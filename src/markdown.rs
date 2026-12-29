use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

type Styled = (char, Style);

pub fn render(markdown: &str, width: usize) -> Vec<Line<'static>> {
    let mut renderer = Renderer::new(width);
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(markdown, options) {
        renderer.event(event);
    }
    renderer.finish()
}

struct Renderer {
    width: usize,
    lines: Vec<Line<'static>>,
    inline: Vec<Styled>,
    styles: Vec<Style>,
    quote: usize,
    lists: Vec<Option<u64>>,
    pending_bullet: Option<String>,
    code: Option<String>,
}

impl Renderer {
    fn new(width: usize) -> Self {
        Self {
            width: width.max(10),
            lines: Vec::new(),
            inline: Vec::new(),
            styles: Vec::new(),
            quote: 0,
            lists: Vec::new(),
            pending_bullet: None,
            code: None,
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => self.text(&text),
            Event::Code(code) => self.push_text(&code, Style::new().yellow()),
            Event::SoftBreak | Event::HardBreak => self.push_text(" ", Style::new()),
            Event::TaskListMarker(done) => {
                self.push_text(if done { "[x] " } else { "[ ] " }, Style::new());
            }
            Event::Rule => {
                self.flush();
                let rule = "─".repeat(self.width.min(40));
                self.lines
                    .push(Line::from(Span::styled(rule, Style::new().dim())));
                self.blank();
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                let style = match level {
                    HeadingLevel::H1 => Style::new().magenta().bold(),
                    _ => Style::new().cyan().bold(),
                };
                self.styles.push(style);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote += 1;
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let depth = self.lists.len().saturating_sub(1);
                let indent = "  ".repeat(depth);
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let marker = format!("{number}. ");
                        *number += 1;
                        marker
                    }
                    _ => "• ".to_string(),
                };
                self.pending_bullet = Some(format!("{indent}{marker}"));
            }
            Tag::Emphasis => self.styles.push(Style::new().italic()),
            Tag::Strong => self.styles.push(Style::new().bold()),
            Tag::Strikethrough => self.styles.push(Style::new().crossed_out()),
            Tag::Link { .. } => self.styles.push(Style::new().blue().underlined()),
            Tag::Image { .. } => self.styles.push(Style::new().italic()),
            Tag::Table(_) => self.flush(),
            Tag::TableHead => self.styles.push(Style::new().bold()),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.flush();
                self.blank();
            }
            TagEnd::Heading(_) => {
                self.flush();
                self.styles.pop();
                self.blank();
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
                self.blank();
            }
            TagEnd::CodeBlock => {
                if let Some(code) = self.code.take() {
                    let prefix = vec![Span::styled("  │ ", Style::new().dark_gray())];
                    for line in code.lines() {
                        let content: Vec<Styled> =
                            line.chars().map(|c| (c, Style::new().yellow())).collect();
                        self.emit(&content, prefix.clone(), prefix.clone());
                    }
                }
                self.blank();
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.blank();
                }
            }
            TagEnd::Item => {
                self.flush();
                self.pending_bullet = None;
            }
            TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => {
                self.styles.pop();
            }
            TagEnd::Table => self.blank(),
            TagEnd::TableHead => {
                self.flush();
                self.styles.pop();
            }
            TagEnd::TableRow => self.flush(),
            TagEnd::TableCell => self.push_text(" │ ", Style::new().dark_gray()),
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        match self.code.as_mut() {
            Some(code) => code.push_str(text),
            None => self.push_text(text, Style::new()),
        }
    }

    fn push_text(&mut self, text: &str, extra: Style) {
        let style = self
            .styles
            .iter()
            .fold(extra, |acc, style| acc.patch(*style));
        self.inline.extend(text.chars().map(|c| (c, style)));
    }

    fn quote_prefix(&self) -> Vec<Span<'static>> {
        if self.quote == 0 {
            return Vec::new();
        }
        let bars = "│ ".repeat(self.quote);
        vec![Span::styled(bars, Style::new().green())]
    }

    fn flush(&mut self) {
        if self.inline.is_empty() {
            return;
        }
        let content = std::mem::take(&mut self.inline);
        let mut first = self.quote_prefix();
        let mut rest = self.quote_prefix();
        if let Some(bullet) = self.pending_bullet.take() {
            let indent = " ".repeat(bullet.chars().count());
            first.push(Span::raw(bullet));
            rest.push(Span::raw(indent));
        }
        self.emit(&content, first, rest);
    }

    fn emit(&mut self, content: &[Styled], first: Vec<Span<'static>>, rest: Vec<Span<'static>>) {
        let prefix_width = |spans: &[Span<'static>]| {
            spans
                .iter()
                .map(|s| s.content.chars().count())
                .sum::<usize>()
        };
        let available = self
            .width
            .saturating_sub(prefix_width(&first).max(prefix_width(&rest)))
            .max(10);
        for (index, row) in wrap_chars(content, available).into_iter().enumerate() {
            let mut spans = if index == 0 {
                first.clone()
            } else {
                rest.clone()
            };
            spans.extend(group(&row));
            self.lines.push(Line::from(spans));
        }
    }

    fn blank(&mut self) {
        if self.lines.last().is_some_and(|line| !line.spans.is_empty()) {
            self.lines.push(Line::default());
        }
    }

    fn finish(mut self) -> Vec<Line<'static>> {
        self.flush();
        while self.lines.last().is_some_and(|line| line.spans.is_empty()) {
            self.lines.pop();
        }
        self.lines
    }
}

fn wrap_chars(items: &[Styled], width: usize) -> Vec<Vec<Styled>> {
    let mut rows: Vec<Vec<Styled>> = Vec::new();
    let mut row: Vec<Styled> = Vec::new();
    let mut index = 0;
    while index < items.len() {
        if items[index].0 == ' ' {
            if row.len() < width {
                row.push(items[index]);
            }
            index += 1;
            continue;
        }
        let start = index;
        while index < items.len() && items[index].0 != ' ' {
            index += 1;
        }
        for chunk in items[start..index].chunks(width) {
            if row.len() + chunk.len() > width {
                trim_end(&mut row);
                rows.push(std::mem::take(&mut row));
            }
            row.extend_from_slice(chunk);
        }
    }
    trim_end(&mut row);
    rows.push(row);
    rows
}

fn trim_end(row: &mut Vec<Styled>) {
    while row.last().is_some_and(|(c, _)| *c == ' ') {
        row.pop();
    }
}

fn group(row: &[Styled]) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for &(c, style) in row {
        match spans.last_mut() {
            Some(span) if span.style == style => span.content.to_mut().push(c),
            _ => spans.push(Span::styled(c.to_string(), style)),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::{Color, Modifier};

    fn text(lines: &[Line<'static>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn wraps_paragraphs_to_the_width() {
        let lines = render("one two three four five", 10);
        assert_eq!(text(&lines), ["one two", "three four", "five"]);
    }

    #[test]
    fn headings_lose_their_markers_and_become_bold() {
        let lines = render("# Title", 40);
        assert_eq!(text(&lines), ["Title"]);
        assert!(
            lines[0].spans[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    #[test]
    fn lists_get_bullets_and_numbers() {
        let lines = render("- one\n- two\n\n1. first\n2. second", 40);
        assert_eq!(
            text(&lines),
            ["• one", "• two", "", "1. first", "2. second"]
        );
    }

    #[test]
    fn code_blocks_keep_their_lines() {
        let lines = render("```\nfn main() {}\n  x\n```", 40);
        assert_eq!(text(&lines), ["  │ fn main() {}", "  │   x"]);
    }

    #[test]
    fn emphasis_applies_styles_without_markers() {
        let lines = render("one **bold** y *italic*", 40);
        assert_eq!(text(&lines), ["one bold y italic"]);
        let bold = lines[0]
            .spans
            .iter()
            .find(|s| s.content == "bold")
            .expect("bold span");
        assert!(bold.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn inline_code_is_yellow() {
        let lines = render("use `ls -la`", 40);
        let code = lines[0]
            .spans
            .iter()
            .find(|s| s.content.contains("ls"))
            .expect("code span");
        assert_eq!(code.style.fg, Some(Color::Yellow));
    }

    #[test]
    fn partial_markdown_while_streaming_does_not_panic() {
        let lines = render("text **unclosed\n```\npartial code", 30);
        assert!(!lines.is_empty());
    }

    #[test]
    fn rules_quotes_and_task_lists() {
        let out = text(&render("---\n\n> quoted\n\n- [x] done\n- [ ] todo", 40));
        assert!(out.contains(&"─".repeat(40)), "{out:?}");
        assert!(out.contains(&"│ quoted".to_string()), "{out:?}");
        assert!(out.contains(&"• [x] done".to_string()), "{out:?}");
        assert!(out.contains(&"• [ ] todo".to_string()), "{out:?}");
    }

    #[test]
    fn nested_lists_are_indented() {
        let out = text(&render("- a\n  - b", 40));
        assert!(out.contains(&"• a".to_string()), "{out:?}");
        assert!(out.contains(&"  • b".to_string()), "{out:?}");
    }

    #[test]
    fn tables_put_each_row_on_its_own_line() {
        let out = text(&render("| a | b |\n|---|---|\n| 1 | 2 |", 40));
        assert!(out.iter().any(|line| line.contains("a │ b")), "{out:?}");
        assert!(out.iter().any(|line| line.contains("1 │ 2")), "{out:?}");
    }

    #[test]
    fn links_images_and_strikethrough_keep_their_text() {
        let out = text(&render(
            "[site](https://example.org) ~~old~~ ![logo](x.png)\nnext",
            60,
        ));
        let joined = out.join("\n");
        assert!(joined.contains("site"), "{joined}");
        assert!(joined.contains("old"), "{joined}");
        assert!(joined.contains("logo"), "{joined}");
        assert!(joined.contains("next"), "{joined}");
    }

    #[test]
    fn html_is_shown_as_written() {
        let out = text(&render("<b>hi</b>", 40));
        assert!(out.iter().any(|line| line.contains("<b>hi</b>")), "{out:?}");
    }

    #[test]
    fn a_tiny_width_still_renders() {
        assert!(!render("a long sentence that must wrap", 0).is_empty());
    }
}
