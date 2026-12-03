//! Finds the AI tools already installed on this machine.
//!
//! Detection is read-only and cheap: it looks for known executables on `PATH`
//! (plus a few user bin directories), asks each one for its version and, for
//! Claude Code, whether it is signed in (`claude auth status`). It never reads
//! a tool's credential files and never enables anything by itself: finding a
//! tool only means `/detect apply` may switch it on, because enabling it sends
//! your prompts (and, for agents, lets them edit files) to that vendor.
//!
//! [`plan`] decides what `apply` would change from the findings and the
//! current config, without touching anything, so it can be shown first.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;
use tokio::task::JoinSet;

use crate::config::store::{self, ProviderUpdate};
use crate::config::{Config, ConfigError, ProviderId, Role};
use crate::providers::cli_agent::is_base_env;

/// Longest a version or login probe may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// A tool `cwsh` looks for.
struct Known {
    command: &'static str,
    label: &'static str,
    /// The provider that runs it, or `None` while `cwsh` has no adapter for it.
    provider: Option<ProviderId>,
    /// Whether `command auth status` says if it is signed in.
    asks_login: bool,
}

const KNOWN: &[Known] = &[
    Known {
        command: "claude",
        label: "Claude Code",
        provider: Some(ProviderId::ClaudeCode),
        asks_login: true,
    },
    Known {
        command: "junie",
        label: "JetBrains Junie",
        provider: Some(ProviderId::Junie),
        asks_login: false,
    },
    Known {
        command: "agy",
        label: "Antigravity",
        provider: Some(ProviderId::Antigravity),
        asks_login: false,
    },
    Known {
        command: "gemini",
        label: "Gemini CLI",
        provider: None,
        asks_login: false,
    },
    Known {
        command: "codex",
        label: "OpenAI Codex",
        provider: None,
        asks_login: false,
    },
    Known {
        command: "ollama",
        label: "Ollama",
        provider: Some(ProviderId::Ollama),
        asks_login: false,
    },
];

/// Where to look and how long to wait.
#[derive(Debug, Clone)]
pub struct Search {
    /// A `PATH`-style list of directories.
    pub path: OsString,
    /// Looked in after `path`, for tools installed where a GUI-launched or
    /// minimal shell does not put them.
    pub extra_dirs: Vec<PathBuf>,
    pub timeout: Duration,
}

impl Search {
    pub fn from_env() -> Self {
        let home = dirs::home_dir();
        let mut extra_dirs: Vec<PathBuf> = ["/opt/homebrew/bin", "/usr/local/bin"]
            .map(PathBuf::from)
            .into();
        if let Some(home) = home {
            extra_dirs.extend(
                [".local/bin", ".cargo/bin", ".bun/bin"]
                    .into_iter()
                    .map(|dir| home.join(dir)),
            );
        }
        Self {
            path: std::env::var_os("PATH").unwrap_or_default(),
            extra_dirs,
            timeout: PROBE_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    SignedIn,
    NotSignedIn,
    /// The tool cannot say, or did not answer in time.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub label: &'static str,
    pub provider: Option<ProviderId>,
    pub path: PathBuf,
    /// False when it was only found in an extra directory, so a bare command
    /// name would not start it.
    pub on_path: bool,
    pub version: Option<String>,
    pub login: Login,
}

/// Looks for every known tool, probing them at the same time. Results are in
/// the order of [`KNOWN`].
pub async fn detect(search: &Search) -> Vec<Found> {
    let mut jobs = JoinSet::new();
    for (index, known) in KNOWN.iter().enumerate() {
        let search = search.clone();
        jobs.spawn(async move { (index, probe(known, &search).await) });
    }
    let mut found: Vec<(usize, Found)> = Vec::new();
    while let Some(joined) = jobs.join_next().await {
        if let Ok((index, Some(tool))) = joined {
            found.push((index, tool));
        }
    }
    found.sort_by_key(|(index, _)| *index);
    found.into_iter().map(|(_, tool)| tool).collect()
}

async fn probe(known: &Known, search: &Search) -> Option<Found> {
    let (path, on_path) = locate(known.command, search)?;
    let version = output_of(&path, &["--version"], search.timeout)
        .await
        .and_then(|text| extract_version(&text));
    let login = if known.asks_login {
        login_of(&path, search.timeout).await
    } else {
        Login::Unknown
    };
    Some(Found {
        label: known.label,
        provider: known.provider,
        path,
        on_path,
        version,
        login,
    })
}

/// The first executable called `command`: `PATH` first, then the extras.
fn locate(command: &str, search: &Search) -> Option<(PathBuf, bool)> {
    let on_path = std::env::split_paths(&search.path)
        .map(|dir| dir.join(command))
        .find(|candidate| is_executable(candidate))
        .map(|candidate| (candidate, true));
    on_path.or_else(|| {
        search
            .extra_dirs
            .iter()
            .map(|dir| dir.join(command))
            .find(|candidate| is_executable(candidate))
            .map(|candidate| (candidate, false))
    })
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Runs a harmless query and returns what it printed. `None` when it could
/// not start, failed, or took too long.
async fn output_of(path: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let child = Command::new(path)
        .args(args)
        .env_clear()
        .envs(std::env::vars().filter(|(name, _)| is_base_env(name)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if stdout.trim().is_empty() {
        // Some tools print their version on stderr.
        return Some(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Some(stdout)
}

async fn login_of(path: &Path, timeout: Duration) -> Login {
    #[derive(Deserialize)]
    struct Status {
        #[serde(rename = "loggedIn")]
        logged_in: bool,
    }
    output_of(path, &["auth", "status"], timeout)
        .await
        .and_then(|text| serde_json::from_str::<Status>(text.trim()).ok())
        .map_or(Login::Unknown, |status| {
            if status.logged_in {
                Login::SignedIn
            } else {
                Login::NotSignedIn
            }
        })
}

/// The first word that looks like `1.2.3` in the first non-empty line:
/// `2.1.333 (Claude Code)`, `codex-cli 0.166.0`, `Junie 26.11.4 (4231.3) ...`.
fn extract_version(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    line.split_whitespace()
        .map(|word| word.trim_matches(['(', ')', ',', ':']))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .map(str::to_owned)
}

// --- What `apply` would change ---------------------------------------------

/// A provider to switch on. `command` is set only when the tool is not on
/// `PATH`, so the config points at where it really is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enable {
    pub provider: ProviderId,
    pub command: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyPlan {
    pub enable: Vec<Enable>,
    /// Move the orchestrator here, because the current one cannot run.
    pub orchestrator: Option<ProviderId>,
    /// Things worth telling the user that `apply` does not do.
    pub suggestions: Vec<String>,
}

impl ApplyPlan {
    pub fn is_empty(&self) -> bool {
        self.enable.is_empty() && self.orchestrator.is_none()
    }
}

/// Decides what to enable from what was found. Pure: nothing is written.
///
/// - A tool `cwsh` has an adapter for is enabled unless it is known not to be
///   signed in.
/// - The orchestrator moves to Claude Code only when the current one cannot
///   run (`unavailable`) and Claude Code is signed in; a working setup is
///   never changed.
/// - Roles are not reassigned: that is a choice. Suggestions are returned.
pub fn plan(
    found: &[Found],
    config: &Config,
    unavailable: &BTreeMap<ProviderId, String>,
) -> ApplyPlan {
    let mut plan = ApplyPlan::default();

    for tool in found {
        let Some(provider) = tool.provider else {
            continue;
        };
        if tool.login == Login::NotSignedIn {
            plan.suggestions.push(format!(
                "{} is installed but not signed in: run `{}` once in a terminal.",
                tool.label,
                tool.path.file_name().map_or_else(
                    || tool.path.display().to_string(),
                    |name| name.to_string_lossy().into_owned()
                )
            ));
            continue;
        }
        let enabled = config
            .providers
            .get(&provider)
            .is_some_and(|provider| provider.enabled);
        if !enabled {
            plan.enable.push(Enable {
                provider,
                command: (!tool.on_path).then(|| tool.path.display().to_string()),
            });
        }
    }

    let claude_signed_in = found
        .iter()
        .any(|tool| tool.provider == Some(ProviderId::ClaudeCode) && tool.login == Login::SignedIn);
    let orchestrator = config.orchestrator.provider;
    if claude_signed_in
        && orchestrator != ProviderId::ClaudeCode
        && unavailable.contains_key(&orchestrator)
    {
        plan.orchestrator = Some(ProviderId::ClaudeCode);
    }

    // Offer Junie for the roles nobody can serve; it is the one found tool
    // that can do worker jobs without spending the Anthropic quota.
    let junie_usable = found
        .iter()
        .any(|tool| tool.provider == Some(ProviderId::Junie) && tool.login != Login::NotSignedIn);
    if junie_usable {
        for role in Role::ALL {
            // `local_bg` is for local models; an agent is no stand-in for it.
            let Some(assignment) = config.roles.get(&role).filter(|_| role != Role::LocalBg) else {
                continue;
            };
            let serves = assignment.provider == ProviderId::Junie
                || plan
                    .enable
                    .iter()
                    .any(|e| e.provider == assignment.provider)
                || (config
                    .providers
                    .get(&assignment.provider)
                    .is_some_and(|provider| provider.enabled)
                    && !unavailable.contains_key(&assignment.provider));
            if !serves {
                plan.suggestions.push(format!(
                    "/swap {role} junie default   (nothing serves {role} yet)"
                ));
            }
        }
    }
    plan
}

/// Writes `plan` to the config file at `path`, keeping its comments.
/// `orchestrator_model` is kept when the orchestrator moves.
pub fn write(path: &Path, plan: &ApplyPlan, orchestrator_model: &str) -> Result<(), ConfigError> {
    for enable in &plan.enable {
        store::set_provider(
            path,
            enable.provider,
            &ProviderUpdate {
                enabled: Some(true),
                command: enable.command.clone(),
                ..ProviderUpdate::default()
            },
        )?;
    }
    if let Some(provider) = plan.orchestrator {
        store::set_orchestrator(path, Some(provider), orchestrator_model)?;
    }
    Ok(())
}

// --- Text for the CLI and the shell ----------------------------------------

fn state_of(tool: &Found, config: &Config) -> String {
    match tool.provider {
        None => "no cwsh adapter yet".to_owned(),
        Some(provider) => {
            let enabled = config
                .providers
                .get(&provider)
                .is_some_and(|provider| provider.enabled);
            format!(
                "{provider} ({})",
                if enabled { "enabled" } else { "disabled" }
            )
        }
    }
}

fn login_text(login: Login) -> &'static str {
    match login {
        Login::SignedIn => "signed in",
        Login::NotSignedIn => "NOT signed in",
        Login::Unknown => "-",
    }
}

/// A table of what was found.
pub fn table(found: &[Found], config: &Config) -> String {
    if found.is_empty() {
        return "No known AI tools found (looked for claude, junie, agy, gemini, codex, ollama)."
            .to_owned();
    }
    let mut text = format!(
        "{:<16} {:<10} {:<14} {:<26} PATH\n",
        "TOOL", "VERSION", "LOGIN", "PROVIDER"
    );
    for tool in found {
        let _ = writeln!(
            text,
            "{:<16} {:<10} {:<14} {:<26} {}",
            tool.label,
            tool.version.as_deref().unwrap_or("?"),
            login_text(tool.login),
            state_of(tool, config),
            tool.path.display()
        );
    }
    text.trim_end().to_owned()
}

/// What `apply` will do, or did.
pub fn describe(plan: &ApplyPlan, done: bool) -> String {
    let (enable, move_to) = if done {
        ("Enabled", "Moved the orchestrator to")
    } else {
        ("Would enable", "Would move the orchestrator to")
    };
    let mut lines = Vec::new();
    for item in &plan.enable {
        lines.push(match &item.command {
            Some(command) => format!("{enable} {} (command: {command})", item.provider),
            None => format!("{enable} {}", item.provider),
        });
    }
    if let Some(provider) = plan.orchestrator {
        lines.push(format!("{move_to} {provider}"));
    }
    if lines.is_empty() {
        lines.push("Nothing to change.".to_owned());
    }
    lines.extend(plan.suggestions.iter().cloned());
    lines.join("\n")
}

/// One line for the shell's first screen, or `None` when nothing was found.
pub fn hint(found: &[Found]) -> Option<String> {
    if found.is_empty() {
        return None;
    }
    let tools: Vec<String> = found
        .iter()
        .map(|tool| {
            let mut text = tool.label.to_owned();
            if let Some(version) = &tool.version {
                text.push(' ');
                text.push_str(version);
            }
            if tool.login == Login::SignedIn {
                text.push_str(" (signed in)");
            }
            text
        })
        .collect();
    Some(format!(
        "Found on this machine: {}. /detect shows details; /detect apply enables the ones \
         cwsh can use.",
        tools.join(", ")
    ))
}

#[cfg(test)]
mod tests;
