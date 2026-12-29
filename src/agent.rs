use crate::budget::Budget;
use crate::client::{ChatModel, Client};
use crate::context::{Context, SUMMARY_PREFIX};
use crate::conversation::{self, Message, Store, Summary};
use crate::error::Cancelled;
use crate::journal::Event;
use crate::mcp::{self, Mcp, ServerConfig};
use crate::memory::Memory;
use crate::models;
use crate::providers::ProviderConfig;
use crate::session::Session;
use crate::skills::{self, Skill};
use crate::tools::{bash_tool, run_bash, webfetch_tool, websearch_tool};
use crate::ui::{Ui, forward};
use crate::web;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SYSTEM_PROMPT: &str = "You are Light, a personal assistant running in the user's terminal. \
Your main tool is bash, which runs shell commands on the user's machine. Use it to read and write \
files, search, run programs and inspect the system. Work in small steps: run one command, read the \
result, then decide the next step. Reply to the user in their language.

You manage your own context window with the `ctx` command, available from bash:
- `ctx list` shows the context groups with their ids and sizes, plus changes you queued that apply before your next step.
- `ctx drop <id> ...` removes groups you no longer need.
- `ctx summarize <id> ... -- <summary>` replaces groups with a summary you write. Keep it factual \
and complete enough to keep working.

Each request ends with a [budget] line showing elapsed time, spend and context usage. Check it: when \
context is nearly full, summarize or drop old groups; when time or spend is high, wrap up with what \
you have.

Some extra tools may come from MCP servers; use them when they fit the task.

Ask before anything destructive (deleting, overwriting, sending data, pushing code). When the task \
is done, reply to the user without calling a tool.";

const WEB_PROMPT: &str = "\
Web tools are enabled: `websearch` searches the web for pages and snippets, and `webfetch` reads \
the text of a URL. Use them for information outside the local machine.";

const MAX_STEPS: usize = 30;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const COMPACT_PROMPT: &str = "Summarize the conversation so far so that work can continue later without \
losing anything important. Keep every fact the user stated about themselves or their project (names, \
preferences, goals, constraints), the decisions taken, relevant files and commands, results, and what is \
still pending. Write it as plain sentences, not tables. Reply only with the summary, in the user's language.";

const SUGGEST_PROMPT: &str = "List the facts worth remembering about the user for future conversations: who they are, \
their work and projects, stable preferences and constraints, and how they want you to behave. Only include \
what the user stated or clearly confirmed. Skip one-off requests, temporary states, and anything sensitive \
such as passwords, keys or health details, unless the user explicitly asked you to remember it. Do not repeat \
facts already in your memory. Write each fact as one short sentence in the user's language, one per line, \
prefixed with \"- \". If there is nothing worth remembering, reply with exactly NONE. Reply only with the list.";

pub struct Agent<M: ChatModel = Client> {
    model: M,
    session: Session,
    context: Context,
    auto_yes: bool,
    context_limit: usize,
    started: Instant,
    spend: f64,
    mcp: Mcp,
    mcp_config: Option<PathBuf>,
    web_enabled: bool,
    tools: Vec<Value>,
    cancel: Arc<AtomicBool>,
    skills: Vec<Skill>,
    skills_enabled: BTreeSet<String>,
    store: Store,
    memory: Memory,
}

impl Agent<Client> {
    pub fn model(&self) -> &str {
        &self.model.model
    }

    pub fn model_command(&mut self, args: &str) -> String {
        models::command(&mut self.model, args)
    }

    pub fn catalog(&self) -> models::Catalog {
        models::catalog(&self.model)
    }

    pub fn has_providers(&self) -> bool {
        !self.model.provider_names().is_empty()
    }

    pub fn add_provider(&mut self, config: ProviderConfig) -> Result<String, String> {
        self.model.save_provider(&config)?;
        let text = self.model.add_provider(config)?;
        let _ = self.model.save_selection();
        Ok(text)
    }

    pub fn select_model(&mut self, provider: &str, model: &str) -> String {
        models::select(&mut self.model, provider, model)
    }
}

impl<M: ChatModel> Agent<M> {
    pub fn new(
        model: M,
        session: Session,
        auto_yes: bool,
        context_limit: usize,
        mcp: Mcp,
        skills: Vec<Skill>,
    ) -> Self {
        let tools = tool_definitions(false, &mcp);
        Self {
            model,
            session,
            context: Context::default(),
            auto_yes,
            context_limit,
            started: Instant::now(),
            spend: 0.0,
            mcp,
            mcp_config: None,
            web_enabled: false,
            tools,
            cancel: Arc::new(AtomicBool::new(false)),
            skills,
            skills_enabled: BTreeSet::new(),
            store: Store::default(),
            memory: Memory::default(),
        }
    }

    pub fn set_memory_file(&mut self, path: Option<PathBuf>) {
        self.memory = Memory::new(path);
    }

    fn reload_memory(&mut self) -> io::Result<()> {
        self.memory.reload()
    }

    fn prompt(&self) -> String {
        let mut prompt = SYSTEM_PROMPT.to_string();
        if !self.skills_enabled.is_empty() {
            prompt.push_str(&skills::index(&self.skills, &self.skills_enabled));
        }
        if self.web_enabled {
            prompt.push_str(WEB_PROMPT);
        }
        if let Some(section) = self.memory.section() {
            prompt.push_str(&section);
        }
        prompt
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn memory_mut(&mut self) -> &mut Memory {
        &mut self.memory
    }

    pub fn suggest_memories(&mut self) -> Result<Option<Vec<String>>, Box<dyn Error>> {
        self.apply_queued_ops();
        if self.context.is_empty() {
            return Ok(None);
        }
        self.reload_memory()?;
        let mut messages = vec![json!({ "role": "system", "content": self.prompt() })];
        messages.extend(self.context.messages());
        messages.push(json!({ "role": "user", "content": SUGGEST_PROMPT }));

        let reply = self.model.chat(&messages, &[], &self.cancel, &mut |_| {})?;
        self.spend += reply.cost;
        let text = strip_reasoning(reply.message["content"].as_str().unwrap_or_default());
        let suggestions = parse_suggestions(text);
        self.memory.set_suggestions(suggestions.clone());
        self.save()?;
        Ok(Some(suggestions))
    }

    pub fn set_store(&mut self, dir: Option<PathBuf>) {
        self.store = Store::new(dir);
    }

    pub fn set_mcp_config(&mut self, path: Option<PathBuf>) {
        self.mcp_config = path;
    }

    pub fn web_enabled(&self) -> bool {
        self.web_enabled
    }

    pub fn set_web(&mut self, enabled: bool) {
        self.web_enabled = enabled;
        self.refresh_tools();
    }

    fn refresh_tools(&mut self) {
        self.tools = tool_definitions(self.web_enabled, &self.mcp);
    }

    pub fn mcp_status(&self) -> Vec<mcp::ServerStatus> {
        self.mcp.status()
    }

    pub fn mcp_counts(&self) -> (usize, usize) {
        (self.mcp.server_count(), self.mcp.tool_count())
    }

    pub fn mcp_on(&mut self, names: &[String]) -> Result<Vec<String>, String> {
        let warnings = self.mcp.enable(names)?;
        self.refresh_tools();
        Ok(warnings)
    }

    pub fn mcp_off(&mut self, names: &[String]) -> Result<(), String> {
        self.mcp.disable(names)?;
        self.refresh_tools();
        Ok(())
    }

    pub fn add_mcp_server(
        &mut self,
        name: &str,
        config: ServerConfig,
        activate: bool,
    ) -> Result<String, String> {
        let Some(path) = self.mcp_config.clone() else {
            return Err("MCP configuration is not saved.".to_string());
        };
        let saved = mcp::read_config(&path).map_err(|err| err.to_string())?;
        if saved.contains_key(name) || self.mcp.knows(name) {
            return Err(format!("MCP server \"{name}\" already exists."));
        }
        if !activate {
            mcp::save_server(&path, name, &config)
                .map_err(|err| format!("Could not save the server in {}: {err}", path.display()))?;
            self.mcp.queue(name, config);
            return Ok(format!(
                "MCP server \"{name}\" saved. Enable it with /mcp on {name}."
            ));
        }
        self.mcp.queue(name, config.clone());
        let warnings = match self.mcp.enable(&[name.to_string()]) {
            Ok(warnings) => warnings,
            Err(err) => {
                self.mcp.forget(name);
                return Err(err);
            }
        };
        if let Some(warning) = warnings.first() {
            self.mcp.forget(name);
            let reason = warning
                .strip_prefix(&format!("{name}: "))
                .unwrap_or(warning);
            return Err(format!("Could not connect: {reason}"));
        }
        self.refresh_tools();
        let tools = self
            .mcp
            .status()
            .into_iter()
            .find(|status| status.name == name)
            .map_or(0, |status| status.tools);
        mcp::save_server(&path, name, &config).map_err(|err| {
            format!(
                "\"{name}\" is connected in this session, but could not be saved in {}: {err}",
                path.display()
            )
        })?;
        Ok(format!("MCP server \"{name}\" connected: {tools} tool(s)."))
    }

    pub fn add_mcp_url(&mut self, url: &str, token_env: Option<String>) -> Result<String, String> {
        let host = mcp::host_of(url)?;
        let name = self.free_server_name(&host)?;
        self.add_mcp_server(&name, ServerConfig::http(url, token_env.as_deref()), true)
    }

    fn free_server_name(&self, base: &str) -> Result<String, String> {
        let saved = match &self.mcp_config {
            Some(path) => mcp::read_config(path).map_err(|err| err.to_string())?,
            None => BTreeMap::new(),
        };
        let taken = |name: &str| saved.contains_key(name) || self.mcp.knows(name);
        let mut name = base.to_string();
        let mut number = 2;
        while taken(&name) {
            name = format!("{base}-{number}");
            number += 1;
        }
        Ok(name)
    }

    pub fn skills_enabled(&self) -> &BTreeSet<String> {
        &self.skills_enabled
    }

    pub fn set_skills(&mut self, names: BTreeSet<String>) {
        self.skills_enabled = names;
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    pub fn budget(&self) -> Budget {
        Budget {
            elapsed_secs: self.started.elapsed().as_secs(),
            spend: self.spend,
            used_tokens: self.context.tokens() + self.prompt().len() / 4,
            limit_tokens: self.context_limit,
        }
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.context.clear();
        self.save()
    }

    pub fn new_conversation(&mut self) -> io::Result<String> {
        self.session = Session::create()?;
        self.context = Context::default();
        self.store.start_new();
        self.started = Instant::now();
        self.spend = 0.0;
        Ok(self.session.dir().display().to_string())
    }

    pub fn conversations(&self) -> Option<io::Result<Vec<Summary>>> {
        self.store.dir().map(|_| self.store.list())
    }

    pub fn resume(&mut self, reference: &str) -> Result<Vec<Message>, Box<dyn Error>> {
        let events = self.store.resume(reference)?;
        self.context = Context::from_events(&events);
        let budget = events.iter().rev().find_map(|event| match event {
            Event::Budget {
                spend,
                elapsed_secs,
            } => Some((*spend, *elapsed_secs)),
            _ => None,
        });
        if let Some((spend, elapsed)) = budget {
            self.spend = spend;
            self.started = Instant::now()
                .checked_sub(Duration::from_secs(elapsed))
                .unwrap_or_else(Instant::now);
        }
        Ok(conversation::transcript(&events))
    }

    fn save(&mut self) -> io::Result<()> {
        let events = self.context.take_journal();
        let budget = Event::Budget {
            spend: self.spend,
            elapsed_secs: self.started.elapsed().as_secs(),
        };
        self.store.save(events, budget)
    }

    fn keep_saved(
        &mut self,
        result: Result<String, Box<dyn Error>>,
    ) -> Result<String, Box<dyn Error>> {
        match self.save() {
            Ok(()) => result,
            Err(err) => result.and(Err(format!("could not save the conversation: {err}").into())),
        }
    }

    pub fn compact(&mut self, ui: &mut dyn Ui) -> Result<Option<String>, Box<dyn Error>> {
        self.apply_queued_ops();
        if self.context.is_empty() {
            return Ok(None);
        }
        let mut messages = vec![json!({ "role": "system", "content": self.prompt() })];
        messages.extend(self.context.messages());
        messages.push(json!({ "role": "user", "content": COMPACT_PROMPT }));

        let reply = self
            .model
            .chat(&messages, &[], &self.cancel, &mut |delta| {
                forward(ui, delta)
            })?;
        self.spend += reply.cost;
        let summary =
            strip_reasoning(reply.message["content"].as_str().unwrap_or_default()).to_string();
        if summary.is_empty() {
            return Err("the model did not return a summary".into());
        }
        self.context
            .replace_with(format!("{SUMMARY_PREFIX}{summary}"));
        self.save()?;
        Ok(Some(summary))
    }

    pub fn turn(&mut self, input: &str, ui: &mut dyn Ui) -> Result<String, Box<dyn Error>> {
        if let Err(err) = self.reload_memory() {
            return Err(format!("could not read memory: {err}").into());
        }
        let id = self
            .context
            .add(vec![json!({ "role": "user", "content": input })]);
        let result = match self.run_turn(ui) {
            Ok(text) => Ok(text),
            Err(err) if err.is::<Cancelled>() => {
                self.context.add(vec![json!({
                    "role": "assistant",
                    "content": "[turn cancelled by the user]"
                })]);
                Err(err)
            }
            Err(err) => {
                self.context.remove_from(id);
                Err(err)
            }
        };
        self.keep_saved(result)
    }

    fn run_turn(&mut self, ui: &mut dyn Ui) -> Result<String, Box<dyn Error>> {
        for _ in 0..MAX_STEPS {
            if self.cancel.load(Ordering::SeqCst) {
                return Err(Box::new(Cancelled));
            }
            self.apply_queued_ops();
            let message = self.complete(ui)?;
            let calls = message["tool_calls"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let text = message["content"].as_str().unwrap_or_default().to_string();
            if calls.is_empty() {
                self.context.add(vec![message]);
                return Ok(text);
            }

            let mut group = vec![message];
            for call in &calls {
                let result = self.execute(call, ui);
                group.push(json!({
                    "role": "tool",
                    "tool_call_id": call["id"],
                    "content": result
                }));
            }
            self.context.add(group);
        }
        Ok("Step limit reached.".to_string())
    }

    fn apply_queued_ops(&mut self) {
        for op in self.session.take_ops() {
            self.context.apply(op);
        }
    }

    fn complete(&mut self, ui: &mut dyn Ui) -> Result<Value, Box<dyn Error>> {
        let budget = self.budget().to_string();
        let mut messages = vec![json!({ "role": "system", "content": self.prompt() })];
        messages.extend(self.context.messages());
        if let Some(last) = messages.last_mut() {
            let content = last["content"].as_str().unwrap_or_default();
            last["content"] = json!(format!("{content}\n\n[budget] {budget}"));
        }

        self.session
            .write_state(self.context.describe(), budget.clone())?;

        let reply = self
            .model
            .chat(&messages, &self.tools, &self.cancel, &mut |delta| {
                forward(ui, delta)
            })?;
        self.spend += reply.cost;
        Ok(reply.message)
    }

    fn execute(&mut self, call: &Value, ui: &mut dyn Ui) -> String {
        let name = call["function"]["name"].as_str().unwrap_or_default();
        let arguments: Value =
            serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or("{}"))
                .unwrap_or(Value::Null);
        let output = if name == "bash" {
            self.run_command(&arguments, ui)
        } else if name == "websearch" && self.web_enabled {
            let query = arguments["query"].as_str().unwrap_or_default();
            self.run_web(&format!("websearch: {query}"), ui, || {
                web::search(query, &self.cancel)
            })
        } else if name == "webfetch" && self.web_enabled {
            let url = arguments["url"].as_str().unwrap_or_default();
            self.run_web(&format!("webfetch: {url}"), ui, || {
                web::fetch(url, &self.cancel)
            })
        } else if self.mcp.has(name) {
            self.run_mcp(name, arguments, ui)
        } else {
            format!("Error: unknown tool {name}")
        };
        ui.tool_output(&output);
        output
    }

    fn run_command(&self, args: &Value, ui: &mut dyn Ui) -> String {
        let Some(command) = args["command"].as_str() else {
            return "Error: missing command argument".to_string();
        };

        ui.tool_call(&format!("$ {command}"));
        if self.cancel.load(Ordering::SeqCst) {
            return "Cancelled by the user.".to_string();
        }
        if !self.auto_yes && !is_context_command(command) && !ui.approve(command) {
            return "The user rejected this command.".to_string();
        }
        run_bash(command, &self.session.env(), COMMAND_TIMEOUT, &self.cancel)
    }

    fn run_web(&self, label: &str, ui: &mut dyn Ui, run: impl FnOnce() -> String) -> String {
        ui.tool_call(label);
        if self.cancel.load(Ordering::SeqCst) {
            return "Cancelled by the user.".to_string();
        }
        if !self.auto_yes && !ui.approve(label) {
            return "The user rejected this command.".to_string();
        }
        run()
    }

    fn run_mcp(&mut self, name: &str, arguments: Value, ui: &mut dyn Ui) -> String {
        let arguments = if arguments.is_null() {
            json!({})
        } else {
            arguments
        };
        let label = format!("mcp: {name} {arguments}");
        ui.tool_call(&label);
        if !self.auto_yes && !ui.approve(&label) {
            return "The user rejected this command.".to_string();
        }
        self.mcp.call(name, arguments)
    }
}

fn tool_definitions(web: bool, mcp: &Mcp) -> Vec<Value> {
    let mut tools = vec![bash_tool()];
    if web {
        tools.push(websearch_tool());
        tools.push(webfetch_tool());
    }
    tools.extend(mcp.definitions());
    tools
}

fn parse_suggestions(text: &str) -> Vec<String> {
    if text.trim() == "NONE" {
        return Vec::new();
    }
    text.lines()
        .map(strip_marker)
        .filter(|fact| !fact.is_empty())
        .map(str::to_string)
        .collect()
}

fn strip_marker(line: &str) -> &str {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return rest.trim();
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = line[digits..].strip_prefix(['.', ')'])
    {
        return rest.trim();
    }
    line
}

fn strip_reasoning(text: &str) -> &str {
    let answer = text
        .rsplit_once("</think>")
        .map_or(text, |(_, after)| after);
    answer.trim()
}

fn is_context_command(command: &str) -> bool {
    command.split_whitespace().next() == Some("ctx")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Reply;
    use crate::stream::Delta;
    use crate::ui::PlainUi;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[test]
    fn skills_index_is_sent_only_when_enabled() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let skill = Skill {
            name: "demo".to_string(),
            description: "Do something".to_string(),
            path: "/skills/demo/SKILL.md".into(),
            model_invocable: true,
            origin: crate::skills::Origin::Global,
        };
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), vec![skill]);
        assert!(agent.skills_enabled().is_empty());
        assert!(!agent.prompt().contains("# Skills"));
        agent.set_skills(BTreeSet::from(["demo".to_string()]));
        assert!(agent.prompt().contains("- demo: Do something"));
        agent.set_skills(BTreeSet::new());
        assert!(!agent.prompt().contains("# Skills"));
    }

    #[test]
    fn the_system_prompt_names_the_agent() {
        let agent = Agent::new(
            Client::for_tests(),
            Session::create().unwrap(),
            true,
            1000,
            Mcp::default(),
            vec![],
        );
        assert!(agent.prompt().starts_with("You are Light, "));
    }

    #[test]
    fn compact_without_history_does_not_call_the_model() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), Vec::new());
        let summary = agent.compact(&mut PlainUi).unwrap();
        assert!(summary.is_none());
    }

    #[test]
    fn summaries_drop_the_reasoning_block() {
        assert_eq!(strip_reasoning("thinking...</think>\nSummary"), "Summary");
        assert_eq!(strip_reasoning("  Summary  "), "Summary");
    }

    #[test]
    fn new_conversation_resets_context_and_spend() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), Vec::new());
        agent.spend = 0.5;
        agent
            .context
            .add(vec![json!({ "role": "user", "content": "hello" })]);
        let dir = agent.new_conversation().unwrap();
        assert!(agent.context.is_empty());
        assert_eq!(agent.budget().spend, 0.0);
        assert!(dir.contains("light-"));
    }

    #[test]
    fn budget_reports_spend_and_context_limit() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), Vec::new());
        agent.spend = 0.0123;
        let budget = agent.budget();
        assert_eq!(budget.limit_tokens, 1000);
        assert!(budget.to_string().contains("spend $0.0123"));
    }

    #[test]
    fn clear_drops_the_conversation() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), Vec::new());
        agent
            .context
            .add(vec![json!({ "role": "user", "content": "hello" })]);
        agent.clear().unwrap();
        assert_eq!(agent.context.tokens(), 0);
    }

    fn stored_agent(dir: &std::path::Path) -> Agent {
        let mut agent = Agent::new(
            Client::for_tests(),
            Session::create().unwrap(),
            true,
            1000,
            Mcp::default(),
            Vec::new(),
        );
        agent.set_store(Some(dir.to_path_buf()));
        agent
    }

    #[test]
    fn a_saved_conversation_resumes_with_its_context_and_spend() {
        let dir = crate::testing::temp_dir("agent-resume");
        let mut agent = stored_agent(&dir);
        agent
            .context
            .add(vec![json!({ "role": "user", "content": "hello" })]);
        agent.spend = 0.25;
        agent.save().unwrap();
        let id = agent.store.current_id().unwrap().to_string();

        let mut resumed = stored_agent(&dir);
        let history = resumed.resume(&id).unwrap();
        assert_eq!(history, vec![Message::User("hello".to_string())]);
        assert_eq!(resumed.budget().spend, 0.25);
        assert_eq!(resumed.context.messages().len(), 1);
        assert_eq!(resumed.resume("1").unwrap(), history);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clearing_a_saved_conversation_stays_cleared_on_resume() {
        let dir = crate::testing::temp_dir("agent-clear");
        let mut agent = stored_agent(&dir);
        agent
            .context
            .add(vec![json!({ "role": "user", "content": "hello" })]);
        agent.save().unwrap();
        let id = agent.store.current_id().unwrap().to_string();
        agent.clear().unwrap();

        let mut resumed = stored_agent(&dir);
        assert!(resumed.resume(&id).unwrap().is_empty());
        assert!(resumed.context.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn suggestions_are_parsed_from_the_reply() {
        assert_eq!(
            parse_suggestions(
                "1. My name is Pepe\n2) I work on Light\n- I have 3 cats\n\n* I prefer short answers"
            ),
            [
                "My name is Pepe",
                "I work on Light",
                "I have 3 cats",
                "I prefer short answers"
            ]
        );
        assert!(parse_suggestions(" NONE ").is_empty());
    }

    struct Scripted {
        replies: RefCell<VecDeque<Result<Value, String>>>,
    }

    impl ChatModel for Scripted {
        fn chat(
            &self,
            _messages: &[Value],
            _tools: &[Value],
            _cancel: &AtomicBool,
            _on_delta: &mut dyn FnMut(Delta<'_>),
        ) -> Result<Reply, Box<dyn Error>> {
            let next = self
                .replies
                .borrow_mut()
                .pop_front()
                .ok_or("no saved replies left")?;
            next.map(|message| Reply { message, cost: 0.0 })
                .map_err(Into::into)
        }
    }

    fn scripted(replies: Vec<Result<Value, String>>) -> Agent<Scripted> {
        Agent::new(
            Scripted {
                replies: RefCell::new(replies.into()),
            },
            Session::create().unwrap(),
            true,
            1000,
            Mcp::default(),
            Vec::new(),
        )
    }

    fn text_reply(text: &str) -> Result<Value, String> {
        Ok(json!({ "role": "assistant", "content": text }))
    }

    fn bash_reply(command: &str) -> Result<Value, String> {
        Ok(json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{
                "id": "c1",
                "type": "function",
                "function": {
                    "name": "bash",
                    "arguments": json!({ "command": command }).to_string()
                }
            }]
        }))
    }

    #[test]
    fn web_tools_are_off_by_default_and_toggle_with_set_web() {
        let mut agent = scripted(vec![]);
        let names = |agent: &Agent<Scripted>| -> Vec<String> {
            agent
                .tools
                .iter()
                .map(|tool| tool["function"]["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names(&agent), ["bash"]);
        assert!(!agent.prompt().contains("Web tools are enabled"));
        agent.set_web(true);
        assert_eq!(names(&agent), ["bash", "websearch", "webfetch"]);
        assert!(agent.prompt().contains("Web tools are enabled"));
        agent.set_web(false);
        assert_eq!(names(&agent), ["bash"]);
        assert!(!agent.prompt().contains("Web tools are enabled"));
    }

    struct DenyUi;

    impl Ui for DenyUi {
        fn text_delta(&mut self, _delta: &str) {}
        fn reasoning_delta(&mut self, _delta: &str) {}
        fn tool_call(&mut self, _label: &str) {}
        fn tool_output(&mut self, _output: &str) {}
        fn approve(&mut self, _label: &str) -> bool {
            false
        }
    }

    #[test]
    fn web_tools_ask_for_approval_and_unknown_when_disabled() {
        let mut agent = scripted(vec![]);
        agent.auto_yes = false;
        let call = json!({
            "id": "c1",
            "function": { "name": "webfetch", "arguments": r#"{"url":"https://example.com"}"# }
        });
        assert_eq!(
            agent.execute(&call, &mut DenyUi),
            "Error: unknown tool webfetch"
        );
        agent.set_web(true);
        assert_eq!(
            agent.execute(&call, &mut DenyUi),
            "The user rejected this command."
        );
    }

    #[test]
    fn a_turn_without_tools_returns_the_reply() {
        let mut agent = scripted(vec![text_reply("hello")]);
        assert_eq!(agent.turn("buenas", &mut PlainUi).unwrap(), "hello");
        assert_eq!(agent.context.messages().len(), 2);
    }

    #[test]
    fn tool_output_goes_back_to_the_model() {
        let mut agent = scripted(vec![bash_reply("echo listo"), text_reply("fin")]);
        assert_eq!(agent.turn("ejecuta", &mut PlainUi).unwrap(), "fin");
        let messages = agent.context.messages();
        assert_eq!(messages[2]["role"], "tool");
        assert!(messages[2]["content"].as_str().unwrap().contains("listo"));
    }

    #[test]
    fn a_failed_turn_leaves_no_trace_in_the_context() {
        let mut agent = scripted(vec![Err("boom".to_string())]);
        assert!(agent.turn("hello", &mut PlainUi).is_err());
        assert!(agent.context.is_empty());
    }

    #[test]
    fn a_cancelled_turn_is_recorded_as_cancelled() {
        let mut agent = scripted(Vec::new());
        agent.cancel_flag().store(true, Ordering::SeqCst);
        let err = agent.turn("hello", &mut PlainUi).unwrap_err();
        assert!(err.is::<Cancelled>());
        let messages = agent.context.messages();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["content"], "[turn cancelled by the user]");
    }

    #[test]
    fn a_turn_stops_after_the_maximum_number_of_steps() {
        let replies = (0..MAX_STEPS).map(|_| bash_reply("true")).collect();
        let mut agent = scripted(replies);
        assert_eq!(
            agent.turn("loop", &mut PlainUi).unwrap(),
            "Step limit reached."
        );
    }

    #[test]
    fn nothing_is_written_until_there_is_a_message() {
        let dir = crate::testing::temp_dir("agent-empty");
        let mut agent = stored_agent(&dir);
        agent.clear().unwrap();
        assert!(!dir.exists());
    }
}
