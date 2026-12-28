#[derive(Debug, PartialEq)]
pub enum Command {
    Exit,
    Clear,
    New,
    Resume(String),
    Compact,
    Help,
    Model(String),
    Memory(String),
    MemorySuggest,
    Provider,
    Mcp(String),
    Unknown(String),
}

const CATALOG: &[(&str, &str)] = &[
    (
        "/new",
        "conversación nueva: sesión nueva, presupuesto a cero",
    ),
    (
        "/resume",
        "lista las conversaciones guardadas o retoma una (/resume <número>)",
    ),
    ("/compact", "resume la conversación para liberar contexto"),
    (
        "/model",
        "lista los modelos o cambia de modelo (/model [proveedor] [modelo])",
    ),
    (
        "/memory",
        "recuerdos sobre ti: list, add <texto>, del <número>, suggest, accept <números>",
    ),
    ("/provider", "añade un proveedor"),
    (
        "/mcp",
        "lista los servidores MCP, los activa o desactiva (/mcp [on|off [nombre...]]) o añade uno (/mcp add ...)",
    ),
    ("/clear", "borra la pantalla y el contexto del modelo"),
    (
        "/skills",
        "lista los skills y los activa o desactiva para el modelo (/skills [on|off] [global|local|all|nombre...])",
    ),
    (
        "/skill",
        "usa un skill, con una tarea opcional (/skill <nombre> [tarea])",
    ),
    ("/help", "muestra la ayuda"),
    ("/exit", "sale"),
];

pub fn help_text() -> String {
    let mut text = String::from("Comandos:");
    for (name, description) in CATALOG {
        text.push_str(&format!("\n  {name:<10} {description}"));
    }
    text
}

pub fn completions(input: &str) -> Vec<(&'static str, &'static str)> {
    if !input.starts_with('/') || input.contains(char::is_whitespace) {
        return Vec::new();
    }
    CATALOG
        .iter()
        .copied()
        .filter(|(name, _)| name.starts_with(input))
        .collect()
}

pub fn parse(input: &str) -> Option<Command> {
    let input = input.trim();
    if !input.starts_with('/') {
        return None;
    }
    if let Some(args) = input
        .strip_prefix("/model")
        .filter(|args| args.is_empty() || args.starts_with(' '))
    {
        return Some(Command::Model(args.trim().to_string()));
    }
    if let Some(args) = input
        .strip_prefix("/memory")
        .filter(|args| args.is_empty() || args.starts_with(' '))
    {
        return Some(match args.trim() {
            "suggest" => Command::MemorySuggest,
            args => Command::Memory(args.to_string()),
        });
    }
    if let Some(args) = input
        .strip_prefix("/resume")
        .filter(|args| args.is_empty() || args.starts_with(' '))
    {
        return Some(Command::Resume(args.trim().to_string()));
    }
    if let Some(args) = input
        .strip_prefix("/mcp")
        .filter(|args| args.is_empty() || args.starts_with(' '))
    {
        return Some(Command::Mcp(args.trim().to_string()));
    }
    Some(match input {
        "/exit" | "/quit" => Command::Exit,
        "/clear" => Command::Clear,
        "/new" => Command::New,
        "/compact" => Command::Compact,
        "/help" => Command::Help,
        "/provider" => Command::Provider,
        other => Command::Unknown(other.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_builtin_commands() {
        assert_eq!(parse("/exit"), Some(Command::Exit));
        assert_eq!(parse("/quit"), Some(Command::Exit));
        assert_eq!(parse("/clear"), Some(Command::Clear));
        assert_eq!(parse("/new"), Some(Command::New));
        assert_eq!(parse("/compact"), Some(Command::Compact));
        assert_eq!(parse("/help"), Some(Command::Help));
        assert_eq!(parse("/provider"), Some(Command::Provider));
    }

    #[test]
    fn model_takes_optional_arguments() {
        assert_eq!(parse("/model"), Some(Command::Model(String::new())));
        assert_eq!(
            parse("/model ollama qwen3.5:latest"),
            Some(Command::Model("ollama qwen3.5:latest".to_string()))
        );
        assert_eq!(
            parse("/modelx"),
            Some(Command::Unknown("/modelx".to_string()))
        );
    }

    #[test]
    fn parses_memory_with_its_arguments() {
        assert_eq!(parse("/memory"), Some(Command::Memory(String::new())));
        assert_eq!(parse("/memory suggest"), Some(Command::MemorySuggest));
        assert_eq!(
            parse("/memory add Me llamo Pepe"),
            Some(Command::Memory("add Me llamo Pepe".to_string()))
        );
        assert_eq!(
            parse("/memoria"),
            Some(Command::Unknown("/memoria".to_string()))
        );
    }

    #[test]
    fn parses_resume_with_an_optional_reference() {
        assert_eq!(parse("/resume"), Some(Command::Resume(String::new())));
        assert_eq!(parse("/resume 2"), Some(Command::Resume("2".to_string())));
        assert_eq!(
            parse("/resumen"),
            Some(Command::Unknown("/resumen".to_string()))
        );
    }

    #[test]
    fn parses_mcp_with_its_arguments() {
        assert_eq!(parse("/mcp"), Some(Command::Mcp(String::new())));
        assert_eq!(
            parse("/mcp add fs npx -y server"),
            Some(Command::Mcp("add fs npx -y server".to_string()))
        );
        assert_eq!(parse("/mcpx"), Some(Command::Unknown("/mcpx".to_string())));
    }

    #[test]
    fn completes_slash_commands_by_prefix() {
        let names = |input| -> Vec<&'static str> {
            completions(input)
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        assert_eq!(names("/").len(), CATALOG.len());
        assert_eq!(names("/mo"), ["/model"]);
        assert_eq!(names("/skill"), ["/skills", "/skill"]);
        assert!(names("/x").is_empty());
        assert!(names("hola").is_empty());
        assert!(names("/mo dels").is_empty());
    }

    #[test]
    fn help_lists_every_catalog_command() {
        let help = help_text();
        for (name, _) in CATALOG {
            assert!(help.contains(name));
        }
    }

    #[test]
    fn unknown_slash_commands_are_reported_and_plain_text_is_not_a_command() {
        assert_eq!(parse("/exti"), Some(Command::Unknown("/exti".to_string())));
        assert_eq!(parse("hola"), None);
    }
}
