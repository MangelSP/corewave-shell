//! OS-aware clipboard detection with explicit fallback when unsupported.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardContent {
    Text(String),
    ImagePath(PathBuf),
    Unsupported(String),
}

/// Reads clipboard text (or image into `temp_dir` when supported by the OS).
pub async fn read_clipboard(temp_dir: &Path) -> ClipboardContent {
    #[cfg(target_os = "macos")]
    {
        if let Some(img) = try_macos_image(temp_dir).await {
            return ClipboardContent::ImagePath(img);
        }
        if let Some(text) = run_text("pbpaste", &[]).await {
            return ClipboardContent::Text(text);
        }
    }

    #[cfg(target_os = "linux")]
    {
        let _ = temp_dir;
        if let Some(text) = run_text("wl-paste", &["--no-newline"]).await {
            return ClipboardContent::Text(text);
        }
        if let Some(text) = run_text("xclip", &["-selection", "clipboard", "-o"]).await {
            return ClipboardContent::Text(text);
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = temp_dir;

    fallback_message()
}

pub fn fallback_message() -> ClipboardContent {
    ClipboardContent::Unsupported(
        "Clipboard image/file paste is not supported in this terminal/OS. Use `/attach file <path>` or `/attach image <path>`."
            .to_owned(),
    )
}

#[cfg(target_os = "macos")]
async fn try_macos_image(temp_dir: &Path) -> Option<PathBuf> {
    let target = temp_dir.join("clipboard.png");
    let mut cmd = Command::new("pngpaste");
    cmd.arg(&target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(3), cmd.status())
        .await
        .ok()?
        .ok()?;
    if status.success() && target.exists() {
        Some(target)
    } else {
        None
    }
}

async fn run_text(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(3), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_points_user_to_attach_command() {
        let ClipboardContent::Unsupported(msg) = fallback_message() else {
            panic!("expected unsupported");
        };
        assert!(msg.contains("/attach"), "{msg}");
    }
}
