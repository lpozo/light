use crate::client::Client;
use crate::tools::{bash_tool, run_bash};
use serde_json::{Value, json};
use std::error::Error;
use std::io::{self, Write};
use std::time::Duration;

const SYSTEM_PROMPT: &str = "Eres un asistente personal que trabaja en la terminal del usuario. \
Tienes una sola herramienta, bash, para leer y escribir archivos, buscar y ejecutar programas. \
Trabaja en pasos pequeños y revisa el resultado de cada comando. \
Pide confirmación antes de acciones destructivas. \
Cuando termines, responde al usuario sin llamar a ninguna herramienta.";

const MAX_STEPS: usize = 30;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

pub struct Agent {
    client: Client,
    messages: Vec<Value>,
    auto_yes: bool,
}

impl Agent {
    pub fn new(client: Client, auto_yes: bool) -> Self {
        Self {
            client,
            messages: vec![json!({ "role": "system", "content": SYSTEM_PROMPT })],
            auto_yes,
        }
    }

    pub fn model(&self) -> &str {
        &self.client.model
    }

    pub fn turn(&mut self, input: &str) -> Result<String, Box<dyn Error>> {
        let mark = self.messages.len();
        match self.run_turn(input) {
            Ok(text) => Ok(text),
            Err(err) => {
                self.messages.truncate(mark);
                Err(err)
            }
        }
    }

    fn run_turn(&mut self, input: &str) -> Result<String, Box<dyn Error>> {
        self.messages
            .push(json!({ "role": "user", "content": input }));
        for _ in 0..MAX_STEPS {
            let message = self.client.chat(&self.messages, &[bash_tool()])?;
            let calls = message["tool_calls"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            self.messages.push(message.clone());
            if calls.is_empty() {
                return Ok(message["content"].as_str().unwrap_or_default().to_string());
            }
            for call in &calls {
                let result = self.execute(call);
                self.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call["id"],
                    "content": result
                }));
            }
        }
        Ok("Límite de pasos alcanzado.".to_string())
    }

    fn execute(&self, call: &Value) -> String {
        if call["function"]["name"] != "bash" {
            return format!(
                "Error: herramienta desconocida {}",
                call["function"]["name"]
            );
        }
        let args: Value =
            serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or("{}"))
                .unwrap_or(Value::Null);
        let Some(command) = args["command"].as_str() else {
            return "Error: falta el argumento command".to_string();
        };

        println!("  $ {command}");
        if !self.auto_yes && !confirm() {
            return "El usuario rechazó este comando.".to_string();
        }
        run_bash(command, COMMAND_TIMEOUT)
    }
}

fn confirm() -> bool {
    print!("  ¿ejecutar? [s/N] ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).is_ok()
        && matches!(
            answer.trim().to_lowercase().as_str(),
            "s" | "si" | "sí" | "y" | "yes"
        )
}
