use crate::budget::Budget;
use crate::conversation::Message;
use crate::models::Catalog;
use crate::stream::Delta;
use std::io::{self, Write};
use std::sync::mpsc::{Sender, channel};

pub trait Ui {
    fn text_delta(&mut self, delta: &str);
    fn reasoning_delta(&mut self, delta: &str);
    fn tool_call(&mut self, label: &str);
    fn tool_output(&mut self, output: &str);
    fn approve(&mut self, label: &str) -> bool;
}

pub fn forward(ui: &mut dyn Ui, delta: Delta<'_>) {
    match delta {
        Delta::Text(text) => ui.text_delta(text),
        Delta::Reasoning(text) => ui.reasoning_delta(text),
    }
}

pub struct PlainUi;

impl Ui for PlainUi {
    fn text_delta(&mut self, delta: &str) {
        print!("{delta}");
        let _ = io::stdout().flush();
    }

    fn reasoning_delta(&mut self, _delta: &str) {}

    fn tool_call(&mut self, label: &str) {
        println!("\n  {label}");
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

pub enum Reply {
    Text(String),
    Info(String),
    Error(String),
    Cancelled,
    Catalog(Catalog),
    Started(String),
    Resumed(Vec<Message>),
    Quit,
}

pub enum UiMsg {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCall(String),
    ToolOutput(String),
    Approval {
        label: String,
        reply: Sender<bool>,
    },
    Finished {
        reply: Reply,
        budget: Budget,
        model: Option<String>,
        mcp_servers: usize,
        mcp_tools: usize,
    },
}

pub struct ChannelUi(pub Sender<UiMsg>);

impl Ui for ChannelUi {
    fn text_delta(&mut self, delta: &str) {
        let _ = self.0.send(UiMsg::TextDelta(delta.to_string()));
    }

    fn reasoning_delta(&mut self, delta: &str) {
        let _ = self.0.send(UiMsg::ReasoningDelta(delta.to_string()));
    }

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
