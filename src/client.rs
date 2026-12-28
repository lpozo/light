use crate::providers::{self, ProviderConfig};
use crate::stream::{Delta, read_stream};
use reqwest::blocking::RequestBuilder;
use serde_json::{Value, json};
use std::env;
use std::error::Error;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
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
    fn from_config(config: ProviderConfig) -> Self {
        let auth = match config.api_key_env {
            None => Auth::None,
            Some(var) => match env::var(&var) {
                Ok(key) => Auth::Key(key),
                Err(_) => Auth::Missing(var),
            },
        };
        Self {
            name: config.name,
            base_url: config.base_url,
            auth,
            default_model: config.model,
        }
    }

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
    active: Option<usize>,
    pub model: String,
    config_path: Option<PathBuf>,
    state_path: Option<PathBuf>,
}

pub struct Reply {
    pub message: Value,
    pub cost: f64,
}

impl Client {
    pub fn load() -> Result<Self, String> {
        let config_path = providers::config_path()
            .ok_or("No se encuentra HOME; define LIGHT_PROVIDERS_CONFIG.")?;
        let configs = providers::load_providers(&config_path)?;
        let state_path = providers::state_path();
        let saved = state_path.as_deref().and_then(providers::load_state);
        Self::new(configs, saved, Some(config_path), state_path)
    }

    fn new(
        configs: Vec<ProviderConfig>,
        saved: Option<(String, String)>,
        config_path: Option<PathBuf>,
        state_path: Option<PathBuf>,
    ) -> Result<Self, String> {
        let providers: Vec<Provider> = configs.into_iter().map(Provider::from_config).collect();
        let saved = saved.and_then(|(name, model)| {
            providers
                .iter()
                .position(|provider| provider.name.eq_ignore_ascii_case(&name))
                .map(|index| (index, model))
        });
        let (active, model) = match saved {
            Some((index, model)) => (Some(index), model),
            None => match providers.first() {
                Some(first) => (Some(0), first.default_model.clone()),
                None => (None, String::new()),
            },
        };
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|err| err.to_string())?;
        Ok(Self {
            http,
            providers,
            active,
            model,
            config_path,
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
            None,
        )
        .unwrap()
    }

    pub fn active_provider(&self) -> Option<&str> {
        self.active.map(|index| self.providers[index].name.as_str())
    }

    pub fn add_provider(&mut self, config: ProviderConfig) -> Result<String, String> {
        let name = config.name.clone();
        let model = config.model.clone();
        let provider = Provider::from_config(config);
        let missing = match &provider.auth {
            Auth::Missing(var) => Some(var.clone()),
            _ => None,
        };
        match self
            .providers
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&name))
        {
            Some(index) => self.providers[index] = provider,
            None => self.providers.push(provider),
        }
        let activated = self.active.is_none();
        if activated {
            self.select(&name, &model)?;
        }
        let mut message = format!("Proveedor «{name}» guardado.");
        if !activated {
            message.push_str(" Elígelo con /model.");
        }
        if let Some(var) = missing {
            message.push_str(&format!(
                " Define {var} en tu shell y reinicia light para usarlo."
            ));
        }
        Ok(message)
    }

    pub fn provider_names(&self) -> Vec<&str> {
        self.providers
            .iter()
            .map(|provider| provider.name.as_str())
            .collect()
    }

    pub fn select(&mut self, provider: &str, model: &str) -> Result<(), String> {
        let Some(index) = self.providers.iter().position(|p| p.name == provider) else {
            return Err(match self.provider_names().as_slice() {
                [] => providers::NO_PROVIDERS.to_string(),
                names => format!(
                    "No hay proveedor «{provider}». Proveedores: {}.",
                    names.join(", ")
                ),
            });
        };
        self.active = Some(index);
        self.model = model.to_string();
        Ok(())
    }

    pub fn save_provider(&self, config: &ProviderConfig) -> Result<(), String> {
        let Some(path) = &self.config_path else {
            return Ok(());
        };
        providers::save_provider(path, config)
            .map_err(|err| format!("No se pudo guardar {}: {err}", path.display()))
    }

    pub fn save_selection(&self) -> io::Result<()> {
        let (Some(path), Some(index)) = (&self.state_path, self.active) else {
            return Ok(());
        };
        providers::save_state(path, &self.providers[index].name, &self.model)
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
}

pub trait ChatModel {
    fn chat(
        &self,
        messages: &[Value],
        tools: &[Value],
        cancel: &AtomicBool,
        on_delta: &mut dyn FnMut(Delta<'_>),
    ) -> Result<Reply, Box<dyn Error>>;
}

impl ChatModel for Client {
    fn chat(
        &self,
        messages: &[Value],
        tools: &[Value],
        cancel: &AtomicBool,
        on_delta: &mut dyn FnMut(Delta<'_>),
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
        let Some(index) = self.active else {
            return Err(providers::NO_PROVIDERS.into());
        };
        let provider = &self.providers[index];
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
        read_stream(BufReader::new(response), cancel, on_delta)
    }
}
