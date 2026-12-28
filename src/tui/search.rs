use super::*;

#[derive(Default)]
pub(super) struct Search {
    pub(super) query: String,
    pub(super) matches: Vec<usize>,
    pub(super) current: usize,
}

impl App {
    pub(super) fn on_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.search = None,
            KeyCode::Enter | KeyCode::Up => self.step_search(-1),
            KeyCode::Down => self.step_search(1),
            KeyCode::Backspace => {
                if let Some(search) = self.search.as_mut() {
                    search.query.pop();
                }
                self.update_search();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(search) = self.search.as_mut() {
                    search.query.push(c);
                }
                self.update_search();
            }
            _ => {}
        }
    }

    pub(super) fn update_search(&mut self) {
        let Some(query) = self
            .search
            .as_ref()
            .map(|search| search.query.to_lowercase())
        else {
            return;
        };
        let matches: Vec<usize> = if query.is_empty() {
            Vec::new()
        } else {
            self.plain_lines()
                .iter()
                .enumerate()
                .filter(|(_, line)| line.to_lowercase().contains(&query))
                .map(|(index, _)| index)
                .collect()
        };
        if let Some(search) = self.search.as_mut() {
            search.current = matches.len().saturating_sub(1);
            search.matches = matches;
        }
        self.jump_to_match();
    }

    pub(super) fn step_search(&mut self, delta: isize) {
        if let Some(search) = self.search.as_mut()
            && !search.matches.is_empty()
        {
            let last = search.matches.len() as isize - 1;
            search.current = (search.current as isize + delta).clamp(0, last) as usize;
        }
        self.jump_to_match();
    }

    pub(super) fn jump_to_match(&mut self) {
        let Some(line) = self
            .search
            .as_ref()
            .and_then(|search| search.matches.get(search.current).copied())
        else {
            return;
        };
        let total = self.line_count();
        let height = self.view.get().height;
        if total <= height {
            return;
        }
        let start = line.saturating_sub(height / 2).min(total - height);
        self.scroll = total - height - start;
    }

    pub(super) fn search_hint(&self) -> String {
        let Some(search) = &self.search else {
            return String::new();
        };
        let position = if search.query.is_empty() {
            "escribe para buscar".to_string()
        } else if search.matches.is_empty() {
            "sin coincidencias".to_string()
        } else {
            format!("{}/{}", search.current + 1, search.matches.len())
        };
        format!(" Buscar: {}▏ · {position}", search.query)
    }
}
