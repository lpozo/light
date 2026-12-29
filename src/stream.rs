use crate::client::Reply;
use crate::error::Cancelled;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};

pub enum Delta<'a> {
    Text(&'a str),
    Reasoning(&'a str),
}

const OPEN_THINK: &str = "<think>";
const CLOSE_THINK: &str = "</think>";

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct Assembler {
    content: String,
    calls: BTreeMap<u64, PartialCall>,
    cost: f64,
    in_think: bool,
    pending: String,
}

impl Assembler {
    fn push(
        &mut self,
        chunk: &Value,
        on_delta: &mut dyn FnMut(Delta<'_>),
    ) -> Result<(), Box<dyn Error>> {
        if let Some(error) = chunk.get("error") {
            return Err(format!("stream error: {error}").into());
        }
        if let Some(cost) = chunk["usage"]["cost"].as_f64() {
            self.cost = cost;
        }
        let delta = &chunk["choices"][0]["delta"];
        if let Some(text) = delta["reasoning"]
            .as_str()
            .or(delta["reasoning_content"].as_str())
            && !text.is_empty()
        {
            on_delta(Delta::Reasoning(text));
        }
        if let Some(text) = delta["content"].as_str() {
            self.route(text, on_delta);
        }
        for item in delta["tool_calls"].as_array().into_iter().flatten() {
            let call = self
                .calls
                .entry(item["index"].as_u64().unwrap_or(0))
                .or_default();
            if let Some(id) = item["id"].as_str()
                && !id.is_empty()
            {
                call.id = id.to_string();
            }
            if let Some(name) = item["function"]["name"].as_str()
                && !name.is_empty()
            {
                call.name = name.to_string();
            }
            if let Some(arguments) = item["function"]["arguments"].as_str() {
                call.arguments.push_str(arguments);
            }
        }
        Ok(())
    }

    fn route(&mut self, text: &str, on_delta: &mut dyn FnMut(Delta<'_>)) {
        self.pending.push_str(text);
        loop {
            let tag = if self.in_think {
                CLOSE_THINK
            } else {
                OPEN_THINK
            };
            match self.pending.find(tag) {
                Some(at) => {
                    let through = at + tag.len();
                    let before: String = self.pending.drain(..through).collect();
                    self.emit(&before[..at], on_delta);
                    self.in_think = !self.in_think;
                }
                None => {
                    let keep = partial_tag_len(&self.pending, tag);
                    let ready: String = self.pending.drain(..self.pending.len() - keep).collect();
                    self.emit(&ready, on_delta);
                    return;
                }
            }
        }
    }

    fn flush(&mut self, on_delta: &mut dyn FnMut(Delta<'_>)) {
        let rest = std::mem::take(&mut self.pending);
        self.emit(&rest, on_delta);
    }

    fn emit(&mut self, text: &str, on_delta: &mut dyn FnMut(Delta<'_>)) {
        if text.is_empty() {
            return;
        }
        if self.in_think {
            on_delta(Delta::Reasoning(text));
        } else {
            self.content.push_str(text);
            on_delta(Delta::Text(text));
        }
    }

    fn finish(self) -> Reply {
        let mut message = json!({ "role": "assistant", "content": self.content });
        if !self.calls.is_empty() {
            let calls: Vec<Value> = self
                .calls
                .into_values()
                .enumerate()
                .map(|(index, call)| {
                    let id = if call.id.is_empty() {
                        format!("call_{index}")
                    } else {
                        call.id
                    };
                    let arguments = if call.arguments.is_empty() {
                        "{}".to_string()
                    } else {
                        call.arguments
                    };
                    json!({
                        "id": id,
                        "type": "function",
                        "function": { "name": call.name, "arguments": arguments }
                    })
                })
                .collect();
            message["tool_calls"] = Value::Array(calls);
        }
        Reply {
            message,
            cost: self.cost,
        }
    }
}

fn partial_tag_len(text: &str, tag: &str) -> usize {
    (1..tag.len())
        .rev()
        .find(|&len| text.ends_with(&tag[..len]))
        .unwrap_or(0)
}

pub fn read_stream(
    reader: impl BufRead,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(Delta<'_>),
) -> Result<Reply, Box<dyn Error>> {
    let mut assembler = Assembler::default();
    for line in reader.lines() {
        if cancel.load(Ordering::SeqCst) {
            return Err(Box::new(Cancelled));
        }
        let line = line?;
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        if data.is_empty() {
            continue;
        }
        let chunk: Value = serde_json::from_str(data)?;
        assembler.push(&chunk, on_delta)?;
    }
    assembler.flush(on_delta);
    Ok(assembler.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NOT_CANCELLED: AtomicBool = AtomicBool::new(false);

    fn parse(sse: &str) -> (Result<Reply, String>, Vec<String>) {
        let mut deltas = Vec::new();
        let result = read_stream(sse.as_bytes(), &NOT_CANCELLED, &mut |d| {
            if let Delta::Text(text) = d {
                deltas.push(text.to_string());
            }
        })
        .map_err(|err| err.to_string());
        (result, deltas)
    }

    #[test]
    fn stops_reading_when_cancelled() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n";
        let cancel = AtomicBool::new(true);
        let result = read_stream(sse.as_bytes(), &cancel, &mut |_| {});
        assert!(result.is_err_and(|err| err.is::<Cancelled>()));
    }

    #[test]
    fn emits_text_deltas_and_builds_the_message() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\", world\"}}]}\n\n\
                   data: {\"choices\":[],\"usage\":{\"cost\":0.002}}\n\n\
                   data: [DONE]\n\n";
        let (result, deltas) = parse(sse);
        let reply = result.unwrap();
        assert_eq!(deltas, ["Hello", ", world"]);
        assert_eq!(reply.message["content"], "Hello, world");
        assert!(reply.message.get("tool_calls").is_none());
        assert_eq!(reply.cost, 0.002);
    }

    #[test]
    fn assembles_tool_calls_split_across_chunks() {
        let sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"bash\",\"arguments\":\"{\\\"comm\"}}]}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"and\\\":\\\"ls\\\"}\"}}]}}]}\n\n\
                   data: [DONE]\n\n";
        let (result, deltas) = parse(sse);
        let reply = result.unwrap();
        assert!(deltas.is_empty());
        let call = &reply.message["tool_calls"][0];
        assert_eq!(call["id"], "call_a");
        assert_eq!(call["function"]["name"], "bash");
        assert_eq!(call["function"]["arguments"], "{\"command\":\"ls\"}");
    }

    #[test]
    fn reports_errors_sent_inside_the_stream() {
        let sse = "data: {\"error\":{\"message\":\"boom\"}}\n\n";
        let (result, _) = parse(sse);
        assert!(result.is_err_and(|err| err.contains("boom")));
    }

    fn tagged(sse: &str) -> (Result<Reply, String>, Vec<(bool, String)>) {
        let mut deltas = Vec::new();
        let result = read_stream(sse.as_bytes(), &NOT_CANCELLED, &mut |d| match d {
            Delta::Text(text) => deltas.push((false, text.to_string())),
            Delta::Reasoning(text) => deltas.push((true, text.to_string())),
        })
        .map_err(|err| err.to_string());
        (result, deltas)
    }

    #[test]
    fn the_reasoning_field_is_kept_apart_from_the_answer() {
        let sse = "data: {\"choices\":[{\"delta\":{\"reasoning\":\"thinking\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n\
                   data: [DONE]\n\n";
        let (result, deltas) = tagged(sse);
        assert_eq!(
            deltas,
            [(true, "thinking".to_string()), (false, "Hello".to_string())]
        );
        assert_eq!(result.unwrap().message["content"], "Hello");
    }

    #[test]
    fn think_tags_in_the_content_are_routed_even_when_split_across_chunks() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"<thi\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"nk>thin\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"king</th\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"ink>Hello\"}}]}\n\n\
                   data: [DONE]\n\n";
        let (result, deltas) = tagged(sse);
        let reasoning: String = deltas
            .iter()
            .filter(|(is_reasoning, _)| *is_reasoning)
            .map(|(_, text)| text.as_str())
            .collect();
        let answer: String = deltas
            .iter()
            .filter(|(is_reasoning, _)| !*is_reasoning)
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(reasoning, "thinking");
        assert_eq!(answer, "Hello");
        assert_eq!(result.unwrap().message["content"], "Hello");
    }

    #[test]
    fn a_partial_tag_at_the_end_of_the_stream_is_answer_text() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"fin <\"}}]}\n\n\
                   data: [DONE]\n\n";
        let (result, deltas) = tagged(sse);
        let answer: String = deltas.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(answer, "fin <");
        assert_eq!(result.unwrap().message["content"], "fin <");
    }
}
