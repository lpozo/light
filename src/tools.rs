use serde_json::{Value, json};
use std::env;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_OUTPUT: usize = 10_000;

pub fn bash_tool() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "bash",
            "description": "Run a shell command on the user's machine and return stdout, stderr and the exit code. Each call starts a fresh shell in the launch directory; state does not persist.",
            "parameters": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Command to run." }
                },
                "required": ["command"]
            }
        }
    })
}

pub fn websearch_tool() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "websearch",
            "description": "Search the web with Brave Search and return titles, URLs and snippets. Use it to find pages or facts outside the local machine.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query." }
                },
                "required": ["query"]
            }
        }
    })
}

pub fn webfetch_tool() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "webfetch",
            "description": "Fetch an http or https URL and return the page as plain text, truncated if long. Use it to read a specific page found with websearch or given by the user.",
            "parameters": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "URL to fetch." }
                },
                "required": ["url"]
            }
        }
    })
}

pub fn run_bash(
    command: &str,
    env: &[(String, String)],
    timeout: Duration,
    cancel: &AtomicBool,
) -> String {
    let Some(program) = bash_program() else {
        return "Git Bash was not found. Install Git for Windows to use the bash tool.".to_string();
    };
    let mut child = match Command::new(program)
        .arg("-c")
        .arg(command)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => return format!("Could not start bash: {err}"),
    };
    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");
    let out_reader = thread::spawn(move || read_all(stdout));
    let err_reader = thread::spawn(move || read_all(stderr));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if cancel.load(Ordering::SeqCst) => {
                let _ = child.kill();
                let _ = child.wait();
                return "Cancelled by the user.".to_string();
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return format!("Timed out after {}s.", timeout.as_secs());
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(err) => return format!("Error waiting for the command: {err}"),
        }
    };

    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let mut output = stdout;
    if !stderr.is_empty() {
        output.push_str("\n[stderr]\n");
        output.push_str(&stderr);
    }
    let truncated = output.chars().count() > MAX_OUTPUT;
    let mut output: String = output.chars().take(MAX_OUTPUT).collect();
    if truncated {
        output.push_str("\n[truncated]");
    }
    let code = status
        .code()
        .map_or("signal".to_string(), |c| c.to_string());
    format!("{output}\n[exit {code}]").trim_start().to_string()
}

/// Windows ships a `bash.exe` that starts WSL, so the bash tool uses Git Bash from its install
/// directories instead of whatever `bash` the PATH finds first.
fn bash_program() -> Option<PathBuf> {
    if !cfg!(windows) {
        return Some(PathBuf::from("bash"));
    }
    let roots: Vec<PathBuf> = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from)
        .chain(env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Programs")))
        .collect();
    roots
        .into_iter()
        .map(|root| root.join("Git").join("bin").join("bash.exe"))
        .find(|path| path.is_file())
}

fn read_all<R: Read>(mut reader: R) -> String {
    let mut bytes = Vec::new();
    let _ = reader.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);
    static NO_CANCEL: AtomicBool = AtomicBool::new(false);

    #[test]
    fn stops_a_running_command_when_cancelled() {
        let cancel = AtomicBool::new(true);
        let out = run_bash("sleep 10", &[], TIMEOUT, &cancel);
        assert_eq!(out, "Cancelled by the user.");
    }

    #[test]
    fn captures_stdout_and_exit_code() {
        let out = run_bash("echo hello", &[], TIMEOUT, &NO_CANCEL);
        assert!(out.starts_with("hello"));
        assert!(out.ends_with("[exit 0]"));
    }

    #[test]
    fn captures_stderr_and_failure_code() {
        let out = run_bash("echo fallo >&2; exit 3", &[], TIMEOUT, &NO_CANCEL);
        assert!(out.contains("[stderr]\nfallo"));
        assert!(out.ends_with("[exit 3]"));
    }

    #[test]
    fn passes_extra_environment_variables() {
        let env = [("LIGHT_TEST_VAR".to_string(), "valor".to_string())];
        let out = run_bash("echo $LIGHT_TEST_VAR", &env, TIMEOUT, &NO_CANCEL);
        assert!(out.starts_with("valor"));
    }

    #[test]
    fn kills_commands_that_exceed_the_timeout() {
        let out = run_bash("sleep 10", &[], Duration::from_secs(1), &NO_CANCEL);
        assert_eq!(out, "Timed out after 1s.");
    }

    #[test]
    fn truncates_large_output() {
        let out = run_bash("yes a | head -c 20000", &[], TIMEOUT, &NO_CANCEL);
        assert!(out.ends_with("[truncated]\n[exit 0]"));
    }
}
