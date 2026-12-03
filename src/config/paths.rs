//! Where configuration lives on disk.
//!
//! The global config is always `~/.config/corewave-shell/config.toml`
//! (also on macOS and Windows), unless overridden by `CWSH_CONFIG_DIR` or
//! `XDG_CONFIG_HOME`. A per-project `.corewave.toml` is discovered by walking
//! up from the current directory.

use std::env;
use std::path::{Path, PathBuf};

pub const APP_DIR: &str = "corewave-shell";
pub const CONFIG_FILE: &str = "config.toml";
pub const PROJECT_FILE: &str = ".corewave.toml";

/// Directory holding the global config, skills and mods.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = non_empty_env("CWSH_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    if let Some(xdg) = non_empty_env("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(xdg).join(APP_DIR));
    }
    dirs::home_dir().map(|home| home.join(".config").join(APP_DIR))
}

pub fn global_config_file() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(CONFIG_FILE))
}

/// Finds the nearest `.corewave.toml` in `start` or any of its ancestors.
pub fn find_project_config(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|dir| dir.join(PROJECT_FILE))
        .find(|candidate| candidate.is_file())
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key).ok().filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_project_config_in_ancestor() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("a/b/c");
        std::fs::create_dir_all(&nested).unwrap();
        let file = root.path().join(PROJECT_FILE);
        std::fs::write(&file, "").unwrap();

        assert_eq!(find_project_config(&nested), Some(file));
    }

    #[test]
    fn returns_none_without_project_config() {
        let root = tempfile::tempdir().unwrap();
        // The tempdir's ancestors (e.g. /tmp) must not contain one either.
        assert_eq!(find_project_config(root.path()), None);
    }
}
