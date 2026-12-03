//! Google Antigravity (`agy`), run headless as a one-shot subprocess.
//!
//! It uses the sign-in the Antigravity CLI already has, so there is no key
//! here, and `cwsh` never reads its credential files. When a `workspace` is
//! given, `agy` runs in that directory with `--mode accept-edits` and
//! `--dangerously-skip-permissions` so it can read and edit project files;
//! [`Provider::mutates_workspace`] is therefore true and the runtime serializes
//! requests per directory. Without a `workspace`, it runs in `--mode plan`
//! from a neutral directory (text-only).
//!
//! Two things to know. The prompt must go in as an argument (`agy` does not
//! read stdin), so a prompt too large for one command-line argument is refused
//! with a clear error. And every call carries a large fixed context of its own
//! (about 40k tokens for a one-word answer), so `/cost` will show it as
//! expensive: use it where that is worth it.

use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use super::cli_agent::{self, Invocation, render_prompt};
use super::{
    Completion, CompletionRequest, Provider, ProviderError, Usage, subprocess_timeout, truncate,
};
use crate::config::{ProviderConfig, ProviderId};

const ID: ProviderId = ProviderId::Antigravity;
const DEFAULT_COMMAND: &str = "agy";
/// Model name meaning "let Antigravity choose" (no `--model` flag).
const DEFAULT_MODEL: &str = "default";
/// One command-line argument cannot exceed 128 KiB on Linux.
const MAX_PROMPT_BYTES: usize = 100_000;
const MAX_ERROR: usize = 500;

#[derive(Debug)]
pub struct Antigravity {
    command: String,
    timeout: Duration,
}

impl Antigravity {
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

    fn args(request: &CompletionRequest, prompt: String) -> Vec<String> {
        let mut args: Vec<String> = vec![
            "--print".to_owned(),
            prompt,
            "--output-format".to_owned(),
            "json".to_owned(),
            "--disable-slash-commands".to_owned(),
        ];
        if request.workspace.is_some() {
            args.push("--mode".to_owned());
            args.push("accept-edits".to_owned());
            args.push("--dangerously-skip-permissions".to_owned());
        } else {
            // Text-only when no workspace is provided.
            args.push("--mode".to_owned());
            args.push("plan".to_owned());
        }
        if !request.model.is_empty() && request.model != DEFAULT_MODEL {
            args.push("--model".to_owned());
            args.push(request.model.clone());
        }
        args
    }
}

/// Only what `cwsh` reads from `agy --output-format json`.
#[derive(Debug, Deserialize)]
struct Reply {
    #[serde(default)]
    status: String,
    #[serde(default)]
    response: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    usage: ReplyUsage,
}

#[derive(Debug, Default, Deserialize)]
struct ReplyUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_read_tokens: u64,
    /// Includes the thinking tokens.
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
            "not the JSON that `agy --output-format json` prints ({error}): {}",
            truncate(stdout.trim(), MAX_ERROR)
        ))
    })?;

    if !reply.status.eq_ignore_ascii_case("success") {
        let why = reply.error.unwrap_or(reply.status);
        return Err(bad(format!(
            "Antigravity reported an error: {}",
            truncate(why.trim(), MAX_ERROR)
        )));
    }
    let text = reply.response.trim().to_owned();
    if text.is_empty() {
        return Err(bad("Antigravity answered with nothing".to_owned()));
    }
    Ok(Completion {
        text,
        usage: Usage {
            input_tokens: reply.usage.input_tokens + reply.usage.cache_read_tokens,
            output_tokens: reply.usage.output_tokens,
            cost_micro_usd: 0,
        },
        // It does not say which model answered.
        model: requested_model.to_owned(),
    })
}

/// The basic environment and nothing else, so other providers' keys stay out.
fn is_forwarded(name: &str) -> bool {
    cli_agent::is_base_env(name)
}

#[async_trait]
impl Provider for Antigravity {
    fn id(&self) -> ProviderId {
        ID
    }

    fn mutates_workspace(&self) -> bool {
        true
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError> {
        let prompt = render_prompt(request);
        if prompt.len() > MAX_PROMPT_BYTES {
            return Err(ProviderError::BadResponse {
                provider: ID,
                detail: format!(
                    "the prompt is {} bytes; `agy` takes it as a command-line argument, which \
                     holds about {MAX_PROMPT_BYTES}. Use a provider that takes long prompts, \
                     or /clear the conversation.",
                    prompt.len()
                ),
            });
        }
        let neutral = cli_agent::neutral_dir();
        let stdout = cli_agent::run(Invocation {
            provider: ID,
            command: &self.command,
            args: Self::args(request, prompt),
            stdin: None,
            workspace: request.workspace.as_deref().or(Some(&neutral)),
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

    const OK: &str = r#"{"conversation_id":"c1","status":"SUCCESS","response":" OK\n",
        "duration_seconds":9.0,"num_turns":1,
        "usage":{"input_tokens":39484,"output_tokens":1012,"thinking_tokens":1010,
        "cache_read_tokens":16,"total_tokens":40496}}"#;

    #[test]
    fn without_workspace_the_call_is_text_only_and_the_prompt_is_an_argument() {
        let request = CompletionRequest::new("default", "hi");
        let args = Antigravity::args(&request, "the prompt".to_owned());

        assert!(args.windows(2).any(|w| w == ["--print", "the prompt"]));
        assert!(args.windows(2).any(|w| w == ["--output-format", "json"]));
        assert!(args.windows(2).any(|w| w == ["--mode", "plan"]));
        assert!(!args.contains(&"--dangerously-skip-permissions".to_owned()));
        assert!(args.contains(&"--disable-slash-commands".to_owned()));
        assert!(!args.contains(&"--model".to_owned()));
    }

    #[test]
    fn with_workspace_the_call_allows_edits() {
        let request =
            CompletionRequest::new("default", "hi").with_workspace(Some("/work/app".into()));
        let args = Antigravity::args(&request, "the prompt".to_owned());

        assert!(args.windows(2).any(|w| w == ["--mode", "accept-edits"]));
        assert!(args.contains(&"--dangerously-skip-permissions".to_owned()));
        assert!(!args.windows(2).any(|w| w == ["--mode", "plan"]));
    }

    #[test]
    fn antigravity_declares_workspace_mutation() {
        let provider = Antigravity::new(&ProviderConfig::default()).unwrap();
        assert!(provider.mutates_workspace());
    }

    #[test]
    fn a_model_becomes_a_flag() {
        let request = CompletionRequest::new("some-model", "hi");
        let args = Antigravity::args(&request, "p".to_owned());
        assert!(args.windows(2).any(|w| w == ["--model", "some-model"]));
    }

    #[test]
    fn a_good_reply_gives_text_and_usage() {
        let completion = parse(OK, "default").unwrap();
        assert_eq!(completion.text, "OK");
        assert_eq!(completion.usage.input_tokens, 39_500);
        assert_eq!(completion.usage.output_tokens, 1_012);
        assert_eq!(completion.model, "default");
    }

    #[test]
    fn an_error_status_reports_the_reason() {
        let reply = r#"{"status":"ERROR","response":"","error":"Error: empty prompt."}"#;
        let message = parse(reply, "default").unwrap_err().to_string();
        assert!(message.contains("empty prompt"), "{message}");
    }

    #[test]
    fn output_that_is_not_json_and_empty_answers_are_reported() {
        let message = parse("Welcome!", "m").unwrap_err().to_string();
        assert!(message.contains("Welcome!"), "{message}");
        assert!(parse(r#"{"status":"SUCCESS","response":" "}"#, "m").is_err());
    }

    #[test]
    fn only_the_basic_environment_is_forwarded() {
        assert!(is_forwarded("HOME"));
        assert!(!is_forwarded("ANTHROPIC_API_KEY"));
        assert!(!is_forwarded("GEMINI_API_KEY"));
    }

    #[cfg(unix)]
    mod subprocess {
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;

        use super::*;

        fn script(dir: &Path, body: &str) -> Antigravity {
            let path = dir.join("fake-agy");
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            Antigravity::new(&ProviderConfig {
                command: Some(path.display().to_string()),
                ..ProviderConfig::default()
            })
            .unwrap()
        }

        #[tokio::test]
        async fn the_prompt_arrives_as_an_argument_and_the_answer_comes_back() {
            let dir = tempfile::tempdir().unwrap();
            let seen = dir.path().join("args.txt");
            let provider = script(
                dir.path(),
                &format!(
                    "printf '%s\\n' \"$@\" > '{}'\ncat <<'EOF'\n{OK}\nEOF",
                    seen.display()
                ),
            );
            let request = CompletionRequest::new("default", "do it").with_system("rules");

            let completion = provider.complete(&request).await.unwrap();

            assert_eq!(completion.text, "OK");
            let args = std::fs::read_to_string(seen).unwrap();
            assert!(args.contains("rules\n\ndo it"), "{args}");
        }

        #[tokio::test]
        async fn with_workspace_it_runs_in_the_project_directory() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(
                dir.path(),
                r#"printf '{"status":"SUCCESS","response":"%s"}' "$(pwd -P)""#,
            );
            let project = tempfile::tempdir().unwrap();
            let request = CompletionRequest::new("default", "hi")
                .with_workspace(Some(project.path().to_path_buf()));

            let completion = provider.complete(&request).await.unwrap();

            assert_eq!(
                completion.text,
                project.path().canonicalize().unwrap().display().to_string()
            );
        }

        #[tokio::test]
        async fn without_workspace_it_runs_in_a_neutral_directory() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(
                dir.path(),
                r#"printf '{"status":"SUCCESS","response":"%s"}' "$(pwd -P)""#,
            );
            let request = CompletionRequest::new("default", "hi");

            let completion = provider.complete(&request).await.unwrap();

            let neutral = std::env::temp_dir().canonicalize().unwrap();
            assert_eq!(completion.text, neutral.display().to_string());
        }

        #[tokio::test]
        async fn a_prompt_too_big_for_an_argument_is_refused_before_running() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(dir.path(), "echo should-not-run");
            let request = CompletionRequest::new("default", "x".repeat(200_000));

            let error = provider.complete(&request).await.unwrap_err();

            assert!(matches!(error, ProviderError::BadResponse { .. }));
            assert!(
                error.to_string().contains("command-line argument"),
                "{error}"
            );
        }

        #[tokio::test]
        async fn a_failing_command_reports_its_stderr() {
            let dir = tempfile::tempdir().unwrap();
            let provider = script(dir.path(), "echo 'error: not signed in' >&2; exit 1");

            let error = provider
                .complete(&CompletionRequest::new("default", "hi"))
                .await
                .unwrap_err();

            assert!(matches!(error, ProviderError::CommandFailed { .. }));
            assert!(error.to_string().contains("not signed in"), "{error}");
        }

        #[tokio::test]
        async fn a_missing_binary_is_a_spawn_error() {
            let provider = Antigravity::new(&ProviderConfig {
                command: Some("/nonexistent/agy".to_owned()),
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
    }
}
