//! AI backends behind one small trait.
//!
//! - [`anthropic`]: the Messages API (the orchestrator, and optionally workers).
//! - [`openai_compat`]: any `/chat/completions` server: DeepSeek, OpenAI,
//!   Gemini (its compatible endpoint) and Ollama.
//! - [`junie_cli`]: JetBrains Junie CLI run as a subprocess.
//! - [`claude_code`]: Claude Code run headless, with your existing login.
//! - [`antigravity`]: Google Antigravity (`agy`), headless, with its own sign-in.
//!   Subprocess providers share [`cli_agent`].
//!
//! Providers only know how to turn a [`CompletionRequest`] into a
//! [`Completion`]. Queuing, concurrency limits and hot-swapping live in
//! `runtime`.

pub mod anthropic;
pub mod antigravity;
pub mod claude_code;
pub(crate) mod cli_agent;
pub mod junie_cli;
pub mod openai_compat;
#[cfg(test)]
pub(crate) mod testutil;
pub mod typesafe;

use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;

use crate::config::{ProviderConfig, ProviderId};

/// Applies to HTTP providers. Generous because reasoning models are slow.
const HTTP_TIMEOUT: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Applies to subprocess providers (an agent may edit files for a while).
const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(900);
/// Error bodies are echoed to the user; keep them short.
const MAX_ERROR_BODY: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRole {
    User,
    Assistant,
}

impl ChatRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: ChatRole,
    pub content: String,
}

impl Message {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
        }
    }
}

/// One provider-neutral request.
#[derive(Debug, Clone, PartialEq)]
pub struct CompletionRequest {
    pub model: String,
    pub system: Option<String>,
    pub messages: Vec<Message>,
    pub max_tokens: u32,
    pub temperature: Option<f32>,
    /// Directory an agentic provider (Junie) works in. Ignored by HTTP APIs.
    pub workspace: Option<PathBuf>,
}

impl CompletionRequest {
    pub const DEFAULT_MAX_TOKENS: u32 = 4096;

    /// A single-turn request.
    pub fn new(model: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self::chat(model, vec![Message::user(prompt)])
    }

    /// A multi-turn request.
    pub fn chat(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            system: None,
            messages,
            max_tokens: Self::DEFAULT_MAX_TOKENS,
            temperature: None,
            workspace: None,
        }
    }

    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    pub fn with_workspace(mut self, workspace: Option<PathBuf>) -> Self {
        self.workspace = workspace;
        self
    }
}

/// Token counts and optional cost as reported by the provider. Zero means "not reported".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micro_usd: u64,
}

/// Converts a USD float (e.g. `total_cost_usd` from Claude Code) to micro-USD.
pub fn usd_to_micro(usd: f64) -> u64 {
    if !usd.is_finite() || usd <= 0.0 {
        0
    } else {
        (usd * 1_000_000.0).round() as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub text: String,
    pub usage: Usage,
    /// Model the provider says it used (may differ from the one requested).
    pub model: String,
}

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("provider `{0}` is disabled (enable it in the config)")]
    Disabled(ProviderId),

    #[error("no API key for `{0}` (run /login or set its api_key_env variable)")]
    MissingApiKey(ProviderId),

    #[error("provider `{provider}` is missing `{setting}` in the config")]
    Misconfigured {
        provider: ProviderId,
        setting: &'static str,
    },

    #[error("request to `{provider}` failed: {error}")]
    Transport {
        provider: ProviderId,
        error: reqwest::Error,
    },

    #[error("`{provider}` returned HTTP {status}: {body}")]
    Api {
        provider: ProviderId,
        status: u16,
        body: String,
    },

    #[error("unexpected response from `{provider}`: {detail}")]
    BadResponse {
        provider: ProviderId,
        detail: String,
    },

    #[error("could not run `{command}`: {error}")]
    Spawn {
        command: String,
        error: std::io::Error,
    },

    #[error("`{command}` exited with {status}: {stderr}")]
    CommandFailed {
        command: String,
        status: String,
        stderr: String,
    },

    #[error("`{provider}` did not answer within {seconds}s")]
    Timeout { provider: ProviderId, seconds: u64 },
}

impl ProviderError {
    /// True for trouble that is about the provider right now (rate limit,
    /// server error, network, timeout), where asking another provider is
    /// reasonable. False for a bad key, a bad request, a missing setting, or
    /// an answer the tool gave but could not be used: a different provider
    /// would not fix those, and hiding them would hide a real problem.
    pub fn is_failover_worthy(&self) -> bool {
        match self {
            Self::Api { status, .. } => matches!(status, 408 | 429) || *status >= 500,
            Self::Transport { .. } | Self::Timeout { .. } => true,
            _ => false,
        }
    }
}

#[async_trait]
pub trait Provider: Send + Sync + Debug {
    fn id(&self) -> ProviderId;

    /// True when a request can modify files in `request.workspace`, so two of
    /// them must never run in the same directory at once.
    fn mutates_workspace(&self) -> bool {
        false
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError>;
}

/// Builds the provider for `id` from its config section.
pub fn build(id: ProviderId, config: &ProviderConfig) -> Result<Arc<dyn Provider>, ProviderError> {
    if !config.enabled {
        return Err(ProviderError::Disabled(id));
    }
    let provider: Arc<dyn Provider> = match id {
        ProviderId::Anthropic => Arc::new(anthropic::Anthropic::new(config)?),
        ProviderId::Deepseek | ProviderId::Openai | ProviderId::Gemini | ProviderId::Ollama => {
            Arc::new(openai_compat::OpenAiCompat::new(id, config)?)
        }
        ProviderId::Junie => Arc::new(junie_cli::JunieCli::new(config)?),
        ProviderId::ClaudeCode => Arc::new(claude_code::ClaudeCode::new(config)?),
        ProviderId::Antigravity => Arc::new(antigravity::Antigravity::new(config)?),
    };
    Ok(provider)
}

pub(crate) fn http_client(provider: ProviderId) -> Result<reqwest::Client, ProviderError> {
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|error| ProviderError::Transport { provider, error })
}

/// Turns a non-2xx response into [`ProviderError::Api`].
pub(crate) async fn check_status(
    provider: ProviderId,
    response: reqwest::Response,
) -> Result<reqwest::Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    Err(ProviderError::Api {
        provider,
        status: status.as_u16(),
        body: truncate(body.trim(), MAX_ERROR_BODY),
    })
}

pub(crate) fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max_chars).collect();
    cut.push('…');
    cut
}

pub(crate) fn subprocess_timeout() -> Duration {
    SUBPROCESS_TIMEOUT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_provider_is_not_built() {
        let config = ProviderConfig::default();
        let error = build(ProviderId::Deepseek, &config).unwrap_err();
        assert!(matches!(
            error,
            ProviderError::Disabled(ProviderId::Deepseek)
        ));
    }

    #[test]
    fn only_trouble_with_the_provider_itself_is_worth_failing_over() {
        let api = |status| ProviderError::Api {
            provider: ProviderId::Openai,
            status,
            body: String::new(),
        };
        for status in [408, 429, 500, 502, 503, 529] {
            assert!(api(status).is_failover_worthy(), "{status}");
        }
        for status in [400, 401, 403, 404, 422] {
            assert!(!api(status).is_failover_worthy(), "{status}");
        }
        let timeout = ProviderError::Timeout {
            provider: ProviderId::Ollama,
            seconds: 1,
        };
        assert!(timeout.is_failover_worthy());
        assert!(!ProviderError::MissingApiKey(ProviderId::Openai).is_failover_worthy());
        assert!(!ProviderError::Disabled(ProviderId::Openai).is_failover_worthy());
        let bad = ProviderError::BadResponse {
            provider: ProviderId::Openai,
            detail: String::new(),
        };
        assert!(!bad.is_failover_worthy());
    }

    #[test]
    fn truncate_is_char_safe() {
        assert_eq!(truncate("héllo", 10), "héllo");
        assert_eq!(truncate("héllo wörld", 5), "héllo…");
    }
}
