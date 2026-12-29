mod agent;
mod banner;
mod budget;
mod client;
mod commands;
mod context;
mod conversation;
mod ctx;
mod dispatch;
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
mod stream;
mod text;
mod tools;
mod tui;
mod ui;
mod web;

#[cfg(test)]
mod testing;

use agent::Agent;
use commands::Command;
use dispatch::{Action, Input};
use session::Session;
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;
use ui::{PlainUi, Reply};

fn main() -> Result<(), Box<dyn Error>> {
    let invoked_as = env::args_os().next().unwrap_or_default();
    let args: Vec<String> = env::args().skip(1).collect();
    if Path::new(&invoked_as).file_stem() == Some(OsStr::new("ctx")) {
        std::process::exit(ctx::run(&args));
    }
    if args.first().map(String::as_str) == Some("ctx") {
        std::process::exit(ctx::run(&args[1..]));
    }

    let auto_yes = args.iter().any(|arg| arg == "--yes" || arg == "-y");
    let plain = args.iter().any(|arg| arg == "--plain");
    let web = args.iter().any(|arg| arg == "--web");
    let client = client::Client::load().unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });
    let config = mcp::load_config().unwrap_or_else(|err| {
        eprintln!("mcp: invalid config: {err}");
        BTreeMap::new()
    });
    let mcp = mcp::Mcp::with_config(config);
    let context_limit = env::var("LIGHT_CTX_LIMIT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(200_000);
    let skills = skills::discover(&skills::default_sources());
    let skills_scope = skills::scope_from_args(&args).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(2);
    });
    let skills_enabled = skills::names_in(&skills, skills_scope);
    let session = Session::create()?;
    let has_providers = !client.provider_names().is_empty();
    let providers_path = providers::config_path()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let info = tui::Info {
        model: if has_providers {
            client.model.clone()
        } else {
            "no provider".to_string()
        },
        session_dir: session.dir().display().to_string(),
        mcp_servers: mcp.server_count(),
        mcp_tools: mcp.tool_count(),
        skills: skills.clone(),
        skills_enabled: skills_enabled.clone(),
        has_providers,
        providers_path,
        inline: inline_from_env(),
    };
    let mut agent = Agent::new(client, session, auto_yes, context_limit, mcp, skills);
    agent.set_skills(skills_enabled);
    agent.set_store(conversation::default_dir());
    agent.set_memory_file(memory::default_path());
    agent.set_mcp_config(mcp::config_path());
    agent.set_web(web);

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
                "LIGHT_TUI must be \"inline\" or \"fullscreen\", not \"{other}\"; using fullscreen."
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
    let dir = env::current_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    for line in banner::plain(&banner::info(&info.model, info.has_providers, &dir)) {
        println!("{line}");
    }
    println!("session: {}\n", info.session_dir);
    if !info.has_providers {
        println!(
            "No providers configured. Add one from the TUI (/provider) or edit {}.",
            info.providers_path
        );
    }
    println!("/exit to quit\n");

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

        match dispatch::route(line, &info.skills, agent.skills_enabled()) {
            Input::Notice(reply) => print_reply(reply, &agent),
            Input::Act(action) => {
                match &action {
                    Action::Turn { .. } => println!(),
                    Action::Command(Command::Compact) => {
                        println!("Summarizing the conversation…")
                    }
                    Action::Command(Command::MemorySuggest) => {
                        println!("Looking for memories in the conversation…")
                    }
                    _ => {}
                }
                let reply = dispatch::run(&mut agent, action, &mut ui);
                if matches!(reply, Reply::Quit) {
                    break;
                }
                print_reply(reply, &agent);
            }
        }
    }
    Ok(())
}

fn print_reply(reply: Reply, agent: &Agent) {
    match reply {
        Reply::Text(_) => println!("\n[{}]\n", agent.budget()),
        Reply::Info(text) => println!("{text}\n"),
        Reply::Error(text) => eprintln!("Error: {text}\n"),
        Reply::Cancelled => eprintln!("\nError: turn cancelled"),
        Reply::Catalog(catalog) => println!("{}\n", models::listing(&catalog)),
        Reply::Started(dir) => println!("New conversation · session: {dir}\n"),
        Reply::Resumed(history) => {
            for message in history {
                print_message(message);
            }
            println!("\nConversation resumed.\n");
        }
        Reply::Quit => {}
    }
}
