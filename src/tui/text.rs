pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        let mut row_len = 0;
        for token in tokens(line) {
            let len = token.chars().count();
            if row_len > 0 && row_len + len > width {
                rows.push(row.trim_end().to_string());
                row.clear();
                row_len = 0;
                if token.starts_with(' ') {
                    continue;
                }
            }
            for c in token.chars() {
                if row_len == width {
                    rows.push(std::mem::take(&mut row));
                    row_len = 0;
                }
                row.push(c);
                row_len += 1;
            }
        }
        rows.push(row.trim_end().to_string());
    }
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows
}

pub(super) fn tokens(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut in_spaces = None;
    for (index, c) in line.char_indices() {
        let spaces = c == ' ';
        if in_spaces.is_some_and(|previous| previous != spaces) {
            tokens.push(&line[start..index]);
            start = index;
        }
        in_spaces = Some(spaces);
    }
    if start < line.len() {
        tokens.push(&line[start..]);
    }
    tokens
}

pub(super) fn layout_composer(
    text: &[char],
    cursor: usize,
    width: usize,
) -> (Vec<String>, usize, usize) {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    let mut col = 0;
    let mut position = (0, 0);
    for (index, &c) in text.iter().enumerate() {
        if c == '\n' {
            if index == cursor {
                position = (rows.len() - 1, col);
            }
            rows.push(String::new());
            col = 0;
            continue;
        }
        if col == width {
            rows.push(String::new());
            col = 0;
        }
        if index == cursor {
            position = (rows.len() - 1, col);
        }
        rows.last_mut().expect("at least one row").push(c);
        col += 1;
    }
    if cursor == text.len() {
        if col == width {
            rows.push(String::new());
            col = 0;
        }
        position = (rows.len() - 1, col);
    }
    (rows, position.0, position.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrap_breaks_between_words() {
        assert_eq!(wrap("uno dos tres", 7), ["uno dos", "tres"]);
        assert_eq!(wrap("uno dos", 4), ["uno", "dos"]);
    }

    #[test]
    fn wrap_splits_words_longer_than_the_row() {
        assert_eq!(wrap("abcdefghijkl", 5), ["abcde", "fghij", "kl"]);
    }

    #[test]
    fn wrap_keeps_inner_and_leading_spaces() {
        assert_eq!(wrap("  x  y", 10), ["  x  y"]);
        assert_eq!(wrap("", 5), [""]);
    }
}
