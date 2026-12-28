use std::env;
use std::path::PathBuf;

pub fn home_file(relative: &str) -> Option<PathBuf> {
    env::var_os("HOME").map(|home| PathBuf::from(home).join(relative))
}
