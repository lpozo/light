use super::*;

pub(super) fn push_user(lines: &mut Vec<Line<'static>>, text: &str, width: usize) {
    for row in wrap(text, width.max(10)) {
        lines.push(Line::from(Span::styled(row, Style::new().cyan().bold())));
    }
}

pub(super) fn push_assistant(lines: &mut Vec<Line<'static>>, text: &str, width: usize) {
    lines.extend(markdown::render(text, width));
}

pub(super) fn push_text(
    lines: &mut Vec<Line<'static>>,
    prefix: &str,
    text: &str,
    width: usize,
    style: Style,
) {
    let indent = " ".repeat(prefix.chars().count());
    let body_width = width.saturating_sub(indent.chars().count()).max(10);
    for (index, row) in wrap(text, body_width).into_iter().enumerate() {
        let lead = if index == 0 {
            prefix.to_string()
        } else {
            indent.clone()
        };
        lines.push(Line::from(vec![Span::styled(lead, style), Span::raw(row)]));
    }
}

impl App {
    pub(super) fn is_done(&self, index: usize) -> bool {
        match self.entries[index].kind {
            Kind::Streaming => false,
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
        let lines = self.entry_lines(&self.entries[self.flushed..end], width);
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
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    pub(super) fn render_transcript(&self, frame: &mut Frame, area: Rect) {
        let width = area.width as usize;
        let lines = self.transcript_lines(width);
        let visible = area.height as usize;
        let max_scroll = lines.len().saturating_sub(visible);
        self.view.set(View {
            width,
            height: visible,
            max_scroll,
        });
        let end = lines.len() - self.scroll.min(max_scroll);
        let start = end.saturating_sub(visible);
        frame.render_widget(Paragraph::new(lines[start..end].to_vec()), area);
    }

    pub(super) fn transcript_lines(&self, width: usize) -> Vec<Line<'static>> {
        self.entry_lines(&self.entries[self.flushed..], width)
    }

    pub(super) fn entry_lines(&self, entries: &[Entry], width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        for entry in entries {
            if matches!(entry.kind, Kind::User | Kind::Assistant | Kind::Streaming)
                && !lines.is_empty()
            {
                lines.push(Line::default());
            }
            match &entry.kind {
                Kind::User => push_user(&mut lines, &entry.text, width),
                Kind::Assistant => push_assistant(&mut lines, &entry.text, width),
                Kind::Streaming => {
                    push_assistant(&mut lines, &format!("{}▌", entry.text), width);
                }
                Kind::Error => push_text(
                    &mut lines,
                    "Error: ",
                    &entry.text,
                    width,
                    Style::new().red(),
                ),
                Kind::Info => push_text(&mut lines, "· ", &entry.text, width, Style::new().dim()),
                Kind::Tool { output } => {
                    push_text(
                        &mut lines,
                        "▸ ",
                        &entry.text,
                        width,
                        Style::new().yellow().bold(),
                    );
                    if let Some(output) = output {
                        let rows: Vec<&str> = output.lines().collect();
                        let shown = if self.expand {
                            rows.len()
                        } else {
                            rows.len().min(PREVIEW_LINES)
                        };
                        for row in &rows[..shown] {
                            push_text(&mut lines, "  ", row, width, Style::new().dim());
                        }
                        if shown < rows.len() {
                            push_text(
                                &mut lines,
                                "  ",
                                &format!("… +{} líneas (Ctrl+O expande)", rows.len() - shown),
                                width,
                                Style::new().dim().italic(),
                            );
                        }
                    }
                }
            }
            lines.push(Line::default());
        }
        lines
    }
}
