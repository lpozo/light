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
}

impl Context {
    pub fn add(&mut self, messages: Vec<Value>) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.groups.push(Group { id, messages });
        id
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

    pub fn replace_with(&mut self, text: String) {
        self.groups.clear();
        self.add(vec![json!({ "role": "user", "content": text })]);
    }

    pub fn remove_from(&mut self, id: u64) {
        self.groups.retain(|group| group.id < id);
    }

    pub fn apply(&mut self, op: Op) {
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
}
