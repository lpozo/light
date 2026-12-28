use crate::client::Client;
use crate::providers;

const LIST_LIMIT: usize = 20;
const MATCH_LIMIT: usize = 30;

#[derive(Clone, PartialEq)]
pub struct Choice {
    pub provider: String,
    pub model: String,
}

pub struct ProviderModels {
    pub name: String,
    pub models: Result<Vec<String>, String>,
}

pub struct Catalog {
    pub providers: Vec<ProviderModels>,
    pub active: Choice,
}

impl Catalog {
    pub fn choices(&self) -> Vec<Choice> {
        self.providers
            .iter()
            .flat_map(|provider| {
                provider.models.iter().flatten().map(|model| Choice {
                    provider: provider.name.clone(),
                    model: model.clone(),
                })
            })
            .collect()
    }
}

pub fn catalog(client: &Client) -> Catalog {
    let providers = client
        .provider_names()
        .into_iter()
        .map(|name| ProviderModels {
            name: name.to_string(),
            models: client.models_of(name).map(chat_models),
        })
        .collect();
    Catalog {
        providers,
        active: Choice {
            provider: client.active_provider().unwrap_or_default().to_string(),
            model: client.model.clone(),
        },
    }
}

pub fn listing(catalog: &Catalog) -> String {
    let active = &catalog.active;
    let mut out = String::new();
    for provider in &catalog.providers {
        if !out.is_empty() {
            out.push('\n');
        }
        if provider.name == active.provider {
            out.push_str(&format!("{} (active)\n", provider.name));
        } else {
            out.push_str(&format!("{}\n", provider.name));
        }
        match &provider.models {
            Ok(models) => {
                for model in models.iter().take(LIST_LIMIT) {
                    let mark = if provider.name == active.provider && *model == active.model {
                        "*"
                    } else {
                        " "
                    };
                    out.push_str(&format!("  {mark} {model}\n"));
                }
                if models.len() > LIST_LIMIT {
                    out.push_str(&format!(
                        "    … and {} more; search with /model <text>\n",
                        models.len() - LIST_LIMIT
                    ));
                }
            }
            Err(err) => out.push_str(&format!("  unavailable: {err}\n")),
        }
    }
    out.trim_end().to_string()
}

pub fn command(client: &mut Client, args: &str) -> String {
    if client.provider_names().is_empty() {
        return providers::NO_PROVIDERS.to_string();
    }
    let words: Vec<&str> = args.split_whitespace().collect();
    match words.as_slice() {
        [] => listing(&catalog(client)),
        [provider, model] => select(client, provider, model),
        [text] => find(client, text),
        _ => "Usage: /model [provider] [model]".to_string(),
    }
}

fn find(client: &mut Client, text: &str) -> String {
    let catalog: Vec<(String, Vec<String>)> = client
        .provider_names()
        .into_iter()
        .filter_map(|name| {
            client
                .models_of(name)
                .ok()
                .map(|models| (name.to_string(), chat_models(models)))
        })
        .collect();

    let active = client.active_provider().unwrap_or_default().to_string();
    let exact = catalog
        .iter()
        .find(|(name, models)| *name == active && models.iter().any(|m| m == text))
        .or_else(|| {
            catalog
                .iter()
                .find(|(_, models)| models.iter().any(|m| m == text))
        });
    if let Some((provider, _)) = exact {
        let provider = provider.clone();
        return select(client, &provider, text);
    }

    let needle = text.to_lowercase();
    let matches: Vec<(&String, &String)> = catalog
        .iter()
        .flat_map(|(name, models)| {
            models
                .iter()
                .filter(|model| model.to_lowercase().contains(&needle))
                .map(move |model| (name, model))
        })
        .collect();
    if matches.is_empty() {
        return format!("No models match \"{text}\". Use /model to see the list.");
    }
    let mut out = format!("Models matching \"{text}\":");
    for (provider, model) in matches.iter().take(MATCH_LIMIT) {
        out.push_str(&format!("\n  {provider}  {model}"));
    }
    if matches.len() > MATCH_LIMIT {
        out.push_str(&format!(
            "\n  … and {} more; narrow the search",
            matches.len() - MATCH_LIMIT
        ));
    }
    out.push_str("\nSwitch with /model <provider> <model>.");
    out
}

pub fn select(client: &mut Client, provider: &str, model: &str) -> String {
    match client.select(provider, model) {
        Ok(()) => {
            let _ = client.save_selection();
            format!("Model: {model} ({provider}).")
        }
        Err(err) => err,
    }
}

fn chat_models(models: Vec<String>) -> Vec<String> {
    models
        .into_iter()
        .filter(|model| !model.contains("embed"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_embedding_models_from_listings() {
        let models = vec![
            "qwen3.5:latest".to_string(),
            "nomic-embed-text:latest".to_string(),
        ];
        assert_eq!(chat_models(models), ["qwen3.5:latest"]);
    }

    #[test]
    fn unknown_provider_is_reported_with_the_available_ones() {
        let mut client = Client::for_tests();
        let text = command(&mut client, "nope model");
        assert!(text.contains("No provider \"nope\""));
        assert!(text.contains("ollama"));
    }

    #[test]
    fn usage_is_shown_for_too_many_words() {
        let mut client = Client::for_tests();
        assert_eq!(
            command(&mut client, "a b c"),
            "Usage: /model [provider] [model]"
        );
    }
}
