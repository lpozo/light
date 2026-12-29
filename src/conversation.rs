use crate::journal::Event;
use crate::paths;
use crate::text;
use serde_json::Value;
use std::collections::HashMap;
use std::error::Error;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq)]
pub enum Message {
    User(String),
    Assistant(String),
    Tool { label: String, output: String },
}

pub struct Summary {
    pub id: String,
    pub preview: String,
    pub modified: SystemTime,
}

pub fn default_dir() -> Option<PathBuf> {
    paths::home_file(".local/share/light/conversations")
}

#[derive(Default)]
pub struct Store {
    dir: Option<PathBuf>,
    current: Option<String>,
}

impl Store {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, current: None }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    #[cfg(test)]
    pub fn current_id(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn start_new(&mut self) {
        self.current = None;
    }

    pub fn list(&self) -> io::Result<Vec<Summary>> {
        match &self.dir {
            Some(dir) => list(dir),
            None => Ok(Vec::new()),
        }
    }

    pub fn save(&mut self, mut events: Vec<Event>, budget: Event) -> io::Result<()> {
        let Some(dir) = self.dir.clone() else {
            return Ok(());
        };
        let has_messages = events
            .iter()
            .any(|event| matches!(event, Event::Add { .. }));
        if events.is_empty() || (self.current.is_none() && !has_messages) {
            return Ok(());
        }
        events.push(budget);
        let id = self.current.get_or_insert_with(new_id).clone();
        append(&dir, &id, &events)
    }

    pub fn resume(&mut self, reference: &str) -> Result<Vec<Event>, Box<dyn Error>> {
        let dir = self.dir.clone().ok_or("conversations are not saved")?;
        let id = match reference.parse::<usize>() {
            Ok(number) => {
                let summaries = list(&dir)?;
                number
                    .checked_sub(1)
                    .and_then(|index| summaries.get(index))
                    .map(|summary| summary.id.clone())
                    .ok_or("no conversation with that number")?
            }
            Err(_) => reference.to_string(),
        };
        let events = load(&dir, &id)?;
        self.current = Some(id);
        Ok(events)
    }
}

pub fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("c{nanos}")
}

fn file_path(dir: &Path, id: &str) -> io::Result<PathBuf> {
    if !id.starts_with('c') || !id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid conversation id",
        ));
    }
    Ok(dir.join(format!("{id}.jsonl")))
}

pub fn append(dir: &Path, id: &str, events: &[Event]) -> io::Result<()> {
    let path = file_path(dir, id)?;
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mut text = String::new();
    for event in events {
        text.push_str(&serde_json::to_string(event)?);
        text.push('\n');
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

pub fn load(dir: &Path, id: &str) -> io::Result<Vec<Event>> {
    let file = File::open(file_path(dir, id)?)?;
    let mut events = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        if !line.trim().is_empty() {
            events.push(serde_json::from_str(&line)?);
        }
    }
    Ok(events)
}

pub fn list(dir: &Path) -> io::Result<Vec<Summary>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut summaries = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(events) = load(dir, id) else {
            continue;
        };
        let first_user = transcript(&events)
            .into_iter()
            .find_map(|message| match message {
                Message::User(content) => Some(text::preview(&content)),
                _ => None,
            });
        let Some(preview) = first_user else {
            continue;
        };
        summaries.push(Summary {
            id: id.to_string(),
            preview,
            modified: entry.metadata()?.modified()?,
        });
    }
    summaries.sort_by_key(|summary| std::cmp::Reverse(summary.modified));
    Ok(summaries)
}

pub fn age(modified: SystemTime) -> String {
    let secs = SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default()
        .as_secs();
    match secs {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

pub fn transcript(events: &[Event]) -> Vec<Message> {
    let mut shown = Vec::new();
    let mut labels = HashMap::new();
    for event in events {
        match event {
            Event::Add { messages } => {
                for message in messages {
                    push_message(&mut shown, &mut labels, message);
                }
            }
            Event::Clear => shown.clear(),
            _ => {}
        }
    }
    shown
}

fn push_message(shown: &mut Vec<Message>, labels: &mut HashMap<String, String>, message: &Value) {
    let content = message["content"].as_str().unwrap_or_default();
    match message["role"].as_str() {
        Some("user") => shown.push(Message::User(content.to_string())),
        Some("assistant") => {
            for call in message["tool_calls"].as_array().into_iter().flatten() {
                let id = call["id"].as_str().unwrap_or_default();
                labels.insert(id.to_string(), call_label(call));
            }
            if !content.is_empty() {
                shown.push(Message::Assistant(content.to_string()));
            }
        }
        Some("tool") => {
            let id = message["tool_call_id"].as_str().unwrap_or_default();
            let label = labels
                .get(id)
                .cloned()
                .unwrap_or_else(|| "tool".to_string());
            shown.push(Message::Tool {
                label,
                output: content.to_string(),
            });
        }
        _ => {}
    }
}

fn call_label(call: &Value) -> String {
    let name = call["function"]["name"].as_str().unwrap_or_default();
    let arguments = call["function"]["arguments"].as_str().unwrap_or("{}");
    if name == "bash" {
        let parsed: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
        format!("$ {}", parsed["command"].as_str().unwrap_or_default())
    } else {
        format!("{name} {arguments}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::temp_dir;
    use serde_json::json;

    fn user(text: &str) -> Event {
        Event::Add {
            messages: vec![json!({ "role": "user", "content": text })],
        }
    }

    #[test]
    fn events_round_trip_through_the_file() {
        let dir = temp_dir("roundtrip");
        let events = vec![
            user("hello"),
            Event::Budget {
                spend: 0.5,
                elapsed_secs: 12,
            },
        ];
        append(&dir, "c42", &events).unwrap();
        let loaded = load(&dir, "c42").unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(matches!(
            loaded[1],
            Event::Budget { spend, elapsed_secs: 12 } if spend == 0.5
        ));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn transcript_keeps_user_text_and_tool_outputs() {
        let events = vec![
            user("list the files"),
            Event::Add {
                messages: vec![
                    json!({
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "id": "c1",
                            "type": "function",
                            "function": { "name": "bash", "arguments": "{\"command\":\"ls\"}" }
                        }]
                    }),
                    json!({ "role": "tool", "tool_call_id": "c1", "content": "a.txt" }),
                ],
            },
            Event::Add {
                messages: vec![json!({ "role": "assistant", "content": "There is a file." })],
            },
        ];
        assert_eq!(
            transcript(&events),
            vec![
                Message::User("list the files".to_string()),
                Message::Tool {
                    label: "$ ls".to_string(),
                    output: "a.txt".to_string(),
                },
                Message::Assistant("There is a file.".to_string()),
            ]
        );
    }

    #[test]
    fn transcript_starts_again_after_a_clear() {
        let events = vec![user("before"), Event::Clear, user("after")];
        assert_eq!(
            transcript(&events),
            vec![Message::User("after".to_string())]
        );
    }

    #[test]
    fn invalid_ids_are_rejected_before_touching_the_disk() {
        let dir = temp_dir("ids");
        assert!(load(&dir, "../secreto").is_err());
        assert!(append(&dir, "a/b", &[]).is_err());
        assert!(!dir.exists());
    }

    #[test]
    fn list_puts_the_newest_conversation_first_with_its_first_message() {
        let dir = temp_dir("list");
        append(&dir, "c1", &[user("first")]).unwrap();
        let older = SystemTime::now() - std::time::Duration::from_secs(60);
        File::options()
            .write(true)
            .open(dir.join("c1.jsonl"))
            .unwrap()
            .set_modified(older)
            .unwrap();
        append(&dir, "c2", &[user("second   with   spaces")]).unwrap();
        let listed = list(&dir).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "c2");
        assert_eq!(listed[0].preview, "second with spaces");
        fs::remove_dir_all(&dir).unwrap();
    }
}
