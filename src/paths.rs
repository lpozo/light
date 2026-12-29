use std::env;
use std::path::PathBuf;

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
    use std::path::Path;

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
