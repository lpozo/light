#[derive(Debug, PartialEq)]
pub enum Command {
    Exit,
    Clear,
    New,
    Compact,
    Help,
    Unknown(String),
}

pub fn parse(input: &str) -> Option<Command> {
    let input = input.trim();
    if !input.starts_with('/') {
        return None;
    }
    Some(match input {
        "/exit" | "/quit" => Command::Exit,
        "/clear" => Command::Clear,
        "/new" => Command::New,
        "/compact" => Command::Compact,
        "/help" => Command::Help,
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
    }

    #[test]
    fn unknown_slash_commands_are_reported_and_plain_text_is_not_a_command() {
        assert_eq!(parse("/exti"), Some(Command::Unknown("/exti".to_string())));
        assert_eq!(parse("hola"), None);
    }
}
