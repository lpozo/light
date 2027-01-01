use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

struct Home {
    dir: PathBuf,
}

impl Home {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("light-test-plain-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn run(&self, providers_json: Option<&str>, input: &str) -> Output {
        self.run_with_env(providers_json, input, &[])
    }

    fn run_with_env(
        &self,
        providers_json: Option<&str>,
        input: &str,
        extra_env: &[(&str, &str)],
    ) -> Output {
        let providers = self.dir.join("providers.json");
        if let Some(json) = providers_json {
            fs::write(&providers, json).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_light"))
            .arg("--plain")
            .env("HOME", &self.dir)
            .env("APPDATA", &self.dir)
            .env("TMPDIR", &self.dir)
            .env("LIGHT_PROVIDERS_CONFIG", &providers)
            .env("LIGHT_MCP_CONFIG", self.dir.join("mcp.json"))
            .env("LIGHT_SKILLS_DIRS", self.dir.join("skills"))
            .envs(extra_env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn providers_json(base_url: &str) -> String {
    format!(
        r#"{{"providers":{{"mock":{{"base_url":"{base_url}","api_key_env":null,"model":"test-model"}}}}}}"#
    )
}

fn read_request(stream: &mut TcpStream) -> (String, String) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (request_line, String::from_utf8(body).unwrap())
}

/// A stand-in for an OpenAI-compatible API: `/models` lists one model and chat completions
/// stream `reply`. Chat request bodies are sent to the returned receiver.
fn mock_llm(reply: &'static str) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let (request_line, body) = read_request(&mut stream);
            let (content_type, reply_body) = if request_line.starts_with("GET /v1/models") {
                (
                    "application/json",
                    r#"{"data":[{"id":"test-model"}]}"#.to_string(),
                )
            } else {
                let _ = tx.send(body);
                let sse = format!(
                    "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{reply}\"}}}}]}}\n\ndata: [DONE]\n\n"
                );
                ("text/event-stream", sse)
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                reply_body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (base_url, rx)
}

#[test]
fn a_turn_streams_the_reply_and_offers_only_bash() {
    let home = Home::new("turn");
    let (base_url, bodies) = mock_llm("Hello from the mock");
    let output = home.run(Some(&providers_json(&base_url)), "hi\n/exit\n");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("Hello from the mock"), "{stdout}");

    let body = bodies.recv().unwrap();
    assert!(body.contains("\"model\":\"test-model\""), "{body}");
    assert!(body.contains("\"name\":\"bash\""), "{body}");
    assert!(!body.contains("websearch"), "{body}");
    assert!(!body.contains("webfetch"), "{body}");
}

#[test]
fn models_lists_the_configured_provider() {
    let home = Home::new("models");
    let (base_url, _bodies) = mock_llm("unused");
    let output = home.run(Some(&providers_json(&base_url)), "/model\n/exit\n");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("mock (active)"), "{stdout}");
    assert!(stdout.contains("* test-model"), "{stdout}");
}

#[test]
fn without_providers_plain_mode_says_how_to_add_one() {
    let home = Home::new("no-providers");
    let output = home.run(None, "/exit\n");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("No providers configured"), "{stdout}");
}

#[test]
fn an_unreachable_provider_is_reported_and_the_session_continues() {
    let home = Home::new("unreachable");
    let output = home.run(
        Some(&providers_json("http://127.0.0.1:9/v1")),
        "hi\n/exit\n",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success());
    assert!(stderr.contains("Error:"), "{stderr}");
}

#[test]
fn a_malformed_providers_file_is_a_startup_error() {
    let home = Home::new("bad-providers");
    let output = home.run(Some("{"), "/exit\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr.contains("providers.json"), "{stderr}");
}

#[test]
fn a_malformed_mcp_file_is_a_warning_and_the_session_starts() {
    let home = Home::new("bad-mcp");
    fs::write(home.dir.join("mcp.json"), "{").unwrap();
    let (base_url, _bodies) = mock_llm("unused");
    let output = home.run(Some(&providers_json(&base_url)), "/exit\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success());
    assert!(stderr.contains("mcp: invalid config"), "{stderr}");
}

#[test]
fn an_unknown_tui_mode_is_reported_and_falls_back() {
    let home = Home::new("bad-tui");
    let output = home.run_with_env(None, "/exit\n", &[("LIGHT_TUI", "sideways")]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success());
    assert!(stderr.contains("LIGHT_TUI must be"), "{stderr}");
}

#[test]
fn end_of_input_ends_the_session_and_blank_lines_are_skipped() {
    let home = Home::new("eof");
    let (base_url, _bodies) = mock_llm("Hello from the mock");
    let output = home.run(Some(&providers_json(&base_url)), "\n   \nhi\n");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("Hello from the mock"), "{stdout}");
}

#[test]
fn compact_and_memory_suggest_announce_their_work() {
    let home = Home::new("announce");
    let (base_url, _bodies) = mock_llm("unused");
    let output = home.run(
        Some(&providers_json(&base_url)),
        "/compact\n/memory suggest\n/exit\n",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("Summarizing the conversation"), "{stdout}");
    assert!(
        stdout.contains("Looking for memories in the conversation"),
        "{stdout}"
    );
}

#[test]
fn resume_replays_a_saved_conversation() {
    let home = Home::new("resume");
    let (base_url, _bodies) = mock_llm("Hello from the mock");
    let output = home.run(
        Some(&providers_json(&base_url)),
        "hi\n/new\nthere\n/resume 2\n/exit\n",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("New conversation"), "{stdout}");
    assert!(stdout.contains("> hi"), "{stdout}");
    assert!(stdout.contains("Conversation resumed."), "{stdout}");
}
