mod agent;
mod client;
mod context;
mod ctx;
mod mcp;
mod session;
mod tools;

use agent::Agent;
use session::Session;
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::io::{self, Write};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("ctx") {
        std::process::exit(ctx::run(&args[1..]));
    }

    let auto_yes = args.iter().any(|arg| arg == "--yes" || arg == "-y");
    let client = client::Client::from_env()?;
    let session = Session::create()?;
    let config = mcp::load_config().unwrap_or_else(|err| {
        eprintln!("mcp: configuración inválida: {err}");
        BTreeMap::new()
    });
    let (mcp, warnings) = mcp::Mcp::connect(&config);
    for warning in &warnings {
        eprintln!("mcp: no se pudo conectar a {warning}");
    }
    println!(
        "light · modelo: {} · sesión: {}",
        client.model,
        session.dir().display()
    );
    if mcp.server_count() > 0 {
        println!(
            "mcp: {} servidor(es), {} herramienta(s)",
            mcp.server_count(),
            mcp.tool_count()
        );
    }
    println!("/exit para salir\n");
    let context_limit = env::var("LIGHT_CTX_LIMIT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(200_000);
    let mut agent = Agent::new(client, session, auto_yes, context_limit, mcp);

    loop {
        print!("Tú: ");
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

        match agent.turn(line) {
            Ok(text) => println!("\nAsistente: {text}\n[{}]\n", agent.budget()),
            Err(err) => eprintln!("Error: {err}"),
        }
    }
    Ok(())
}
