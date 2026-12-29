use std::env;
use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

pub fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn home_file(relative: &str) -> Option<PathBuf> {
    home_dir().map(|home| home.join(relative))
}

pub fn config_file(name: &str) -> Option<PathBuf> {
    app_dir(".config/light").map(|dir| dir.join(name))
}

pub fn data_file(name: &str) -> Option<PathBuf> {
    app_dir(".local/share/light").map(|dir| dir.join(name))
}

/// Options for a file only its owner can read: mode 0600 on Unix.
pub fn private_file() -> OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options.mode(0o600);
        options
    }
    #[cfg(not(unix))]
    OpenOptions::new()
}

/// Creates a directory, with mode 0700 on Unix.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

fn app_dir(unix_relative: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("light"))
    } else {
        home_file(unix_relative)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_and_data_files_live_in_a_light_directory() {
        assert!(
            config_file("state.json")
                .unwrap()
                .ends_with(Path::new("light").join("state.json"))
        );
        assert!(
            data_file("conversations")
                .unwrap()
                .ends_with(Path::new("light").join("conversations"))
        );
    }
}
