use crate::agent::Agent;
use crate::budget::Budget;
use crate::commands::{self, Command};
use crate::conversation::Message;
use crate::dispatch::{self, Action, Input};
use crate::markdown;
use crate::models::{Catalog, Choice};
use crate::provider_form::{FIELDS, HINTS, KEY_FIELD, ProviderForm};
use crate::providers;
use crate::skills::Skill;
use crate::ui::{ChannelUi, Reply, UiMsg};
use ratatui::backend::{Backend, ClearType};
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::crossterm::terminal::disable_raw_mode;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget, Wrap};
use ratatui::{DefaultTerminal, Frame, TerminalOptions, Viewport};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

mod actions;
mod clipboard;
mod composer;
mod form;
mod keys;
mod picker;
mod render;
mod search;
mod selection;
mod text;
mod transcript;

use crate::banner;
use composer::*;
use form::*;
use picker::*;
use render::*;
use search::*;
use text::*;

#[cfg(test)]
mod tests;

const PREVIEW_LINES: usize = 5;

const WHEEL_LINES: usize = 3;

const VIEWPORT_HEIGHT: u16 = 14;

const FLUSH_ROWS: usize = 256;

const MAX_COMPOSER_ROWS: usize = 6;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

const SHORTCUTS: &str = "Atajos:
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
  Ctrl+T               mostrar u ocultar el pensamiento del modelo
  Ctrl+L               limpiar la pantalla
  Ctrl+C               salir";

pub(super) struct Info {
    pub model: String,
    pub session_dir: String,
    pub mcp_servers: usize,
    pub mcp_tools: usize,
    pub skills: Vec<Skill>,
    pub skills_enabled: BTreeSet<String>,
    pub has_providers: bool,
    pub providers_path: String,
    pub inline: bool,
}

pub(super) enum Kind {
    Banner,
    User,
    Assistant,
    Streaming,
    Thinking,
    Tool { output: Option<String> },
    Info,
    Error,
}

pub(super) struct Entry {
    kind: Kind,
    text: String,
}

pub(super) struct Approval {
    label: String,
    reply: Sender<bool>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct View {
    x: u16,
    y: u16,
    width: usize,
    height: usize,
    max_scroll: usize,
    top: usize,
}

pub(super) struct App {
    entries: Vec<Entry>,
    composer: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    history_pos: Option<usize>,
    busy: bool,
    cancelling: bool,
    cancel: Arc<AtomicBool>,
    skills_enabled: BTreeSet<String>,
    tick: usize,
    scroll: usize,
    view: Cell<View>,
    selection: Option<selection::Selection>,
    copy: fn(&str) -> Result<(), String>,
    inline: bool,
    flushed: usize,
    wipe: bool,
    viewport_top: Cell<u16>,
    expand: bool,
    thinking: bool,
    approval: Option<Approval>,
    picker: Option<Picker>,
    search: Option<Search>,
    suggest: usize,
    suggest_closed: bool,
    provider_form: Option<ProviderForm>,
    budget: Budget,
    info: Info,
    requests: Sender<Action>,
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

pub(super) fn spawn_worker(
    mut agent: Agent,
    requests: Receiver<Action>,
    events: Sender<UiMsg>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for action in requests {
            let mut ui = ChannelUi(events.clone());
            let reply = dispatch::run(&mut agent, action, &mut ui);
            let message = UiMsg::Finished {
                reply,
                budget: agent.budget(),
                model: agent.has_providers().then(|| agent.model().to_string()),
                mcp_servers: agent.mcp_counts().0,
                mcp_tools: agent.mcp_counts().1,
            };
            if events.send(message).is_err() {
                break;
            }
        }
    })
}

pub(super) fn finish(app: App, cancel: &AtomicBool, worker: thread::JoinHandle<()>) {
    cancel.store(true, Ordering::SeqCst);
    drop(app);
    let _ = worker.join();
}

impl App {
    pub(super) fn new(
        info: Info,
        requests: Sender<Action>,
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
            skills_enabled: info.skills_enabled.clone(),
            tick: 0,
            scroll: 0,
            view: Cell::new(View::default()),
            selection: None,
            copy: clipboard::copy,
            inline: info.inline,
            flushed: 0,
            wipe: false,
            viewport_top: Cell::new(0),
            expand: false,
            thinking: false,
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
        let dir = std::env::current_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let info = banner::info(&app.info.model, app.info.has_providers, &dir);
        app.push(Kind::Banner, info.join("\n"));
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

    pub(super) fn run(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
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

    pub(super) fn on_event(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => self.on_key(key),
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => self.scroll_up(WHEEL_LINES),
                MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(WHEEL_LINES),
                MouseEventKind::Down(MouseButton::Left) => {
                    self.begin_selection(mouse.column, mouse.row)
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.extend_selection(mouse.column, mouse.row)
                }
                MouseEventKind::Up(MouseButton::Left) => self.finish_selection(),
                _ => {}
            },
            _ => {}
        }
    }

    pub(super) fn drain_events(&mut self) {
        while let Ok(msg) = self.events.try_recv() {
            match msg {
                UiMsg::TextDelta(delta) => match self.entries.last_mut() {
                    Some(Entry {
                        kind: Kind::Streaming,
                        text,
                    }) => text.push_str(&delta),
                    _ => self.push(Kind::Streaming, delta),
                },
                UiMsg::ReasoningDelta(delta) => match self.entries.last_mut() {
                    Some(Entry {
                        kind: Kind::Thinking,
                        text,
                    }) => text.push_str(&delta),
                    _ => self.push(Kind::Thinking, delta),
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
                UiMsg::Finished {
                    reply,
                    budget,
                    model,
                    mcp_servers,
                    mcp_tools,
                } => {
                    self.busy = false;
                    self.cancelling = false;
                    self.budget = budget;
                    if let Some(model) = model {
                        self.info.model = model;
                    }
                    self.info.mcp_servers = mcp_servers;
                    self.info.mcp_tools = mcp_tools;
                    self.show(reply);
                }
            }
        }
    }

    pub(super) fn show(&mut self, reply: Reply) {
        match reply {
            Reply::Text(text) => match self.entries.last_mut() {
                Some(Entry {
                    kind: Kind::Streaming,
                    text: streamed,
                }) => {
                    *streamed = text;
                    self.finish_streaming();
                }
                _ => self.push(Kind::Assistant, text),
            },
            Reply::Info(text) => self.push(Kind::Info, text),
            Reply::Error(err) => {
                self.finish_streaming();
                self.push(Kind::Error, err);
            }
            Reply::Cancelled => {
                self.finish_streaming();
                self.push(Kind::Info, "Turno cancelado.");
            }
            Reply::Catalog(catalog) => {
                for provider in &catalog.providers {
                    if let Err(err) = &provider.models {
                        self.push(
                            Kind::Error,
                            format!("{} no disponible: {err}", provider.name),
                        );
                    }
                }
                if catalog.choices().is_empty() {
                    self.push(Kind::Error, "No hay modelos disponibles.");
                } else {
                    self.picker = Some(Picker::new(catalog));
                }
            }
            Reply::Started(session_dir) => self.push(
                Kind::Info,
                format!("Nueva conversación · sesión: {session_dir}"),
            ),
            Reply::Resumed(history) => {
                self.clear_screen();
                self.push_history(history);
                self.push(Kind::Info, "Conversación retomada.");
            }
            Reply::Quit => self.should_quit = true,
        }
    }

    pub(super) fn finish_streaming(&mut self) {
        if let Some(Entry { kind, .. }) = self.entries.last_mut()
            && matches!(kind, Kind::Streaming)
        {
            *kind = Kind::Assistant;
        }
    }

    pub(super) fn push(&mut self, kind: Kind, text: impl Into<String>) {
        self.entries.push(Entry {
            kind,
            text: text.into(),
        });
    }

    pub(super) fn push_history(&mut self, history: Vec<Message>) {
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

    pub(super) fn clear_screen(&mut self) {
        self.entries.clear();
        self.scroll = 0;
        self.flushed = 0;
        self.wipe = self.inline;
    }
}
