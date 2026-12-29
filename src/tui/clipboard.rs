use std::io::{self, Write};
use std::process::{Command, Stdio};

const TOOLS: &[&[&str]] = &[
    &["pbcopy"],
    &["wl-copy"],
    &["xclip", "-selection", "clipboard"],
    &[
        "powershell",
        "-NoProfile",
        "-Command",
        "$input | Set-Clipboard",
    ],
];

pub(super) fn copy(text: &str) -> Result<(), String> {
    copy_with(TOOLS, text)
}

fn copy_with(tools: &[&[&str]], text: &str) -> Result<(), String> {
    for tool in tools {
        let Ok(mut child) = Command::new(tool[0])
            .args(&tool[1..])
            .stdin(Stdio::piped())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            match stdin.write_all(text.as_bytes()) {
                Err(err) if err.kind() != io::ErrorKind::BrokenPipe => {
                    return Err(err.to_string());
                }
                _ => {}
            }
        }
        let status = child.wait().map_err(|err| err.to_string())?;
        return if status.success() {
            Ok(())
        } else {
            Err(format!("{} failed", tool[0]))
        };
    }
    Err("could not find pbcopy, wl-copy, xclip or PowerShell".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_first_tool_that_exists_is_used() {
        let tools: &[&[&str]] = &[&["light-no-such-clipboard-tool"], &["cat"]];
        assert_eq!(copy_with(tools, "text"), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_tool_is_reported_by_name() {
        let tools: &[&[&str]] = &[&["false"]];
        assert_eq!(copy_with(tools, "text"), Err("false failed".to_string()));
    }

    #[test]
    fn missing_tools_are_reported() {
        let tools: &[&[&str]] = &[&["light-no-such-clipboard-tool"]];
        assert!(
            copy_with(tools, "text")
                .unwrap_err()
                .starts_with("could not find")
        );
    }
}
