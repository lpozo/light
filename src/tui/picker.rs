use super::*;

const PICKER_PAGE: isize = 10;

pub(super) struct Picker {
    pub(super) choices: Vec<Choice>,
    pub(super) active: Choice,
    pub(super) filter: String,
    pub(super) cursor: usize,
    pub(super) offset: Cell<usize>,
}

impl Picker {
    pub(super) fn new(catalog: Catalog) -> Self {
        let choices = catalog.choices();
        let cursor = choices
            .iter()
            .position(|choice| *choice == catalog.active)
            .unwrap_or(0);
        Self {
            choices,
            active: catalog.active,
            filter: String::new(),
            cursor,
            offset: Cell::new(0),
        }
    }

    pub(super) fn visible(&self) -> Vec<&Choice> {
        let needle = self.filter.to_lowercase();
        self.choices
            .iter()
            .filter(|choice| {
                format!("{}/{}", choice.provider, choice.model)
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect()
    }

    pub(super) fn selected(&self) -> Option<Choice> {
        self.visible()
            .get(self.cursor)
            .map(|choice| (*choice).clone())
    }

    pub(super) fn move_by(&mut self, delta: isize) {
        let last = self.visible().len().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + delta).clamp(0, last) as usize;
    }

    pub(super) fn type_char(&mut self, c: char) {
        self.filter.push(c);
        self.cursor = 0;
    }

    pub(super) fn backspace(&mut self) {
        self.filter.pop();
        self.cursor = 0;
    }
}

pub(super) fn render_picker(frame: &mut Frame, area: Rect, picker: &Picker) {
    let visible = picker.visible();
    let width = area.width.saturating_sub(4).min(90);
    let max_rows = area.height.saturating_sub(4).max(1) as usize;
    let rows = visible.len().clamp(1, max_rows);
    let popup = centered(area, width, rows as u16 + 2);
    frame.render_widget(Clear, popup);

    let inner = popup.height.saturating_sub(2) as usize;
    let mut start = picker.offset.get();
    if picker.cursor < start {
        start = picker.cursor;
    }
    if inner > 0 && picker.cursor >= start + inner {
        start = picker.cursor + 1 - inner;
    }
    picker.offset.set(start);

    let lines: Vec<Line> = if visible.is_empty() {
        vec![Line::from(Span::styled("  no matches", Style::new().dim()))]
    } else {
        let name_width = visible
            .iter()
            .map(|choice| choice.provider.chars().count())
            .max()
            .unwrap_or(0);
        visible
            .iter()
            .enumerate()
            .skip(start)
            .take(inner)
            .map(|(index, choice)| {
                let mark = if **choice == picker.active { '*' } else { ' ' };
                let text = format!(" {mark} {:<name_width$}  {}", choice.provider, choice.model);
                if index == picker.cursor {
                    Line::from(Span::styled(text, Style::new().reversed()))
                } else {
                    Line::from(text)
                }
            })
            .collect()
    };

    let title = if picker.filter.is_empty() {
        " models ".to_string()
    } else {
        format!(" models · filter: {} ", picker.filter)
    };
    let block = Block::bordered()
        .title(title)
        .title_bottom(" ↑↓ move · type to filter · Enter select · Esc close ")
        .cyan();
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

impl App {
    pub(super) fn on_picker_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Enter => {
                let choice = self.picker.as_ref().and_then(Picker::selected);
                self.picker = None;
                if let Some(choice) = choice {
                    self.send(Action::SelectModel {
                        provider: choice.provider,
                        model: choice.model,
                    });
                }
            }
            _ => {
                let Some(picker) = self.picker.as_mut() else {
                    return;
                };
                match key.code {
                    KeyCode::Up => picker.move_by(-1),
                    KeyCode::Down => picker.move_by(1),
                    KeyCode::PageUp => picker.move_by(-PICKER_PAGE),
                    KeyCode::PageDown => picker.move_by(PICKER_PAGE),
                    KeyCode::Home => picker.cursor = 0,
                    KeyCode::End => picker.cursor = picker.visible().len().saturating_sub(1),
                    KeyCode::Backspace => picker.backspace(),
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        picker.type_char(c)
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Catalog, ProviderModels};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn two_providers() -> Catalog {
        Catalog {
            providers: vec![
                ProviderModels {
                    name: "ollama".to_string(),
                    models: Ok(vec!["qwen3.5:latest".to_string()]),
                },
                ProviderModels {
                    name: "openrouter".to_string(),
                    models: Ok(vec![
                        "anthropic/haiku".to_string(),
                        "anthropic/sonnet".to_string(),
                    ]),
                },
            ],
            active: Choice {
                provider: "openrouter".to_string(),
                model: "anthropic/haiku".to_string(),
            },
        }
    }

    fn screen(picker: &Picker) -> String {
        let mut terminal = Terminal::new(TestBackend::new(70, 10)).unwrap();
        terminal
            .draw(|frame| render_picker(frame, frame.area(), picker))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn the_picker_starts_on_the_active_model() {
        let picker = Picker::new(two_providers());
        assert_eq!(picker.selected().unwrap().model, "anthropic/haiku");
    }

    #[test]
    fn the_picker_marks_the_active_model_and_says_when_nothing_matches() {
        let mut picker = Picker::new(two_providers());
        let listed = screen(&picker);
        assert!(listed.contains("* openrouter"), "{listed}");
        assert!(listed.contains("anthropic/sonnet"), "{listed}");
        for c in "zzz".chars() {
            picker.type_char(c);
        }
        assert!(screen(&picker).contains("no matches"));
        assert!(picker.selected().is_none());
    }

    #[test]
    fn picker_moves_filters_and_selects() {
        let choice = |provider: &str, model: &str| Choice {
            provider: provider.to_string(),
            model: model.to_string(),
        };
        let catalog = Catalog {
            providers: vec![
                ProviderModels {
                    name: "ollama".to_string(),
                    models: Ok(vec!["qwen3.5:latest".to_string()]),
                },
                ProviderModels {
                    name: "openrouter".to_string(),
                    models: Ok(vec![
                        "anthropic/haiku".to_string(),
                        "anthropic/sonnet".to_string(),
                    ]),
                },
            ],
            active: choice("ollama", "qwen3.5:latest"),
        };
        let mut picker = Picker::new(catalog);
        assert_eq!(picker.selected().unwrap().model, "qwen3.5:latest");
        picker.move_by(5);
        assert_eq!(picker.selected().unwrap().model, "anthropic/sonnet");
        for c in "haiku".chars() {
            picker.type_char(c);
        }
        assert_eq!(picker.visible().len(), 1);
        assert_eq!(picker.selected().unwrap().model, "anthropic/haiku");
    }
}
