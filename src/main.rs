mod client;

use serde_json::json;
use std::error::Error;
use std::io::{self, Write};

const SYSTEM_PROMPT: &str = "Eres un asistente útil y conciso. Responde en el idioma del usuario.";

fn main() -> Result<(), Box<dyn Error>> {
    let client = client::Client::from_env()?;
    let mut messages = vec![json!({ "role": "system", "content": SYSTEM_PROMPT })];

    println!("light · modelo: {}\n/exit para salir\n", client.model);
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

        messages.push(json!({ "role": "user", "content": line }));
        match client.chat(&messages) {
            Ok(message) => {
                println!(
                    "\nAsistente: {}\n",
                    message["content"].as_str().unwrap_or_default()
                );
                messages.push(message);
            }
            Err(err) => {
                eprintln!("Error: {err}");
                messages.pop();
            }
        }
    }
    Ok(())
}
