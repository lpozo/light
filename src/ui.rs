use crate::budget::Budget;
use std::io::{self, Write};
use std::sync::mpsc::{Sender, channel};

pub trait Ui {
    fn tool_call(&mut self, label: &str);
    fn tool_output(&mut self, output: &str);
    fn approve(&mut self, label: &str) -> bool;
}

pub struct PlainUi;

impl Ui for PlainUi {
    fn tool_call(&mut self, label: &str) {
        println!("  {label}");
    }

    fn tool_output(&mut self, _output: &str) {}

    fn approve(&mut self, _label: &str) -> bool {
        print!("  ¿ejecutar? [s/N] ");
        let _ = io::stdout().flush();
        let mut answer = String::new();
        io::stdin().read_line(&mut answer).is_ok()
            && matches!(
                answer.trim().to_lowercase().as_str(),
                "s" | "si" | "sí" | "y" | "yes"
            )
    }
}

pub enum UiMsg {
    ToolCall(String),
    ToolOutput(String),
    Approval {
        label: String,
        reply: Sender<bool>,
    },
    Done {
        result: Result<String, String>,
        budget: Budget,
    },
}

pub struct ChannelUi(pub Sender<UiMsg>);

impl Ui for ChannelUi {
    fn tool_call(&mut self, label: &str) {
        let _ = self.0.send(UiMsg::ToolCall(label.to_string()));
    }

    fn tool_output(&mut self, output: &str) {
        let _ = self.0.send(UiMsg::ToolOutput(output.to_string()));
    }

    fn approve(&mut self, label: &str) -> bool {
        let (reply, answer) = channel();
        if self
            .0
            .send(UiMsg::Approval {
                label: label.to_string(),
                reply,
            })
            .is_err()
        {
            return false;
        }
        answer.recv().unwrap_or(false)
    }
}
