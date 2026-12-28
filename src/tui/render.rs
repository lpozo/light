use super::*;

pub(super) fn render_approval(frame: &mut Frame, area: Rect, label: &str) {
    let popup = centered(area, 70, 9);
    frame.render_widget(Clear, popup);
    let text = vec![
        Line::from("El asistente quiere ejecutar:"),
        Line::from(Span::styled(label.to_string(), Style::new().bold())),
        Line::default(),
        Line::from("[y] sí    [n] no / Esc"),
    ];
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" Aprobación ").yellow()),
        popup,
    );
}

pub(super) fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

impl App {
    pub(super) fn render(&self, frame: &mut Frame) {
        let area = frame.area();
        self.viewport_top.set(area.y);
        let composer_width = (area.width as usize).saturating_sub(2);
        let (rows, cursor_row, cursor_col) =
            layout_composer(&self.composer, self.cursor, composer_width);
        let composer_height = rows.len().clamp(1, MAX_COMPOSER_ROWS) as u16 + 2;

        let [transcript, composer, status, hints] = Layout::vertical([
            Constraint::Min(3),
            Constraint::Length(composer_height),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);

        self.render_transcript(frame, transcript);
        self.render_composer(frame, composer, &rows, cursor_row, cursor_col);
        let suggestions = self.suggestions();
        if !suggestions.is_empty() {
            let selected = self.suggest.min(suggestions.len() - 1);
            render_suggestions(frame, composer, &suggestions, selected);
        }
        self.render_status(frame, status);
        let up = self.scroll.min(self.view.get().max_scroll);
        let hint_line = if self.search.is_some() {
            Paragraph::new(self.search_hint()).style(Style::new().cyan().bold())
        } else if up > 0 {
            Paragraph::new(format!(" ↑ {up} líneas arriba")).style(Style::new().yellow().bold())
        } else {
            Paragraph::new("")
        };
        frame.render_widget(hint_line, hints);
        if let Some(picker) = &self.picker {
            render_picker(frame, area, picker);
        }
        if let Some(form) = &self.provider_form {
            render_provider_form(frame, area, form, &self.info.providers_path);
        }
        if let Some(approval) = &self.approval {
            render_approval(frame, area, &approval.label);
        }
    }

    pub(super) fn render_status(&self, frame: &mut Frame, area: Rect) {
        let indicator = if self.busy {
            SPINNER[self.tick % SPINNER.len()]
        } else {
            "●"
        };
        let percent = self.budget.percent();
        let filled = ((percent / 100.0) * 10.0).round().clamp(0.0, 10.0) as usize;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled));
        let text = format!(
            " {indicator} light · {} · {}s · ${:.4} · ctx {bar} {percent:.1}% · MCP {}/{}",
            self.info.model,
            self.budget.elapsed_secs,
            self.budget.spend,
            self.info.mcp_servers,
            self.info.mcp_tools,
        );
        frame.render_widget(
            Paragraph::new(text).style(Style::new().bg(Color::DarkGray).white()),
            area,
        );
    }
}
