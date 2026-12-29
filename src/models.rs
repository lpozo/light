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
    use crate::providers::ProviderConfig;
    use crate::testing::serve_once;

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

    fn provider(name: &str, base_url: &str) -> ProviderConfig {
        ProviderConfig {
            name: name.to_string(),
            base_url: base_url.to_string(),
            api_key_env: None,
            model: "m1".to_string(),
        }
    }

    fn catalog_of(models: Vec<String>) -> Catalog {
        Catalog {
            providers: vec![ProviderModels {
                name: "a".to_string(),
                models: Ok(models),
            }],
            active: Choice {
                provider: "a".to_string(),
                model: "m03".to_string(),
            },
        }
    }

    #[test]
    fn listing_marks_the_active_model_and_truncates_long_lists() {
        let models = (0..25).map(|i| format!("m{i:02}")).collect();
        let text = listing(&catalog_of(models));
        assert!(text.starts_with("a (active)\n"));
        assert!(text.contains("  * m03\n"));
        assert!(text.contains("  m00\n"));
        assert!(text.contains("  m19\n"));
        assert!(!text.contains("m20"));
        assert!(text.ends_with("… and 5 more; search with /model <text>"));
    }

    #[test]
    fn listing_shows_why_a_provider_is_unavailable() {
        let catalog = Catalog {
            providers: vec![ProviderModels {
                name: "b".to_string(),
                models: Err("HTTP 500".to_string()),
            }],
            active: Choice {
                provider: String::new(),
                model: String::new(),
            },
        };
        assert_eq!(listing(&catalog), "b\n  unavailable: HTTP 500");
        assert!(catalog.choices().is_empty());
    }

    #[test]
    fn choices_are_every_model_of_every_available_provider() {
        let catalog = Catalog {
            providers: vec![
                ProviderModels {
                    name: "a".to_string(),
                    models: Ok(vec!["x".to_string(), "y".to_string()]),
                },
                ProviderModels {
                    name: "b".to_string(),
                    models: Err("down".to_string()),
                },
            ],
            active: Choice {
                provider: "a".to_string(),
                model: "x".to_string(),
            },
        };
        let choices: Vec<(String, String)> = catalog
            .choices()
            .into_iter()
            .map(|choice| (choice.provider, choice.model))
            .collect();
        assert_eq!(
            choices,
            [
                ("a".to_string(), "x".to_string()),
                ("a".to_string(), "y".to_string())
            ]
        );
    }

    #[test]
    fn a_provider_and_model_select_directly() {
        let mut client =
            Client::for_tests_with(vec![provider("a", "http://x"), provider("b", "http://y")]);
        assert_eq!(command(&mut client, "b m9"), "Model: m9 (b).");
        assert_eq!(client.active_provider(), Some("b"));
        assert_eq!(client.model, "m9");
    }

    #[test]
    fn a_model_name_found_on_a_provider_selects_it() {
        let (a, _) = serve_once(
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"x1"}]}"#,
            "",
        );
        let (b, _) = serve_once(
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"target"}]}"#,
            "",
        );
        let mut client = Client::for_tests_with(vec![provider("a", &a), provider("b", &b)]);
        assert_eq!(command(&mut client, "target"), "Model: target (b).");
        assert_eq!(client.active_provider(), Some("b"));
    }

    #[test]
    fn a_partial_name_lists_the_matches() {
        let (url, _) = serve_once(
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"qwen3.5:latest"},{"id":"qwen3-coder"},{"id":"llama"},{"id":"nomic-embed-text"}]}"#,
            "",
        );
        let mut client = Client::for_tests_with(vec![provider("a", &url)]);
        let text = command(&mut client, "qwen");
        assert_eq!(
            text,
            "Models matching \"qwen\":\n  a  qwen3-coder\n  a  qwen3.5:latest\nSwitch with /model <provider> <model>."
        );
    }

    #[test]
    fn a_name_that_matches_nothing_says_so() {
        let (url, _) = serve_once(
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"llama"}]}"#,
            "",
        );
        let mut client = Client::for_tests_with(vec![provider("a", &url)]);
        assert_eq!(
            command(&mut client, "zzz"),
            "No models match \"zzz\". Use /model to see the list."
        );
    }

    #[test]
    fn no_providers_is_reported_before_anything_else() {
        let mut client = Client::for_tests_with(vec![]);
        assert_eq!(command(&mut client, ""), providers::NO_PROVIDERS);
    }
}
