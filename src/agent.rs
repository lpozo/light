use crate::client::Client;
use crate::context::Context;
use crate::session::Session;
use crate::tools::{bash_tool, run_bash};
use serde_json::{Value, json};
use std::error::Error;
use std::io::{self, Write};
use std::time::Duration;

const SYSTEM_PROMPT: &str = "You are a personal assistant running in the user's terminal. \
Your only tool is bash, which runs shell commands on the user's machine. Use it to read and write \
files, search, run programs and inspect the system. Work in small steps: run one command, read the \
result, then decide the next step. Reply to the user in their language.

You manage your own context window with the `ctx` command, available from bash:
- `ctx list` shows the context groups with their ids and sizes.
- `ctx drop <id> ...` removes groups you no longer need.
- `ctx summarize <id> ... -- <summary>` replaces groups with a summary you write. Keep it factual \
and complete enough to keep working.

Ask before anything destructive (deleting, overwriting, sending data, pushing code). When the task \
is done, reply to the user without calling a tool.";

const MAX_STEPS: usize = 30;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

pub struct Agent {
    client: Client,
    session: Session,
    context: Context,
    auto_yes: bool,
}

impl Agent {
    pub fn new(client: Client, session: Session, auto_yes: bool) -> Self {
        Self {
            client,
            session,
            context: Context::default(),
            auto_yes,
        }
    }

    pub fn turn(&mut self, input: &str) -> Result<String, Box<dyn Error>> {
        let id = self
            .context
            .add(vec![json!({ "role": "user", "content": input })]);
        match self.run_turn() {
            Ok(text) => Ok(text),
            Err(err) => {
                self.context.remove_from(id);
                Err(err)
            }
        }
    }

    fn run_turn(&mut self) -> Result<String, Box<dyn Error>> {
        for _ in 0..MAX_STEPS {
            self.apply_queued_ops();
            let message = self.complete()?;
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
                let result = self.execute(call);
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

    fn complete(&self) -> Result<Value, Box<dyn Error>> {
        let mut messages = vec![json!({ "role": "system", "content": SYSTEM_PROMPT })];
        messages.extend(self.context.messages());
        self.session.write_state(&self.context.describe())?;
        self.client.chat(&messages, &[bash_tool()])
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
        if !self.auto_yes && !is_context_command(command) && !confirm() {
            return "El usuario rechazó este comando.".to_string();
        }
        run_bash(command, &self.session.env(), COMMAND_TIMEOUT)
    }
}

fn is_context_command(command: &str) -> bool {
    command.split_whitespace().next() == Some("ctx")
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
