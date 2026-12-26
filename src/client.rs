use crate::agent::Cancelled;
use crate::providers::{self, ProviderConfig};
use reqwest::blocking::RequestBuilder;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

enum Auth {
    None,
    Key(String),
    Missing(String),
}

struct Provider {
    name: String,
    base_url: String,
    auth: Auth,
    default_model: String,
}

impl Provider {
    fn authorize(&self, request: RequestBuilder) -> Result<RequestBuilder, String> {
        match &self.auth {
            Auth::None => Ok(request),
            Auth::Key(key) => Ok(request.bearer_auth(key)),
            Auth::Missing(var) => Err(format!("falta la variable de entorno {var}")),
        }
    }
}

pub struct Client {
    http: reqwest::blocking::Client,
    providers: Vec<Provider>,
    active: usize,
    pub model: String,
    state_path: Option<PathBuf>,
}

pub struct Reply {
    pub message: Value,
    pub cost: f64,
}

impl Client {
    pub fn load() -> Result<Self, String> {
        let config = providers::config_path()
            .ok_or("No se encuentra HOME; define LIGHT_PROVIDERS_CONFIG.")?;
        let configs = providers::load_providers(&config)?;
        let state_path = providers::state_path();
        let saved = state_path.as_deref().and_then(providers::load_state);
        Self::new(configs, saved, state_path)
    }

    fn new(
        configs: Vec<ProviderConfig>,
        saved: Option<(String, String)>,
        state_path: Option<PathBuf>,
    ) -> Result<Self, String> {
        if configs.is_empty() {
            return Err("No hay proveedores configurados.".to_string());
        }
        let providers: Vec<Provider> = configs
            .into_iter()
            .map(|config| Provider {
                auth: match config.api_key_env {
                    None => Auth::None,
                    Some(var) => match env::var(&var) {
                        Ok(key) => Auth::Key(key),
                        Err(_) => Auth::Missing(var),
                    },
                },
                name: config.name,
                base_url: config.base_url,
                default_model: config.model,
            })
            .collect();
        let (active, model) = saved
            .and_then(|(name, model)| {
                providers
                    .iter()
                    .position(|provider| provider.name == name)
                    .map(|index| (index, model))
            })
            .unwrap_or_else(|| (0, providers[0].default_model.clone()));
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|err| err.to_string())?;
        Ok(Self {
            http,
            providers,
            active,
            model,
            state_path,
        })
    }

    #[cfg(test)]
    pub fn for_tests() -> Self {
        Self::new(
            vec![ProviderConfig {
                name: "ollama".to_string(),
                base_url: "http://localhost:11434/v1".to_string(),
                api_key_env: None,
                model: "qwen3.5:latest".to_string(),
            }],
            None,
            None,
        )
        .unwrap()
    }

    pub fn active_provider(&self) -> &str {
        &self.providers[self.active].name
    }

    pub fn provider_names(&self) -> Vec<&str> {
        self.providers
            .iter()
            .map(|provider| provider.name.as_str())
            .collect()
    }

    pub fn select(&mut self, provider: &str, model: &str) -> Result<(), String> {
        let Some(index) = self.providers.iter().position(|p| p.name == provider) else {
            return Err(format!(
                "No hay proveedor «{provider}». Proveedores: {}.",
                self.provider_names().join(", ")
            ));
        };
        self.active = index;
        self.model = model.to_string();
        if let Some(path) = &self.state_path {
            let _ = providers::save_state(path, provider, model);
        }
        Ok(())
    }

    pub fn models_of(&self, provider: &str) -> Result<Vec<String>, String> {
        let Some(provider) = self.providers.iter().find(|p| p.name == provider) else {
            return Err(format!("no hay proveedor «{provider}»"));
        };
        let response = provider
            .authorize(self.http.get(format!("{}/models", provider.base_url)))?
            .timeout(Duration::from_secs(10))
            .send()
            .map_err(|err| err.to_string())?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }
        let body: Value = response.json().map_err(|err| err.to_string())?;
        let mut ids: Vec<String> = body["data"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        Ok(ids)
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
        let provider = &self.providers[self.active];
        let response = provider
            .authorize(
                self.http
                    .post(format!("{}/chat/completions", provider.base_url)),
            )?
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
