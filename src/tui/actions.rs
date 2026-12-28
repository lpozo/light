use super::*;

impl App {
    pub(super) fn submit(&mut self) {
        if self.busy {
            return;
        }
        let text = self.composer.iter().collect::<String>().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.set_composer("");
        self.history_pos = None;
        match dispatch::route(&text, &self.info.skills, &self.skills_enabled) {
            Input::Notice(reply) => self.show(reply),
            Input::Act(Action::Skills(names)) => {
                self.skills_enabled = names.clone();
                self.send(Action::Skills(names));
            }
            Input::Act(Action::Turn { text, message }) => {
                self.history.push(text.clone());
                self.push(Kind::User, text.clone());
                self.scroll = 0;
                self.busy = true;
                self.cancel.store(false, Ordering::SeqCst);
                self.send(Action::Turn { text, message });
            }
            Input::Act(Action::Command(command)) => self.command(command),
            Input::Act(action) => self.send(action),
        }
    }

    pub(super) fn send(&self, action: Action) {
        let _ = self.requests.send(action);
    }

    pub(super) fn start_work(&mut self, notice: &str, command: Command) {
        self.busy = true;
        self.cancel.store(false, Ordering::SeqCst);
        self.push(Kind::Info, notice);
        self.send(Action::Command(command));
    }

    pub(super) fn command(&mut self, command: Command) {
        match command {
            Command::Exit => self.should_quit = true,
            Command::Clear => {
                self.clear_screen();
                self.send(Action::Command(Command::Clear));
            }
            Command::New => {
                self.clear_screen();
                self.send(Action::Command(Command::New));
            }
            Command::Resume(reference) => {
                if self.busy {
                    self.push(
                        Kind::Info,
                        "Wait for the turn to finish before resuming a conversation.",
                    );
                } else {
                    self.send(Action::Command(Command::Resume(reference)));
                }
            }
            Command::Compact => {
                self.start_work("Summarizing the conversation…", Command::Compact);
            }
            Command::Provider => {
                if self.busy {
                    self.push(
                        Kind::Info,
                        "Wait for the turn to finish before adding a provider.",
                    );
                } else {
                    self.provider_form = Some(self.open_provider_form());
                }
            }
            Command::Help => self.push(
                Kind::Info,
                format!("{SHORTCUTS}\n{}", commands::help_text()),
            ),
            Command::MemorySuggest => {
                if self.busy {
                    self.push(
                        Kind::Info,
                        "Wait for the turn to finish before requesting suggestions.",
                    );
                } else {
                    self.start_work(
                        "Looking for memories in the conversation…",
                        Command::MemorySuggest,
                    );
                }
            }
            other => self.send(Action::Command(other)),
        }
    }
}
