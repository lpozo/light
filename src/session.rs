use crate::context::GroupInfo;
use crate::journal::Op;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
pub struct State {
    pub groups: Vec<GroupInfo>,
    #[serde(default)]
    pub budget: String,
}

pub struct Session {
    dir: PathBuf,
}

impl Session {
    pub fn create() -> io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let sequence = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("light-{}-{nanos}-{sequence}", std::process::id()));
        let bin = dir.join("bin");
        fs::create_dir_all(&bin)?;
        fs::write(dir.join("ops.jsonl"), "")?;

        let script = bin.join("ctx");
        let exe = env::current_exe()?;
        let quoted = format!("'{}'", exe.to_string_lossy().replace('\'', "'\\''"));
        let target = if cfg!(windows) {
            format!("\"$(cygpath -u {quoted})\"")
        } else {
            quoted
        };
        fs::write(&script, format!("#!/bin/sh\nexec {target} ctx \"$@\"\n"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755))?;
        }

        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let mut dirs = vec![self.dir.join("bin")];
        if let Some(path) = env::var_os("PATH") {
            dirs.extend(env::split_paths(&path));
        }
        let path = env::join_paths(dirs).unwrap_or_default();
        vec![
            ("PATH".to_string(), path.to_string_lossy().into_owned()),
            (
                "LIGHT_SESSION_DIR".to_string(),
                self.dir.display().to_string(),
            ),
        ]
    }

    pub fn write_state(&self, groups: Vec<GroupInfo>, budget: String) -> io::Result<()> {
        let state = State { groups, budget };
        let text = serde_json::to_string(&state).map_err(io::Error::other)?;
        fs::write(self.dir.join("state.json"), text)
    }

    pub fn take_ops(&self) -> Vec<Op> {
        let ops = queued_ops(&self.dir);
        if !ops.is_empty() {
            let _ = fs::write(self.dir.join("ops.jsonl"), "");
        }
        ops
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn read_state(dir: &Path) -> Option<State> {
    serde_json::from_str(&fs::read_to_string(dir.join("state.json")).ok()?).ok()
}

pub fn queued_ops(dir: &Path) -> Vec<Op> {
    fs::read_to_string(dir.join("ops.jsonl"))
        .map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_its_directory_when_dropped() {
        let session = Session::create().unwrap();
        let dir = session.dir().to_path_buf();
        assert!(dir.join("bin/ctx").exists());
        drop(session);
        assert!(!dir.exists());
    }

    #[test]
    fn the_session_bin_comes_first_on_path() {
        let session = Session::create().unwrap();
        let path = session
            .env()
            .into_iter()
            .find(|(key, _)| key == "PATH")
            .unwrap()
            .1;
        let first = env::split_paths(&path).next().unwrap();
        assert_eq!(first, session.dir().join("bin"));
        let _ = fs::remove_dir_all(session.dir());
    }
}
