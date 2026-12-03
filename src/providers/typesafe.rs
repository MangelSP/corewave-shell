//! TypeSafe AI System One (`jev`) decision client.
//!
//! Unlike autoregressive text models, System One models evaluate an application
//! `state` and answer typed questions (`noul`, `choice`, `score`) in a single
//! parallel pass with calibrated probabilities. `cwsh` uses this as a fast,
//! zero-hallucination decision layer (intent routing, risk gating, untrusted
//! content screening) rather than as a generative `coder` or `orchestrator`.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::Usage;
use crate::config::SystemOneConfig;

const DEFAULT_PATH: &str = "/v1/systemone";
const MAX_ERROR_BODY: usize = 500;

/// A typed question sent to `POST /v1/systemone`.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Question {
    Noul {
        instructions: String,
    },
    Choice {
        instructions: String,
        choices: Vec<String>,
    },
    Score {
        instructions: String,
        min: i32,
        max: i32,
    },
}

impl Question {
    pub fn noul(instructions: impl Into<String>) -> Self {
        Self::Noul {
            instructions: instructions.into(),
        }
    }

    pub fn choice(instructions: impl Into<String>, choices: Vec<String>) -> Self {
        Self::Choice {
            instructions: instructions.into(),
            choices,
        }
    }
}

/// A typed answer returned by `POST /v1/systemone`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Answer {
    Noul {
        noul: f64,
    },
    Choice {
        choice: String,
        #[serde(default)]
        probabilities: BTreeMap<String, f64>,
    },
    Score {
        score: f64,
    },
}

impl Answer {
    pub fn as_noul(&self) -> Option<f64> {
        match self {
            Self::Noul { noul } => Some(*noul),
            _ => None,
        }
    }

    pub fn as_choice(&self) -> Option<&str> {
        match self {
            Self::Choice { choice, .. } => Some(choice.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SystemOneResponse {
    pub model: String,
    pub answers: BTreeMap<String, Answer>,
    pub usage: Usage,
}

#[derive(Debug, thiserror::Error)]
pub enum SystemOneError {
    #[error("system_one is disabled")]
    Disabled,
    #[error("no API key for `system_one` (set TYPESAFE_API_KEY or system_one.api_key)")]
    MissingApiKey,
    #[error("system_one request failed: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("system_one returned HTTP {status}: {body}")]
    Api { status: u16, body: String },
    #[error("unexpected response from system_one: {0}")]
    BadResponse(String),
}

/// Abstraction over Jev so tests can run without hitting the network.
#[async_trait]
pub trait DecisionEngine: Send + Sync + Debug {
    async fn decide(
        &self,
        state: &str,
        questions: BTreeMap<String, Question>,
    ) -> Result<SystemOneResponse, SystemOneError>;
}

#[derive(Debug, Clone)]
pub struct SystemOneClient {
    client: reqwest::Client,
    endpoint: String,
    api_key: String,
    model: String,
}

impl SystemOneClient {
    pub fn from_config(config: &SystemOneConfig) -> Result<Self, SystemOneError> {
        if !config.enabled {
            return Err(SystemOneError::Disabled);
        }
        let api_key = config
            .resolve_api_key()
            .ok_or(SystemOneError::MissingApiKey)?
            .expose()
            .to_owned();
        let timeout = Duration::from_secs(config.timeout_secs.max(1));
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        let base = config.base_url.trim_end_matches('/');
        let endpoint = format!("{base}{DEFAULT_PATH}");
        Ok(Self {
            client,
            endpoint,
            api_key,
            model: config.model.clone(),
        })
    }
}

#[derive(Serialize)]
struct RequestBody<'a> {
    model: &'a str,
    state: &'a str,
    questions: BTreeMap<String, Question>,
}

#[derive(Deserialize)]
struct RawResponse {
    #[serde(default)]
    model: String,
    #[serde(default)]
    answers: BTreeMap<String, Answer>,
    #[serde(default)]
    usage: RawUsage,
}

#[derive(Default, Deserialize)]
struct RawUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

#[async_trait]
impl DecisionEngine for SystemOneClient {
    async fn decide(
        &self,
        state: &str,
        questions: BTreeMap<String, Question>,
    ) -> Result<SystemOneResponse, SystemOneError> {
        let body = RequestBody {
            model: &self.model,
            state,
            questions,
        };
        let response = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(SystemOneError::Api {
                status: status.as_u16(),
                body: super::truncate(text.trim(), MAX_ERROR_BODY),
            });
        }

        let raw: RawResponse = response
            .json()
            .await
            .map_err(|err| SystemOneError::BadResponse(err.to_string()))?;

        Ok(SystemOneResponse {
            model: if raw.model.is_empty() {
                self.model.clone()
            } else {
                raw.model
            },
            answers: raw.answers,
            usage: Usage {
                input_tokens: raw.usage.input_tokens,
                output_tokens: raw.usage.output_tokens,
                cost_micro_usd: 0,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Secret;
    use crate::providers::testutil::MockServer;

    fn test_config(base_url: String, key: &str) -> SystemOneConfig {
        SystemOneConfig {
            enabled: true,
            api_key: Some(Secret::new(key)),
            api_key_env: None,
            base_url,
            model: "jev-latest".to_owned(),
            timeout_secs: 5,
        }
    }

    #[tokio::test]
    async fn sends_bearer_auth_and_parses_typed_answers() {
        let server = MockServer::json(
            200,
            r#"{
                "model": "jev-1.14.0",
                "answers": {
                    "intent": {
                        "type": "choice",
                        "choice": "chat",
                        "probabilities": {"chat": 0.94, "execute": 0.06}
                    },
                    "is_high_risk": {
                        "type": "noul",
                        "noul": 0.02
                    },
                    "confidence": {
                        "type": "score",
                        "score": 9.0
                    }
                },
                "usage": {"input_tokens": 42, "output_tokens": 8}
            }"#,
        )
        .await;

        let client =
            SystemOneClient::from_config(&test_config(server.url(), "secret-jev")).unwrap();
        let questions = BTreeMap::from([
            (
                "intent".to_owned(),
                Question::choice("Classify intent", vec!["chat".into(), "execute".into()]),
            ),
            ("is_high_risk".to_owned(), Question::noul("High risk?")),
        ]);

        let reply = client.decide("Hola!", questions).await.unwrap();

        assert_eq!(reply.model, "jev-1.14.0");
        assert_eq!(reply.answers["intent"].as_choice(), Some("chat"));
        assert_eq!(reply.answers["is_high_risk"].as_noul(), Some(0.02));
        assert_eq!(reply.usage.input_tokens, 42);
        assert_eq!(reply.usage.output_tokens, 8);

        let recorded = server.requests();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].method, "POST");
        assert_eq!(recorded[0].path, "/v1/systemone");
        assert_eq!(
            recorded[0].header("authorization"),
            Some("Bearer secret-jev")
        );
        assert!(recorded[0].body.contains("\"model\":\"jev-latest\""));
        assert!(recorded[0].body.contains("\"state\":\"Hola!\""));
    }

    #[tokio::test]
    async fn http_error_surfaces_status_and_never_leaks_key() {
        let server = MockServer::json(429, "rate limit exceeded").await;
        let client =
            SystemOneClient::from_config(&test_config(server.url(), "secret-jev")).unwrap();

        let err = client
            .decide("hi", BTreeMap::from([("q".into(), Question::noul("?"))]))
            .await
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("429"), "{msg}");
        assert!(msg.contains("rate limit exceeded"), "{msg}");
        assert!(!msg.contains("secret-jev"), "{msg}");
    }

    #[test]
    fn disabled_or_missing_key_is_rejected() {
        let disabled = SystemOneConfig::default();
        assert!(matches!(
            SystemOneClient::from_config(&disabled).unwrap_err(),
            SystemOneError::Disabled
        ));

        let no_key = SystemOneConfig {
            enabled: true,
            api_key: None,
            api_key_env: None,
            ..SystemOneConfig::default()
        };
        assert!(matches!(
            SystemOneClient::from_config(&no_key).unwrap_err(),
            SystemOneError::MissingApiKey
        ));
    }
}
