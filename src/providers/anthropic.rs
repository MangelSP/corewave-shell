//! Anthropic Messages API (`POST {base_url}/v1/messages`).

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;

use super::{
    Completion, CompletionRequest, Provider, ProviderError, Usage, check_status, http_client,
};
use crate::config::{ProviderConfig, ProviderId, Secret};

const API_VERSION: &str = "2023-06-01";
const ID: ProviderId = ProviderId::Anthropic;

#[derive(Debug)]
pub struct Anthropic {
    client: reqwest::Client,
    endpoint: String,
    api_key: Secret,
}

impl Anthropic {
    pub fn new(config: &ProviderConfig) -> Result<Self, ProviderError> {
        let api_key = config
            .resolve_api_key()
            .ok_or(ProviderError::MissingApiKey(ID))?;
        let base_url = config
            .base_url
            .as_deref()
            .ok_or(ProviderError::Misconfigured {
                provider: ID,
                setting: "base_url",
            })?;
        Ok(Self {
            client: http_client(ID)?,
            endpoint: format!("{}/v1/messages", base_url.trim_end_matches('/')),
            api_key,
        })
    }
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    content: Vec<Block>,
    #[serde(default)]
    model: String,
    #[serde(default)]
    usage: ResponseUsage,
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize, Default)]
struct ResponseUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

#[async_trait]
impl Provider for Anthropic {
    fn id(&self) -> ProviderId {
        ID
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError> {
        let messages: Vec<_> = request
            .messages
            .iter()
            .map(|m| json!({ "role": m.role.as_str(), "content": m.content }))
            .collect();

        let mut body = json!({
            "model": request.model,
            "max_tokens": request.max_tokens,
            "messages": messages,
        });
        if let Some(system) = &request.system {
            body["system"] = json!(system);
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }

        let transport = |error| ProviderError::Transport {
            provider: ID,
            error,
        };
        let response = self
            .client
            .post(&self.endpoint)
            .header("x-api-key", self.api_key.expose())
            .header("anthropic-version", API_VERSION)
            .json(&body)
            .send()
            .await
            .map_err(transport)?;
        let parsed: Response = check_status(ID, response)
            .await?
            .json()
            .await
            .map_err(|error| ProviderError::BadResponse {
                provider: ID,
                detail: error.to_string(),
            })?;

        // The reply is a list of blocks; only `text` blocks carry the answer.
        let text: String = parsed
            .content
            .iter()
            .filter(|block| block.kind == "text")
            .map(|block| block.text.as_str())
            .collect();
        if text.is_empty() {
            return Err(ProviderError::BadResponse {
                provider: ID,
                detail: "the reply contained no text".to_owned(),
            });
        }

        Ok(Completion {
            text,
            usage: Usage {
                input_tokens: parsed.usage.input_tokens,
                output_tokens: parsed.usage.output_tokens,
                cost_micro_usd: 0,
            },
            model: if parsed.model.is_empty() {
                request.model.clone()
            } else {
                parsed.model
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::testutil::MockServer;

    fn config(base_url: &str) -> ProviderConfig {
        ProviderConfig {
            enabled: true,
            api_key: Some(Secret::new("sk-ant-test")),
            base_url: Some(base_url.to_owned()),
            ..ProviderConfig::default()
        }
    }

    #[tokio::test]
    async fn sends_the_messages_request_and_parses_text_and_usage() {
        let server = MockServer::json(
            200,
            r#"{"model":"claude-opus-5-5","content":[{"type":"text","text":"Hello "},
                {"type":"tool_use","name":"x"},{"type":"text","text":"world"}],
                "usage":{"input_tokens":12,"output_tokens":3}}"#,
        )
        .await;
        let provider = Anthropic::new(&config(&server.url())).unwrap();

        let request = CompletionRequest::new("claude-opus-5-5", "hi")
            .with_system("be brief")
            .with_max_tokens(100);
        let completion = provider.complete(&request).await.unwrap();

        assert_eq!(completion.text, "Hello world");
        assert_eq!(completion.usage.input_tokens, 12);
        assert_eq!(completion.usage.output_tokens, 3);

        let seen = server.requests();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].path, "/v1/messages");
        assert_eq!(seen[0].header("x-api-key"), Some("sk-ant-test"));
        assert_eq!(seen[0].header("anthropic-version"), Some(API_VERSION));
        let body: serde_json::Value = serde_json::from_str(&seen[0].body).unwrap();
        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(body["system"], "be brief");
        assert_eq!(body["max_tokens"], 100);
        assert_eq!(body["messages"][0]["role"], "user");
        assert!(body.get("temperature").is_none());
    }

    #[tokio::test]
    async fn http_errors_carry_status_and_body_but_never_the_key() {
        let server = MockServer::json(429, r#"{"error":"rate limited"}"#).await;
        let provider = Anthropic::new(&config(&server.url())).unwrap();

        let error = provider
            .complete(&CompletionRequest::new("m", "hi"))
            .await
            .unwrap_err();

        assert!(matches!(error, ProviderError::Api { status: 429, .. }));
        let message = error.to_string();
        assert!(message.contains("rate limited"));
        assert!(!message.contains("sk-ant-test"));
    }

    #[tokio::test]
    async fn a_reply_without_text_is_an_error() {
        let server = MockServer::json(200, r#"{"content":[],"usage":{}}"#).await;
        let provider = Anthropic::new(&config(&server.url())).unwrap();

        let error = provider
            .complete(&CompletionRequest::new("m", "hi"))
            .await
            .unwrap_err();

        assert!(matches!(error, ProviderError::BadResponse { .. }));
    }

    #[test]
    fn requires_an_api_key() {
        let config = ProviderConfig {
            enabled: true,
            base_url: Some("http://x".to_owned()),
            ..ProviderConfig::default()
        };
        assert!(matches!(
            Anthropic::new(&config),
            Err(ProviderError::MissingApiKey(ProviderId::Anthropic))
        ));
    }

    #[test]
    fn debug_output_hides_the_key() {
        let provider = Anthropic::new(&config("http://x")).unwrap();
        assert!(!format!("{provider:?}").contains("sk-ant-test"));
    }
}
