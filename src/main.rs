mod agent;
mod client;
mod tools;

use agent::Agent;
use std::error::Error;
use std::io::{self, Write};

fn main() -> Result<(), Box<dyn Error>> {
    let auto_yes = std::env::args().any(|arg| arg == "--yes" || arg == "-y");
    let client = client::Client::from_env()?;
    let mut agent = Agent::new(client, auto_yes);

    println!("light · modelo: {}\n/exit para salir\n", agent.model());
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
            Ok(text) => println!("\nAsistente: {text}\n"),
            Err(err) => eprintln!("Error: {err}"),
        }
    }
    Ok(())
}
