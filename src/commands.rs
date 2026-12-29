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
    Web(String),
    Unknown(String),
}

const CATALOG: &[(&str, &str)] = &[
    (
        "/new",
        "new conversation: new session, budget reset to zero",
    ),
    (
        "/resume",
        "lists saved conversations or resumes one (/resume <number>)",
    ),
    ("/compact", "summarizes the conversation to free context"),
    (
        "/model",
        "lists models or switches model (/model [provider] [model])",
    ),
    (
        "/memory",
        "memories about you: list, add <text>, del <number>, suggest, accept <numbers>",
    ),
    ("/provider", "adds a provider"),
    (
        "/mcp",
        "lists MCP servers, enables or disables them (/mcp [on|off [name...]]) or adds one (/mcp add ...)",
    ),
    ("/clear", "clears the screen and the model's context"),
    (
        "/skills",
        "lists skills and enables or disables them for the model (/skills [on|off] [global|local|all|name...])",
    ),
    (
        "/skill",
        "uses a skill, with an optional task (/skill <name> [task])",
    ),
    (
        "/web",
        "enables or disables websearch and webfetch for the model (/web [on|off])",
    ),
    ("/help", "shows the help"),
    ("/exit", "exits"),
];

pub fn help_text() -> String {
    let mut text = String::from("Commands:");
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
    if let Some(args) = input
        .strip_prefix("/web")
        .filter(|args| args.is_empty() || args.starts_with(' '))
    {
        return Some(Command::Web(args.trim().to_string()));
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
            parse("/memory add My name is Pepe"),
            Some(Command::Memory("add My name is Pepe".to_string()))
        );
        assert_eq!(
            parse("/recall"),
            Some(Command::Unknown("/recall".to_string()))
        );
    }

    #[test]
    fn parses_resume_with_an_optional_reference() {
        assert_eq!(parse("/resume"), Some(Command::Resume(String::new())));
        assert_eq!(parse("/resume 2"), Some(Command::Resume("2".to_string())));
        assert_eq!(
            parse("/summary"),
            Some(Command::Unknown("/summary".to_string()))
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
    fn parses_web_with_its_arguments() {
        assert_eq!(parse("/web"), Some(Command::Web(String::new())));
        assert_eq!(parse("/web on"), Some(Command::Web("on".to_string())));
        assert_eq!(parse("/web off"), Some(Command::Web("off".to_string())));
        assert_eq!(parse("/webx"), Some(Command::Unknown("/webx".to_string())));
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
        assert!(names("hello").is_empty());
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
        assert_eq!(parse("hello"), None);
    }
}
