use crate::budget::Budget;
use crate::client::{ChatModel, Client};
use crate::context::{Context, SUMMARY_PREFIX};
use crate::conversation::{self, Message};
use crate::error::Cancelled;
use crate::journal::Event;
use crate::mcp::Mcp;
use crate::memory;
use crate::models;
use crate::providers::ProviderConfig;
use crate::session::Session;
use crate::skills::{self, Scope, Skill};
use crate::tools::{bash_tool, run_bash};
use crate::ui::Ui;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SYSTEM_PROMPT: &str = "You are a personal assistant running in the user's terminal. \
Your only tool is bash, which runs shell commands on the user's machine. Use it to read and write \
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

const MAX_STEPS: usize = 30;
const LIST_LIMIT: usize = 10;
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
    tools: Vec<Value>,
    cancel: Arc<AtomicBool>,
    skills: Vec<Skill>,
    skills_scope: Scope,
    store: Option<PathBuf>,
    conversation: Option<String>,
    memory_file: Option<PathBuf>,
    memory: Vec<String>,
    suggestions: Vec<String>,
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
        self.model.add_provider(config)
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
        let mut tools = vec![bash_tool()];
        tools.extend(mcp.definitions());
        Self {
            model,
            session,
            context: Context::default(),
            auto_yes,
            context_limit,
            started: Instant::now(),
            spend: 0.0,
            mcp,
            tools,
            cancel: Arc::new(AtomicBool::new(false)),
            skills,
            skills_scope: Scope::Off,
            store: None,
            conversation: None,
            memory_file: None,
            memory: Vec::new(),
            suggestions: Vec::new(),
        }
    }

    pub fn set_memory_file(&mut self, path: Option<PathBuf>) {
        self.memory_file = path;
    }

    fn reload_memory(&mut self) -> io::Result<()> {
        self.memory = match &self.memory_file {
            Some(path) => memory::load(path)?,
            None => Vec::new(),
        };
        Ok(())
    }

    fn prompt(&self) -> String {
        let mut prompt = SYSTEM_PROMPT.to_string();
        if self.skills_scope.enabled() {
            prompt.push_str(&skills::index(&self.skills, self.skills_scope));
        }
        if !self.memory.is_empty() {
            prompt.push_str(
                "\n\n# Memory\nFacts the user asked you to remember about them and their work. Use them when \
they help; do not recite them unless they are relevant.\n",
            );
            for fact in &self.memory {
                prompt.push_str(&format!("- {fact}\n"));
            }
        }
        prompt
    }

    pub fn memory_command(&mut self, args: &str) -> String {
        const USAGE: &str = "Uso: /memory [list] · /memory add <texto> · /memory del <número> · \
/memory suggest · /memory accept <números>";
        let Some(path) = self.memory_file.clone() else {
            return "No se guarda la memoria.".to_string();
        };
        let (action, rest) = args.split_once(' ').unwrap_or((args, ""));
        let rest = rest.trim();
        let result = match action {
            "" | "list" => return list_memory(&path),
            "add" => memory::add(&path, rest).map(|()| "Recuerdo añadido.".to_string()),
            "del" => match rest.parse::<usize>() {
                Ok(number) => memory::remove(&path, number)
                    .map(|removed| format!("Recuerdo {number} borrado: {removed}")),
                Err(_) => return USAGE.to_string(),
            },
            "accept" => return self.accept_suggestions(&path, rest),
            _ => return USAGE.to_string(),
        };
        result.unwrap_or_else(|err| format!("Error: {err}"))
    }

    fn accept_suggestions(&mut self, path: &Path, args: &str) -> String {
        if self.suggestions.is_empty() {
            return "No hay sugerencias pendientes. Usa /memory suggest primero.".to_string();
        }
        let count = self.suggestions.len();
        let mut chosen = BTreeSet::new();
        for word in args.split_whitespace() {
            match word.parse::<usize>() {
                Ok(number) if (1..=count).contains(&number) => {
                    chosen.insert(number);
                }
                _ => {
                    return format!("No hay ninguna sugerencia «{word}». Elige entre 1 y {count}.");
                }
            }
        }
        if chosen.is_empty() {
            return "Indica los números de las sugerencias a guardar, por ejemplo: /memory accept 1 3."
                .to_string();
        }
        for number in &chosen {
            if let Err(err) = memory::add(path, &self.suggestions[number - 1]) {
                return format!("Error: {err}");
            }
        }
        self.suggestions.clear();
        format!("{} recuerdo(s) añadido(s).", chosen.len())
    }

    pub fn memory_suggest(&mut self) -> Result<String, Box<dyn Error>> {
        if self.memory_file.is_none() {
            return Ok("No se guarda la memoria.".to_string());
        }
        self.apply_queued_ops();
        if self.context.is_empty() {
            return Ok("No hay conversación de la que extraer recuerdos.".to_string());
        }
        self.reload_memory()?;
        let mut messages = vec![json!({ "role": "system", "content": self.prompt() })];
        messages.extend(self.context.messages());
        messages.push(json!({ "role": "user", "content": SUGGEST_PROMPT }));

        let reply = self
            .model
            .chat(&messages, &[], &self.cancel, &mut |_: &str| {})?;
        self.spend += reply.cost;
        let text = strip_reasoning(reply.message["content"].as_str().unwrap_or_default());
        self.suggestions = parse_suggestions(text);
        self.save()?;
        if self.suggestions.is_empty() {
            return Ok("No he encontrado nada que valga la pena recordar.".to_string());
        }
        let mut lines =
            vec!["Recuerdos sugeridos (elige con /memory accept <números>):".to_string()];
        lines.extend(
            self.suggestions
                .iter()
                .enumerate()
                .map(|(index, fact)| format!("  {:>2}  {fact}", index + 1)),
        );
        Ok(lines.join("\n"))
    }

    pub fn set_store(&mut self, dir: Option<PathBuf>) {
        self.store = dir;
    }

    pub fn skills_scope(&self) -> Scope {
        self.skills_scope
    }

    pub fn set_skills(&mut self, scope: Scope) {
        self.skills_scope = scope;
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
        self.conversation = None;
        self.started = Instant::now();
        self.spend = 0.0;
        Ok(self.session.dir().display().to_string())
    }

    pub fn list_conversations(&self) -> String {
        let Some(dir) = &self.store else {
            return "No se guardan conversaciones.".to_string();
        };
        match conversation::list(dir) {
            Ok(summaries) if summaries.is_empty() => "No hay conversaciones guardadas.".to_string(),
            Ok(summaries) => {
                let mut text =
                    String::from("Conversaciones guardadas (/resume <número> para retomar una):");
                for (index, summary) in summaries.iter().take(LIST_LIMIT).enumerate() {
                    text.push_str(&format!(
                        "\n  {:>2}  {:<16} {}",
                        index + 1,
                        conversation::age(summary.modified),
                        summary.preview
                    ));
                }
                text
            }
            Err(err) => format!("No se pudo leer el directorio de conversaciones: {err}"),
        }
    }

    pub fn resume(&mut self, reference: &str) -> Result<Vec<Message>, Box<dyn Error>> {
        let dir = self.store.clone().ok_or("no se guardan conversaciones")?;
        let id = match reference.parse::<usize>() {
            Ok(number) => {
                let summaries = conversation::list(&dir)?;
                number
                    .checked_sub(1)
                    .and_then(|index| summaries.get(index))
                    .map(|summary| summary.id.clone())
                    .ok_or("no hay ninguna conversación con ese número")?
            }
            Err(_) => reference.to_string(),
        };
        let events = conversation::load(&dir, &id)?;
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
        self.conversation = Some(id);
        Ok(conversation::transcript(&events))
    }

    fn save(&mut self) -> io::Result<()> {
        let mut events = self.context.take_journal();
        let Some(dir) = self.store.clone() else {
            return Ok(());
        };
        let has_messages = events
            .iter()
            .any(|event| matches!(event, Event::Add { .. }));
        if events.is_empty() || (self.conversation.is_none() && !has_messages) {
            return Ok(());
        }
        events.push(Event::Budget {
            spend: self.spend,
            elapsed_secs: self.started.elapsed().as_secs(),
        });
        let id = self
            .conversation
            .get_or_insert_with(conversation::new_id)
            .clone();
        conversation::append(&dir, &id, &events)
    }

    fn keep_saved(
        &mut self,
        result: Result<String, Box<dyn Error>>,
    ) -> Result<String, Box<dyn Error>> {
        match self.save() {
            Ok(()) => result,
            Err(err) => result.and(Err(
                format!("no se pudo guardar la conversación: {err}").into()
            )),
        }
    }

    pub fn compact(&mut self, ui: &mut dyn Ui) -> Result<String, Box<dyn Error>> {
        self.apply_queued_ops();
        if self.context.is_empty() {
            return Ok("No hay conversación que compactar.".to_string());
        }
        let mut messages = vec![json!({ "role": "system", "content": self.prompt() })];
        messages.extend(self.context.messages());
        messages.push(json!({ "role": "user", "content": COMPACT_PROMPT }));

        let reply = self
            .model
            .chat(&messages, &[], &self.cancel, &mut |delta| {
                ui.text_delta(delta)
            })?;
        self.spend += reply.cost;
        let summary =
            strip_reasoning(reply.message["content"].as_str().unwrap_or_default()).to_string();
        if summary.is_empty() {
            return Err("el modelo no devolvió un resumen".into());
        }
        self.context
            .replace_with(format!("{SUMMARY_PREFIX}{summary}"));
        self.save()?;
        Ok(summary)
    }

    pub fn turn(&mut self, input: &str, ui: &mut dyn Ui) -> Result<String, Box<dyn Error>> {
        if let Err(err) = self.reload_memory() {
            return Err(format!("no se pudo leer la memoria: {err}").into());
        }
        let id = self
            .context
            .add(vec![json!({ "role": "user", "content": input })]);
        let result = match self.run_turn(ui) {
            Ok(text) => Ok(text),
            Err(err) if err.is::<Cancelled>() => {
                self.context.add(vec![json!({
                    "role": "assistant",
                    "content": "[turno cancelado por el usuario]"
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
        Ok("Límite de pasos alcanzado.".to_string())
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
                ui.text_delta(delta)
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
        } else if self.mcp.has(name) {
            self.run_mcp(name, arguments, ui)
        } else {
            format!("Error: herramienta desconocida {name}")
        };
        ui.tool_output(&output);
        output
    }

    fn run_command(&self, args: &Value, ui: &mut dyn Ui) -> String {
        let Some(command) = args["command"].as_str() else {
            return "Error: falta el argumento command".to_string();
        };

        ui.tool_call(&format!("$ {command}"));
        if self.cancel.load(Ordering::SeqCst) {
            return "Cancelado por el usuario.".to_string();
        }
        if !self.auto_yes && !is_context_command(command) && !ui.approve(command) {
            return "El usuario rechazó este comando.".to_string();
        }
        run_bash(command, &self.session.env(), COMMAND_TIMEOUT, &self.cancel)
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
            return "El usuario rechazó este comando.".to_string();
        }
        self.mcp.call(name, arguments)
    }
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

fn list_memory(path: &Path) -> String {
    match memory::load(path) {
        Ok(facts) if facts.is_empty() => {
            "No hay recuerdos guardados. Añade uno con /memory add <texto>.".to_string()
        }
        Ok(facts) => {
            let lines: Vec<String> = facts
                .iter()
                .enumerate()
                .map(|(index, fact)| format!("  {:>2}  {fact}", index + 1))
                .collect();
            format!(
                "Recuerdos (se envían al modelo en cada turno):\n{}",
                lines.join("\n")
            )
        }
        Err(err) => format!("Error: {err}"),
    }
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
    use crate::ui::PlainUi;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[test]
    fn skills_index_is_sent_only_when_enabled() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let skill = Skill {
            name: "demo".to_string(),
            description: "Haz algo".to_string(),
            path: "/skills/demo/SKILL.md".into(),
            model_invocable: true,
            origin: crate::skills::Origin::Global,
        };
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), vec![skill]);
        assert_eq!(agent.skills_scope(), Scope::Off);
        assert!(!agent.prompt().contains("# Skills"));
        agent.set_skills(Scope::All);
        assert!(agent.prompt().contains("- demo: Haz algo"));
        agent.set_skills(Scope::Off);
        assert!(!agent.prompt().contains("# Skills"));
    }

    #[test]
    fn compact_without_history_does_not_call_the_model() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), Vec::new());
        let summary = agent.compact(&mut PlainUi).unwrap();
        assert_eq!(summary, "No hay conversación que compactar.");
    }

    #[test]
    fn summaries_drop_the_reasoning_block() {
        assert_eq!(strip_reasoning("pienso...</think>\nResumen"), "Resumen");
        assert_eq!(strip_reasoning("  Resumen  "), "Resumen");
    }

    #[test]
    fn new_conversation_resets_context_and_spend() {
        let client = Client::for_tests();
        let session = Session::create().unwrap();
        let mut agent = Agent::new(client, session, true, 1000, Mcp::default(), Vec::new());
        agent.spend = 0.5;
        agent
            .context
            .add(vec![json!({ "role": "user", "content": "hola" })]);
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
            .add(vec![json!({ "role": "user", "content": "hola" })]);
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
        let dir = std::env::temp_dir().join(format!("light-agent-resume-{}", std::process::id()));
        let mut agent = stored_agent(&dir);
        agent
            .context
            .add(vec![json!({ "role": "user", "content": "hola" })]);
        agent.spend = 0.25;
        agent.save().unwrap();
        let id = agent.conversation.clone().unwrap();

        let mut resumed = stored_agent(&dir);
        let history = resumed.resume(&id).unwrap();
        assert_eq!(history, vec![Message::User("hola".to_string())]);
        assert_eq!(resumed.budget().spend, 0.25);
        assert_eq!(resumed.context.messages().len(), 1);
        assert_eq!(resumed.resume("1").unwrap(), history);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clearing_a_saved_conversation_stays_cleared_on_resume() {
        let dir = std::env::temp_dir().join(format!("light-agent-clear-{}", std::process::id()));
        let mut agent = stored_agent(&dir);
        agent
            .context
            .add(vec![json!({ "role": "user", "content": "hola" })]);
        agent.save().unwrap();
        let id = agent.conversation.clone().unwrap();
        agent.clear().unwrap();

        let mut resumed = stored_agent(&dir);
        assert!(resumed.resume(&id).unwrap().is_empty());
        assert!(resumed.context.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn memory_command_manages_the_facts_sent_in_the_prompt() {
        let dir = std::env::temp_dir().join(format!("light-agent-memory-{}", std::process::id()));
        let path = dir.join("memory.md");
        let mut agent = stored_agent(&dir);
        agent.set_memory_file(Some(path.clone()));
        assert!(agent.memory_command("").contains("No hay recuerdos"));
        agent.memory_command("add Me llamo Pepe");
        agent.memory_command("add Trabajo en light");
        agent.reload_memory().unwrap();
        assert!(agent.prompt().contains("- Me llamo Pepe"));
        assert!(agent.memory_command("list").contains("Trabajo en light"));
        assert!(agent.memory_command("del 1").contains("Me llamo Pepe"));
        agent.reload_memory().unwrap();
        assert!(!agent.prompt().contains("Me llamo Pepe"));
        assert!(agent.prompt().contains("- Trabajo en light"));
        assert!(agent.memory_command("del 9").starts_with("Error"));
        assert!(agent.memory_command("borra todo").starts_with("Uso"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn suggestions_are_parsed_from_the_reply() {
        assert_eq!(
            parse_suggestions(
                "1. Me llamo Pepe\n2) Trabajo en light\n- Tengo 3 gatos\n\n* Prefiero respuestas cortas"
            ),
            [
                "Me llamo Pepe",
                "Trabajo en light",
                "Tengo 3 gatos",
                "Prefiero respuestas cortas"
            ]
        );
        assert!(parse_suggestions(" NONE ").is_empty());
    }

    #[test]
    fn accept_adds_only_the_chosen_suggestions_and_clears_them() {
        let dir = std::env::temp_dir().join(format!("light-agent-accept-{}", std::process::id()));
        let path = dir.join("memory.md");
        let mut agent = stored_agent(&dir);
        agent.set_memory_file(Some(path.clone()));
        assert!(
            agent
                .memory_command("accept 1")
                .contains("No hay sugerencias")
        );
        agent.suggestions = vec!["Me llamo Pepe".to_string(), "Trabajo en light".to_string()];
        assert!(agent.memory_command("accept 3").contains("«3»"));
        assert_eq!(
            agent.memory_command("accept 2 2"),
            "1 recuerdo(s) añadido(s)."
        );
        assert_eq!(crate::memory::load(&path).unwrap(), ["Trabajo en light"]);
        assert!(agent.suggestions.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn suggest_without_conversation_does_not_call_the_model() {
        let dir = std::env::temp_dir().join(format!("light-agent-suggest-{}", std::process::id()));
        let mut agent = stored_agent(&dir);
        agent.set_memory_file(Some(dir.join("memory.md")));
        assert!(
            agent
                .memory_suggest()
                .unwrap()
                .contains("No hay conversación")
        );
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
            _on_text: &mut dyn FnMut(&str),
        ) -> Result<Reply, Box<dyn Error>> {
            let next = self
                .replies
                .borrow_mut()
                .pop_front()
                .ok_or("no quedan respuestas guardadas")?;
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
    fn a_turn_without_tools_returns_the_reply() {
        let mut agent = scripted(vec![text_reply("hola")]);
        assert_eq!(agent.turn("buenas", &mut PlainUi).unwrap(), "hola");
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
        assert!(agent.turn("hola", &mut PlainUi).is_err());
        assert!(agent.context.is_empty());
    }

    #[test]
    fn a_cancelled_turn_is_recorded_as_cancelled() {
        let mut agent = scripted(Vec::new());
        agent.cancel_flag().store(true, Ordering::SeqCst);
        let err = agent.turn("hola", &mut PlainUi).unwrap_err();
        assert!(err.is::<Cancelled>());
        let messages = agent.context.messages();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["content"], "[turno cancelado por el usuario]");
    }

    #[test]
    fn a_turn_stops_after_the_maximum_number_of_steps() {
        let replies = (0..MAX_STEPS).map(|_| bash_reply("true")).collect();
        let mut agent = scripted(replies);
        assert_eq!(
            agent.turn("bucle", &mut PlainUi).unwrap(),
            "Límite de pasos alcanzado."
        );
    }

    #[test]
    fn nothing_is_written_until_there_is_a_message() {
        let dir = std::env::temp_dir().join(format!("light-agent-empty-{}", std::process::id()));
        let mut agent = stored_agent(&dir);
        agent.clear().unwrap();
        assert!(!dir.exists());
    }
}
