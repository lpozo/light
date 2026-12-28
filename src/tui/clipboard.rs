use std::io::Write;
use std::process::{Command, Stdio};

const TOOLS: &[&[&str]] = &[
    &["pbcopy"],
    &["wl-copy"],
    &["xclip", "-selection", "clipboard"],
];

pub(super) fn copy(text: &str) -> Result<(), String> {
    for tool in TOOLS {
        let Ok(mut child) = Command::new(tool[0])
            .args(&tool[1..])
            .stdin(Stdio::piped())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|err| err.to_string())?;
        }
        let status = child.wait().map_err(|err| err.to_string())?;
        return if status.success() {
            Ok(())
        } else {
            Err(format!("{} ha fallado", tool[0]))
        };
    }
    Err("could not find pbcopy, wl-copy or xclip".to_string())
}
