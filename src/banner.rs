use std::env;

pub const MARK: [&str; 6] = [
    "  ╲  ││  ╱  ",
    "    ▄▄▄▄    ",
    "   █ ●● █   ",
    " ─ █ ╰╯ █ ─ ",
    "    ▀██▀    ",
    "    ▄██▄    ",
];

const BLANK_MARK: &str = "            ";

pub fn info(model: &str, has_providers: bool, dir: &str) -> Vec<String> {
    let model_line = if has_providers {
        format!("modelo: {model}")
    } else {
        "sin proveedores: añade uno con /provider".to_string()
    };
    vec![
        format!("light v{}", env!("CARGO_PKG_VERSION")),
        model_line,
        shorten_home(dir, env::var("HOME").ok().as_deref()),
        "/help para ver los comandos".to_string(),
    ]
}

pub fn plain(info: &[String]) -> Vec<String> {
    (0..MARK.len().max(info.len()))
        .map(|index| {
            let mark = MARK.get(index).copied().unwrap_or(BLANK_MARK);
            let text = info.get(index).map_or("", String::as_str);
            format!("{mark}{text}")
        })
        .collect()
}

fn shorten_home(dir: &str, home: Option<&str>) -> String {
    match home.and_then(|home| dir.strip_prefix(home)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => dir.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_starts_with_the_version_and_the_model() {
        let lines = info("qwen3", true, "/tmp/proyecto");
        assert!(lines[0].starts_with("light v"));
        assert_eq!(lines[1], "modelo: qwen3");
        assert_eq!(lines[2], "/tmp/proyecto");
    }

    #[test]
    fn without_providers_the_banner_points_to_provider() {
        let lines = info("qwen3", false, "/tmp");
        assert!(lines[1].contains("/provider"));
    }

    #[test]
    fn the_home_directory_is_shown_as_tilde() {
        assert_eq!(
            shorten_home("/Users/ana/proyecto", Some("/Users/ana")),
            "~/proyecto"
        );
        assert_eq!(shorten_home("/Users/ana", Some("/Users/ana")), "~");
        assert_eq!(
            shorten_home("/Users/anabel", Some("/Users/ana")),
            "/Users/anabel"
        );
        assert_eq!(shorten_home("/tmp", None), "/tmp");
    }

    #[test]
    fn every_mark_row_has_the_same_width() {
        assert!(
            MARK.iter()
                .all(|row| row.chars().count() == BLANK_MARK.len())
        );
    }

    #[test]
    fn plain_puts_the_info_next_to_the_mark() {
        let lines = plain(&["uno".to_string()]);
        assert_eq!(lines.len(), MARK.len());
        assert_eq!(lines[0], format!("{}uno", MARK[0]));
        assert_eq!(lines[1], MARK[1]);
    }
}
