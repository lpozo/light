use super::*;

pub(super) fn render_suggestions(
    frame: &mut Frame,
    anchor: Rect,
    items: &[(&str, &str)],
    selected: usize,
) {
    let height = (items.len() as u16 + 2).min(anchor.y);
    let area = Rect::new(
        anchor.x,
        anchor.y.saturating_sub(height),
        anchor.width,
        height,
    );
    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(index, (name, description))| {
            let text = format!(" {name:<12} {description}");
            if index == selected {
                Line::from(Span::styled(text, Style::new().reversed()))
            } else {
                Line::from(text)
            }
        })
        .collect();
    frame.render_widget(Clear, area);
    let block = Block::bordered().title(" comandos ").cyan();
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

impl App {
    pub(super) fn set_composer(&mut self, text: &str) {
        self.composer = text.chars().collect();
        self.cursor = self.composer.len();
        self.composer_edited();
    }

    pub(super) fn composer_edited(&mut self) {
        self.suggest = 0;
        self.suggest_closed = false;
    }

    pub(super) fn composer_text(&self) -> String {
        self.composer.iter().collect()
    }

    pub(super) fn suggestions(&self) -> Vec<(&'static str, &'static str)> {
        if self.suggest_closed || !self.is_single_line() {
            return Vec::new();
        }
        commands::completions(&self.composer_text())
    }

    pub(super) fn on_suggest_key(&mut self, key: KeyEvent, suggestions: &[(&str, &str)]) -> bool {
        let selected = suggestions[self.suggest.min(suggestions.len() - 1)].0;
        let last = suggestions.len() - 1;
        match key.code {
            KeyCode::Up => self.suggest = self.suggest.saturating_sub(1),
            KeyCode::Down => self.suggest = (self.suggest + 1).min(last),
            KeyCode::Tab => self.complete(selected),
            KeyCode::Enter
                if !key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT)
                    && self.composer_text() != selected =>
            {
                self.complete(selected)
            }
            KeyCode::Esc => self.suggest_closed = true,
            _ => return false,
        }
        true
    }

    pub(super) fn complete(&mut self, name: &str) {
        self.set_composer(&format!("{name} "));
    }

    pub(super) fn insert(&mut self, c: char) {
        self.composer.insert(self.cursor, c);
        self.cursor += 1;
        self.history_pos = None;
        self.composer_edited();
    }

    pub(super) fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.composer.remove(self.cursor);
            self.history_pos = None;
            self.composer_edited();
        }
    }

    pub(super) fn delete(&mut self) {
        if self.cursor < self.composer.len() {
            self.composer.remove(self.cursor);
            self.history_pos = None;
            self.composer_edited();
        }
    }

    pub(super) fn is_single_line(&self) -> bool {
        !self.composer.contains(&'\n')
    }

    pub(super) fn history_prev(&mut self) {
        if self.history.is_empty() || !self.is_single_line() {
            return;
        }
        let pos = match self.history_pos {
            None => self.history.len() - 1,
            Some(0) => 0,
            Some(pos) => pos - 1,
        };
        self.history_pos = Some(pos);
        let text = self.history[pos].clone();
        self.set_composer(&text);
    }

    pub(super) fn history_next(&mut self) {
        if !self.is_single_line() {
            return;
        }
        match self.history_pos {
            None => {}
            Some(pos) if pos + 1 < self.history.len() => {
                self.history_pos = Some(pos + 1);
                let text = self.history[pos + 1].clone();
                self.set_composer(&text);
            }
            Some(_) => {
                self.history_pos = None;
                self.set_composer("");
            }
        }
    }

    pub(super) fn render_composer(
        &self,
        frame: &mut Frame,
        area: Rect,
        rows: &[String],
        cursor_row: usize,
        cursor_col: usize,
    ) {
        let title = if self.cancelling {
            Some(" cancelando… ")
        } else if self.busy {
            Some(" esperando respuesta… ")
        } else {
            None
        };
        let visible_rows = area.height.saturating_sub(2) as usize;
        let offset = (cursor_row + 1).saturating_sub(visible_rows);
        let mut block = Block::bordered();
        if let Some(title) = title {
            block = block.title(title);
        }
        frame.render_widget(
            Paragraph::new(rows.join("\n"))
                .block(block)
                .scroll((offset as u16, 0)),
            area,
        );
        let x = area.x + 1 + cursor_col as u16;
        let y = area.y + 1 + cursor_row.saturating_sub(offset) as u16;
        frame.set_cursor_position(Position::new(x, y));
    }
}
