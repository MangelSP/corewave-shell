//! Security boundaries, configurable limits, and secret-file exclusion.

use std::path::{Path, PathBuf};

/// Configurable caps to protect memory, context budget, and disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaLimits {
    pub max_file_bytes: u64,
    pub max_session_bytes: u64,
    pub max_files: usize,
    pub max_video_secs: u64,
    pub max_frames: usize,
}

impl Default for MediaLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 25 * 1024 * 1024,
            max_session_bytes: 100 * 1024 * 1024,
            max_files: 20,
            max_video_secs: 600,
            max_frames: 12,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecurityError {
    #[error("path `{0}` escapes the authorized workspace")]
    PathTraversal(String),
    #[error("refusing to read potential secret or credential file `{0}`")]
    SecretFile(String),
    #[error("cannot resolve `{0}`: {1}")]
    Io(String, String),
}

/// Resolves `candidate` within `allowed_root` (when given), blocking `..`
/// escapes, symlinks pointing outside `allowed_root`, and known secret files.
pub fn validate_path(
    candidate: &Path,
    allowed_root: Option<&Path>,
) -> Result<PathBuf, SecurityError> {
    if is_secret_path(candidate) {
        return Err(SecurityError::SecretFile(candidate.display().to_string()));
    }

    let canonical = candidate
        .canonicalize()
        .map_err(|e| SecurityError::Io(candidate.display().to_string(), e.to_string()))?;

    if is_secret_path(&canonical) {
        return Err(SecurityError::SecretFile(canonical.display().to_string()));
    }

    if let Some(root) = allowed_root {
        let canonical_root = root
            .canonicalize()
            .map_err(|e| SecurityError::Io(root.display().to_string(), e.to_string()))?;
        if !canonical.starts_with(&canonical_root) {
            return Err(SecurityError::PathTraversal(
                candidate.display().to_string(),
            ));
        }
    }

    Ok(canonical)
}

/// True for files that commonly hold API keys, private keys, or credentials.
pub fn is_secret_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower == ".env"
        || lower.starts_with(".env.")
        || lower == ".netrc"
        || lower == "credentials.json"
        || lower == "id_rsa"
        || lower == "id_ed25519"
        || lower == "id_ecdsa"
        || lower.starts_with("secrets.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
    {
        return true;
    }
    let path_str = path.to_string_lossy().to_ascii_lowercase();
    path_str.contains("/.ssh/") || path_str.contains("/.aws/credentials")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_secret_filenames() {
        for name in [".env", ".env.local", "server.pem", "private.key", "id_rsa"] {
            let err = validate_path(Path::new(name), None).unwrap_err();
            assert!(matches!(err, SecurityError::SecretFile(_)), "{name}");
        }
    }

    #[test]
    fn blocks_path_traversal_outside_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("note.txt");
        std::fs::write(&outside_file, "hi").unwrap();

        let err = validate_path(&outside_file, Some(root.path())).unwrap_err();
        assert!(matches!(err, SecurityError::PathTraversal(_)));
    }

    #[cfg(unix)]
    #[test]
    fn blocks_symlink_escaping_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, "hi").unwrap();

        let link = root.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let err = validate_path(&link, Some(root.path())).unwrap_err();
        assert!(matches!(err, SecurityError::PathTraversal(_)));
    }
}
