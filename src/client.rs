use serde_json::{Value, json};
use std::env;
use std::error::Error;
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

    pub fn chat(&self, messages: &[Value], tools: &[Value]) -> Result<Reply, Box<dyn Error>> {
        let mut body = json!({ "model": self.model, "messages": messages });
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
        let value: Value = response.json()?;
        if !status.is_success() {
            return Err(format!("HTTP {status}: {value}").into());
        }

        let message = value["choices"][0]["message"].clone();
        if message.is_null() {
            return Err(format!("respuesta inesperada: {value}").into());
        }
        Ok(Reply {
            message,
            cost: value["usage"]["cost"].as_f64().unwrap_or(0.0),
        })
    }
}
