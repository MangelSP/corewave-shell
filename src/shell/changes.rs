//! Lazy two-pane Git changes viewer (`Alt+G` or `/changes`).
//!
//! Never runs `git` at startup; only executes `git status` / `git diff` when
//! opened by the user.

use std::path::{Component, Path};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::process::Command;

use crate::providers::cli_agent::is_base_env;

const MAX_UNTRACKED_BYTES: usize = 64 * 1024;
const MAX_UNTRACKED_LINES: usize = 400;
const DIFF_SCROLL_PAGE: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeEntry {
    pub status: String,
    pub path: String,
    pub untracked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesAction {
    Continue,
    Close,
    Refresh,
    LoadDiff { path: String, untracked: bool },
}

pub struct ChangesViewer {
    pub loading: bool,
    pub error: Option<String>,
    pub entries: Vec<ChangeEntry>,
    pub selected: usize,
    pub diff_path: Option<String>,
    pub diff_lines: Vec<String>,
    pub diff_scroll: usize,
}

impl ChangesViewer {
    pub fn loading() -> Self {
        Self {
            loading: true,
            error: None,
            entries: Vec::new(),
            selected: 0,
            diff_path: None,
            diff_lines: Vec::new(),
            diff_scroll: 0,
        }
    }

    /// Stores loaded status entries and returns the first file to diff, if any.
    pub fn set_entries(
        &mut self,
        result: Result<Vec<ChangeEntry>, String>,
    ) -> Option<(String, bool)> {
        self.loading = false;
        match result {
            Ok(entries) => {
                self.error = None;
                self.entries = entries;
                self.selected = 0;
                self.diff_scroll = 0;
                if let Some(first) = self.entries.first() {
                    self.diff_path = Some(first.path.clone());
                    self.diff_lines = vec!["Loading diff...".to_owned()];
                    Some((first.path.clone(), first.untracked))
                } else {
                    self.diff_path = None;
                    self.diff_lines.clear();
                    None
                }
            }
            Err(err) => {
                self.error = Some(err);
                self.entries.clear();
                self.diff_path = None;
                self.diff_lines.clear();
                None
            }
        }
    }

    pub fn set_diff(&mut self, path: String, result: Result<Vec<String>, String>) {
        if self.entries.get(self.selected).map(|e| e.path.as_str()) != Some(path.as_str()) {
            return;
        }
        self.diff_path = Some(path);
        self.diff_scroll = 0;
        self.diff_lines = match result {
            Ok(lines) => lines,
            Err(err) => vec![format!("Error loading diff: {err}")],
        };
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> ChangesAction {
        let is_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => ChangesAction::Close,
            KeyCode::Char('c') if is_ctrl => ChangesAction::Close,
            KeyCode::Char('r') => {
                self.loading = true;
                self.error = None;
                ChangesAction::Refresh
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::PageUp | KeyCode::Char('u') => {
                self.diff_scroll = self.diff_scroll.saturating_sub(DIFF_SCROLL_PAGE);
                ChangesAction::Continue
            }
            KeyCode::PageDown | KeyCode::Char('d') => {
                let max_scroll = self.diff_lines.len().saturating_sub(1);
                self.diff_scroll = (self.diff_scroll + DIFF_SCROLL_PAGE).min(max_scroll);
                ChangesAction::Continue
            }
            _ => ChangesAction::Continue,
        }
    }

    fn move_selection(&mut self, delta: isize) -> ChangesAction {
        let len = self.entries.len();
        if len == 0 {
            return ChangesAction::Continue;
        }
        let len_isize = isize::try_from(len).unwrap_or(isize::MAX);
        let cur = isize::try_from(self.selected).unwrap_or(0);
        let next = usize::try_from((cur + delta).rem_euclid(len_isize)).unwrap_or(0);
        if next == self.selected && self.diff_path.is_some() {
            return ChangesAction::Continue;
        }
        self.selected = next;
        self.diff_scroll = 0;
        let entry = &self.entries[next];
        self.diff_path = Some(entry.path.clone());
        self.diff_lines = vec!["Loading diff...".to_owned()];
        ChangesAction::LoadDiff {
            path: entry.path.clone(),
            untracked: entry.untracked,
        }
    }
}

/// Parses `git status --porcelain=v1 -uall` output.
pub fn parse_porcelain(output: &str) -> Vec<ChangeEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        if line.len() < 4 {
            continue;
        }
        let status = &line[..2];
        let raw_path = line[3..].trim();
        let path = match raw_path.split_once(" -> ") {
            Some((_, new_path)) => new_path.trim(),
            None => raw_path,
        };
        let path = path.trim_matches('"');
        if path.is_empty() {
            continue;
        }
        entries.push(ChangeEntry {
            status: status.trim().to_owned(),
            path: path.to_owned(),
            untracked: status == "??",
        });
    }
    entries
}

fn git_command(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd).env_clear();
    for (key, value) in std::env::vars_os() {
        if let Some(name) = key.to_str()
            && is_base_env(name)
        {
            cmd.env(key, value);
        }
    }
    cmd
}

/// Lists uncommitted changes in `cwd` using `git status --porcelain=v1 -uall`.
pub async fn load_status(cwd: &Path) -> Result<Vec<ChangeEntry>, String> {
    let output = git_command(cwd)
        .args(["status", "--porcelain=v1", "-uall"])
        .output()
        .await
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            "not a git repository".to_owned()
        } else {
            stderr
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_porcelain(&stdout))
}

/// Loads the diff for `path` inside `cwd`, ensuring `path` cannot escape `cwd`.
pub async fn load_diff(cwd: &Path, path: &str, untracked: bool) -> Result<Vec<String>, String> {
    let rel = Path::new(path);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err("refusing path outside repository".to_owned());
    }

    if untracked {
        let root = std::fs::canonicalize(cwd).map_err(|e| format!("cannot resolve repo: {e}"))?;
        let full = std::fs::canonicalize(root.join(rel))
            .map_err(|e| format!("cannot open `{path}`: {e}"))?;
        if !full.starts_with(&root) {
            return Err("refusing symlink outside repository".to_owned());
        }
        let bytes = tokio::task::spawn_blocking(move || std::fs::read(&full))
            .await
            .map_err(|e| format!("failed to read `{path}`: {e}"))?
            .map_err(|e| format!("cannot read `{path}`: {e}"))?;
        let slice = &bytes[..bytes.len().min(MAX_UNTRACKED_BYTES)];
        let Ok(text) = std::str::from_utf8(slice) else {
            return Ok(vec!["(binary file)".to_owned()]);
        };
        let mut lines: Vec<String> = text
            .lines()
            .take(MAX_UNTRACKED_LINES)
            .map(|l| format!("+{l}"))
            .collect();
        if bytes.len() > MAX_UNTRACKED_BYTES || text.lines().count() > MAX_UNTRACKED_LINES {
            lines.push("... (truncated)".to_owned());
        }
        if lines.is_empty() {
            lines.push("(empty untracked file)".to_owned());
        }
        return Ok(lines);
    }

    let mut out = git_command(cwd)
        .args(["diff", "HEAD", "--", path])
        .output()
        .await
        .map_err(|e| format!("failed to run git diff: {e}"))?;

    if !out.status.success() {
        out = git_command(cwd)
            .args(["diff", "--", path])
            .output()
            .await
            .map_err(|e| format!("failed to run git diff: {e}"))?;
    }

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(stderr);
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.is_empty() {
        Ok(vec!["(no diff output)".to_owned()])
    } else {
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_code(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn parses_porcelain_statuses_and_renames() {
        let sample = " M src/main.rs\n?? new_file.txt\nR  old.rs -> new.rs\n D gone.rs\n";
        let entries = parse_porcelain(sample);
        assert_eq!(
            entries,
            vec![
                ChangeEntry {
                    status: "M".into(),
                    path: "src/main.rs".into(),
                    untracked: false,
                },
                ChangeEntry {
                    status: "??".into(),
                    path: "new_file.txt".into(),
                    untracked: true,
                },
                ChangeEntry {
                    status: "R".into(),
                    path: "new.rs".into(),
                    untracked: false,
                },
                ChangeEntry {
                    status: "D".into(),
                    path: "gone.rs".into(),
                    untracked: false,
                },
            ]
        );
    }

    #[test]
    fn viewer_navigates_entries_and_closes_on_esc() {
        let mut viewer = ChangesViewer::loading();
        let first = viewer.set_entries(Ok(vec![
            ChangeEntry {
                status: "M".into(),
                path: "a.rs".into(),
                untracked: false,
            },
            ChangeEntry {
                status: "??".into(),
                path: "b.rs".into(),
                untracked: true,
            },
        ]));
        assert_eq!(first, Some(("a.rs".into(), false)));

        assert_eq!(
            viewer.handle_key(key_code(KeyCode::Down)),
            ChangesAction::LoadDiff {
                path: "b.rs".into(),
                untracked: true,
            }
        );
        assert_eq!(viewer.selected, 1);
        assert_eq!(
            viewer.handle_key(key_code(KeyCode::Esc)),
            ChangesAction::Close
        );
    }

    #[tokio::test]
    async fn load_status_and_diff_work_in_temp_repo_and_reject_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let init = git_command(root).args(["init"]).output().await.unwrap();
        assert!(init.status.success());
        git_command(root)
            .args(["config", "user.email", "test@example.com"])
            .output()
            .await
            .unwrap();
        git_command(root)
            .args(["config", "user.name", "Test"])
            .output()
            .await
            .unwrap();

        std::fs::write(root.join("a.txt"), "hello\n").unwrap();
        git_command(root)
            .args(["add", "a.txt"])
            .output()
            .await
            .unwrap();
        git_command(root)
            .args(["commit", "-m", "init"])
            .output()
            .await
            .unwrap();

        std::fs::write(root.join("a.txt"), "hello\nworld\n").unwrap();
        std::fs::write(root.join("b.txt"), "brand new\n").unwrap();

        let entries = load_status(root).await.unwrap();
        assert_eq!(entries.len(), 2);

        let diff_a = load_diff(root, "a.txt", false).await.unwrap();
        assert!(diff_a.iter().any(|l| l == "+world"), "{diff_a:?}");

        let diff_b = load_diff(root, "b.txt", true).await.unwrap();
        assert_eq!(diff_b, vec!["+brand new"]);

        let traversal = load_diff(root, "../secret.txt", true).await.unwrap_err();
        assert!(traversal.contains("outside repository"), "{traversal}");
    }
}
