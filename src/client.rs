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
            Auth::Missing(var) => Err(format!("environment variable {var} is missing")),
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
        let config_path =
            providers::config_path().ok_or("HOME not found; set LIGHT_PROVIDERS_CONFIG.")?;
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
        Self::for_tests_with(vec![ProviderConfig {
            name: "ollama".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            api_key_env: None,
            model: "qwen3.5:latest".to_string(),
        }])
    }

    #[cfg(test)]
    pub fn for_tests_with(configs: Vec<ProviderConfig>) -> Self {
        Self::new(configs, None, None, None).unwrap()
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
        let mut message = format!("Provider \"{name}\" saved.");
        if !activated {
            message.push_str(" Select it with /model.");
        }
        if let Some(var) = missing {
            message.push_str(&format!(
                " Set {var} in your shell and restart Light to use it."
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
                    "No provider \"{provider}\". Providers: {}.",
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
            .map_err(|err| format!("Could not save {}: {err}", path.display()))
    }

    pub fn save_selection(&self) -> io::Result<()> {
        let (Some(path), Some(index)) = (&self.state_path, self.active) else {
            return Ok(());
        };
        providers::save_state(path, &self.providers[index].name, &self.model)
    }

    pub fn models_of(&self, provider: &str) -> Result<Vec<String>, String> {
        let Some(provider) = self.providers.iter().find(|p| p.name == provider) else {
            return Err(format!("no provider \"{provider}\""));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{serve_once, temp_dir};

    static NO_CANCEL: AtomicBool = AtomicBool::new(false);

    const MISSING_KEY: &str = "LIGHT_TEST_CLIENT_MISSING_KEY";

    fn config(name: &str, base_url: &str, api_key_env: Option<&str>) -> ProviderConfig {
        ProviderConfig {
            name: name.to_string(),
            base_url: base_url.to_string(),
            api_key_env: api_key_env.map(str::to_string),
            model: "m1".to_string(),
        }
    }

    #[test]
    fn models_are_listed_sorted_and_sent_with_the_key() {
        // PATH is always set, so its value is a known key to check the header against.
        let (url, seen) = serve_once(
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"zeta"},{"id":"alpha"},{"object":"no id"}]}"#,
            "",
        );
        let client = Client::for_tests_with(vec![config("p", &url, Some("PATH"))]);
        assert_eq!(client.models_of("p").unwrap(), ["alpha", "zeta"]);
        let request = seen.recv().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /test/models "));
        let key = env::var("PATH").unwrap().to_ascii_lowercase();
        assert!(request.contains(&format!("authorization: bearer {key}")));
    }

    #[test]
    fn model_listing_reports_http_errors() {
        let (url, _seen) = serve_once("500 Internal Server Error", "text/plain", "boom", "");
        let client = Client::for_tests_with(vec![config("p", &url, None)]);
        assert_eq!(
            client.models_of("p").unwrap_err(),
            "HTTP 500 Internal Server Error"
        );
    }

    #[test]
    fn a_missing_key_fails_before_any_request() {
        let client = Client::for_tests_with(vec![config(
            "p",
            "http://127.0.0.1:9/v1",
            Some(MISSING_KEY),
        )]);
        assert_eq!(
            client.models_of("p").unwrap_err(),
            format!("environment variable {MISSING_KEY} is missing")
        );
    }

    #[test]
    fn listing_an_unknown_provider_fails() {
        let client = Client::for_tests();
        assert_eq!(
            client.models_of("nope").unwrap_err(),
            "no provider \"nope\""
        );
    }

    #[test]
    fn chat_sends_the_messages_and_returns_the_streamed_reply() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: [DONE]\n\n";
        let (url, seen) = serve_once("200 OK", "text/event-stream", sse, "");
        let client = Client::for_tests_with(vec![config("p", &url, None)]);
        let messages = [json!({"role": "user", "content": "hello"})];
        let tools = [json!({"type": "function", "function": {"name": "bash"}})];
        let reply = client
            .chat(&messages, &tools, &NO_CANCEL, &mut |_| {})
            .unwrap();
        assert_eq!(reply.message["content"], "Hi");
        let request = seen.recv().unwrap();
        assert!(request.starts_with("POST /test/chat/completions "));
    }

    #[test]
    fn chat_reports_http_errors_with_the_body() {
        let (url, _seen) = serve_once("401 Unauthorized", "text/plain", "bad key", "");
        let client = Client::for_tests_with(vec![config("p", &url, None)]);
        let err = client
            .chat(&[], &[], &NO_CANCEL, &mut |_| {})
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "HTTP 401 Unauthorized: bad key");
    }

    #[test]
    fn chat_without_a_provider_is_an_error() {
        let client = Client::for_tests_with(vec![]);
        let err = client
            .chat(&[], &[], &NO_CANCEL, &mut |_| {})
            .err()
            .unwrap();
        assert_eq!(err.to_string(), providers::NO_PROVIDERS);
    }

    #[test]
    fn the_first_provider_is_activated_and_saving_again_replaces_it() {
        let mut client = Client::for_tests_with(vec![]);
        let saved = client.add_provider(config("a", "http://x", None)).unwrap();
        assert_eq!(saved, "Provider \"a\" saved.");
        assert_eq!(client.active_provider(), Some("a"));
        assert_eq!(client.model, "m1");

        let saved = client.add_provider(config("B", "http://y", None)).unwrap();
        assert_eq!(saved, "Provider \"B\" saved. Select it with /model.");
        client.add_provider(config("A", "http://z", None)).unwrap();
        assert_eq!(client.provider_names(), ["A", "B"]);
    }

    #[test]
    fn a_provider_with_a_missing_key_says_which_variable_to_set() {
        let mut client = Client::for_tests_with(vec![]);
        let saved = client
            .add_provider(config("a", "http://x", Some(MISSING_KEY)))
            .unwrap();
        assert!(saved.ends_with(&format!(
            "Set {MISSING_KEY} in your shell and restart Light to use it."
        )));
    }

    #[test]
    fn selecting_an_unknown_provider_lists_the_known_ones() {
        let mut client = Client::for_tests();
        assert_eq!(
            client.select("zz", "m").unwrap_err(),
            "No provider \"zz\". Providers: ollama."
        );
        let mut empty = Client::for_tests_with(vec![]);
        assert_eq!(
            empty.select("zz", "m").unwrap_err(),
            providers::NO_PROVIDERS
        );
    }

    #[test]
    fn the_saved_selection_is_restored_ignoring_case() {
        let configs = vec![config("a", "http://x", None), config("b", "http://y", None)];
        let saved = Some(("B".to_string(), "chosen".to_string()));
        let client = Client::new(configs, saved, None, None).unwrap();
        assert_eq!(client.active_provider(), Some("b"));
        assert_eq!(client.model, "chosen");
    }

    #[test]
    fn the_selection_is_written_to_the_state_file() {
        let dir = temp_dir("client-state");
        let state = dir.join("state.json");
        let mut client = Client::new(
            vec![config("a", "http://x", None)],
            None,
            None,
            Some(state.clone()),
        )
        .unwrap();
        client.select("a", "picked").unwrap();
        client.save_selection().unwrap();
        assert_eq!(
            providers::load_state(&state),
            Some(("a".to_string(), "picked".to_string()))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
