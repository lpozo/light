const PREVIEW_CHARS: usize = 60;

pub fn preview(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(PREVIEW_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_flattens_whitespace_and_truncates() {
        assert_eq!(preview("  uno \n dos  "), "uno dos");
        assert_eq!(preview(&"a".repeat(100)).chars().count(), PREVIEW_CHARS);
    }
}
