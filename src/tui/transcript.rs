use super::*;

pub(super) struct Row {
    pub(super) line: Line<'static>,
    pub(super) soft: bool,
    pub(super) indent: usize,
}

impl Row {
    fn hard(line: Line<'static>) -> Self {
        Self {
            line,
            soft: false,
            indent: 0,
        }
    }
}

pub(super) fn push_user(rows: &mut Vec<Row>, text: &str, width: usize) {
    for (row, soft) in wrap_rows(text, width.max(10)) {
        rows.push(Row {
            line: Line::from(Span::styled(row, Style::new().cyan().bold())),
            soft,
            indent: 0,
        });
    }
}

pub(super) fn push_banner(rows: &mut Vec<Row>, info: &str) {
    let info: Vec<&str> = info.lines().collect();
    for (index, mark) in banner::MARK.iter().enumerate() {
        let text = info.get(index).copied().unwrap_or("");
        let style = if index == 0 {
            Style::new().bold()
        } else {
            Style::new().dim()
        };
        rows.push(Row::hard(Line::from(vec![
            Span::styled(mark.to_string(), Style::new().yellow()),
            Span::styled(text.to_string(), style),
        ])));
    }
}

pub(super) fn push_thinking(rows: &mut Vec<Row>, text: &str, width: usize, expanded: bool) {
    let style = Style::new().dim().italic();
    let count = text.lines().count();
    let lines = if count == 1 { "línea" } else { "líneas" };
    let (prefix, action) = if expanded {
        ("▾ ", "Ctrl+T oculta")
    } else {
        ("▸ ", "Ctrl+T muestra")
    };
    push_text(
        rows,
        prefix,
        &format!("pensamiento · {count} {lines} · {action}"),
        width,
        style,
    );
    if expanded {
        for line in text.lines() {
            push_text(rows, "  ", line, width, style);
        }
    }
}

pub(super) fn push_assistant(rows: &mut Vec<Row>, text: &str, width: usize) {
    rows.extend(markdown::render(text, width).into_iter().map(Row::hard));
}

pub(super) fn push_text(rows: &mut Vec<Row>, prefix: &str, text: &str, width: usize, style: Style) {
    let indent_width = prefix.chars().count();
    let indent = " ".repeat(indent_width);
    let body_width = width.saturating_sub(indent_width).max(10);
    for (index, (row, soft)) in wrap_rows(text, body_width).into_iter().enumerate() {
        let (lead, indent_of_row) = if index == 0 {
            (prefix.to_string(), 0)
        } else {
            (indent.clone(), indent_width)
        };
        rows.push(Row {
            line: Line::from(vec![Span::styled(lead, style), Span::raw(row)]),
            soft,
            indent: indent_of_row,
        });
    }
}

impl App {
    pub(super) fn is_done(&self, index: usize) -> bool {
        match self.entries[index].kind {
            Kind::Streaming => false,
            Kind::Thinking => index + 1 < self.entries.len(),
            Kind::Tool { output: None } => index + 1 < self.entries.len(),
            _ => true,
        }
    }

    pub(super) fn flushable_end(&self) -> usize {
        let mut end = self.flushed;
        while end < self.entries.len() && self.is_done(end) {
            end += 1;
        }
        end
    }

    pub(super) fn flush(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        let end = self.flushable_end();
        if end == self.flushed {
            return Ok(());
        }
        let width = terminal.size()?.width as usize;
        let lines: Vec<Line<'static>> = self
            .entry_rows(&self.entries[self.flushed..end], width)
            .into_iter()
            .map(|row| row.line)
            .collect();
        self.flushed = end;
        for chunk in lines.chunks(FLUSH_ROWS) {
            terminal.insert_before(chunk.len() as u16, |buf| {
                Paragraph::new(chunk.to_vec()).render(buf.area, buf)
            })?;
        }
        Ok(())
    }

    pub(super) fn line_count(&self) -> usize {
        let width = self.view.get().width;
        if width == 0 {
            return 0;
        }
        self.transcript_lines(width).len()
    }

    pub(super) fn keep_position(&mut self, before: usize) {
        if self.scroll > 0 {
            self.scroll += self.line_count().saturating_sub(before);
        }
    }

    pub(super) fn scroll_up(&mut self, lines: usize) {
        self.scroll = (self.scroll + lines).min(self.view.get().max_scroll);
    }

    pub(super) fn page(&self) -> usize {
        (self.view.get().height / 2).max(1)
    }

    pub(super) fn plain_lines(&self) -> Vec<String> {
        let width = self.view.get().width;
        if width == 0 {
            return Vec::new();
        }
        self.transcript_lines(width)
            .iter()
            .map(|row| {
                row.line
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    pub(super) fn render_transcript(&self, frame: &mut Frame, area: Rect) {
        let width = area.width as usize;
        let rows = self.transcript_lines(width);
        let visible = area.height as usize;
        let max_scroll = rows.len().saturating_sub(visible);
        let end = rows.len() - self.scroll.min(max_scroll);
        let start = end.saturating_sub(visible);
        self.view.set(View {
            x: area.x,
            y: area.y,
            width,
            height: visible,
            max_scroll,
            top: start,
        });
        let lines: Vec<Line<'static>> = rows[start..end]
            .iter()
            .enumerate()
            .map(|(offset, row)| self.highlighted(row.line.clone(), start + offset))
            .collect();
        frame.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn transcript_lines(&self, width: usize) -> Vec<Row> {
        self.entry_rows(&self.entries[self.flushed..], width)
    }

    pub(super) fn entry_rows(&self, entries: &[Entry], width: usize) -> Vec<Row> {
        let mut rows = Vec::new();
        for entry in entries {
            if matches!(
                entry.kind,
                Kind::User | Kind::Assistant | Kind::Streaming | Kind::Thinking
            ) && !rows.is_empty()
            {
                rows.push(Row::hard(Line::default()));
            }
            match &entry.kind {
                Kind::Banner => push_banner(&mut rows, &entry.text),
                Kind::Thinking => push_thinking(&mut rows, &entry.text, width, self.thinking),
                Kind::User => push_user(&mut rows, &entry.text, width),
                Kind::Assistant => push_assistant(&mut rows, &entry.text, width),
                Kind::Streaming => {
                    push_assistant(&mut rows, &format!("{}▌", entry.text), width);
                }
                Kind::Error => {
                    push_text(&mut rows, "Error: ", &entry.text, width, Style::new().red())
                }
                Kind::Info => push_text(&mut rows, "· ", &entry.text, width, Style::new().dim()),
                Kind::Tool { output } => {
                    push_text(
                        &mut rows,
                        "▸ ",
                        &entry.text,
                        width,
                        Style::new().yellow().bold(),
                    );
                    if let Some(output) = output {
                        let output_rows: Vec<&str> = output.lines().collect();
                        let shown = if self.expand {
                            output_rows.len()
                        } else {
                            output_rows.len().min(PREVIEW_LINES)
                        };
                        for row in &output_rows[..shown] {
                            push_text(&mut rows, "  ", row, width, Style::new().dim());
                        }
                        if shown < output_rows.len() {
                            push_text(
                                &mut rows,
                                "  ",
                                &format!(
                                    "… +{} líneas (Ctrl+O expande)",
                                    output_rows.len() - shown
                                ),
                                width,
                                Style::new().dim().italic(),
                            );
                        }
                    }
                }
            }
            rows.push(Row::hard(Line::default()));
        }
        rows
    }
}
