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
        print!("  run? [y/N] ");
        let _ = io::stdout().flush();
        let mut answer = String::new();
        io::stdin().read_line(&mut answer).is_ok()
            && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::thread;

    #[test]
    fn forward_sends_text_and_reasoning_to_their_own_methods() {
        let (tx, rx) = channel();
        let mut ui = ChannelUi(tx);
        forward(&mut ui, Delta::Text("answer"));
        forward(&mut ui, Delta::Reasoning("thought"));
        assert!(matches!(rx.recv().unwrap(), UiMsg::TextDelta(text) if text == "answer"));
        assert!(matches!(rx.recv().unwrap(), UiMsg::ReasoningDelta(text) if text == "thought"));
    }

    #[test]
    fn tool_events_arrive_in_order() {
        let (tx, rx) = channel();
        let mut ui = ChannelUi(tx);
        ui.tool_call("bash: ls");
        ui.tool_output("main.rs");
        assert!(matches!(rx.recv().unwrap(), UiMsg::ToolCall(label) if label == "bash: ls"));
        assert!(matches!(rx.recv().unwrap(), UiMsg::ToolOutput(text) if text == "main.rs"));
    }

    #[test]
    fn approval_returns_the_answer_given_by_the_screen() {
        let (tx, rx) = channel();
        let asked = thread::spawn(move || ChannelUi(tx).approve("rm file"));
        let Ok(UiMsg::Approval { label, reply }) = rx.recv() else {
            panic!("expected an approval request");
        };
        assert_eq!(label, "rm file");
        reply.send(true).unwrap();
        assert!(asked.join().unwrap());
    }

    #[test]
    fn approval_is_denied_when_the_screen_is_gone() {
        let (tx, rx) = channel();
        drop(rx);
        assert!(!ChannelUi(tx).approve("rm file"));
    }

    #[test]
    fn approval_is_denied_when_the_answer_is_dropped() {
        let (tx, rx) = channel();
        let asked = thread::spawn(move || ChannelUi(tx).approve("rm file"));
        let Ok(UiMsg::Approval { reply, .. }) = rx.recv() else {
            panic!("expected an approval request");
        };
        drop(reply);
        assert!(!asked.join().unwrap());
    }
}
