use super::*;

pub(super) fn render_provider_form(frame: &mut Frame, area: Rect, form: &ProviderForm, path: &str) {
    let mut lines = Vec::new();
    for (index, label) in FIELDS.iter().enumerate() {
        let focused = index == form.focus;
        let mut value = form.value(index).to_string();
        if focused {
            value.push('▏');
        }
        let label_style = if focused {
            Style::new().bold()
        } else {
            Style::new()
        };
        let mut spans = vec![
            Span::styled(format!(" {label:<22}"), label_style),
            Span::raw(value),
        ];
        if index == KEY_FIELD
            && let Some(set) = form.key_state()
        {
            let status = if set {
                "✓ definida en el entorno"
            } else {
                "no definida en el entorno"
            };
            spans.push(Span::styled(format!("  {status}"), Style::new().dim()));
        }
        lines.push(Line::from(spans));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        format!(" {}", HINTS[form.focus]),
        Style::new().dim(),
    )));
    if let Some(error) = &form.error {
        lines.push(Line::from(Span::styled(
            format!(" {error}"),
            Style::new().red(),
        )));
    }
    lines.push(Line::from(Span::styled(
        format!(" Se guarda en {path}"),
        Style::new().dim(),
    )));

    let popup = centered(area, 90, lines.len() as u16 + 2);
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .title(" nuevo proveedor ")
        .title_bottom(" ↑↓ campo · Enter siguiente o guardar · Esc cancelar ")
        .cyan();
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

impl App {
    pub(super) fn open_provider_form(&self) -> ProviderForm {
        let existing =
            providers::load_providers(Path::new(&self.info.providers_path)).unwrap_or_default();
        ProviderForm::new(existing)
    }

    pub(super) fn on_form_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.provider_form = None;
            return;
        }
        let Some(form) = self.provider_form.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Enter if form.is_last() => match form.config() {
                Ok(config) => {
                    self.provider_form = None;
                    self.send(Action::AddProvider(config));
                }
                Err(err) => form.error = Some(err),
            },
            KeyCode::Enter | KeyCode::Tab | KeyCode::Down => form.next(),
            KeyCode::Up | KeyCode::BackTab => form.previous(),
            KeyCode::Backspace => form.backspace(),
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => form.type_char(c),
            _ => {}
        }
    }
}
