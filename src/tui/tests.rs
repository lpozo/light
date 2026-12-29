use super::*;
use crate::agent::Agent;
use crate::budget::Budget;
use crate::client::Client;
use crate::conversation::Message;
use crate::mcp::Mcp;
use crate::models::ProviderModels;
use crate::session::Session;
use ratatui::crossterm::event::MouseEvent;
use std::env;
use std::fs;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn app() -> (App, Receiver<Action>, Sender<UiMsg>) {
    app_with(true)
}

fn app_with(has_providers: bool) -> (App, Receiver<Action>, Sender<UiMsg>) {
    let (requests_tx, requests_rx) = mpsc::channel();
    let (events_tx, events_rx) = mpsc::channel();
    let info = Info {
        model: "test".to_string(),
        session_dir: "/tmp/test".to_string(),
        mcp_servers: 0,
        mcp_tools: 0,
        skills: Vec::new(),
        skills_enabled: BTreeSet::new(),
        has_providers,
        providers_path: "/no/such/providers.json".to_string(),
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
    type_text(&mut app, "hello");
    press(&mut app, KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_text(&mut app, "world");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    match requests.try_recv() {
        Ok(Action::Turn { message, .. }) => assert_eq!(message, "hello\nworld"),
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
    type_text(&mut app, "one");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    app.busy = false;
    type_text(&mut app, "two");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    app.busy = false;
    press(&mut app, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "two");
    press(&mut app, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "one");
    press(&mut app, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "two");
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
        Ok(Action::AddProvider(config)) => {
            assert_eq!(config.name, "ollama");
            assert_eq!(config.model, "qwen3.5:latest");
            assert_eq!(config.api_key_env, None);
        }
        _ => panic!("expected AddProvider"),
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
    let form = app.provider_form.as_ref().expect("the form is still open");
    assert_eq!(
        form.error.as_deref(),
        Some("Base URL must start with http:// or https://.")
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
    let form = app.provider_form.as_ref().expect("the form is open");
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
    assert!(screen.contains("new provider"));
    assert!(screen.contains("Key variable"));
    assert!(screen.contains("Esc cancel"));
}

fn long_transcript() -> App {
    let (mut app, _requests, _events) = app();
    for n in 0..40 {
        app.push(Kind::Info, format!("line {n}"));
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
    assert!(screen.contains("lines up"));
    assert!(!screen.contains("Ctrl+End"));
}

#[test]
fn new_output_keeps_a_scrolled_view_on_the_same_lines() {
    let mut app = long_transcript();
    press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
    let scrolled = app.scroll;
    let before = app.line_count();
    app.push(Kind::Info, "new line");
    app.keep_position(before);
    assert_eq!(app.scroll, scrolled + (app.line_count() - before));
    assert!(app.scroll > scrolled);
}

#[test]
fn search_jumps_to_the_match_and_cycles_through_matches() {
    let mut app = long_transcript();
    press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    type_text(&mut app, "line 5");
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
    assert!(app.search_hint().contains("no matches"));
}

#[test]
fn only_finished_entries_are_flushed_to_the_scrollback() {
    let (mut app, _requests, _events) = app();
    let banner = app.entries.len();
    app.push(Kind::User, "hello");
    app.push(Kind::Assistant, "answer");
    app.push(Kind::Streaming, "partial");
    assert_eq!(app.flushable_end(), banner + 2);
    app.finish_streaming();
    assert_eq!(app.flushable_end(), banner + 3);
    app.push(Kind::Tool { output: None }, "$ ls");
    assert_eq!(app.flushable_end(), banner + 3);
    app.push(Kind::Info, "next");
    assert_eq!(app.flushable_end(), banner + 5);
}

#[test]
fn inline_clearing_forgets_the_flushed_entries() {
    let (mut app, _requests, _events) = app();
    app.inline = true;
    app.push(Kind::Info, "something");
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
    app.push(Kind::Info, "new line");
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
    type_text(&mut app, "hello");
    let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains("Light · test"));
    assert!(!screen.contains("Enter send"));
    assert!(screen.contains("hello"));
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
    assert!(app.entries.last().unwrap().text.contains("Shortcuts"));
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

static COPIED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn record_copy(text: &str) -> Result<(), String> {
    *COPIED.lock().unwrap() = text.to_string();
    Ok(())
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

#[test]
fn dragging_over_a_message_copies_it_without_the_wrap_breaks() {
    let (mut app, _requests, _events) = app_with(true);
    app.copy = record_copy;
    app.push(
        Kind::Error,
        "Could not connect: the server requires authentication (401): add --token-env with a variable holding the token",
    );
    let mut terminal = Terminal::new(TestBackend::new(48, 12)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let view = app.view.get();
    let bottom = view.y + view.height as u16 - 1;
    let error_row = app
        .plain_lines()
        .iter()
        .position(|line| line.starts_with("Error:"))
        .unwrap();
    let top = view.y + (error_row - view.top) as u16;
    app.on_event(mouse(MouseEventKind::Down(MouseButton::Left), view.x, top));
    app.on_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        view.x + 60,
        bottom,
    ));
    app.on_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        view.x + 60,
        bottom,
    ));
    let copied = COPIED.lock().unwrap().clone();
    assert!(copied.starts_with("Error: Could not connect"), "{copied:?}");
    assert!(
        copied.contains("add --token-env with a variable holding the token"),
        "{copied:?}"
    );
    assert!(copied.contains("requires authentication"), "{copied:?}");
    assert!(
        app.entries
            .last()
            .unwrap()
            .text
            .starts_with("Copied to clipboard")
    );
}

#[test]
fn a_plain_click_selects_nothing_and_copies_nothing() {
    let (mut app, _requests, _events) = app_with(true);
    app.copy = record_copy;
    app.push(Kind::Info, "hello");
    let mut terminal = Terminal::new(TestBackend::new(48, 12)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let view = app.view.get();
    app.on_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        view.x,
        view.y,
    ));
    app.on_event(mouse(MouseEventKind::Up(MouseButton::Left), view.x, view.y));
    assert!(app.selection.is_none());
    assert_eq!(app.entries.len(), 2);
}

#[test]
fn the_startup_banner_shows_the_mark_and_the_version_before_any_message() {
    let (app, _requests, _events) = app_with(true);
    let mut terminal = Terminal::new(TestBackend::new(60, 14)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains(banner::MARK[0]), "{screen}");
    assert!(screen.contains("Light v"), "{screen}");
    assert!(screen.contains("/help for commands"), "{screen}");
}

#[test]
fn reasoning_stays_collapsed_until_ctrl_t_shows_it() {
    let (mut app, _requests, events) = app();
    events
        .send(UiMsg::ReasoningDelta("first idea\nsecond idea".to_string()))
        .unwrap();
    events.send(UiMsg::TextDelta("Answer".to_string())).unwrap();
    app.drain_events();
    draw(&app);
    let collapsed = app.plain_lines().join("\n");
    assert!(
        collapsed.contains("reasoning · 2 lines · Ctrl+T shows"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("first idea"), "{collapsed}");
    press(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    draw(&app);
    let expanded = app.plain_lines().join("\n");
    assert!(expanded.contains("first idea"), "{expanded}");
    assert!(expanded.contains("second idea"), "{expanded}");
    assert!(expanded.contains("Answer"), "{expanded}");
}

fn models_catalog() -> Catalog {
    Catalog {
        providers: vec![
            ProviderModels {
                name: "a".to_string(),
                models: Ok(vec!["m1".to_string(), "m2".to_string()]),
            },
            ProviderModels {
                name: "b".to_string(),
                models: Ok(vec!["x".to_string()]),
            },
        ],
        active: Choice {
            provider: "b".to_string(),
            model: "x".to_string(),
        },
    }
}

#[test]
fn the_model_picker_selects_the_highlighted_model_on_enter() {
    let (mut app, requests, _events) = app();
    app.picker = Some(Picker::new(models_catalog()));
    press(&mut app, KeyCode::Up, KeyModifiers::NONE);
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.picker.is_none());
    match requests.try_recv() {
        Ok(Action::SelectModel { provider, model }) => {
            assert_eq!((provider.as_str(), model.as_str()), ("a", "m2"));
        }
        _ => panic!("expected a model selection"),
    }
}

#[test]
fn escape_closes_the_model_picker_without_selecting() {
    let (mut app, requests, _events) = app();
    app.picker = Some(Picker::new(models_catalog()));
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.picker.is_none());
    assert!(requests.try_recv().is_err());
}

#[test]
fn typing_filters_the_model_picker_and_enter_with_no_match_selects_nothing() {
    let (mut app, requests, _events) = app();
    app.picker = Some(Picker::new(models_catalog()));
    type_text(&mut app, "a/");
    assert_eq!(app.picker.as_ref().unwrap().visible().len(), 2);
    type_text(&mut app, "zz");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.picker.is_none());
    assert!(requests.try_recv().is_err());
}

fn rendered(app: &App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn enter_is_ignored_while_a_turn_is_running() {
    let (mut app, requests, _events) = app();
    app.busy = true;
    type_text(&mut app, "hello");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "hello");
    assert!(requests.try_recv().is_err());
}

#[test]
fn an_empty_message_is_not_sent() {
    let (mut app, requests, _events) = app();
    press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(requests.try_recv().is_err());
}

#[test]
fn exit_quits_the_app() {
    let (mut app, _requests, _events) = app();
    type_text(&mut app, "/exit");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.should_quit);
}

#[test]
fn clear_empties_the_screen_and_asks_the_agent_to_clear() {
    let (mut app, requests, _events) = app();
    app.push(Kind::Info, "earlier output");
    type_text(&mut app, "/clear");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!rendered(&app).contains("earlier output"));
    assert!(matches!(
        requests.try_recv(),
        Ok(Action::Command(Command::Clear))
    ));
}

#[test]
fn resume_with_a_number_asks_the_agent_for_that_conversation() {
    let (mut app, requests, _events) = app();
    type_text(&mut app, "/resume 2");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(matches!(
        requests.try_recv(),
        Ok(Action::Command(Command::Resume(reference))) if reference == "2"
    ));
}

#[test]
fn compact_and_memory_suggest_mark_the_turn_as_busy() {
    let (mut app, requests, _events) = app();
    type_text(&mut app, "/compact");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.busy);
    assert!(matches!(
        requests.try_recv(),
        Ok(Action::Command(Command::Compact))
    ));

    app.busy = false;
    type_text(&mut app, "/memory suggest");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.busy);
    assert!(matches!(
        requests.try_recv(),
        Ok(Action::Command(Command::MemorySuggest))
    ));
    assert!(rendered(&app).contains("Summarizing the conversation"));
}

#[test]
fn skills_without_any_installed_says_so_without_asking_the_agent() {
    let (mut app, requests, _events) = app();
    type_text(&mut app, "/skills");
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(rendered(&app).contains("No skills"));
    assert!(requests.try_recv().is_err());
}

#[test]
fn typing_a_slash_lists_the_matching_commands_above_the_composer() {
    let (mut app, _requests, _events) = app();
    type_text(&mut app, "/mo");
    let screen = rendered(&app);
    assert!(screen.contains(" comandos "), "{screen}");
    assert!(screen.contains("/model"), "{screen}");
}

fn finished(reply: Reply) -> UiMsg {
    UiMsg::Finished {
        reply,
        budget: Budget::default(),
        model: None,
        mcp_servers: 0,
        mcp_tools: 0,
    }
}

fn last_entry(app: &App) -> (&Kind, &str) {
    let entry = app.entries.last().unwrap();
    (&entry.kind, entry.text.as_str())
}

#[test]
fn streamed_text_is_one_entry_that_becomes_an_assistant_message() {
    let (mut app, _requests, events) = app();
    app.busy = true;
    events.send(UiMsg::TextDelta("Hel".to_string())).unwrap();
    events.send(UiMsg::TextDelta("lo".to_string())).unwrap();
    app.drain_events();
    assert!(matches!(last_entry(&app), (Kind::Streaming, "Hello")));

    events
        .send(finished(Reply::Text("Hello".to_string())))
        .unwrap();
    app.drain_events();
    assert!(matches!(last_entry(&app), (Kind::Assistant, "Hello")));
    assert!(!app.busy);
}

#[test]
fn a_reply_without_streamed_text_is_an_assistant_message() {
    let (mut app, _requests, events) = app();
    events
        .send(finished(Reply::Text("done".to_string())))
        .unwrap();
    app.drain_events();
    assert!(matches!(last_entry(&app), (Kind::Assistant, "done")));
}

#[test]
fn reasoning_is_kept_apart_from_the_answer() {
    let (mut app, _requests, events) = app();
    events.send(UiMsg::ReasoningDelta("a".to_string())).unwrap();
    events.send(UiMsg::ReasoningDelta("b".to_string())).unwrap();
    events.send(UiMsg::TextDelta("c".to_string())).unwrap();
    app.drain_events();
    let kinds: Vec<(&Kind, &str)> = app
        .entries
        .iter()
        .rev()
        .take(2)
        .map(|e| (&e.kind, e.text.as_str()))
        .collect();
    assert!(matches!(kinds[0], (Kind::Streaming, "c")));
    assert!(matches!(kinds[1], (Kind::Thinking, "ab")));
}

#[test]
fn tool_calls_take_their_output_as_it_arrives() {
    let (mut app, _requests, events) = app();
    events
        .send(UiMsg::ToolCall("bash: ls".to_string()))
        .unwrap();
    events
        .send(UiMsg::ToolOutput("main.rs".to_string()))
        .unwrap();
    app.drain_events();
    match app.entries.last().unwrap() {
        Entry {
            kind: Kind::Tool {
                output: Some(output),
            },
            text,
        } => assert_eq!((text.as_str(), output.as_str()), ("bash: ls", "main.rs")),
        _ => panic!("expected a tool entry with its output"),
    }
}

#[test]
fn a_finished_turn_updates_the_model_and_the_mcp_counts() {
    let (mut app, _requests, events) = app();
    app.busy = true;
    events
        .send(UiMsg::Finished {
            reply: Reply::Info("ok".to_string()),
            budget: Budget::default(),
            model: Some("picked".to_string()),
            mcp_servers: 2,
            mcp_tools: 5,
        })
        .unwrap();
    app.drain_events();
    assert_eq!(app.info.model, "picked");
    assert_eq!((app.info.mcp_servers, app.info.mcp_tools), (2, 5));
    assert!(!app.busy);
}

#[test]
fn replies_are_shown_with_their_kind() {
    let (mut app, _requests, events) = app();
    events
        .send(finished(Reply::Error("boom".to_string())))
        .unwrap();
    app.drain_events();
    assert!(matches!(last_entry(&app), (Kind::Error, "boom")));

    events.send(finished(Reply::Cancelled)).unwrap();
    app.drain_events();
    assert!(matches!(last_entry(&app), (Kind::Info, "Turn cancelled.")));

    events
        .send(finished(Reply::Started("/tmp/session".to_string())))
        .unwrap();
    app.drain_events();
    assert!(matches!(
        last_entry(&app),
        (Kind::Info, "New conversation · session: /tmp/session")
    ));
}

#[test]
fn a_catalog_with_no_usable_model_says_so_and_opens_no_picker() {
    let (mut app, _requests, events) = app();
    let catalog = Catalog {
        providers: vec![ProviderModels {
            name: "x".to_string(),
            models: Err("down".to_string()),
        }],
        active: Choice {
            provider: "x".to_string(),
            model: "m".to_string(),
        },
    };
    events.send(finished(Reply::Catalog(catalog))).unwrap();
    app.drain_events();
    assert!(app.picker.is_none());
    let texts: Vec<&str> = app.entries.iter().map(|e| e.text.as_str()).collect();
    assert!(texts.contains(&"x unavailable: down"));
    assert!(matches!(
        last_entry(&app),
        (Kind::Error, "No models available.")
    ));
}

#[test]
fn a_catalog_with_models_opens_the_picker() {
    let (mut app, _requests, events) = app();
    events
        .send(finished(Reply::Catalog(models_catalog())))
        .unwrap();
    app.drain_events();
    assert!(app.picker.is_some());
}

#[test]
fn resuming_replays_the_saved_messages_and_remembers_the_user_ones() {
    let (mut app, _requests, events) = app();
    app.push(Kind::Info, "before");
    events
        .send(finished(Reply::Resumed(vec![
            Message::User("question".to_string()),
            Message::Assistant("answer".to_string()),
            Message::Tool {
                label: "bash: ls".to_string(),
                output: "out".to_string(),
            },
        ])))
        .unwrap();
    app.drain_events();
    let texts: Vec<&str> = app.entries.iter().map(|e| e.text.as_str()).collect();
    assert!(!texts.contains(&"before"));
    assert!(matches!(
        last_entry(&app),
        (Kind::Info, "Conversation resumed.")
    ));
    assert_eq!(app.history, ["question"]);
}

#[test]
fn quit_closes_the_app() {
    let (mut app, _requests, events) = app();
    events.send(finished(Reply::Quit)).unwrap();
    app.drain_events();
    assert!(app.should_quit);
}

#[test]
fn ctrl_c_quits_from_anywhere() {
    let (mut app, _requests, _events) = app();
    press(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(app.should_quit);
}

#[test]
fn shift_enter_adds_a_newline_without_sending() {
    let (mut app, requests, _events) = app();
    type_text(&mut app, "a");
    press(&mut app, KeyCode::Enter, KeyModifiers::SHIFT);
    type_text(&mut app, "b");
    assert_eq!(app.composer_text(), "a\nb");
    assert!(requests.try_recv().is_err());
}

#[test]
fn ctrl_o_and_ctrl_t_toggle_the_tool_and_reasoning_views() {
    let (mut app, _requests, _events) = app();
    let expand = app.expand;
    let thinking = app.thinking;
    press(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
    press(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert_eq!((app.expand, app.thinking), (!expand, !thinking));
}

#[test]
fn ctrl_f_opens_search_and_ctrl_l_clears_the_screen() {
    let (mut app, _requests, _events) = app();
    app.push(Kind::Info, "earlier output");
    press(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL);
    assert!(app.entries.iter().all(|e| e.text != "earlier output"));
    press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    assert!(app.search.is_some());
}

#[test]
fn the_composer_moves_and_deletes_around_the_cursor() {
    let (mut app, _requests, _events) = app();
    type_text(&mut app, "abc");
    press(&mut app, KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(app.cursor, 2);
    press(&mut app, KeyCode::Home, KeyModifiers::NONE);
    press(&mut app, KeyCode::Delete, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "bc");
    press(&mut app, KeyCode::Right, KeyModifiers::NONE);
    press(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "c");
    press(&mut app, KeyCode::End, KeyModifiers::NONE);
    assert_eq!(app.cursor, 1);
}

#[test]
fn escape_during_an_approval_denies_it_and_cancels_the_turn() {
    let (mut app, _requests, events) = app();
    app.busy = true;
    let (reply, answer) = mpsc::channel();
    events
        .send(UiMsg::Approval {
            label: "rm file".to_string(),
            reply,
        })
        .unwrap();
    app.drain_events();
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!answer.recv().unwrap());
    assert!(app.approval.is_none());
    assert!(app.cancelling);
    assert!(app.cancel.load(Ordering::SeqCst));
}

#[test]
fn the_worker_runs_each_request_and_reports_when_it_finishes() {
    let (requests_tx, requests_rx) = mpsc::channel();
    let (events_tx, events_rx) = mpsc::channel();
    let agent = Agent::new(
        Client::for_tests(),
        Session::create().unwrap(),
        true,
        1000,
        Mcp::default(),
        Vec::new(),
    );
    let worker = spawn_worker(agent, requests_rx, events_tx);
    requests_tx.send(Action::Command(Command::Help)).unwrap();
    match events_rx.recv() {
        Ok(UiMsg::Finished {
            reply: Reply::Info(text),
            model,
            ..
        }) => {
            assert!(text.contains("/help"));
            assert_eq!(model.as_deref(), Some("qwen3.5:latest"));
        }
        _ => panic!("expected a finished message"),
    }
    drop(requests_tx);
    worker.join().unwrap();
}

#[test]
fn finishing_cancels_the_running_turn_and_waits_for_the_worker() {
    let (app, _requests, _events) = app();
    let cancel = AtomicBool::new(false);
    let worker = thread::spawn(|| {});
    finish(app, &cancel, worker);
    assert!(cancel.load(Ordering::SeqCst));
}
