use crate::agent::Agent;
use crate::client::Client;
use crate::commands::{self, Command};
use crate::conversation;
use crate::error::Cancelled;
use crate::memory::Memory;
use crate::providers::{self, ProviderConfig};
use crate::skills::{self, Expanded, Scope, Skill};
use crate::ui::{Reply, Ui};
use std::collections::BTreeSet;
use std::error::Error;

const LIST_LIMIT: usize = 10;
const MEMORY_USAGE: &str = "Uso: /memory [list] · /memory add <texto> · /memory del <número> · \
/memory suggest · /memory accept <números>";

pub enum Action {
    Turn { text: String, message: String },
    Command(Command),
    Skills(Scope),
    AddProvider(ProviderConfig),
    SelectModel { provider: String, model: String },
}

pub enum Input {
    Act(Action),
    Notice(Reply),
}

pub fn route(line: &str, skills: &[Skill], scope: Scope) -> Input {
    match skills::expand(line, skills, scope) {
        Some(Expanded::List(text)) => Input::Notice(Reply::Info(text)),
        Some(Expanded::Error(text)) => Input::Notice(Reply::Error(text)),
        Some(Expanded::Enable(scope)) => Input::Act(Action::Skills(scope)),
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
        Action::Skills(scope) => {
            agent.set_skills(scope);
            Reply::Info(format!("Skills para el modelo: {}.", scope.label()))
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
            Ok(()) => Reply::Info("Conversación borrada.".to_string()),
            Err(err) => Reply::Error(format!("No se pudo guardar la conversación: {err}")),
        },
        Command::New => match agent.new_conversation() {
            Ok(dir) => Reply::Started(dir),
            Err(err) => Reply::Error(format!("No se pudo crear la sesión: {err}")),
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
            Ok(None) => Reply::Info("No hay conversación que compactar.".to_string()),
            Err(err) => Reply::Error(err.to_string()),
        },
        Command::Help => Reply::Info(commands::help_text()),
        Command::Provider => Reply::Info(format!(
            "Los proveedores se añaden desde la TUI con /provider. Archivo: {}",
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
        Command::Unknown(other) => {
            Reply::Error(format!("Comando desconocido: {other}. Prueba /help."))
        }
    }
}

fn conversations_text(agent: &Agent<Client>) -> String {
    match agent.conversations() {
        None => "No se guardan conversaciones.".to_string(),
        Some(Err(err)) => format!("No se pudo leer el directorio de conversaciones: {err}"),
        Some(Ok(summaries)) if summaries.is_empty() => {
            "No hay conversaciones guardadas.".to_string()
        }
        Some(Ok(summaries)) => {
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
    }
}

fn memory_command(agent: &mut Agent<Client>, args: &str) -> Reply {
    if agent.memory().path().is_none() {
        return Reply::Info("No se guarda la memoria.".to_string());
    }
    let (action, rest) = args.split_once(' ').unwrap_or((args, ""));
    let rest = rest.trim();
    match action {
        "" | "list" => match agent.memory_mut().reload() {
            Ok(()) => Reply::Info(list_memory(agent.memory())),
            Err(err) => Reply::Error(err.to_string()),
        },
        "add" => match agent.memory_mut().remember(rest) {
            Ok(()) => Reply::Info("Recuerdo añadido.".to_string()),
            Err(err) => Reply::Error(err.to_string()),
        },
        "del" => match rest.parse::<usize>() {
            Ok(number) => match agent.memory_mut().forget(number) {
                Ok(removed) => Reply::Info(format!("Recuerdo {number} borrado: {removed}")),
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
        return Reply::Info(
            "No hay sugerencias pendientes. Usa /memory suggest primero.".to_string(),
        );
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
                    "No hay ninguna sugerencia «{word}». Elige entre 1 y {count}."
                ));
            }
        }
    }
    if chosen.is_empty() {
        return Reply::Info(
            "Indica los números de las sugerencias a guardar, por ejemplo: /memory accept 1 3."
                .to_string(),
        );
    }
    let facts: Vec<String> = chosen
        .iter()
        .map(|number| suggestions[number - 1].clone())
        .collect();
    match agent.memory_mut().accept(&facts) {
        Ok(()) => Reply::Info(format!("{} recuerdo(s) añadido(s).", facts.len())),
        Err(err) => Reply::Error(err.to_string()),
    }
}

fn memory_suggest(agent: &mut Agent<Client>) -> Reply {
    if agent.memory().path().is_none() {
        return Reply::Info("No se guarda la memoria.".to_string());
    }
    match agent.suggest_memories() {
        Ok(None) => Reply::Info("No hay conversación de la que extraer recuerdos.".to_string()),
        Ok(Some(facts)) if facts.is_empty() => {
            Reply::Info("No he encontrado nada que valga la pena recordar.".to_string())
        }
        Ok(Some(facts)) => {
            let mut lines =
                vec!["Recuerdos sugeridos (elige con /memory accept <números>):".to_string()];
            lines.extend(
                facts
                    .iter()
                    .enumerate()
                    .map(|(index, fact)| format!("  {:>2}  {fact}", index + 1)),
            );
            Reply::Info(lines.join("\n"))
        }
        Err(err) => Reply::Error(err.to_string()),
    }
}

fn list_memory(memory: &Memory) -> String {
    let facts = memory.facts();
    if facts.is_empty() {
        return "No hay recuerdos guardados. Añade uno con /memory add <texto>.".to_string();
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::Mcp;
    use crate::memory;
    use crate::session::Session;
    use crate::testing::temp_dir;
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
            _ => panic!("respuesta inesperada"),
        }
    }

    #[test]
    fn memory_command_manages_the_facts() {
        let dir = temp_dir("dispatch-memory");
        let mut agent = agent(&dir);
        assert!(text(memory_command(&mut agent, "")).contains("No hay recuerdos"));
        memory_command(&mut agent, "add Me llamo Pepe");
        memory_command(&mut agent, "add Trabajo en light");
        assert!(text(memory_command(&mut agent, "list")).contains("Trabajo en light"));
        assert!(text(memory_command(&mut agent, "del 1")).contains("Me llamo Pepe"));
        assert_eq!(agent.memory().facts(), ["Trabajo en light"]);
        assert!(text(memory_command(&mut agent, "del 9")).contains("ningún recuerdo"));
        assert!(text(memory_command(&mut agent, "borra todo")).starts_with("Uso"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn accept_adds_only_the_chosen_suggestions_and_clears_them() {
        let dir = temp_dir("dispatch-accept");
        let path = dir.join("memory.md");
        let mut agent = agent(&dir);
        assert!(text(memory_command(&mut agent, "accept 1")).contains("No hay sugerencias"));
        agent.memory_mut().set_suggestions(vec![
            "Me llamo Pepe".to_string(),
            "Trabajo en light".to_string(),
        ]);
        assert!(text(memory_command(&mut agent, "accept 3")).contains("«3»"));
        assert_eq!(
            text(memory_command(&mut agent, "accept 2 2")),
            "1 recuerdo(s) añadido(s)."
        );
        assert_eq!(memory::load(&path).unwrap(), ["Trabajo en light"]);
        assert!(agent.memory().suggestions().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn suggest_without_conversation_does_not_call_the_model() {
        let dir = temp_dir("dispatch-suggest");
        let mut agent = agent(&dir);
        assert!(text(memory_suggest(&mut agent)).contains("No hay conversación"));
    }

    #[test]
    fn compact_without_history_says_so() {
        let dir = temp_dir("dispatch-compact");
        let mut agent = agent(&dir);
        let reply = run(&mut agent, Action::Command(Command::Compact), &mut PlainUi);
        assert!(text(reply).contains("No hay conversación que compactar"));
    }

    #[test]
    fn routes_commands_and_turns() {
        assert!(matches!(
            route("/exit", &[], Scope::Off),
            Input::Act(Action::Command(Command::Exit))
        ));
        assert!(matches!(
            route("hola", &[], Scope::Off),
            Input::Act(Action::Turn { ref message, .. }) if message == "hola"
        ));
    }
}
