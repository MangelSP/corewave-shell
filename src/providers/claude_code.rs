//! Claude Code (`claude`), run headless as a one-shot subprocess.
//!
//! This lets the orchestrator use the Claude login you already have on the
//! machine instead of an API key. `cwsh` only starts the official binary: it
//! never reads Claude Code's credential files, and it does not pass
//! `ANTHROPIC_*` variables, so the tool signs in the way it always does.
//!
//! The call is pure text, like an API call: no tools (nothing can be read or
//! edited), no settings files, no MCP servers, no skills and no saved session.
//! That keeps your global `CLAUDE.md`, hooks and MCP servers out of planning
//! calls, and keeps `cwsh` traffic out of your Claude Code history.
//!
//! The prompt goes in through stdin (arguments have size limits), and the
//! answer comes back as one JSON object. Its exit status is not enough: a
//! failure such as "Not logged in" exits with 0 and sets `is_error`.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::cli_agent::{self, Invocation};
use super::{
    Completion, CompletionRequest, Provider, ProviderError, Usage, subprocess_timeout, truncate,
};
use crate::config::{ProviderConfig, ProviderId};

const ID: ProviderId = ProviderId::ClaudeCode;
const DEFAULT_COMMAND: &str = "claude";
/// Model name meaning "let Claude Code choose" (no `--model` flag).
const DEFAULT_MODEL: &str = "default";
const MAX_ERROR: usize = 500;

#[derive(Debug)]
pub struct ClaudeCode {
    command: String,
    timeout: Duration,
}

impl ClaudeCode {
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
        let mut args: Vec<String> = [
            "--print",
            "--output-format",
            "json",
            // An empty list switches every built-in tool off.
            "--tools",
            "",
            // No user, project or local settings: hooks and permissions stay
            // out of the call.
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--no-session-persistence",
        ]
        .map(str::to_owned)
        .into();
        if let Some(system) = &request.system {
            args.push("--system-prompt".to_owned());
            args.push(system.clone());
        }
        if !request.model.is_empty() && request.model != DEFAULT_MODEL {
            args.push("--model".to_owned());
            args.push(request.model.clone());
        }
        args
    }
}

/// Only what `cwsh` reads from `claude --output-format json`.
#[derive(Debug, Deserialize)]
struct Reply {
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    result: String,
    #[serde(default)]
    usage: ReplyUsage,
    #[serde(default)]
    total_cost_usd: Option<f64>,
    /// Keyed by the model that answered.
    #[serde(default, rename = "modelUsage")]
    model_usage: BTreeMap<String, IgnoredAny>,
}

#[derive(Debug, Default, Deserialize)]
struct ReplyUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

fn parse(stdout: &str, requested_model: &str) -> Result<Completion, ProviderError> {
    let bad = |detail: String| ProviderError::BadResponse {
        provider: ID,
        detail,
    };
    let reply: Reply = serde_json::from_str(stdout.trim()).map_err(|error| {
        bad(format!(
            "not the JSON that `claude --output-format json` prints ({error}): {}",
            truncate(stdout.trim(), MAX_ERROR)
        ))
    })?;

    if reply.is_error {
        let message = truncate(reply.result.trim(), MAX_ERROR);
        let hint = if message.to_lowercase().contains("not logged in") {
            " (run `claude` once in a terminal to sign in)"
        } else {
            ""
        };
        return Err(bad(format!(
            "Claude Code reported an error: {message}{hint}"
        )));
    }
    let text = reply.result.trim().to_owned();
    if text.is_empty() {
        return Err(bad("Claude Code answered with nothing".to_owned()));
    }
    Ok(Completion {
        text,
        usage: Usage {
            // Cached input is still input the model read.
            input_tokens: reply.usage.input_tokens
                + reply.usage.cache_creation_input_tokens
                + reply.usage.cache_read_input_tokens,
            output_tokens: reply.usage.output_tokens,
            cost_micro_usd: reply.total_cost_usd.map(super::usd_to_micro).unwrap_or(0),
        },
        model: reply
            .model_usage
            .into_keys()
            .next()
            .unwrap_or_else(|| requested_model.to_owned()),
    })
}

/// Claude Code gets the basic environment and its config directory, nothing
/// else: `ANTHROPIC_*` is left out on purpose so the subscription login is
/// used, and the variables a parent Claude Code session sets must not leak in.
fn is_forwarded(name: &str) -> bool {
    cli_agent::is_base_env(name) || name == "CLAUDE_CONFIG_DIR"
}

#[async_trait]
impl Provider for ClaudeCode {
    fn id(&self) -> ProviderId {
        ID
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError> {
        // Nothing is read or written, so the project directory is not needed;
        // running elsewhere keeps a project's own `CLAUDE.md` out of the call.
        let neutral = cli_agent::neutral_dir();
        let stdout = cli_agent::run(Invocation {
            provider: ID,
            command: &self.command,
            args: Self::args(request),
            stdin: Some(cli_agent::flatten_messages(&request.messages)),
            workspace: Some(&neutral),
            timeout: self.timeout,
            forwards: is_forwarded,
        })
        .await?;
        parse(&stdout, &request.model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"{"is_error":false,"result":" hello ","usage":{"input_tokens":2,
        "cache_creation_input_tokens":600,"cache_read_input_tokens":8,"output_tokens":4},
        "modelUsage":{"claude-opus-5-5":{"inputTokens":2}},"total_cost_usd":0.01}"#;

    #[test]
    fn the_call_is_text_only_and_isolated() {
        let args = ClaudeCode::args(&CompletionRequest::new("default", "hi"));
        assert!(args.windows(2).any(|w| w == ["--tools", ""]));
        assert!(args.windows(2).any(|w| w == ["--setting-sources", ""]));
        assert!(args.windows(2).any(|w| w == ["--output-format", "json"]));
        for flag in [
            "--print",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--no-session-persistence",
        ] {
            assert!(args.contains(&flag.to_owned()), "missing {flag}");
        }
        assert!(!args.contains(&"--model".to_owned()));
        assert!(!args.contains(&"--system-prompt".to_owned()));
    }

    #[test]
    fn model_and_system_prompt_become_flags() {
        let request = CompletionRequest::new("claude-opus-5-5", "hi").with_system("be brief");
        let args = ClaudeCode::args(&request);
        assert!(args.windows(2).any(|w| w == ["--model", "claude-opus-5-5"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--system-prompt", "be brief"])
        );
    }

    #[test]
    fn a_good_reply_gives_text_usage_and_model() {
        let completion = parse(OK, "requested").unwrap();
        assert_eq!(completion.text, "hello");
        assert_eq!(completion.usage.input_tokens, 610);
        assert_eq!(completion.usage.output_tokens, 4);
        assert_eq!(completion.model, "claude-opus-5-5");
    }

    #[test]
    fn the_requested_model_is_used_when_none_is_reported() {
        let completion = parse(r#"{"result":"ok"}"#, "requested").unwrap();
        assert_eq!(completion.model, "requested");
        assert_eq!(completion.usage, Usage::default());
    }

    #[test]
    fn is_error_is_a_failure_even_though_the_exit_status_was_zero() {
        let reply = r#"{"is_error":true,"result":"Not logged in · Please run /login"}"#;
        let message = parse(reply, "m").unwrap_err().to_string();
        assert!(message.contains("Not logged in"), "{message}");
        assert!(message.contains("run `claude` once"), "{message}");
    }

    #[test]
    fn output_that_is_not_json_is_reported() {
        let message = parse("Welcome to Claude!", "m").unwrap_err().to_string();
        assert!(message.contains("Welcome to Claude!"), "{message}");
    }

    #[test]
    fn an_empty_answer_is_reported() {
        assert!(parse(r#"{"result":"  "}"#, "m").is_err());
    }

    #[test]
    fn only_the_login_environment_is_forwarded() {
        for name in ["PATH", "HOME", "USER", "LOGNAME", "CLAUDE_CONFIG_DIR"] {
            assert!(is_forwarded(name), "{name} should be forwarded");
        }
        for name in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "OPENAI_API_KEY",
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION_ID",
        ] {
            assert!(!is_forwarded(name), "{name} must not be forwarded");
        }
    }

    #[cfg(unix)]
    mod subprocess {
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;

        use super::*;

        fn script(dir: &Path, body: &str) -> ClaudeCode {
            let path = dir.join("fake-claude");
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            ClaudeCode::new(&ProviderConfig {
                command: Some(path.display().to_string()),
                ..ProviderConfig::default()
            })
            .unwrap()
        }

        #[tokio::test]
        async fn the_prompt_goes_in_through_stdin_and_the_answer_comes_back() {
            let dir = tempfile::tempdir().unwrap();
            let seen = dir.path().join("stdin.txt");
            let provider = script(
                dir.path(),
                &format!("cat > '{}'\ncat <<'EOF'\n{OK}\nEOF", seen.display()),
            );
            let request = CompletionRequest::new("default", "the whole prompt");

            let completion = provider.complete(&request).await.unwrap();

            assert_eq!(completion.text, "hello");
            assert_eq!(std::fs::read_to_string(seen).unwrap(), "the whole prompt");
        }

        #[tokio::test]
        async fn it_runs_in_a_neutral_directory_not_the_project() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(
                dir.path(),
                r#"cat >/dev/null
printf '{"result":"%s"}' "$(pwd -P)""#,
            );
            let project = tempfile::tempdir().unwrap();
            let request = CompletionRequest::new("default", "hi")
                .with_workspace(Some(project.path().to_path_buf()));

            let completion = provider.complete(&request).await.unwrap();

            let neutral = std::env::temp_dir().canonicalize().unwrap();
            assert_eq!(completion.text, neutral.display().to_string());
        }

        #[tokio::test]
        async fn a_long_prompt_does_not_deadlock() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(
                dir.path(),
                &format!("cat >/dev/null\ncat <<'EOF'\n{OK}\nEOF"),
            );
            let request = CompletionRequest::new("default", "x".repeat(2_000_000));

            let completion = provider.complete(&request).await.unwrap();

            assert_eq!(completion.text, "hello");
        }

        #[tokio::test]
        async fn a_login_failure_with_exit_zero_is_an_error() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(
                dir.path(),
                r#"echo '{"is_error":true,"result":"Not logged in"}'"#,
            );

            let error = provider
                .complete(&CompletionRequest::new("default", "hi"))
                .await
                .unwrap_err();

            assert!(matches!(error, ProviderError::BadResponse { .. }));
        }

        #[tokio::test]
        async fn a_failing_command_reports_its_stderr() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(dir.path(), "echo 'boom' >&2; exit 2");

            let error = provider
                .complete(&CompletionRequest::new("default", "hi"))
                .await
                .unwrap_err();

            assert!(matches!(error, ProviderError::CommandFailed { .. }));
            assert!(error.to_string().contains("boom"));
        }

        #[tokio::test]
        async fn a_missing_binary_is_a_spawn_error() {
            let provider = ClaudeCode::new(&ProviderConfig {
                command: Some("/nonexistent/claude".to_owned()),
                ..ProviderConfig::default()
            })
            .unwrap();

            let error = provider
                .complete(&CompletionRequest::new("default", "hi"))
                .await
                .unwrap_err();

            assert!(matches!(error, ProviderError::Spawn { .. }));
        }

        #[tokio::test]
        async fn a_hung_command_times_out() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(dir.path(), "sleep 30").with_timeout(Duration::from_millis(200));

            let error = provider
                .complete(&CompletionRequest::new("default", "hi"))
                .await
                .unwrap_err();

            assert!(matches!(error, ProviderError::Timeout { .. }));
        }

        #[test]
        fn parses_total_cost_usd_into_micro_usd() {
            let json = r#"{
                "is_error": false,
                "result": "ok",
                "total_cost_usd": 0.012345,
                "usage": { "input_tokens": 10, "output_tokens": 5 }
            }"#;
            let completion = parse(json, "default").unwrap();
            assert_eq!(completion.usage.cost_micro_usd, 12_345);
        }
    }
}
