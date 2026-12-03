//! Shared plumbing for providers that are a command-line tool run as a
//! subprocess (Junie, Claude Code).
//!
//! The tool is a third party, so it gets a minimal environment instead of
//! ours: the other providers' API keys must not leak into it. Each provider
//! adds the few variables its own tool needs on top of [`is_base_env`].

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::{ChatRole, CompletionRequest, Message, ProviderError, truncate};
use crate::config::ProviderId;

const MAX_STDERR: usize = 500;

/// One run of a command-line tool.
pub(crate) struct Invocation<'a> {
    pub provider: ProviderId,
    pub command: &'a str,
    pub args: Vec<String>,
    /// Written to the child's stdin, which is then closed. `None` closes
    /// stdin straight away. Stdin carries long prompts that would not fit in
    /// one argument.
    pub stdin: Option<String>,
    /// Becomes the child's working directory.
    pub workspace: Option<&'a Path>,
    pub timeout: Duration,
    /// Which of our environment variables the child may see.
    pub forwards: fn(&str) -> bool,
}

/// Runs the tool and returns its standard output. A non-zero exit becomes
/// [`ProviderError::CommandFailed`] with the tail of its stderr.
pub(crate) async fn run(invocation: Invocation<'_>) -> Result<String, ProviderError> {
    let Invocation {
        provider,
        command: program,
        args,
        stdin,
        workspace,
        timeout,
        forwards,
    } = invocation;

    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(std::env::vars().filter(|(name, _)| forwards(name)))
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // If the timeout below drops the future, the child dies with it.
        .kill_on_drop(true);
    if let Some(workspace) = workspace {
        command.current_dir(workspace);
    }

    let spawn_error = |error| ProviderError::Spawn {
        command: program.to_owned(),
        error,
    };
    let mut child = command.spawn().map_err(spawn_error)?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // Written on its own task so a tool that prints before it has read
        // everything cannot deadlock us. A tool that exits early just closes
        // the pipe, and its exit status tells the story.
        tokio::spawn(async move {
            let _ = pipe.write_all(text.as_bytes()).await;
        });
    }
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| ProviderError::Timeout {
            provider,
            seconds: timeout.as_secs(),
        })?
        .map_err(spawn_error)?;

    if !output.status.success() {
        return Err(ProviderError::CommandFailed {
            command: program.to_owned(),
            status: output.status.to_string(),
            stderr: truncate(String::from_utf8_lossy(&output.stderr).trim(), MAX_STDERR),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Variables every tool needs to find its home, its login and its locale.
pub(crate) fn is_base_env(name: &str) -> bool {
    const EXACT: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "LANG",
        "TERM",
        "TMPDIR",
        "TEMP",
        "TMP",
        "SYSTEMROOT",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PATHEXT",
        "COMSPEC",
    ];
    EXACT.contains(&name) || name.starts_with("LC_") || name.starts_with("XDG_")
}

/// Where a text-only tool runs: a directory with nothing of the user's in it,
/// so it cannot pick up a project's instructions or files by accident.
pub(crate) fn neutral_dir() -> PathBuf {
    std::env::temp_dir()
}

/// One prompt string: the system prompt (if any), then the conversation.
pub(crate) fn render_prompt(request: &CompletionRequest) -> String {
    let mut parts = Vec::new();
    if let Some(system) = &request.system {
        parts.push(system.clone());
    }
    parts.push(flatten_messages(&request.messages));
    parts.join("\n\n")
}

/// The tools take one prompt string, so a conversation is flattened into it.
/// A single user message is passed as it is; more are labelled by speaker.
pub(crate) fn flatten_messages(messages: &[Message]) -> String {
    let multi_turn = messages.len() > 1;
    messages
        .iter()
        .map(|message| {
            if multi_turn {
                let label = match message.role {
                    ChatRole::User => "User",
                    ChatRole::Assistant => "Assistant",
                };
                format!("{label}:\n{}", message.content)
            } else {
                message.content.clone()
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_message_is_not_labelled() {
        assert_eq!(flatten_messages(&[Message::user("hi")]), "hi");
    }

    #[test]
    fn several_messages_are_labelled_by_speaker() {
        let text = flatten_messages(&[
            Message::user("a"),
            Message::assistant("b"),
            Message::user("c"),
        ]);
        assert_eq!(text, "User:\na\n\nAssistant:\nb\n\nUser:\nc");
    }

    #[test]
    fn only_basic_variables_are_forwarded() {
        for name in [
            "PATH",
            "HOME",
            "USER",
            "LOGNAME",
            "LC_ALL",
            "XDG_CONFIG_HOME",
        ] {
            assert!(is_base_env(name), "{name} should be forwarded");
        }
        for name in [
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "DEEPSEEK_API_KEY",
            "GH_TOKEN",
        ] {
            assert!(!is_base_env(name), "{name} must not be forwarded");
        }
    }
}
