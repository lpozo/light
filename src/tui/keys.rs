use super::*;

impl App {
    pub(super) fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        if self.approval.is_some() {
            self.on_approval_key(key);
            return;
        }
        if self.provider_form.is_some() {
            self.on_form_key(key);
            return;
        }
        if self.picker.is_some() {
            self.on_picker_key(key);
            return;
        }
        if self.search.is_some() {
            self.on_search_key(key);
            return;
        }
        let suggestions = self.suggestions();
        if !suggestions.is_empty() && self.on_suggest_key(key, &suggestions) {
            return;
        }
        match key.code {
            KeyCode::Enter
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) =>
            {
                self.insert('\n')
            }
            KeyCode::Enter => self.submit(),
            KeyCode::Esc => self.cancel_turn(),
            KeyCode::Char('j') if ctrl => self.insert('\n'),
            KeyCode::Char('o') if ctrl => self.expand = !self.expand,
            KeyCode::Char('t') if ctrl => self.thinking = !self.thinking,
            KeyCode::Char('f') if ctrl && !self.inline => self.search = Some(Search::default()),
            KeyCode::Char('l') if ctrl => self.clear_screen(),
            KeyCode::Char(c) if !ctrl => self.insert(c),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.composer.len()),
            KeyCode::Home if ctrl && !self.inline => self.scroll = self.view.get().max_scroll,
            KeyCode::End if ctrl && !self.inline => self.scroll = 0,
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.composer.len(),
            KeyCode::Up => self.history_prev(),
            KeyCode::Down => self.history_next(),
            KeyCode::PageUp if !self.inline => self.scroll_up(self.page()),
            KeyCode::PageDown if !self.inline => {
                self.scroll = self.scroll.saturating_sub(self.page())
            }
            _ => {}
        }
    }

    pub(super) fn on_approval_key(&mut self, key: KeyEvent) {
        let answer = match key.code {
            KeyCode::Char('y' | 's') => true,
            KeyCode::Char('n') | KeyCode::Esc => false,
            _ => return,
        };
        if let Some(approval) = self.approval.take() {
            let _ = approval.reply.send(answer);
        }
        if key.code == KeyCode::Esc {
            self.cancel_turn();
        }
    }

    pub(super) fn cancel_turn(&mut self) {
        if self.busy && !self.cancelling {
            self.cancelling = true;
            self.cancel.store(true, Ordering::SeqCst);
        }
    }
}
