use crate::agent::Agent;
use crate::client::Client;
use crate::commands::{self, Command};
use crate::conversation;
use crate::error::Cancelled;
use crate::mcp::ServerConfig;
use crate::memory::Memory;
use crate::providers::{self, ProviderConfig};
use crate::skills::{self, Expanded, Skill};
use crate::ui::{Reply, Ui};
use crate::web;
use std::collections::BTreeSet;
use std::error::Error;

const LIST_LIMIT: usize = 10;
const MEMORY_USAGE: &str = "Usage: /memory [list] · /memory add <text> · /memory del <number> · \
/memory suggest · /memory accept <numbers>";
const MCP_USAGE: &str = "Usage: /mcp [on|off [name...]] · /mcp <url> [--token-env VAR] · /mcp add <name> <command> [args...]";
const WEB_USAGE: &str = "Usage: /web [on|off]";

pub enum Action {
    Turn { text: String, message: String },
    Command(Command),
    Skills(BTreeSet<String>),
    AddProvider(ProviderConfig),
    SelectModel { provider: String, model: String },
}

pub enum Input {
    Act(Action),
    Notice(Reply),
}

pub fn route(line: &str, skills: &[Skill], enabled: &BTreeSet<String>) -> Input {
    match skills::expand(line, skills, enabled) {
        Some(Expanded::List(text)) => Input::Notice(Reply::Info(text)),
        Some(Expanded::Error(text)) => Input::Notice(Reply::Error(text)),
        Some(Expanded::Enable(names)) => Input::Act(Action::Skills(names)),
        Some(Expanded::Turn(message)) => Input::Act(Action::Turn {
            text: line.to_string(),
            message,
        }),
        None => match commands::parse(line) {
            Some(command) => Input::Act(Action::Command(command)),
            None => Input::Act(Action::Turn {
                text: line.to_string(),
                message: line.to_string(),
            }),
        },
    }
}

pub fn run(agent: &mut Agent<Client>, action: Action, ui: &mut dyn Ui) -> Reply {
    match action {
        Action::Turn { message, .. } => turn_reply(agent.turn(&message, ui)),
        Action::Skills(names) => {
            let count = names.len();
            agent.set_skills(names);
            Reply::Info(format!("Skills active for the model: {count}."))
        }
        Action::AddProvider(config) => match agent.add_provider(config) {
            Ok(text) => Reply::Info(text),
            Err(err) => Reply::Error(err),
        },
        Action::SelectModel { provider, model } => {
            Reply::Info(agent.select_model(&provider, &model))
        }
        Action::Command(command) => command_reply(agent, command, ui),
    }
}

fn turn_reply(result: Result<String, Box<dyn Error>>) -> Reply {
    match result {
        Ok(text) => Reply::Text(text),
        Err(err) if err.is::<Cancelled>() => Reply::Cancelled,
        Err(err) => Reply::Error(err.to_string()),
    }
}

fn command_reply(agent: &mut Agent<Client>, command: Command, ui: &mut dyn Ui) -> Reply {
    match command {
        Command::Exit => Reply::Quit,
        Command::Clear => match agent.clear() {
            Ok(()) => Reply::Info("Conversation cleared.".to_string()),
            Err(err) => Reply::Error(format!("Could not save the conversation: {err}")),
        },
        Command::New => match agent.new_conversation() {
            Ok(dir) => Reply::Started(dir),
            Err(err) => Reply::Error(format!("Could not create the session: {err}")),
        },
        Command::Resume(reference) if reference.is_empty() => {
            Reply::Info(conversations_text(agent))
        }
        Command::Resume(reference) => match agent.resume(&reference) {
            Ok(history) => Reply::Resumed(history),
            Err(err) => Reply::Error(err.to_string()),
        },
        Command::Compact => match agent.compact(ui) {
            Ok(Some(summary)) => Reply::Text(summary),
            Ok(None) => Reply::Info("No conversation to compact.".to_string()),
            Err(err) => Reply::Error(err.to_string()),
        },
        Command::Help => Reply::Info(commands::help_text()),
        Command::Provider => Reply::Info(format!(
            "Add providers from the TUI with /provider. File: {}",
            providers::config_path()
                .map(|path| path.display().to_string())
                .unwrap_or_default()
        )),
        Command::Model(args) if args.is_empty() => {
            if agent.has_providers() {
                Reply::Catalog(agent.catalog())
            } else {
                Reply::Info(providers::NO_PROVIDERS.to_string())
            }
        }
        Command::Model(args) => Reply::Info(agent.model_command(&args)),
        Command::Memory(args) => memory_command(agent, &args),
        Command::MemorySuggest => memory_suggest(agent),
        Command::Mcp(args) => mcp_command(agent, &args),
        Command::Web(args) => web_command(agent, &args),
        Command::Unknown(other) => Reply::Error(format!("Unknown command: {other}. Try /help.")),
    }
}

fn conversations_text(agent: &Agent<Client>) -> String {
    match agent.conversations() {
        None => "Conversations are not saved.".to_string(),
        Some(Err(err)) => format!("Could not read the conversations directory: {err}"),
        Some(Ok(summaries)) if summaries.is_empty() => "No saved conversations.".to_string(),
        Some(Ok(summaries)) => {
            let mut text = String::from("Saved conversations (/resume <number> to resume one):");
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
    }
}

fn memory_command(agent: &mut Agent<Client>, args: &str) -> Reply {
    if agent.memory().path().is_none() {
        return Reply::Info("Memory is not saved.".to_string());
    }
    let (action, rest) = args.split_once(' ').unwrap_or((args, ""));
    let rest = rest.trim();
    match action {
        "" | "list" => match agent.memory_mut().reload() {
            Ok(()) => Reply::Info(list_memory(agent.memory())),
            Err(err) => Reply::Error(err.to_string()),
        },
        "add" => match agent.memory_mut().remember(rest) {
            Ok(()) => Reply::Info("Memory added.".to_string()),
            Err(err) => Reply::Error(err.to_string()),
        },
        "del" => match rest.parse::<usize>() {
            Ok(number) => match agent.memory_mut().forget(number) {
                Ok(removed) => Reply::Info(format!("Memory {number} removed: {removed}")),
                Err(err) => Reply::Error(err.to_string()),
            },
            Err(_) => Reply::Info(MEMORY_USAGE.to_string()),
        },
        "accept" => accept_suggestions(agent, rest),
        _ => Reply::Info(MEMORY_USAGE.to_string()),
    }
}

fn accept_suggestions(agent: &mut Agent<Client>, args: &str) -> Reply {
    let suggestions = agent.memory().suggestions();
    if suggestions.is_empty() {
        return Reply::Info("No pending suggestions. Use /memory suggest first.".to_string());
    }
    let count = suggestions.len();
    let mut chosen = BTreeSet::new();
    for word in args.split_whitespace() {
        match word.parse::<usize>() {
            Ok(number) if (1..=count).contains(&number) => {
                chosen.insert(number);
            }
            _ => {
                return Reply::Info(format!(
                    "No suggestion \"{word}\". Choose between 1 and {count}."
                ));
            }
        }
    }
    if chosen.is_empty() {
        return Reply::Info(
            "Give the numbers of the suggestions to save, e.g. /memory accept 1 3.".to_string(),
        );
    }
    let facts: Vec<String> = chosen
        .iter()
        .map(|number| suggestions[number - 1].clone())
        .collect();
    match agent.memory_mut().accept(&facts) {
        Ok(()) => Reply::Info(format!("{} memory/memories added.", facts.len())),
        Err(err) => Reply::Error(err.to_string()),
    }
}

fn memory_suggest(agent: &mut Agent<Client>) -> Reply {
    if agent.memory().path().is_none() {
        return Reply::Info("Memory is not saved.".to_string());
    }
    match agent.suggest_memories() {
        Ok(None) => Reply::Info("No conversation to extract memories from.".to_string()),
        Ok(Some(facts)) if facts.is_empty() => {
            Reply::Info("I found nothing worth remembering.".to_string())
        }
        Ok(Some(facts)) => Reply::Info(format!(
            "Suggested memories (choose with /memory accept <numbers>):\n{}",
            numbered(&facts)
        )),
        Err(err) => Reply::Error(err.to_string()),
    }
}

fn mcp_command(agent: &mut Agent<Client>, args: &str) -> Reply {
    let mut words = args.split_whitespace();
    match words.next() {
        None | Some("list") => Reply::Info(mcp_text(agent)),
        Some("on") => {
            let names: Vec<String> = words.map(str::to_string).collect();
            match agent.mcp_on(&names) {
                Ok(warnings) => {
                    let mut text = mcp_text(agent);
                    for warning in warnings {
                        text.push_str(&format!("\n  could not connect to {warning}"));
                    }
                    Reply::Info(text)
                }
                Err(err) => Reply::Error(err),
            }
        }
        Some("off") => {
            let names: Vec<String> = words.map(str::to_string).collect();
            match agent.mcp_off(&names) {
                Ok(()) => Reply::Info(mcp_text(agent)),
                Err(err) => Reply::Error(err),
            }
        }
        Some(url) if url.starts_with("http://") || url.starts_with("https://") => {
            mcp_url(agent, url, words)
        }
        Some("add") => match (words.next(), words.next()) {
            (Some(name), Some(command)) => {
                let config = ServerConfig::stdio(command, words.map(str::to_string).collect());
                match agent.add_mcp_server(name, config, false) {
                    Ok(text) => Reply::Info(text),
                    Err(err) => Reply::Error(err),
                }
            }
            _ => Reply::Info(MCP_USAGE.to_string()),
        },
        Some(_) => Reply::Info(MCP_USAGE.to_string()),
    }
}

fn mcp_url<'a>(
    agent: &mut Agent<Client>,
    url: &str,
    mut rest: impl Iterator<Item = &'a str>,
) -> Reply {
    let token_env = match (rest.next(), rest.next(), rest.next()) {
        (None, _, _) => None,
        (Some("--token-env"), Some(name), None) => Some(name.to_string()),
        _ => return Reply::Info(MCP_USAGE.to_string()),
    };
    match agent.add_mcp_url(url, token_env) {
        Ok(text) => Reply::Info(text),
        Err(err) => Reply::Error(err),
    }
}

fn web_command(agent: &mut Agent<Client>, args: &str) -> Reply {
    match args.trim() {
        "" => Reply::Info(if agent.web_enabled() {
            "Web tools are active: websearch, webfetch.".to_string()
        } else {
            "Web tools are inactive. Enable them with /web on.".to_string()
        }),
        "on" => {
            agent.set_web(true);
            let mut text = "Web tools active: websearch, webfetch.".to_string();
            if let Err(err) = web::search_key() {
                text.push_str(&format!(" {err}"));
            }
            Reply::Info(text)
        }
        "off" => {
            agent.set_web(false);
            Reply::Info("Web tools inactive.".to_string())
        }
        _ => Reply::Info(WEB_USAGE.to_string()),
    }
}

fn mcp_text(agent: &Agent<Client>) -> String {
    let statuses = agent.mcp_status();
    if statuses.is_empty() {
        return "No MCP servers. Add one with /mcp add <name> <command> [args...].".to_string();
    }
    let (servers, tools) = agent.mcp_counts();
    let mut lines = vec![format!(
        "MCP servers (active for the model: {servers}, tools: {tools}). Change with /mcp on|off [name...]."
    )];
    for status in statuses {
        let state = if status.enabled {
            format!("active, {} tool(s)", status.tools)
        } else {
            "inactive".to_string()
        };
        lines.push(format!("  {}  ({state})", status.name));
    }
    lines.join("\n")
}

fn list_memory(memory: &Memory) -> String {
    let facts = memory.facts();
    if facts.is_empty() {
        return "No saved memories. Add one with /memory add <text>.".to_string();
    }
    format!(
        "Memories (sent to the model on every turn):\n{}",
        numbered(facts)
    )
}

fn numbered(items: &[String]) -> String {
    items
        .iter()
        .enumerate()
        .map(|(index, item)| format!("  {:>2}  {item}", index + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation;
    use crate::mcp::{self, Mcp};
    use crate::memory;
    use crate::session::Session;
    use crate::testing::{self, temp_dir};
    use crate::ui::PlainUi;
    use std::path::Path;

    fn agent(dir: &Path) -> Agent<Client> {
        let mut agent = Agent::new(
            Client::for_tests(),
            Session::create().unwrap(),
            true,
            1000,
            Mcp::default(),
            Vec::new(),
        );
        agent.set_store(Some(dir.to_path_buf()));
        agent.set_memory_file(Some(dir.join("memory.md")));
        agent
    }

    fn text(reply: Reply) -> String {
        match reply {
            Reply::Info(text) | Reply::Error(text) => text,
            _ => panic!("unexpected reply"),
        }
    }

    #[test]
    fn memory_command_manages_the_facts() {
        let dir = temp_dir("dispatch-memory");
        let mut agent = agent(&dir);
        assert!(text(memory_command(&mut agent, "")).contains("No saved memories"));
        memory_command(&mut agent, "add My name is Pepe");
        memory_command(&mut agent, "add I work on Light");
        assert!(text(memory_command(&mut agent, "list")).contains("I work on Light"));
        assert!(text(memory_command(&mut agent, "del 1")).contains("My name is Pepe"));
        assert_eq!(agent.memory().facts(), ["I work on Light"]);
        assert!(text(memory_command(&mut agent, "del 9")).contains("no memory"));
        assert!(text(memory_command(&mut agent, "clear all")).starts_with("Usage"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn accept_adds_only_the_chosen_suggestions_and_clears_them() {
        let dir = temp_dir("dispatch-accept");
        let path = dir.join("memory.md");
        let mut agent = agent(&dir);
        assert!(text(memory_command(&mut agent, "accept 1")).contains("No pending suggestions"));
        agent.memory_mut().set_suggestions(vec![
            "My name is Pepe".to_string(),
            "I work on Light".to_string(),
        ]);
        assert!(text(memory_command(&mut agent, "accept 3")).contains("\"3\""));
        assert_eq!(
            text(memory_command(&mut agent, "accept 2 2")),
            "1 memory/memories added."
        );
        assert_eq!(memory::load(&path).unwrap(), ["I work on Light"]);
        assert!(agent.memory().suggestions().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn suggest_without_conversation_does_not_call_the_model() {
        let dir = temp_dir("dispatch-suggest");
        let mut agent = agent(&dir);
        assert!(text(memory_suggest(&mut agent)).contains("No conversation"));
    }

    #[test]
    fn mcp_add_saves_the_server_as_pending() {
        let dir = temp_dir("dispatch-mcp");
        let config_path = dir.join("mcp.json");
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake_mcp.py");
        let mut agent = agent(&dir);
        agent.set_mcp_config(Some(config_path.clone()));
        assert!(text(mcp_command(&mut agent, "add fake")).starts_with("Usage"));
        assert!(
            text(mcp_command(
                &mut agent,
                &format!("add fake {} {script}", testing::python())
            ))
            .contains("saved")
        );
        assert!(!agent.mcp_status()[0].enabled);
        assert!(mcp::read_config(&config_path).unwrap().contains_key("fake"));
        assert!(text(mcp_command(&mut agent, "")).contains("inactive"));
        assert!(
            text(mcp_command(
                &mut agent,
                &format!("add fake {} {script}", testing::python())
            ))
            .contains("already exists")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mcp_on_and_off_take_server_names() {
        let dir = temp_dir("dispatch-mcp-on");
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake_mcp.py");
        let mut agent = agent(&dir);
        agent.set_mcp_config(Some(dir.join("mcp.json")));
        mcp_command(
            &mut agent,
            &format!("add fake {} {script}", testing::python()),
        );
        assert!(text(mcp_command(&mut agent, "on nope")).contains("No MCP server"));
        assert!(text(mcp_command(&mut agent, "on fake")).contains("active"));
        assert_eq!(agent.mcp_counts().0, 1);
        assert!(text(mcp_command(&mut agent, "off fake")).contains("inactive"));
        assert_eq!(agent.mcp_counts().0, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mcp_add_without_a_config_file_is_refused() {
        let dir = temp_dir("dispatch-mcp-none");
        let mut agent = agent(&dir);
        let reply = mcp_command(&mut agent, &format!("add fake {}", testing::python()));
        assert!(text(reply).contains("not saved"));
        assert!(agent.mcp_status().is_empty());
    }

    #[test]
    fn mcp_url_checks_its_arguments_before_connecting() {
        let dir = temp_dir("dispatch-mcp-url");
        let mut agent = agent(&dir);
        assert!(
            text(mcp_command(&mut agent, "https://x.test/mcp --token-env")).starts_with("Usage")
        );
        assert!(text(mcp_command(&mut agent, "https://x.test/mcp --bogus A")).starts_with("Usage"));
        assert!(text(mcp_command(&mut agent, "ftp://x.test/mcp")).starts_with("Usage"));
        assert!(text(mcp_command(&mut agent, "https://x.test/mcp")).contains("not saved"));
        assert!(agent.mcp_status().is_empty());
    }

    #[test]
    fn web_on_and_off_toggle_the_tools() {
        let dir = temp_dir("dispatch-web");
        let mut agent = agent(&dir);
        assert!(text(web_command(&mut agent, "")).contains("inactive"));
        assert!(text(web_command(&mut agent, "maybe")).starts_with("Usage"));
        assert!(text(web_command(&mut agent, "on")).contains("websearch, webfetch"));
        assert!(agent.web_enabled());
        assert!(text(web_command(&mut agent, "")).contains("active"));
        assert!(text(web_command(&mut agent, "off")).contains("inactive"));
        assert!(!agent.web_enabled());
    }

    #[test]
    fn compact_without_history_says_so() {
        let dir = temp_dir("dispatch-compact");
        let mut agent = agent(&dir);
        let reply = run(&mut agent, Action::Command(Command::Compact), &mut PlainUi);
        assert!(text(reply).contains("No conversation to compact"));
    }

    #[test]
    fn routes_commands_and_turns() {
        assert!(matches!(
            route("/exit", &[], &BTreeSet::new()),
            Input::Act(Action::Command(Command::Exit))
        ));
        assert!(matches!(
            route("hello", &[], &BTreeSet::new()),
            Input::Act(Action::Turn { ref message, .. }) if message == "hello"
        ));
    }

    #[test]
    fn an_unknown_skill_is_a_notice_not_a_turn() {
        let reply = match route("/skill nope", &[], &BTreeSet::new()) {
            Input::Notice(reply) => reply,
            Input::Act(_) => panic!("expected a notice"),
        };
        assert!(text(reply).contains("No skill \"nope\""));
    }

    #[test]
    fn exit_quits_and_help_lists_the_commands() {
        let dir = temp_dir("dispatch-exit");
        let mut agent = agent(&dir);
        assert!(matches!(
            command_reply(&mut agent, Command::Exit, &mut PlainUi),
            Reply::Quit
        ));
        assert_eq!(
            text(command_reply(&mut agent, Command::Help, &mut PlainUi)),
            commands::help_text()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_and_new_report_the_result() {
        let dir = temp_dir("dispatch-clear");
        let mut agent = agent(&dir);
        assert_eq!(
            text(command_reply(&mut agent, Command::Clear, &mut PlainUi)),
            "Conversation cleared."
        );
        assert!(matches!(
            command_reply(&mut agent, Command::New, &mut PlainUi),
            Reply::Started(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_lists_the_catalog_or_says_there_are_no_providers() {
        let dir = temp_dir("dispatch-models");
        let mut agent = agent(&dir);
        assert!(matches!(
            command_reply(&mut agent, Command::Model(String::new()), &mut PlainUi),
            Reply::Catalog(_)
        ));
        let mut empty = Agent::new(
            Client::for_tests_with(Vec::new()),
            Session::create().unwrap(),
            true,
            1000,
            Mcp::default(),
            Vec::new(),
        );
        assert_eq!(
            text(command_reply(
                &mut empty,
                Command::Model(String::new()),
                &mut PlainUi
            )),
            providers::NO_PROVIDERS
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_command_points_to_help() {
        let dir = temp_dir("dispatch-unknown");
        let mut agent = agent(&dir);
        let reply = command_reply(
            &mut agent,
            Command::Unknown("/nope".to_string()),
            &mut PlainUi,
        );
        assert!(text(reply).contains("Unknown command: /nope. Try /help."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn actions_change_the_skills_the_model_sees_and_the_selected_model() {
        let dir = temp_dir("dispatch-actions");
        let mut agent = agent(&dir);
        let skills = BTreeSet::from(["a".to_string(), "b".to_string()]);
        assert_eq!(
            text(run(&mut agent, Action::Skills(skills), &mut PlainUi)),
            "Skills active for the model: 2."
        );
        assert_eq!(agent.skills_enabled().len(), 2);
        let selected = run(
            &mut agent,
            Action::SelectModel {
                provider: "ollama".to_string(),
                model: "m2".to_string(),
            },
            &mut PlainUi,
        );
        assert_eq!(text(selected), "Model: m2 (ollama).");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_without_an_argument_lists_the_saved_conversations() {
        let dir = temp_dir("dispatch-list");
        let mut agent = agent(&dir);
        assert!(
            text(command_reply(
                &mut agent,
                Command::Resume(String::new()),
                &mut PlainUi
            ))
            .contains("No saved conversations.")
        );

        conversation::append(
            &dir,
            "c1",
            &[crate::journal::Event::Add {
                messages: vec![serde_json::json!({ "role": "user", "content": "first question" })],
            }],
        )
        .unwrap();
        let listed = text(command_reply(
            &mut agent,
            Command::Resume(String::new()),
            &mut PlainUi,
        ));
        assert!(listed.starts_with("Saved conversations"), "{listed}");
        assert!(listed.contains("first question"), "{listed}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_says_when_conversations_are_not_saved() {
        let mut agent = Agent::new(
            Client::for_tests(),
            Session::create().unwrap(),
            true,
            1000,
            Mcp::default(),
            Vec::new(),
        );
        agent.set_store(None);
        assert_eq!(
            text(command_reply(
                &mut agent,
                Command::Resume(String::new()),
                &mut PlainUi
            )),
            "Conversations are not saved."
        );
    }
}
