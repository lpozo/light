use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(test)]
const EXAMPLE: &str = r#"{
  "providers": {
    "ollama": { "base_url": "http://localhost:11434/v1", "model": "qwen3.5:latest" },
    "openrouter": {
      "base_url": "https://openrouter.ai/api/v1",
      "api_key_env": "OPENROUTER_API_KEY",
      "model": "~anthropic/claude-haiku-latest"
    }
  }
}"#;

pub const NO_PROVIDERS: &str = "No hay proveedores configurados. Usa /provider para añadir uno.";

#[derive(Deserialize, Serialize, Default)]
struct ConfigFile {
    providers: BTreeMap<String, ProviderFile>,
}

#[derive(Deserialize, Serialize)]
struct ProviderFile {
    base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_key_env: Option<String>,
    model: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderConfig {
    pub name: String,
    pub base_url: String,
    pub api_key_env: Option<String>,
    pub model: String,
}

pub fn config_path() -> Option<PathBuf> {
    match env::var_os("LIGHT_PROVIDERS_CONFIG") {
        Some(path) => Some(PathBuf::from(path)),
        None => home_file("providers.json"),
    }
}

pub fn state_path() -> Option<PathBuf> {
    home_file("state.json")
}

fn home_file(name: &str) -> Option<PathBuf> {
    env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/light").join(name))
}

pub fn load_providers(path: &Path) -> Result<Vec<ProviderConfig>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("No se pudo leer {}: {err}", path.display())),
    };
    let file: ConfigFile =
        serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(file
        .providers
        .into_iter()
        .map(|(name, provider)| ProviderConfig {
            name,
            base_url: provider.base_url,
            api_key_env: provider.api_key_env,
            model: provider.model,
        })
        .collect())
}

pub fn save_provider(path: &Path, config: &ProviderConfig) -> io::Result<()> {
    let mut file = match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<ConfigFile>(&text).map_err(io::Error::other)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => ConfigFile::default(),
        Err(err) => return Err(err),
    };
    file.providers
        .retain(|name, _| !name.eq_ignore_ascii_case(&config.name));
    file.providers.insert(
        config.name.clone(),
        ProviderFile {
            base_url: config.base_url.clone(),
            api_key_env: config.api_key_env.clone(),
            model: config.model.clone(),
        },
    );
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    fs::write(path, format!("{text}\n"))
}

pub fn load_state(path: &Path) -> Option<(String, String)> {
    let value: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    Some((
        value["provider"].as_str()?.to_string(),
        value["model"].as_str()?.to_string(),
    ))
}

pub fn save_state(path: &Path, provider: &str, model: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(
        path,
        json!({ "provider": provider, "model": model }).to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str, content: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = env::temp_dir().join(format!("light-providers-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("providers.json");
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn loads_every_configured_provider_with_its_key_variable() {
        let path = temp_file("load", EXAMPLE);
        let providers = load_providers(&path).unwrap();
        let names: Vec<&str> = providers.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["ollama", "openrouter"]);
        assert_eq!(providers[0].api_key_env, None);
        assert_eq!(
            providers[1].api_key_env.as_deref(),
            Some("OPENROUTER_API_KEY")
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn missing_file_means_no_providers() {
        let path = env::temp_dir().join("light-providers-no-existe/providers.json");
        assert!(load_providers(&path).unwrap().is_empty());
    }

    #[test]
    fn save_provider_keeps_the_other_providers_and_never_stores_a_key() {
        let path = temp_file("save", EXAMPLE);
        let config = ProviderConfig {
            name: "nuevo".to_string(),
            base_url: "https://ejemplo.test/v1".to_string(),
            api_key_env: Some("NUEVO_API_KEY".to_string()),
            model: "modelo-x".to_string(),
        };
        save_provider(&path, &config).unwrap();
        let names: Vec<String> = load_providers(&path)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["nuevo", "ollama", "openrouter"]);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("NUEVO_API_KEY"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn saving_a_name_that_differs_only_in_case_replaces_the_provider() {
        let path = temp_file("case", EXAMPLE);
        let config = ProviderConfig {
            name: "OLLAMA".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            api_key_env: None,
            model: "otro".to_string(),
        };
        save_provider(&path, &config).unwrap();
        let providers = load_providers(&path).unwrap();
        let names: Vec<&str> = providers.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["OLLAMA", "openrouter"]);
        assert_eq!(providers[0].model, "otro");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_provider_without_model_is_an_error() {
        let path = temp_file("nomodel", r#"{"providers":{"x":{"base_url":"http://x"}}}"#);
        assert!(load_providers(&path).is_err());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn state_round_trips_the_last_selection() {
        let path = temp_file("state", "");
        let state = path.with_file_name("state.json");
        save_state(&state, "openrouter", "anthropic/claude-haiku-4.5").unwrap();
        assert_eq!(
            load_state(&state),
            Some((
                "openrouter".to_string(),
                "anthropic/claude-haiku-4.5".to_string()
            ))
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
