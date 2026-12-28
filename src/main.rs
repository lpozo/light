mod agent;
mod budget;
mod client;
mod commands;
mod context;
mod conversation;
mod ctx;
mod error;
mod journal;
mod markdown;
mod mcp;
mod memory;
mod models;
mod paths;
mod provider_form;
mod providers;
mod session;
mod skills;
mod text;
mod tools;
mod tui;
mod ui;

#[cfg(test)]
mod testing;

use agent::Agent;
use commands::Command;
use session::Session;
use skills::Expanded;
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::io::{self, Write};
use ui::PlainUi;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("ctx") {
        std::process::exit(ctx::run(&args[1..]));
    }

    let auto_yes = args.iter().any(|arg| arg == "--yes" || arg == "-y");
    let plain = args.iter().any(|arg| arg == "--plain");
    let client = client::Client::load().unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });
    let config = mcp::load_config().unwrap_or_else(|err| {
        eprintln!("mcp: configuración inválida: {err}");
        BTreeMap::new()
    });
    let (mcp, warnings) = mcp::Mcp::connect(&config);
    let context_limit = env::var("LIGHT_CTX_LIMIT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(200_000);
    let skills = skills::discover(&skills::default_sources());
    let skills_scope = skills::scope_from_args(&args).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(2);
    });
    let session = Session::create()?;
    let has_providers = !client.provider_names().is_empty();
    let providers_path = providers::config_path()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let info = tui::Info {
        model: if has_providers {
            client.model.clone()
        } else {
            "sin proveedor".to_string()
        },
        session_dir: session.dir().display().to_string(),
        mcp_servers: mcp.server_count(),
        mcp_tools: mcp.tool_count(),
        warnings,
        skills: skills.clone(),
        skills_scope,
        has_providers,
        providers_path,
        inline: inline_from_env(),
    };
    let mut agent = Agent::new(client, session, auto_yes, context_limit, mcp, skills);
    agent.set_skills(skills_scope);
    agent.set_store(conversation::default_dir());
    agent.set_memory_file(memory::default_path());

    if plain {
        run_plain(agent, info)?;
    } else {
        tui::run(agent, info)?;
    }
    Ok(())
}

fn inline_from_env() -> bool {
    match env::var("LIGHT_TUI").as_deref() {
        Ok("inline") => true,
        Ok("fullscreen") | Err(_) => false,
        Ok(other) => {
            eprintln!(
                "LIGHT_TUI debe ser «inline» o «fullscreen», no «{other}»; se usa fullscreen."
            );
            false
        }
    }
}

fn print_message(message: conversation::Message) {
    match message {
        conversation::Message::User(text) => println!("> {text}"),
        conversation::Message::Assistant(text) => println!("{text}\n"),
        conversation::Message::Tool { label, .. } => println!("  {label}"),
    }
}

fn run_plain(mut agent: Agent, info: tui::Info) -> Result<(), Box<dyn Error>> {
    println!(
        "light · modelo: {} · sesión: {}",
        info.model, info.session_dir
    );
    if !info.has_providers {
        println!(
            "Sin proveedores configurados. Añádelos desde la TUI (/provider) o edita {}.",
            info.providers_path
        );
    }
    for warning in &info.warnings {
        eprintln!("mcp: no se pudo conectar a {warning}");
    }
    if info.mcp_servers > 0 {
        println!(
            "mcp: {} servidor(es), {} herramienta(s)",
            info.mcp_servers, info.mcp_tools
        );
    }
    println!("/exit para salir\n");

    let mut ui = PlainUi;
    loop {
        print!("> ");
        io::stdout().flush()?;

        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            println!();
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "/exit" {
            break;
        }

        let message = match skills::expand(line, &info.skills, agent.skills_scope()) {
            Some(Expanded::List(text)) => {
                println!("{text}\n");
                continue;
            }
            Some(Expanded::Error(text)) => {
                eprintln!("{text}\n");
                continue;
            }
            Some(Expanded::Enable(scope)) => {
                agent.set_skills(scope);
                println!("Skills para el modelo: {}.\n", scope.label());
                continue;
            }
            Some(Expanded::Turn(message)) => message,
            None => match commands::parse(line) {
                Some(Command::Exit) => break,
                Some(Command::Clear) => {
                    agent.clear().unwrap_or_else(|err| {
                        eprintln!("No se pudo guardar la conversación: {err}")
                    });
                    println!("Conversación borrada.\n");
                    continue;
                }
                Some(Command::New) => {
                    let dir = agent.new_conversation()?;
                    println!("Nueva conversación · sesión: {dir}\n");
                    continue;
                }
                Some(Command::Resume(reference)) if reference.is_empty() => {
                    println!("{}\n", agent.list_conversations());
                    continue;
                }
                Some(Command::Resume(reference)) => {
                    match agent.resume(&reference) {
                        Ok(history) => {
                            for message in history {
                                print_message(message);
                            }
                            println!("\nConversación retomada.\n");
                        }
                        Err(err) => eprintln!("Error: {err}\n"),
                    }
                    continue;
                }
                Some(Command::Compact) => {
                    println!("Compactando la conversación…");
                    match agent.compact(&mut ui) {
                        Ok(_) => println!("\n[{}]\n", agent.budget()),
                        Err(err) => eprintln!("\nError: {err}"),
                    }
                    continue;
                }
                Some(Command::Help) => {
                    println!(
                        "Comandos: /new, /resume, /compact, /model, /memory, /provider, /clear, /skills, /skill <nombre>, /help, /exit\n"
                    );
                    continue;
                }
                Some(Command::Provider) => {
                    println!(
                        "Los proveedores se añaden desde la TUI con /provider. Archivo: {}\n",
                        info.providers_path
                    );
                    continue;
                }
                Some(Command::Model(args)) => {
                    println!("{}\n", agent.model_command(&args));
                    continue;
                }
                Some(Command::Memory(args)) => {
                    println!("{}\n", agent.memory_command(&args));
                    continue;
                }
                Some(Command::MemorySuggest) => {
                    println!("Buscando recuerdos en la conversación…");
                    match agent.memory_suggest() {
                        Ok(text) => println!("{text}\n"),
                        Err(err) => eprintln!("Error: {err}\n"),
                    }
                    continue;
                }
                Some(Command::Unknown(other)) => {
                    eprintln!("Comando desconocido: {other}. Prueba /help.\n");
                    continue;
                }
                None => line.to_string(),
            },
        };

        println!();
        match agent.turn(&message, &mut ui) {
            Ok(_) => println!("\n[{}]\n", agent.budget()),
            Err(err) => eprintln!("\nError: {err}"),
        }
    }
    Ok(())
}
