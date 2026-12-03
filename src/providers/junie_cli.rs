//! JetBrains Junie CLI, run as a one-shot subprocess.
//!
//! Junie is an agent: it reads and edits files in the project it runs in.
//! That is why [`Provider::mutates_workspace`] is true and the runtime
//! serializes requests per directory.
//!
//! Flags follow <https://junie.jetbrains.com/docs/parameters.html>:
//! `--task` (non-interactive run), `--project`, `--model`, `--output-format`.
//! Junie signs in on its own (`junie` once, or `JUNIE_*` variables), so there
//! is no API key here.

use std::time::Duration;

use async_trait::async_trait;

use super::cli_agent::{self, Invocation};
use super::{Completion, CompletionRequest, Provider, ProviderError, Usage, subprocess_timeout};
use crate::config::{ProviderConfig, ProviderId};

const ID: ProviderId = ProviderId::Junie;
const DEFAULT_COMMAND: &str = "junie";
/// Model name meaning "let Junie choose" (no `--model` flag).
const DEFAULT_MODEL: &str = "default";

#[derive(Debug)]
pub struct JunieCli {
    command: String,
    timeout: Duration,
}

impl JunieCli {
    pub fn new(config: &ProviderConfig) -> Result<Self, ProviderError> {
        Ok(Self {
            command: config
                .command
                .clone()
                .filter(|command| !command.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_COMMAND.to_owned()),
            timeout: subprocess_timeout(),
        })
    }

    #[cfg(test)]
    fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn args(request: &CompletionRequest) -> Vec<String> {
        let mut args = vec![
            "--task".to_owned(),
            render_prompt(request),
            "--output-format".to_owned(),
            "text".to_owned(),
            "--skip-update-check".to_owned(),
        ];
        if let Some(workspace) = &request.workspace {
            args.push("--project".to_owned());
            args.push(workspace.display().to_string());
        }
        if !request.model.is_empty() && request.model != DEFAULT_MODEL {
            args.push("--model".to_owned());
            args.push(request.model.clone());
        }
        args
    }
}

/// Junie takes one task string, so the system prompt and the conversation are
/// flattened into it.
fn render_prompt(request: &CompletionRequest) -> String {
    let mut parts = Vec::new();
    if let Some(system) = &request.system {
        parts.push(system.clone());
    }
    parts.push(cli_agent::flatten_messages(&request.messages));
    parts.join("\n\n")
}

/// Junie gets the basic environment plus its own `JUNIE_*` settings, never
/// the other providers' API keys.
fn is_forwarded(name: &str) -> bool {
    cli_agent::is_base_env(name) || name.starts_with("JUNIE_")
}

#[async_trait]
impl Provider for JunieCli {
    fn id(&self) -> ProviderId {
        ID
    }

    fn mutates_workspace(&self) -> bool {
        true
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError> {
        let stdout = cli_agent::run(Invocation {
            provider: ID,
            command: &self.command,
            args: Self::args(request),
            stdin: None,
            workspace: request.workspace.as_deref(),
            timeout: self.timeout,
            forwards: is_forwarded,
        })
        .await?;

        let text = stdout.trim().to_owned();
        if text.is_empty() {
            return Err(ProviderError::BadResponse {
                provider: ID,
                detail: "the command printed nothing".to_owned(),
            });
        }
        Ok(Completion {
            text,
            // The CLI does not report token usage in text mode.
            usage: Usage::default(),
            model: request.model.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_headless_command_line() {
        let request = CompletionRequest::new("sonnet", "fix the bug")
            .with_workspace(Some("/work/app".into()));
        let args = JunieCli::args(&request);

        assert_eq!(args[..2], ["--task", "fix the bug"]);
        assert!(args.windows(2).any(|w| w == ["--project", "/work/app"]));
        assert!(args.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(args.contains(&"--skip-update-check".to_owned()));
    }

    #[test]
    fn the_default_model_adds_no_model_flag() {
        let args = JunieCli::args(&CompletionRequest::new("default", "task"));
        assert!(!args.contains(&"--model".to_owned()));
        assert!(!args.contains(&"--project".to_owned()));
    }

    #[test]
    fn system_prompt_and_turns_are_flattened() {
        let mut request = CompletionRequest::new("default", "first").with_system("rules");
        request
            .messages
            .push(crate::providers::Message::assistant("ok"));
        request
            .messages
            .push(crate::providers::Message::user("second"));

        let prompt = render_prompt(&request);

        assert!(prompt.starts_with("rules\n\n"));
        assert!(prompt.contains("User:\nfirst"));
        assert!(prompt.contains("Assistant:\nok"));
        assert!(prompt.ends_with("User:\nsecond"));
    }

    #[test]
    fn other_providers_secrets_are_not_forwarded() {
        for secret in ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "DEEPSEEK_API_KEY"] {
            assert!(!is_forwarded(secret), "{secret} must not be forwarded");
        }
        for needed in ["PATH", "HOME", "JUNIE_API_KEY", "XDG_CONFIG_HOME", "LC_ALL"] {
            assert!(is_forwarded(needed), "{needed} should be forwarded");
        }
    }

    #[cfg(unix)]
    mod subprocess {
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;

        use super::*;

        fn script(dir: &Path, body: &str) -> JunieCli {
            let path = dir.join("fake-junie");
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            JunieCli::new(&ProviderConfig {
                command: Some(path.display().to_string()),
                ..ProviderConfig::default()
            })
            .unwrap()
        }

        #[tokio::test]
        async fn returns_trimmed_stdout_and_runs_in_the_workspace() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(dir.path(), "echo \"  done in $(basename \"$PWD\")  \"");
            let workspace = tempfile::tempdir().unwrap();
            let request = CompletionRequest::new("default", "task")
                .with_workspace(Some(workspace.path().to_path_buf()));

            let completion = provider.complete(&request).await.unwrap();

            let name = workspace.path().file_name().unwrap().to_string_lossy();
            assert_eq!(completion.text, format!("done in {name}"));
        }

        #[tokio::test]
        async fn a_failing_command_reports_its_stderr() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(dir.path(), "echo 'not logged in' >&2; exit 3");

            let error = provider
                .complete(&CompletionRequest::new("default", "task"))
                .await
                .unwrap_err();

            let message = error.to_string();
            assert!(matches!(error, ProviderError::CommandFailed { .. }));
            assert!(message.contains("not logged in"), "{message}");
        }

        #[tokio::test]
        async fn a_missing_binary_is_a_spawn_error() {
            let provider = JunieCli::new(&ProviderConfig {
                command: Some("/nonexistent/junie".to_owned()),
                ..ProviderConfig::default()
            })
            .unwrap();

            let error = provider
                .complete(&CompletionRequest::new("default", "task"))
                .await
                .unwrap_err();

            assert!(matches!(error, ProviderError::Spawn { .. }));
        }

        #[tokio::test]
        async fn a_hung_command_times_out() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(dir.path(), "sleep 30").with_timeout(Duration::from_millis(200));

            let error = provider
                .complete(&CompletionRequest::new("default", "task"))
                .await
                .unwrap_err();

            assert!(matches!(error, ProviderError::Timeout { .. }));
        }
    }
}
