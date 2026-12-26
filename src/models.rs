use crate::client::Client;
use crate::providers;

const LIST_LIMIT: usize = 20;
const MATCH_LIMIT: usize = 30;

#[derive(Clone, PartialEq)]
pub struct Choice {
    pub provider: String,
    pub model: String,
}

pub struct Catalog {
    pub choices: Vec<Choice>,
    pub notes: Vec<String>,
    pub active: Choice,
}

pub fn catalog(client: &Client) -> Catalog {
    let mut choices = Vec::new();
    let mut notes = Vec::new();
    for name in client.provider_names() {
        match client.models_of(name) {
            Ok(models) => choices.extend(chat_models(models).into_iter().map(|model| Choice {
                provider: name.to_string(),
                model,
            })),
            Err(err) => notes.push(format!("{name} no disponible: {err}")),
        }
    }
    Catalog {
        choices,
        notes,
        active: Choice {
            provider: client.active_provider().unwrap_or_default().to_string(),
            model: client.model.clone(),
        },
    }
}

pub fn command(client: &mut Client, args: &str) -> String {
    if client.provider_names().is_empty() {
        return providers::NO_PROVIDERS.to_string();
    }
    let words: Vec<&str> = args.split_whitespace().collect();
    match words.as_slice() {
        [] => listing(client),
        [provider, model] => select(client, provider, model),
        [text] => find(client, text),
        _ => "Uso: /model [proveedor] [modelo]".to_string(),
    }
}

fn listing(client: &Client) -> String {
    let active = client.active_provider().unwrap_or_default();
    let current = client.model.as_str();
    let mut out = String::new();
    for name in client.provider_names() {
        if !out.is_empty() {
            out.push('\n');
        }
        if name == active {
            out.push_str(&format!("{name} (activo)\n"));
        } else {
            out.push_str(&format!("{name}\n"));
        }
        match client.models_of(name) {
            Ok(models) => {
                let models = chat_models(models);
                for model in models.iter().take(LIST_LIMIT) {
                    let mark = if name == active && model == current {
                        "*"
                    } else {
                        " "
                    };
                    out.push_str(&format!("  {mark} {model}\n"));
                }
                if models.len() > LIST_LIMIT {
                    out.push_str(&format!(
                        "    … y {} más; busca con /model <texto>\n",
                        models.len() - LIST_LIMIT
                    ));
                }
            }
            Err(err) => out.push_str(&format!("  no disponible: {err}\n")),
        }
    }
    out.trim_end().to_string()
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
        return format!("No hay modelos que coincidan con «{text}». Usa /model para ver la lista.");
    }
    let mut out = format!("Modelos que coinciden con «{text}»:");
    for (provider, model) in matches.iter().take(MATCH_LIMIT) {
        out.push_str(&format!("\n  {provider}  {model}"));
    }
    if matches.len() > MATCH_LIMIT {
        out.push_str(&format!(
            "\n  … y {} más; afina la búsqueda",
            matches.len() - MATCH_LIMIT
        ));
    }
    out.push_str("\nCambia con /model <proveedor> <modelo>.");
    out
}

pub fn select(client: &mut Client, provider: &str, model: &str) -> String {
    match client.select(provider, model) {
        Ok(()) => format!("Modelo: {model} ({provider})."),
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
        let text = command(&mut client, "nope modelo");
        assert!(text.contains("No hay proveedor «nope»"));
        assert!(text.contains("ollama"));
    }

    #[test]
    fn usage_is_shown_for_too_many_words() {
        let mut client = Client::for_tests();
        assert_eq!(
            command(&mut client, "a b c"),
            "Uso: /model [proveedor] [modelo]"
        );
    }
}
