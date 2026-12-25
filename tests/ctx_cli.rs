use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Session {
    dir: PathBuf,
}

impl Session {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("light-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ops.jsonl"), "").unwrap();
        Self { dir }
    }

    fn ctx(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_light"))
            .arg("ctx")
            .args(args)
            .env("LIGHT_SESSION_DIR", &self.dir)
            .output()
            .unwrap()
    }

    fn ops(&self) -> String {
        fs::read_to_string(self.dir.join("ops.jsonl")).unwrap()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn list_prints_groups_from_state() {
    let session = Session::new("list");
    let state =
        r#"{"groups":[{"id":1,"tokens":8,"preview":"hola"},{"id":2,"tokens":11,"preview":"eco"}]}"#;
    fs::write(session.dir.join("state.json"), state).unwrap();

    let output = session.ctx(&["list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("1\t~8 tokens\thola"), "{stdout}");
    assert!(stdout.contains("2\t~11 tokens\teco"), "{stdout}");
}

#[test]
fn list_hides_groups_with_a_pending_drop() {
    let session = Session::new("pending");
    let state =
        r#"{"groups":[{"id":1,"tokens":8,"preview":"hola"},{"id":2,"tokens":11,"preview":"eco"}]}"#;
    fs::write(session.dir.join("state.json"), state).unwrap();
    session.ctx(&["drop", "1"]);

    let output = session.ctx(&["list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("hola"), "{stdout}");
    assert!(stdout.contains("2\t~11 tokens\teco"), "{stdout}");
    assert!(stdout.contains("pending: drop [1]"), "{stdout}");
}

#[test]
fn drop_queues_an_operation() {
    let session = Session::new("drop");
    let output = session.ctx(&["drop", "1", "3"]);
    assert!(output.status.success());
    assert_eq!(session.ops(), "{\"op\":\"drop\",\"ids\":[1,3]}\n");
}

#[test]
fn summarize_queues_text_after_separator() {
    let session = Session::new("summarize");
    let output = session.ctx(&["summarize", "2", "--", "resumen", "de", "prueba"]);
    assert!(output.status.success());
    assert_eq!(
        session.ops(),
        "{\"op\":\"summarize\",\"ids\":[2],\"text\":\"resumen de prueba\"}\n"
    );
}

#[test]
fn summarize_without_separator_is_a_usage_error() {
    let session = Session::new("usage");
    let output = session.ctx(&["summarize", "2", "resumen"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(session.ops().is_empty());
}

#[test]
fn budget_prints_the_stored_line() {
    let session = Session::new("budget");
    fs::write(
        session.dir.join("state.json"),
        r#"{"groups":[],"budget":"elapsed 3s · spend $0.0012"}"#,
    )
    .unwrap();

    let output = session.ctx(&["budget"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "elapsed 3s · spend $0.0012"
    );
}
