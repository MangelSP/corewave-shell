use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine the config directory (set CWSH_CONFIG_DIR or HOME)")]
    NoConfigDir,

    #[error("I/O error on {}: {error}", path.display())]
    Io {
        path: PathBuf,
        error: std::io::Error,
    },

    #[error("invalid TOML{}: {error}", location(.path))]
    Parse {
        path: Option<PathBuf>,
        error: toml::de::Error,
    },

    /// The existing file could not be parsed for editing (comment-preserving).
    #[error("cannot edit {}: {error}", path.display())]
    Edit {
        path: PathBuf,
        error: toml_edit::TomlError,
    },

    /// The existing file has a shape the editor does not know how to update.
    #[error("cannot edit {}: {reason}", path.display())]
    EditShape { path: PathBuf, reason: String },

    #[error("invalid configuration{}:\n{}", location(.path), bullet_list(.problems))]
    Invalid {
        path: Option<PathBuf>,
        problems: Vec<String>,
    },

    #[error("could not serialize configuration: {0}")]
    Serialize(#[from] toml::ser::Error),

    #[error("{} already exists (use --force to overwrite)", .0.display())]
    AlreadyExists(PathBuf),
}

fn location(path: &Option<PathBuf>) -> String {
    path.as_ref()
        .map(|p| format!(" in {}", p.display()))
        .unwrap_or_default()
}

fn bullet_list(problems: &[String]) -> String {
    problems
        .iter()
        .map(|p| format!("  - {p}"))
        .collect::<Vec<_>>()
        .join("\n")
}
