use crate::agent::Cancelled;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub struct Client {
    http: reqwest::blocking::Client,
    base_url: String,
    api_key: String,
    pub model: String,
}

pub struct Reply {
    pub message: Value,
    pub cost: f64,
}

impl Client {
    pub fn from_env() -> Result<Self, Box<dyn Error>> {
        let (base_url, api_key, default_model) = match env::var("OPENROUTER_API_KEY") {
            Ok(key) => (
                "https://openrouter.ai/api/v1",
                key,
                "~anthropic/claude-haiku-latest",
            ),
            Err(_) => (
                "http://localhost:11434/v1",
                "ollama".to_string(),
                "qwen3.5:latest",
            ),
        };
        Ok(Self {
            http: reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(300))
                .build()?,
            base_url: env::var("LIGHT_BASE_URL").unwrap_or_else(|_| base_url.to_string()),
            api_key,
            model: env::var("LIGHT_MODEL").unwrap_or_else(|_| default_model.to_string()),
        })
    }

    pub fn chat(
        &self,
        messages: &[Value],
        tools: &[Value],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Reply, Box<dyn Error>> {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true }
        });
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools.to_vec());
        }
        let response = self
            .http
            .post(format!("{}/chat/completions", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text()?;
            return Err(format!("HTTP {status}: {text}").into());
        }
        read_stream(BufReader::new(response), cancel, on_text)
    }
}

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
}

impl Assembler {
    fn push(&mut self, chunk: &Value, on_text: &mut dyn FnMut(&str)) -> Result<(), Box<dyn Error>> {
        if let Some(error) = chunk.get("error") {
            return Err(format!("error en el stream: {error}").into());
        }
        if let Some(cost) = chunk["usage"]["cost"].as_f64() {
            self.cost = cost;
        }
        let delta = &chunk["choices"][0]["delta"];
        if let Some(text) = delta["content"].as_str()
            && !text.is_empty()
        {
            self.content.push_str(text);
            on_text(text);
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

fn read_stream(
    reader: impl BufRead,
    cancel: &AtomicBool,
    on_text: &mut dyn FnMut(&str),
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
        assembler.push(&chunk, on_text)?;
    }
    Ok(assembler.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NOT_CANCELLED: AtomicBool = AtomicBool::new(false);

    fn parse(sse: &str) -> (Result<Reply, String>, Vec<String>) {
        let mut deltas = Vec::new();
        let result = read_stream(sse.as_bytes(), &NOT_CANCELLED, &mut |d| {
            deltas.push(d.to_string())
        })
        .map_err(|err| err.to_string());
        (result, deltas)
    }

    #[test]
    fn stops_reading_when_cancelled() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hola\"}}]}\n\n";
        let cancel = AtomicBool::new(true);
        let result = read_stream(sse.as_bytes(), &cancel, &mut |_| {});
        assert!(result.is_err_and(|err| err.is::<Cancelled>()));
    }

    #[test]
    fn emits_text_deltas_and_builds_the_message() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hola\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\", mundo\"}}]}\n\n\
                   data: {\"choices\":[],\"usage\":{\"cost\":0.002}}\n\n\
                   data: [DONE]\n\n";
        let (result, deltas) = parse(sse);
        let reply = result.unwrap();
        assert_eq!(deltas, ["Hola", ", mundo"]);
        assert_eq!(reply.message["content"], "Hola, mundo");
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
}
