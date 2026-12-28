use crate::agent::Agent;
use crate::budget::Budget;
use crate::commands::{self, Command};
use crate::conversation::Message;
use crate::error::Cancelled;
use crate::markdown;
use crate::models::{Catalog, Choice};
use crate::provider_form::{FIELDS, HINTS, KEY_FIELD, ProviderForm};
use crate::providers::{self, ProviderConfig};
use crate::skills::{self, Expanded, Scope, Skill};
use crate::ui::{ChannelUi, Outcome, UiMsg};
use ratatui::backend::{Backend, ClearType};
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseEventKind,
};
use ratatui::crossterm::terminal::disable_raw_mode;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget, Wrap};
use ratatui::{DefaultTerminal, Frame, TerminalOptions, Viewport};
use std::cell::Cell;
use std::error::Error;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

const PREVIEW_LINES: usize = 5;
const WHEEL_LINES: usize = 3;
const VIEWPORT_HEIGHT: u16 = 14;
const FLUSH_ROWS: usize = 256;
const MAX_COMPOSER_ROWS: usize = 6;
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const HELP: &str = "Atajos:
  Enter                enviar el mensaje
  Alt+Enter o Ctrl+J   nueva línea
  ↑ / ↓                historial (con una sola línea)
  PgUp / PgDn          desplazar media pantalla (fullscreen)
  rueda del ratón      desplazar (fullscreen)
  Ctrl+Home            ir al principio de la transcripción (fullscreen)
  Ctrl+End             volver al final y seguir la salida (fullscreen)
  Ctrl+F               buscar en la transcripción (fullscreen)
  Esc                  cancela el turno en curso
  Ctrl+O               expandir o contraer salidas de herramientas
  Ctrl+L               limpiar la pantalla
  Ctrl+C               salir
Comandos:
  /new              conversación nueva: sesión nueva, presupuesto a cero
  /resume [número]  lista las conversaciones guardadas o retoma una
  /memory [list|add <texto>|del <número>]  recuerdos sobre ti, en cada turno
  /memory suggest                  propone recuerdos desde esta conversación
  /memory accept <números>         guarda las sugerencias que elijas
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
    pub inline: bool,
}

enum Request {
    ModelCatalog,
    SelectModel { provider: String, model: String },
    Turn(String),
    Clear,
    New,
    Resume(String),
    Memory(String),
    MemorySuggest,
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

#[derive(Default)]
struct Search {
    query: String,
    matches: Vec<usize>,
    current: usize,
}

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

#[derive(Clone, Copy, Default)]
struct View {
    width: usize,
    height: usize,
    max_scroll: usize,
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
    scroll: usize,
    view: Cell<View>,
    inline: bool,
    flushed: usize,
    wipe: bool,
    viewport_top: Cell<u16>,
    expand: bool,
    approval: Option<Approval>,
    picker: Option<Picker>,
    search: Option<Search>,
    suggest: usize,
    suggest_closed: bool,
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
    let worker = spawn_worker(agent, requests_rx, events_tx);

    let inline = info.inline;
    let mut app = App::new(info, requests_tx, events_rx, Arc::clone(&cancel));
    app.budget = budget;
    if inline {
        let mut terminal = ratatui::init_with_options(TerminalOptions {
            viewport: Viewport::Inline(VIEWPORT_HEIGHT),
        });
        let result = app.run(&mut terminal);
        let backend = terminal.backend_mut();
        let _ = backend.set_cursor_position(Position::new(0, app.viewport_top.get()));
        let _ = backend.clear_region(ClearType::AfterCursor);
        let _ = io::stdout().flush();
        let _ = disable_raw_mode();
        let _ = terminal.show_cursor();
        finish(app, &cancel, worker);
        return result;
    }
    let mut terminal = ratatui::init();
    let result = ratatui::crossterm::execute!(
        io::stdout(),
        ratatui::crossterm::terminal::Clear(ratatui::crossterm::terminal::ClearType::All),
        EnableMouseCapture
    )
    .and_then(|_| app.run(&mut terminal));
    let _ = ratatui::crossterm::execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    finish(app, &cancel, worker);
    result
}

fn outcome_of(result: Result<String, Box<dyn Error>>) -> Outcome {
    match result {
        Ok(text) => Outcome::Text(text),
        Err(err) if err.is::<Cancelled>() => Outcome::Cancelled,
        Err(err) => Outcome::Failed(err.to_string()),
    }
}

fn spawn_worker(
    mut agent: Agent,
    requests: Receiver<Request>,
    events: Sender<UiMsg>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for request in requests {
            match request {
                Request::Clear => {
                    if let Err(err) = agent.clear() {
                        let text = format!("No se pudo guardar la conversación: {err}");
                        if events.send(UiMsg::Info(text)).is_err() {
                            break;
                        }
                    }
                }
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
                Request::MemorySuggest => {
                    let result = agent.memory_suggest();
                    let done = UiMsg::Done {
                        outcome: outcome_of(result),
                        budget: agent.budget(),
                    };
                    if events.send(done).is_err() {
                        break;
                    }
                }
                Request::Memory(args) => {
                    if events
                        .send(UiMsg::Info(agent.memory_command(&args)))
                        .is_err()
                    {
                        break;
                    }
                }
                Request::Resume(reference) => {
                    let message = if reference.is_empty() {
                        UiMsg::Info(agent.list_conversations())
                    } else {
                        match agent.resume(&reference) {
                            Ok(history) => UiMsg::Resumed {
                                budget: agent.budget(),
                                history,
                            },
                            Err(err) => UiMsg::Done {
                                outcome: Outcome::Failed(err.to_string()),
                                budget: agent.budget(),
                            },
                        }
                    };
                    if events.send(message).is_err() {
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
    })
}

fn finish(app: App, cancel: &AtomicBool, worker: thread::JoinHandle<()>) {
    cancel.store(true, Ordering::SeqCst);
    drop(app);
    let _ = worker.join();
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
            scroll: 0,
            view: Cell::new(View::default()),
            inline: info.inline,
            flushed: 0,
            wipe: false,
            viewport_top: Cell::new(0),
            expand: false,
            approval: None,
            picker: None,
            search: None,
            suggest: 0,
            suggest_closed: false,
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
            let before = if self.scroll > 0 {
                self.line_count()
            } else {
                0
            };
            self.drain_events();
            self.keep_position(before);
            self.tick = self.tick.wrapping_add(1);
            if self.wipe {
                self.wipe = false;
                terminal.backend_mut().clear()?;
                terminal.clear()?;
            }
            if self.inline {
                self.flush(terminal)?;
            }
            terminal.draw(|frame| self.render(frame))?;
            if event::poll(Duration::from_millis(100))? {
                self.on_event(event::read()?);
            }
        }
        Ok(())
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => self.on_key(key),
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => self.scroll_up(WHEEL_LINES),
                MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(WHEEL_LINES),
                _ => {}
            },
            _ => {}
        }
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
                UiMsg::Resumed { budget, history } => {
                    self.clear_screen();
                    self.budget = budget;
                    self.push_history(history);
                    self.push(Kind::Info, "Conversación retomada.");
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

    fn push_history(&mut self, history: Vec<Message>) {
        for message in history {
            match message {
                Message::User(text) => {
                    self.history.push(text.clone());
                    self.push(Kind::User, text);
                }
                Message::Assistant(text) => self.push(Kind::Assistant, text),
                Message::Tool { label, output } => self.push(
                    Kind::Tool {
                        output: Some(output),
                    },
                    label,
                ),
            }
        }
    }

    fn clear_screen(&mut self) {
        self.entries.clear();
        self.scroll = 0;
        self.flushed = 0;
        self.wipe = self.inline;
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
        let lines = self.entry_lines(&self.entries[self.flushed..end], width);
        self.flushed = end;
        for chunk in lines.chunks(FLUSH_ROWS) {
            terminal.insert_before(chunk.len() as u16, |buf| {
                Paragraph::new(chunk.to_vec()).render(buf.area, buf)
            })?;
        }
        Ok(())
    }

    fn line_count(&self) -> usize {
        let width = self.view.get().width;
        if width == 0 {
            return 0;
        }
        self.transcript_lines(width).len()
    }

    fn keep_position(&mut self, before: usize) {
        if self.scroll > 0 {
            self.scroll += self.line_count().saturating_sub(before);
        }
    }

    fn scroll_up(&mut self, lines: usize) {
        self.scroll = (self.scroll + lines).min(self.view.get().max_scroll);
    }

    fn page(&self) -> usize {
        (self.view.get().height / 2).max(1)
    }

    fn plain_lines(&self) -> Vec<String> {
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

    fn on_search_key(&mut self, key: KeyEvent) {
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

    fn update_search(&mut self) {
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

    fn step_search(&mut self, delta: isize) {
        if let Some(search) = self.search.as_mut()
            && !search.matches.is_empty()
        {
            let last = search.matches.len() as isize - 1;
            search.current = (search.current as isize + delta).clamp(0, last) as usize;
        }
        self.jump_to_match();
    }

    fn jump_to_match(&mut self) {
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

    fn search_hint(&self) -> String {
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
        self.scroll = 0;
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
            Some(Command::Resume(reference)) => {
                if self.busy {
                    self.push(
                        Kind::Info,
                        "Espera a que termine el turno para retomar una conversación.",
                    );
                } else {
                    let _ = self.requests.send(Request::Resume(reference));
                }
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
            Some(Command::Memory(args)) => {
                let _ = self.requests.send(Request::Memory(args));
            }
            Some(Command::MemorySuggest) => {
                if self.busy {
                    self.push(
                        Kind::Info,
                        "Espera a que termine el turno para pedir sugerencias.",
                    );
                } else {
                    self.busy = true;
                    self.cancel.store(false, Ordering::SeqCst);
                    self.push(Kind::Info, "Buscando recuerdos en la conversación…");
                    let _ = self.requests.send(Request::MemorySuggest);
                }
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
        self.composer_edited();
    }

    fn composer_edited(&mut self) {
        self.suggest = 0;
        self.suggest_closed = false;
    }

    fn composer_text(&self) -> String {
        self.composer.iter().collect()
    }

    fn suggestions(&self) -> Vec<(&'static str, &'static str)> {
        if self.suggest_closed || !self.is_single_line() {
            return Vec::new();
        }
        commands::completions(&self.composer_text())
    }

    fn on_suggest_key(&mut self, key: KeyEvent, suggestions: &[(&str, &str)]) -> bool {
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

    fn complete(&mut self, name: &str) {
        self.set_composer(&format!("{name} "));
    }

    fn insert(&mut self, c: char) {
        self.composer.insert(self.cursor, c);
        self.cursor += 1;
        self.history_pos = None;
        self.composer_edited();
    }

    fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.composer.remove(self.cursor);
            self.history_pos = None;
            self.composer_edited();
        }
    }

    fn delete(&mut self) {
        if self.cursor < self.composer.len() {
            self.composer.remove(self.cursor);
            self.history_pos = None;
            self.composer_edited();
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

    fn transcript_lines(&self, width: usize) -> Vec<Line<'static>> {
        self.entry_lines(&self.entries[self.flushed..], width)
    }

    fn entry_lines(&self, entries: &[Entry], width: usize) -> Vec<Line<'static>> {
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
}

fn render_suggestions(frame: &mut Frame, anchor: Rect, items: &[(&str, &str)], selected: usize) {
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
    use ratatui::crossterm::event::MouseEvent;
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
            inline: false,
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

    fn long_transcript() -> App {
        let (mut app, _requests, _events) = app();
        for n in 0..40 {
            app.push(Kind::Info, format!("línea {n}"));
        }
        draw(&app);
        app
    }

    fn draw(app: &App) {
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
    }

    #[test]
    fn the_wheel_scrolls_the_transcript() {
        let mut app = long_transcript();
        let wheel = |kind| {
            Event::Mouse(MouseEvent {
                kind,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            })
        };
        app.on_event(wheel(MouseEventKind::ScrollUp));
        assert_eq!(app.scroll, WHEEL_LINES);
        app.on_event(wheel(MouseEventKind::ScrollDown));
        app.on_event(wheel(MouseEventKind::ScrollDown));
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn scrolling_stops_at_the_ends_and_ctrl_end_returns_to_the_bottom() {
        let mut app = long_transcript();
        let max = app.view.get().max_scroll;
        assert!(max > 0);
        press(&mut app, KeyCode::Home, KeyModifiers::CONTROL);
        assert_eq!(app.scroll, max);
        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(app.scroll, max);
        press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn scrolled_view_shows_the_position_and_how_to_return() {
        let mut app = long_transcript();
        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("líneas arriba"));
        assert!(!screen.contains("Ctrl+End"));
    }

    #[test]
    fn new_output_keeps_a_scrolled_view_on_the_same_lines() {
        let mut app = long_transcript();
        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        let scrolled = app.scroll;
        let before = app.line_count();
        app.push(Kind::Info, "nueva línea");
        app.keep_position(before);
        assert_eq!(app.scroll, scrolled + (app.line_count() - before));
        assert!(app.scroll > scrolled);
    }

    #[test]
    fn search_jumps_to_the_match_and_cycles_through_matches() {
        let mut app = long_transcript();
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        type_text(&mut app, "línea 5");
        let search = app.search.as_ref().unwrap();
        assert_eq!(search.matches.len(), 1);
        let line = search.matches[0];
        let total = app.line_count();
        let height = app.view.get().height;
        let end = total - app.scroll;
        assert!(end - height <= line && line < end);

        for _ in 0..7 {
            press(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
        }
        type_text(&mut app, "1");
        let matches = app.search.as_ref().unwrap().matches.len();
        assert!(matches > 1);
        assert_eq!(app.search.as_ref().unwrap().current, matches - 1);
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.search.as_ref().unwrap().current, matches - 2);
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.search.is_none());
    }

    #[test]
    fn search_without_matches_says_so() {
        let mut app = long_transcript();
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        type_text(&mut app, "zzz");
        assert!(app.search_hint().contains("sin coincidencias"));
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
    fn inline_clearing_forgets_the_flushed_entries() {
        let (mut app, _requests, _events) = app();
        app.inline = true;
        app.push(Kind::Info, "algo");
        app.flushed = app.entries.len();
        app.clear_screen();
        assert!(app.entries.is_empty());
        assert_eq!(app.flushed, 0);
        assert!(app.wipe);
    }

    #[test]
    fn new_output_follows_the_bottom_when_not_scrolled() {
        let mut app = long_transcript();
        let before = app.line_count();
        app.push(Kind::Info, "nueva línea");
        app.keep_position(before);
        assert_eq!(app.scroll, 0);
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
        let collapsed = app.transcript_lines(80).len();
        press(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
        let expanded = app.transcript_lines(80).len();
        assert!(expanded > collapsed);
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
        assert!(!screen.contains("Enter enviar"));
        assert!(screen.contains("hola"));
    }

    #[test]
    fn tab_completes_the_selected_slash_command() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "/he");
        press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.composer_text(), "/help ");
    }

    #[test]
    fn enter_completes_an_incomplete_command_and_submits_an_exact_one() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "/he");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.composer_text(), "/help ");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.composer_text().is_empty());
        assert!(app.entries.last().unwrap().text.contains("Atajos"));
    }

    #[test]
    fn up_and_down_choose_among_the_suggestions() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "/");
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.composer_text(), "/resume ");
    }

    #[test]
    fn esc_closes_the_suggestions_until_the_text_changes() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "/");
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.suggestions().is_empty());
        assert!(!app.cancel.load(Ordering::SeqCst));
        type_text(&mut app, "mo");
        assert_eq!(app.suggestions().len(), 1);
    }

    #[test]
    fn no_suggestions_once_the_command_has_arguments() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "/model ");
        assert!(app.suggestions().is_empty());
    }

    #[test]
    fn the_shortcuts_are_listed_by_help() {
        let (mut app, _requests, _events) = app();
        type_text(&mut app, "/help");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        let help = &app.entries.last().unwrap().text;
        assert!(help.contains("Ctrl+End"));
        assert!(help.contains("Ctrl+F"));
        assert!(help.contains("/exit"));
    }
}
