use crate::agent::Agent;
use crate::budget::Budget;
use crate::commands::{self, Command};
use crate::markdown;
use crate::models::{Catalog, Choice};
use crate::provider_form::{FIELDS, HINTS, KEY_FIELD, ProviderForm};
use crate::providers::{self, ProviderConfig};
use crate::skills::{self, Expanded, Scope, Skill};
use crate::ui::{ChannelUi, Outcome, UiMsg};
use ratatui::backend::Backend;
use ratatui::crossterm::cursor::MoveTo;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal::{ClearType, disable_raw_mode};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget, Wrap};
use ratatui::{DefaultTerminal, Frame, TerminalOptions, Viewport};
use std::cell::Cell;
use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

const PREVIEW_LINES: usize = 5;
const MAX_COMPOSER_ROWS: usize = 6;
const VIEWPORT_HEIGHT: u16 = 14;
const FLUSH_ROWS: usize = 256;
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const HELP: &str = "Atajos:
  Enter enviar · Alt+Enter o Ctrl+J nueva línea
  ↑/↓ historial (con una sola línea) · la rueda o el scroll del terminal recorren el historial
  Esc cancela el turno en curso · Ctrl+O expandir o contraer salidas
  Ctrl+L limpiar pantalla · Ctrl+C salir
Comandos:
  /new              conversación nueva: sesión nueva, presupuesto a cero
  /compact          resume la conversación para liberar contexto
  /model [proveedor] [modelo]  lista los modelos o cambia de modelo
  /provider         añade un proveedor (se guarda en providers.json)
  /clear            borra la pantalla y el contexto del modelo
  /skills           lista los skills y si el modelo los usa
  /skills on [global|local|all]  activa skills para el modelo (por defecto, todos)
  /skills off       desactiva los skills para el modelo
  /skill <nombre>   usa un skill, con una tarea opcional
  /help             muestra esta ayuda
  /exit             sale";

pub struct Info {
    pub model: String,
    pub session_dir: String,
    pub mcp_servers: usize,
    pub mcp_tools: usize,
    pub warnings: Vec<String>,
    pub skills: Vec<Skill>,
    pub skills_scope: Scope,
    pub has_providers: bool,
    pub providers_path: String,
}

enum Request {
    ModelCatalog,
    SelectModel { provider: String, model: String },
    Turn(String),
    Clear,
    New,
    Compact,
    Model(String),
    SetSkills(Scope),
    AddProvider(ProviderConfig),
}

enum Kind {
    User,
    Assistant,
    Streaming,
    Tool { output: Option<String> },
    Info,
    Error,
}

struct Entry {
    kind: Kind,
    text: String,
}

struct Approval {
    label: String,
    reply: Sender<bool>,
}

const PICKER_PAGE: isize = 10;

struct Picker {
    choices: Vec<Choice>,
    active: Choice,
    filter: String,
    cursor: usize,
    offset: Cell<usize>,
}

impl Picker {
    fn new(catalog: Catalog) -> Self {
        let cursor = catalog
            .choices
            .iter()
            .position(|choice| *choice == catalog.active)
            .unwrap_or(0);
        Self {
            choices: catalog.choices,
            active: catalog.active,
            filter: String::new(),
            cursor,
            offset: Cell::new(0),
        }
    }

    fn visible(&self) -> Vec<&Choice> {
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

    fn selected(&self) -> Option<Choice> {
        self.visible()
            .get(self.cursor)
            .map(|choice| (*choice).clone())
    }

    fn move_by(&mut self, delta: isize) {
        let last = self.visible().len().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + delta).clamp(0, last) as usize;
    }

    fn type_char(&mut self, c: char) {
        self.filter.push(c);
        self.cursor = 0;
    }

    fn backspace(&mut self) {
        self.filter.pop();
        self.cursor = 0;
    }
}

pub struct App {
    entries: Vec<Entry>,
    composer: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    history_pos: Option<usize>,
    busy: bool,
    cancelling: bool,
    cancel: Arc<AtomicBool>,
    skills_scope: Scope,
    tick: usize,
    flushed: usize,
    wipe: bool,
    viewport_top: u16,
    expand: bool,
    approval: Option<Approval>,
    picker: Option<Picker>,
    provider_form: Option<ProviderForm>,
    budget: Budget,
    info: Info,
    requests: Sender<Request>,
    events: Receiver<UiMsg>,
    should_quit: bool,
}

pub fn run(agent: Agent, info: Info) -> io::Result<()> {
    let (requests_tx, requests_rx) = mpsc::channel();
    let (events_tx, events_rx) = mpsc::channel();
    let budget = agent.budget();
    let cancel = agent.cancel_flag();
    spawn_worker(agent, requests_rx, events_tx);

    let mut app = App::new(info, requests_tx, events_rx, cancel);
    app.budget = budget;
    ratatui::crossterm::execute!(
        io::stdout(),
        ratatui::crossterm::terminal::Clear(ClearType::All),
        MoveTo(0, 0)
    )?;
    let mut terminal = ratatui::init_with_options(TerminalOptions {
        viewport: Viewport::Inline(VIEWPORT_HEIGHT),
    });
    let result = app.run(&mut terminal);
    let _ = disable_raw_mode();
    let _ = terminal.clear();
    let _ = terminal.set_cursor_position(Position::new(0, app.viewport_top));
    let _ = terminal.show_cursor();
    result
}

fn outcome_of(result: Result<String, Box<dyn Error>>) -> Outcome {
    match result {
        Ok(text) => Outcome::Text(text),
        Err(err) if err.is::<crate::agent::Cancelled>() => Outcome::Cancelled,
        Err(err) => Outcome::Failed(err.to_string()),
    }
}

fn spawn_worker(mut agent: Agent, requests: Receiver<Request>, events: Sender<UiMsg>) {
    thread::spawn(move || {
        for request in requests {
            match request {
                Request::Clear => agent.clear(),
                Request::SetSkills(on) => agent.set_skills(on),
                Request::ModelCatalog => {
                    let message = if agent.has_providers() {
                        UiMsg::Catalog(agent.catalog())
                    } else {
                        UiMsg::Info(providers::NO_PROVIDERS.to_string())
                    };
                    if events.send(message).is_err() {
                        break;
                    }
                }
                Request::AddProvider(config) => {
                    let message = match agent.add_provider(config) {
                        Ok(text) => UiMsg::Info(text),
                        Err(err) => UiMsg::Done {
                            outcome: Outcome::Failed(err),
                            budget: agent.budget(),
                        },
                    };
                    if events.send(message).is_err() {
                        break;
                    }
                    if events
                        .send(UiMsg::Model(agent.model().to_string()))
                        .is_err()
                    {
                        break;
                    }
                }
                Request::SelectModel { provider, model } => {
                    if events
                        .send(UiMsg::Info(agent.select_model(&provider, &model)))
                        .is_err()
                    {
                        break;
                    }
                    if events
                        .send(UiMsg::Model(agent.model().to_string()))
                        .is_err()
                    {
                        break;
                    }
                }
                Request::Model(args) => {
                    if events
                        .send(UiMsg::Info(agent.model_command(&args)))
                        .is_err()
                    {
                        break;
                    }
                    if events
                        .send(UiMsg::Model(agent.model().to_string()))
                        .is_err()
                    {
                        break;
                    }
                }
                Request::New => {
                    let message = match agent.new_conversation() {
                        Ok(session_dir) => UiMsg::Reset {
                            budget: agent.budget(),
                            session_dir,
                        },
                        Err(err) => UiMsg::Done {
                            outcome: Outcome::Failed(format!("No se pudo crear la sesión: {err}")),
                            budget: agent.budget(),
                        },
                    };
                    if events.send(message).is_err() {
                        break;
                    }
                }
                Request::Turn(input) => {
                    let mut ui = ChannelUi(events.clone());
                    let result = agent.turn(&input, &mut ui);
                    let done = UiMsg::Done {
                        outcome: outcome_of(result),
                        budget: agent.budget(),
                    };
                    if events.send(done).is_err() {
                        break;
                    }
                }
                Request::Compact => {
                    let mut ui = ChannelUi(events.clone());
                    let result = agent.compact(&mut ui);
                    let done = UiMsg::Done {
                        outcome: outcome_of(result),
                        budget: agent.budget(),
                    };
                    if events.send(done).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

impl App {
    fn new(
        info: Info,
        requests: Sender<Request>,
        events: Receiver<UiMsg>,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        let mut app = Self {
            entries: Vec::new(),
            composer: Vec::new(),
            cursor: 0,
            history: Vec::new(),
            history_pos: None,
            busy: false,
            cancelling: false,
            cancel,
            skills_scope: info.skills_scope,
            tick: 0,
            flushed: 0,
            wipe: false,
            viewport_top: 0,
            expand: false,
            approval: None,
            picker: None,
            provider_form: None,
            budget: Budget {
                limit_tokens: 200_000,
                ..Budget::default()
            },
            info,
            requests,
            events,
            should_quit: false,
        };
        let warnings = app.info.warnings.clone();
        for warning in warnings {
            app.push(Kind::Error, format!("MCP: no se pudo conectar a {warning}"));
        }
        if !app.info.has_providers {
            app.push(
                Kind::Info,
                format!(
                    "No hay proveedores configurados. Añade uno; se guarda en {}.",
                    app.info.providers_path
                ),
            );
            app.provider_form = Some(ProviderForm::default());
        }
        app
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        while !self.should_quit {
            self.drain_events();
            self.tick = self.tick.wrapping_add(1);
            if self.wipe {
                self.wipe = false;
                terminal.backend_mut().clear()?;
                terminal.clear()?;
            }
            self.flush(terminal)?;
            let completed = terminal.draw(|frame| self.render(frame))?;
            self.viewport_top = completed.area.y;
            if event::poll(Duration::from_millis(100))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                self.on_key(key);
            }
        }
        Ok(())
    }

    fn drain_events(&mut self) {
        while let Ok(msg) = self.events.try_recv() {
            match msg {
                UiMsg::TextDelta(delta) => match self.entries.last_mut() {
                    Some(Entry {
                        kind: Kind::Streaming,
                        text,
                    }) => text.push_str(&delta),
                    _ => self.push(Kind::Streaming, delta),
                },
                UiMsg::ToolCall(label) => {
                    self.finish_streaming();
                    self.push(Kind::Tool { output: None }, label);
                }
                UiMsg::ToolOutput(output) => {
                    if let Some(Entry {
                        kind: Kind::Tool { output: slot },
                        ..
                    }) = self.entries.last_mut()
                    {
                        *slot = Some(output);
                    }
                }
                UiMsg::Approval { label, reply } => self.approval = Some(Approval { label, reply }),
                UiMsg::Info(text) => self.push(Kind::Info, text),
                UiMsg::Catalog(catalog) => {
                    for note in &catalog.notes {
                        self.push(Kind::Error, note.as_str());
                    }
                    if catalog.choices.is_empty() {
                        self.push(Kind::Error, "No hay modelos disponibles.");
                    } else {
                        self.picker = Some(Picker::new(catalog));
                    }
                }
                UiMsg::Model(model) => self.info.model = model,
                UiMsg::Reset {
                    budget,
                    session_dir,
                } => {
                    self.budget = budget;
                    self.push(
                        Kind::Info,
                        format!("Nueva conversación · sesión: {session_dir}"),
                    );
                }
                UiMsg::Done { outcome, budget } => {
                    self.busy = false;
                    self.cancelling = false;
                    self.budget = budget;
                    match outcome {
                        Outcome::Text(text) => match self.entries.last_mut() {
                            Some(Entry {
                                kind: Kind::Streaming,
                                text: streamed,
                            }) => {
                                *streamed = text;
                                self.finish_streaming();
                            }
                            _ => self.push(Kind::Assistant, text),
                        },
                        Outcome::Cancelled => {
                            self.finish_streaming();
                            self.push(Kind::Info, "Turno cancelado.");
                        }
                        Outcome::Failed(err) => {
                            self.finish_streaming();
                            self.push(Kind::Error, err);
                        }
                    }
                }
            }
        }
    }

    fn finish_streaming(&mut self) {
        if let Some(Entry { kind, .. }) = self.entries.last_mut()
            && matches!(kind, Kind::Streaming)
        {
            *kind = Kind::Assistant;
        }
    }

    fn push(&mut self, kind: Kind, text: impl Into<String>) {
        self.entries.push(Entry {
            kind,
            text: text.into(),
        });
    }

    fn clear_screen(&mut self) {
        self.entries.clear();
        self.flushed = 0;
        self.wipe = true;
    }

    fn is_done(&self, index: usize) -> bool {
        match self.entries[index].kind {
            Kind::Streaming => false,
            Kind::Tool { output: None } => index + 1 < self.entries.len(),
            _ => true,
        }
    }

    fn flushable_end(&self) -> usize {
        let mut end = self.flushed;
        while end < self.entries.len() && self.is_done(end) {
            end += 1;
        }
        end
    }

    fn flush(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        let end = self.flushable_end();
        if end == self.flushed {
            return Ok(());
        }
        let width = terminal.size()?.width as usize;
        let lines = self.transcript_lines(&self.entries[self.flushed..end], width);
        self.flushed = end;
        for chunk in lines.chunks(FLUSH_ROWS) {
            terminal.insert_before(chunk.len() as u16, |buf| {
                Paragraph::new(chunk.to_vec()).render(buf.area, buf)
            })?;
        }
        Ok(())
    }

    fn on_key(&mut self, key: KeyEvent) {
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
            KeyCode::Char('l') if ctrl => self.clear_screen(),
            KeyCode::Char(c) if !ctrl => self.insert(c),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.composer.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.composer.len(),
            KeyCode::Up => self.history_prev(),
            KeyCode::Down => self.history_next(),
            _ => {}
        }
    }

    fn on_approval_key(&mut self, key: KeyEvent) {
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

    fn cancel_turn(&mut self) {
        if self.busy && !self.cancelling {
            self.cancelling = true;
            self.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn submit(&mut self) {
        if self.busy {
            return;
        }
        let text = self.composer.iter().collect::<String>().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.set_composer("");
        self.history_pos = None;
        let message = match skills::expand(&text, &self.info.skills, self.skills_scope) {
            Some(Expanded::List(list)) => {
                self.push(Kind::Info, list);
                return;
            }
            Some(Expanded::Enable(scope)) => {
                self.skills_scope = scope;
                let _ = self.requests.send(Request::SetSkills(scope));
                self.push(
                    Kind::Info,
                    format!("Skills para el modelo: {}.", scope.label()),
                );
                return;
            }
            Some(Expanded::Error(err)) => {
                self.push(Kind::Error, err);
                return;
            }
            Some(Expanded::Turn(message)) => message,
            None if text.starts_with('/') => {
                self.command(&text);
                return;
            }
            None => text.clone(),
        };
        self.history.push(text.clone());
        self.push(Kind::User, text);
        self.busy = true;
        self.cancel.store(false, Ordering::SeqCst);
        let _ = self.requests.send(Request::Turn(message));
    }

    fn command(&mut self, text: &str) {
        match commands::parse(text) {
            Some(Command::Exit) => self.should_quit = true,
            Some(Command::Clear) => {
                self.clear_screen();
                let _ = self.requests.send(Request::Clear);
                self.push(Kind::Info, "Conversación borrada.");
            }
            Some(Command::New) => {
                self.clear_screen();
                let _ = self.requests.send(Request::New);
            }
            Some(Command::Compact) => {
                self.busy = true;
                self.cancel.store(false, Ordering::SeqCst);
                self.push(Kind::Info, "Compactando la conversación…");
                let _ = self.requests.send(Request::Compact);
            }
            Some(Command::Provider) => {
                if self.busy {
                    self.push(
                        Kind::Info,
                        "Espera a que termine el turno para añadir un proveedor.",
                    );
                } else {
                    self.provider_form = Some(self.open_provider_form());
                }
            }
            Some(Command::Help) => self.push(Kind::Info, HELP),
            Some(Command::Model(args)) if args.is_empty() => {
                let _ = self.requests.send(Request::ModelCatalog);
            }
            Some(Command::Model(args)) => {
                let _ = self.requests.send(Request::Model(args));
            }
            Some(Command::Unknown(other)) => self.push(
                Kind::Error,
                format!("Comando desconocido: {other}. Prueba /help."),
            ),
            None => {}
        }
    }

    fn set_composer(&mut self, text: &str) {
        self.composer = text.chars().collect();
        self.cursor = self.composer.len();
    }

    fn insert(&mut self, c: char) {
        self.composer.insert(self.cursor, c);
        self.cursor += 1;
        self.history_pos = None;
    }

    fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.composer.remove(self.cursor);
            self.history_pos = None;
        }
    }

    fn delete(&mut self) {
        if self.cursor < self.composer.len() {
            self.composer.remove(self.cursor);
            self.history_pos = None;
        }
    }

    fn is_single_line(&self) -> bool {
        !self.composer.contains(&'\n')
    }

    fn history_prev(&mut self) {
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

    fn history_next(&mut self) {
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

    fn render(&self, frame: &mut Frame) {
        let area = frame.area();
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
        self.render_status(frame, status);
        frame.render_widget(
            Paragraph::new(" Enter enviar · Alt+Enter nueva línea · ↑↓ historial · Esc cancelar · Ctrl+O herramientas · /help · Ctrl+C salir")
                .style(Style::new().dim()),
            hints,
        );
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

    fn open_provider_form(&self) -> ProviderForm {
        let existing =
            providers::load_providers(Path::new(&self.info.providers_path)).unwrap_or_default();
        ProviderForm::new(existing)
    }

    fn on_form_key(&mut self, key: KeyEvent) {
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
                    let _ = self.requests.send(Request::AddProvider(config));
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

    fn on_picker_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Enter => {
                let choice = self.picker.as_ref().and_then(Picker::selected);
                self.picker = None;
                if let Some(choice) = choice {
                    let _ = self.requests.send(Request::SelectModel {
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

    fn render_transcript(&self, frame: &mut Frame, area: Rect) {
        let lines = self.transcript_lines(&self.entries[self.flushed..], area.width as usize);
        let start = lines.len().saturating_sub(area.height as usize);
        frame.render_widget(Paragraph::new(lines[start..].to_vec()), area);
    }

    fn transcript_lines(&self, entries: &[Entry], width: usize) -> Vec<Line<'static>> {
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

    fn render_status(&self, frame: &mut Frame, area: Rect) {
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

    fn render_composer(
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

    #[cfg(test)]
    fn composer_text(&self) -> String {
        self.composer.iter().collect()
    }
}

fn render_picker(frame: &mut Frame, area: Rect, picker: &Picker) {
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
        vec![Line::from(Span::styled(
            "  sin coincidencias",
            Style::new().dim(),
        ))]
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
        " modelos ".to_string()
    } else {
        format!(" modelos · filtro: {} ", picker.filter)
    };
    let block = Block::bordered()
        .title(title)
        .title_bottom(" ↑↓ mover · escribe para filtrar · Enter elegir · Esc cerrar ")
        .cyan();
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

fn render_provider_form(frame: &mut Frame, area: Rect, form: &ProviderForm, path: &str) {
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

fn render_approval(frame: &mut Frame, area: Rect, label: &str) {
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

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn push_user(lines: &mut Vec<Line<'static>>, text: &str, width: usize) {
    for row in wrap(text, width.max(10)) {
        lines.push(Line::from(Span::styled(row, Style::new().cyan().bold())));
    }
}

fn push_assistant(lines: &mut Vec<Line<'static>>, text: &str, width: usize) {
    lines.extend(markdown::render(text, width));
}

fn push_text(lines: &mut Vec<Line<'static>>, prefix: &str, text: &str, width: usize, style: Style) {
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

fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        let mut row_len = 0;
        for token in tokens(line) {
            let len = token.chars().count();
            if row_len > 0 && row_len + len > width {
                rows.push(row.trim_end().to_string());
                row.clear();
                row_len = 0;
                if token.starts_with(' ') {
                    continue;
                }
            }
            for c in token.chars() {
                if row_len == width {
                    rows.push(std::mem::take(&mut row));
                    row_len = 0;
                }
                row.push(c);
                row_len += 1;
            }
        }
        rows.push(row.trim_end().to_string());
    }
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows
}

fn tokens(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut in_spaces = None;
    for (index, c) in line.char_indices() {
        let spaces = c == ' ';
        if in_spaces.is_some_and(|previous| previous != spaces) {
            tokens.push(&line[start..index]);
            start = index;
        }
        in_spaces = Some(spaces);
    }
    if start < line.len() {
        tokens.push(&line[start..]);
    }
    tokens
}

fn layout_composer(text: &[char], cursor: usize, width: usize) -> (Vec<String>, usize, usize) {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    let mut col = 0;
    let mut position = (0, 0);
    for (index, &c) in text.iter().enumerate() {
        if c == '\n' {
            if index == cursor {
                position = (rows.len() - 1, col);
            }
            rows.push(String::new());
            col = 0;
            continue;
        }
        if col == width {
            rows.push(String::new());
            col = 0;
        }
        if index == cursor {
            position = (rows.len() - 1, col);
        }
        rows.last_mut().expect("at least one row").push(c);
        col += 1;
    }
    if cursor == text.len() {
        if col == width {
            rows.push(String::new());
            col = 0;
        }
        position = (rows.len() - 1, col);
    }
    (rows, position.0, position.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;

    #[test]
    fn picker_moves_filters_and_selects() {
        let choice = |provider: &str, model: &str| Choice {
            provider: provider.to_string(),
            model: model.to_string(),
        };
        let catalog = Catalog {
            choices: vec![
                choice("ollama", "qwen3.5:latest"),
                choice("openrouter", "anthropic/haiku"),
                choice("openrouter", "anthropic/sonnet"),
            ],
            notes: Vec::new(),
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

    #[test]
    fn wrap_breaks_between_words() {
        assert_eq!(wrap("uno dos tres", 7), ["uno dos", "tres"]);
        assert_eq!(wrap("uno dos", 4), ["uno", "dos"]);
    }

    #[test]
    fn wrap_splits_words_longer_than_the_row() {
        assert_eq!(wrap("abcdefghijkl", 5), ["abcde", "fghij", "kl"]);
    }

    #[test]
    fn wrap_keeps_inner_and_leading_spaces() {
        assert_eq!(wrap("  x  y", 10), ["  x  y"]);
        assert_eq!(wrap("", 5), [""]);
    }

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn app() -> (App, Receiver<Request>, Sender<UiMsg>) {
        app_with(true)
    }

    fn app_with(has_providers: bool) -> (App, Receiver<Request>, Sender<UiMsg>) {
        let (requests_tx, requests_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        let info = Info {
            model: "test".to_string(),
            session_dir: "/tmp/test".to_string(),
            mcp_servers: 0,
            mcp_tools: 0,
            warnings: Vec::new(),
            skills: Vec::new(),
            skills_scope: Scope::Off,
            has_providers,
            providers_path: "/no/existe/providers.json".to_string(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        (
            App::new(info, requests_tx, events_rx, cancel),
            requests_rx,
            events_tx,
        )
    }

    fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        app.on_key(KeyEvent::new(code, modifiers));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    #[test]
    fn enter_sends_the_message_and_ctrl_j_adds_a_newline() {
        let (mut app, requests, _events) = app();
        type_text(&mut app, "hola");
        press(&mut app, KeyCode::Char('j'), KeyModifiers::CONTROL);
        type_text(&mut app, "mundo");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        match requests.try_recv() {
            Ok(Request::Turn(text)) => assert_eq!(text, "hola\nmundo"),
            _ => panic!("expected a turn request"),
        }
        assert!(app.busy);
        assert_eq!(app.composer_text(), "");
    }

    #[test]
    fn slash_commands_do_not_reach_the_agent() {
        let (mut app, requests, _events) = app();
        type_text(&mut app, "/exit");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.should_quit);
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn history_recalls_previous_messages() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "uno");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        app.busy = false;
        type_text(&mut app, "dos");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        app.busy = false;
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.composer_text(), "dos");
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.composer_text(), "uno");
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.composer_text(), "dos");
    }

    #[test]
    fn approval_answers_with_y_or_n() {
        let (mut app, _requests, events) = app();
        let (reply, answer) = mpsc::channel();
        events
            .send(UiMsg::Approval {
                label: "rm -rf x".to_string(),
                reply,
            })
            .unwrap();
        app.drain_events();
        assert!(app.approval.is_some());
        press(&mut app, KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(answer.try_recv(), Ok(false));
        assert!(app.approval.is_none());
    }

    #[test]
    fn provider_form_opens_from_the_command_and_closes_with_esc() {
        let (mut app, requests, _events) = app();
        type_text(&mut app, "/provider");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.provider_form.is_some());
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.provider_form.is_none());
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn provider_form_sends_the_provider_when_the_last_field_is_confirmed() {
        let (mut app, requests, _events) = app();
        type_text(&mut app, "/provider");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        type_text(&mut app, "ollama");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        type_text(&mut app, "http://localhost:11434/v1");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        type_text(&mut app, "qwen3.5:latest");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.provider_form.is_none());
        match requests.try_recv() {
            Ok(Request::AddProvider(config)) => {
                assert_eq!(config.name, "ollama");
                assert_eq!(config.model, "qwen3.5:latest");
                assert_eq!(config.api_key_env, None);
            }
            _ => panic!("se esperaba AddProvider"),
        }
    }

    #[test]
    fn invalid_provider_keeps_the_form_open_with_the_reason() {
        let (mut app, requests, _events) = app();
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        type_text(&mut app, "/provider");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        type_text(&mut app, "ollama");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        let form = app
            .provider_form
            .as_ref()
            .expect("el formulario sigue abierto");
        assert_eq!(
            form.error.as_deref(),
            Some("La URL base debe empezar por http:// o https://.")
        );
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn provider_form_loads_the_stored_provider_when_its_name_is_left() {
        let (mut app, _requests, _events) = app();
        let dir = env::temp_dir().join(format!("light-tui-provider-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("providers.json");
        fs::write(
            &path,
            r#"{"providers":{"Ollama":{"base_url":"http://localhost:11434/v1","model":"qwen3.5:latest"}}}"#,
        )
        .unwrap();
        app.info.providers_path = path.display().to_string();
        type_text(&mut app, "/provider");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        type_text(&mut app, "ollama");
        press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
        let form = app
            .provider_form
            .as_ref()
            .expect("el formulario está abierto");
        assert_eq!(form.value(1), "http://localhost:11434/v1");
        assert_eq!(form.value(2), "qwen3.5:latest");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_providers_the_form_opens_at_start() {
        let (app, _requests, _events) = app_with(false);
        assert!(app.provider_form.is_some());
    }

    #[test]
    fn provider_form_is_drawn_with_its_fields_and_key_hint() {
        let (app, _requests, _events) = app_with(false);
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("nuevo proveedor"));
        assert!(screen.contains("Variable de la clave"));
        assert!(screen.contains("Esc cancelar"));
    }

    #[test]
    fn tool_output_collapses_until_expanded() {
        let (mut app, _requests, events) = app();
        events
            .send(UiMsg::ToolCall("$ seq 20".to_string()))
            .unwrap();
        let output: String = (1..=20).map(|n| format!("{n}\n")).collect();
        events.send(UiMsg::ToolOutput(output)).unwrap();
        app.drain_events();
        let collapsed = app.transcript_lines(&app.entries, 80).len();
        press(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
        let expanded = app.transcript_lines(&app.entries, 80).len();
        assert!(expanded > collapsed);
    }

    #[test]
    fn only_finished_entries_are_flushed_to_the_scrollback() {
        let (mut app, _requests, _events) = app();
        app.push(Kind::User, "hola");
        app.push(Kind::Assistant, "respuesta");
        app.push(Kind::Streaming, "parcial");
        assert_eq!(app.flushable_end(), 2);
        app.finish_streaming();
        assert_eq!(app.flushable_end(), 3);
        app.push(Kind::Tool { output: None }, "$ ls");
        assert_eq!(app.flushable_end(), 3);
        app.push(Kind::Info, "siguiente");
        assert_eq!(app.flushable_end(), 5);
    }

    #[test]
    fn clearing_the_screen_forgets_the_flushed_entries() {
        let (mut app, _requests, _events) = app();
        app.push(Kind::Info, "algo");
        app.flushed = app.entries.len();
        app.clear_screen();
        assert!(app.entries.is_empty());
        assert_eq!(app.flushed, 0);
        assert!(app.wipe);
    }

    #[test]
    fn composer_layout_tracks_the_cursor_across_wrapped_rows() {
        let text: Vec<char> = "abcdef".chars().collect();
        let (rows, row, col) = layout_composer(&text, 4, 3);
        assert_eq!(rows, ["abc", "def"]);
        assert_eq!((row, col), (1, 1));
    }

    #[test]
    fn renders_status_bar_and_hints() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "hola");
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("light · test"));
        assert!(screen.contains("Enter enviar"));
        assert!(screen.contains("hola"));
    }
}
