use crate::conversation::Event;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const PREVIEW_CHARS: usize = 60;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    Drop { ids: Vec<u64> },
    Summarize { ids: Vec<u64>, text: String },
}

impl Op {
    pub fn ids(&self) -> &[u64] {
        match self {
            Op::Drop { ids } | Op::Summarize { ids, .. } => ids,
        }
    }
}

struct Group {
    id: u64,
    messages: Vec<Value>,
}

impl Group {
    fn tokens(&self) -> usize {
        serde_json::to_string(&self.messages).map_or(0, |s| s.chars().count() / 4)
    }

    fn preview(&self) -> String {
        let first = &self.messages[0];
        let text = match first["content"].as_str() {
            Some(content) if !content.is_empty() => content.to_string(),
            _ => first["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        };
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        flat.chars().take(PREVIEW_CHARS).collect()
    }
}

#[derive(Default)]
pub struct Context {
    groups: Vec<Group>,
    next_id: u64,
    journal: Vec<Event>,
}

impl Context {
    pub fn from_events(events: &[Event]) -> Self {
        let mut context = Self::default();
        for event in events {
            context.perform(event);
        }
        context
    }

    pub fn take_journal(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.journal)
    }

    pub fn add(&mut self, messages: Vec<Value>) -> u64 {
        self.record(Event::Add { messages })
    }

    pub fn messages(&self) -> Vec<Value> {
        self.groups
            .iter()
            .flat_map(|group| group.messages.iter().cloned())
            .collect()
    }

    pub fn tokens(&self) -> usize {
        self.groups.iter().map(Group::tokens).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn clear(&mut self) {
        self.record(Event::Clear);
    }

    pub fn replace_with(&mut self, text: String) {
        self.record(Event::Replace { text });
    }

    pub fn remove_from(&mut self, id: u64) {
        self.record(Event::Remove { from: id });
    }

    pub fn apply(&mut self, op: Op) {
        self.record(Event::Op { op });
    }

    fn record(&mut self, event: Event) -> u64 {
        let id = self.perform(&event);
        self.journal.push(event);
        id
    }

    fn perform(&mut self, event: &Event) -> u64 {
        match event {
            Event::Add { messages } => self.push_group(messages.clone()),
            Event::Remove { from } => {
                self.groups.retain(|group| group.id < *from);
                0
            }
            Event::Op { op } => {
                self.apply_op(op);
                0
            }
            Event::Replace { text } => {
                self.groups.clear();
                self.push_group(vec![json!({ "role": "user", "content": text })])
            }
            Event::Clear => {
                self.groups.clear();
                self.next_id = 0;
                0
            }
            Event::Budget { .. } => 0,
        }
    }

    fn push_group(&mut self, messages: Vec<Value>) -> u64 {
        self.next_id += 1;
        self.groups.push(Group {
            id: self.next_id,
            messages,
        });
        self.next_id
    }

    fn apply_op(&mut self, op: &Op) {
        match op {
            Op::Drop { ids } => self.groups.retain(|group| !ids.contains(&group.id)),
            Op::Summarize { ids, text } => {
                let Some(first) = self.groups.iter().position(|g| ids.contains(&g.id)) else {
                    return;
                };
                let position = self.groups[..first]
                    .iter()
                    .filter(|g| !ids.contains(&g.id))
                    .count();
                self.groups.retain(|group| !ids.contains(&group.id));
                self.next_id += 1;
                let note = json!({
                    "role": "user",
                    "content": format!("[Summary of earlier context]\n{text}")
                });
                self.groups.insert(
                    position,
                    Group {
                        id: self.next_id,
                        messages: vec![note],
                    },
                );
            }
        }
    }

    pub fn describe(&self) -> Value {
        let groups: Vec<Value> = self
            .groups
            .iter()
            .map(|group| {
                json!({
                    "id": group.id,
                    "tokens": group.tokens(),
                    "preview": group.preview(),
                })
            })
            .collect();
        json!({ "groups": groups })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_with_leaves_a_single_summary_group() {
        let mut context = Context::default();
        context.add(vec![json!({ "role": "user", "content": "uno" })]);
        context.add(vec![json!({ "role": "user", "content": "dos" })]);
        context.replace_with("resumen".to_string());
        let messages = context.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"], "resumen");
    }

    fn text(content: &str) -> Vec<Value> {
        vec![json!({ "role": "user", "content": content })]
    }

    fn sample() -> Context {
        let mut context = Context::default();
        context.add(text("uno"));
        context.add(text("dos"));
        context.add(text("tres"));
        context.add(text("cuatro"));
        context
    }

    fn contents(context: &Context) -> Vec<String> {
        context
            .messages()
            .iter()
            .map(|m| m["content"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    #[test]
    fn drop_removes_only_the_listed_groups() {
        let mut context = sample();
        context.apply(Op::Drop { ids: vec![2, 3] });
        assert_eq!(contents(&context), ["uno", "cuatro"]);
    }

    #[test]
    fn summarize_replaces_groups_at_the_first_position() {
        let mut context = sample();
        context.apply(Op::Summarize {
            ids: vec![3, 2],
            text: "resumen".to_string(),
        });
        let texts = contents(&context);
        assert_eq!(texts.len(), 3);
        assert_eq!(texts[0], "uno");
        assert_eq!(texts[1], "[Summary of earlier context]\nresumen");
        assert_eq!(texts[2], "cuatro");
    }

    #[test]
    fn remove_from_discards_groups_from_the_given_id() {
        let mut context = sample();
        context.remove_from(3);
        assert_eq!(contents(&context), ["uno", "dos"]);
    }

    #[test]
    fn ops_deserialize_from_queue_lines() {
        let op: Op = serde_json::from_str(r#"{"op":"drop","ids":[1,4]}"#).unwrap();
        let mut context = sample();
        context.apply(op);
        assert_eq!(contents(&context), ["dos", "tres"]);
    }

    #[test]
    fn describe_lists_ids_and_previews() {
        let described = sample().describe();
        assert_eq!(described["groups"][0]["id"], 1);
        assert_eq!(described["groups"][0]["preview"], "uno");
    }

    #[test]
    fn replaying_the_journal_rebuilds_the_same_context() {
        let mut context = sample();
        context.apply(Op::Drop { ids: vec![2] });
        context.replace_with("resumen".to_string());
        context.add(text("cinco"));
        let events = context.take_journal();
        let rebuilt = Context::from_events(&events);
        assert_eq!(contents(&rebuilt), contents(&context));
        assert_eq!(rebuilt.describe(), context.describe());
    }

    #[test]
    fn clear_is_journaled_and_restarts_the_ids() {
        let mut context = sample();
        context.clear();
        assert!(context.is_empty());
        assert_eq!(context.add(text("nuevo")), 1);
        let events = context.take_journal();
        assert!(matches!(events[4], Event::Clear));
    }
}
