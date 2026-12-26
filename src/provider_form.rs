use crate::providers::ProviderConfig;

pub const FIELDS: [&str; 4] = ["Nombre", "URL base", "Modelo", "Variable de la clave"];
pub const HINTS: [&str; 4] = [
    "Identificador sin espacios. Si ya existe, se sustituye.",
    "URL compatible con OpenAI, p. ej. https://openrouter.ai/api/v1",
    "Id del modelo, p. ej. anthropic/claude-haiku-4.5",
    "Opcional. Variable de entorno con la clave, p. ej. OPENROUTER_API_KEY",
];
pub const KEY_FIELD: usize = 3;

#[derive(Default)]
pub struct ProviderForm {
    values: [String; 4],
    pub focus: usize,
    pub error: Option<String>,
    existing: Vec<ProviderConfig>,
}

impl ProviderForm {
    pub fn new(existing: Vec<ProviderConfig>) -> Self {
        Self {
            existing,
            ..Self::default()
        }
    }

    pub fn value(&self, field: usize) -> &str {
        &self.values[field]
    }

    pub fn is_last(&self) -> bool {
        self.focus == FIELDS.len() - 1
    }

    pub fn next(&mut self) {
        if self.focus == 0 {
            self.load_existing();
        }
        self.focus = (self.focus + 1) % FIELDS.len();
    }

    fn load_existing(&mut self) {
        let found = self
            .existing
            .iter()
            .find(|provider| provider.name.eq_ignore_ascii_case(self.value(0)))
            .cloned();
        if let Some(provider) = found {
            self.values[1] = provider.base_url;
            self.values[2] = provider.model;
            self.values[KEY_FIELD] = provider.api_key_env.unwrap_or_default();
        }
    }

    pub fn previous(&mut self) {
        self.focus = (self.focus + FIELDS.len() - 1) % FIELDS.len();
    }

    pub fn type_char(&mut self, c: char) {
        if c.is_whitespace() {
            return;
        }
        self.values[self.focus].push(c);
        self.error = None;
    }

    pub fn backspace(&mut self) {
        self.values[self.focus].pop();
        self.error = None;
    }

    pub fn key_var(&self) -> Option<&str> {
        let var = self.value(KEY_FIELD);
        (!var.is_empty()).then_some(var)
    }

    pub fn key_state(&self) -> Option<bool> {
        self.key_var().map(|var| std::env::var_os(var).is_some())
    }

    pub fn config(&self) -> Result<ProviderConfig, String> {
        let name = self.value(0);
        let base_url = self.value(1).trim_end_matches('/');
        let model = self.value(2);
        if name.is_empty() {
            return Err("Falta el nombre del proveedor.".to_string());
        }
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("El nombre solo admite letras, números, «-» y «_».".to_string());
        }
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err("La URL base debe empezar por http:// o https://.".to_string());
        }
        if model.is_empty() {
            return Err("Falta el modelo.".to_string());
        }
        let key_var = self.key_var();
        if let Some(var) = key_var
            && !is_env_name(var)
        {
            return Err(
                "Solo el nombre de la variable, en mayúsculas: no pegues la clave.".to_string(),
            );
        }
        Ok(ProviderConfig {
            name: name.to_string(),
            base_url: base_url.to_string(),
            api_key_env: key_var.map(str::to_string),
            model: model.to_string(),
        })
    }
}

fn is_env_name(text: &str) -> bool {
    !text.starts_with(|c: char| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(values: [&str; 4]) -> ProviderForm {
        let mut form = ProviderForm::default();
        for (index, value) in values.iter().enumerate() {
            form.focus = index;
            value.chars().for_each(|c| form.type_char(c));
        }
        form.focus = 0;
        form
    }

    #[test]
    fn builds_a_config_without_a_key_variable() {
        let form = filled(["ollama", "http://localhost:11434/v1/", "qwen3.5:latest", ""]);
        let config = form.config().unwrap();
        assert_eq!(config.name, "ollama");
        assert_eq!(config.base_url, "http://localhost:11434/v1");
        assert_eq!(config.api_key_env, None);
    }

    #[test]
    fn accepts_the_name_of_the_key_variable() {
        let form = filled([
            "openrouter",
            "https://openrouter.ai/api/v1",
            "anthropic/claude-haiku-4.5",
            "OPENROUTER_API_KEY",
        ]);
        let config = form.config().unwrap();
        assert_eq!(config.api_key_env.as_deref(), Some("OPENROUTER_API_KEY"));
    }

    #[test]
    fn rejects_a_pasted_key_instead_of_a_variable_name() {
        let form = filled([
            "openrouter",
            "https://openrouter.ai/api/v1",
            "m",
            "sk-or-v1-abc",
        ]);
        assert!(form.config().is_err());
    }

    #[test]
    fn rejects_missing_or_malformed_fields() {
        let no_name = filled(["", "https://a.test/v1", "m", ""]);
        assert!(no_name.config().is_err());
        let bad_name = filled(["a/b", "https://a.test/v1", "m", ""]);
        assert!(bad_name.config().is_err());
        let bad_url = filled(["a", "ftp://a.test", "m", ""]);
        assert!(bad_url.config().is_err());
        let no_model = filled(["a", "https://a.test/v1", "", ""]);
        assert!(no_model.config().is_err());
    }

    #[test]
    fn whitespace_is_never_typed() {
        let mut form = ProviderForm::default();
        "a b\tc".chars().for_each(|c| form.type_char(c));
        assert_eq!(form.value(0), "abc");
    }

    fn stored() -> Vec<ProviderConfig> {
        vec![ProviderConfig {
            name: "Ollama".to_string(),
            base_url: "http://localhost:11434".to_string(),
            api_key_env: None,
            model: "qwen3.5:latest".to_string(),
        }]
    }

    fn typed_name(existing: Vec<ProviderConfig>, name: &str) -> ProviderForm {
        let mut form = ProviderForm::new(existing);
        name.chars().for_each(|c| form.type_char(c));
        form.next();
        form
    }

    #[test]
    fn leaving_the_name_loads_the_matching_provider_ignoring_case() {
        let form = typed_name(stored(), "ollama");
        assert_eq!(form.value(1), "http://localhost:11434");
        assert_eq!(form.value(2), "qwen3.5:latest");
        assert_eq!(form.value(KEY_FIELD), "");
        assert_eq!(form.focus, 1);
    }

    #[test]
    fn leaving_an_unknown_name_keeps_the_fields_empty() {
        let form = typed_name(stored(), "nuevo");
        assert_eq!(form.value(1), "");
        assert_eq!(form.value(2), "");
    }

    #[test]
    fn the_loaded_values_can_be_confirmed_as_they_are() {
        let form = typed_name(stored(), "Ollama");
        let config = form.config().unwrap();
        assert_eq!(config.name, "Ollama");
        assert_eq!(config.base_url, "http://localhost:11434");
        assert_eq!(config.model, "qwen3.5:latest");
    }

    #[test]
    fn focus_moves_forward_and_back_with_wrap() {
        let mut form = ProviderForm::default();
        form.previous();
        assert_eq!(form.focus, FIELDS.len() - 1);
        assert!(form.is_last());
        form.next();
        assert_eq!(form.focus, 0);
    }
}
