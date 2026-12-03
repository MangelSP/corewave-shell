//! Any server that speaks OpenAI's `/chat/completions`: DeepSeek, OpenAI,
//! Gemini (through its compatible endpoint) and Ollama.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    Completion, CompletionRequest, Provider, ProviderError, Usage, check_status, http_client,
};
use crate::config::{ProviderConfig, ProviderId, Secret};

#[derive(Debug)]
pub struct OpenAiCompat {
    id: ProviderId,
    client: reqwest::Client,
    endpoint: String,
    /// `None` for local servers (Ollama) that need no key.
    api_key: Option<Secret>,
}

impl OpenAiCompat {
    pub fn new(id: ProviderId, config: &ProviderConfig) -> Result<Self, ProviderError> {
        let api_key = if id.uses_api_key() {
            Some(
                config
                    .resolve_api_key()
                    .ok_or(ProviderError::MissingApiKey(id))?,
            )
        } else {
            None
        };
        let base_url = config
            .base_url
            .as_deref()
            .ok_or(ProviderError::Misconfigured {
                provider: id,
                setting: "base_url",
            })?
            .trim_end_matches('/');

        // Ollama serves the OpenAI API under /v1; the others configure it in
        // their base URL already.
        let endpoint = match id {
            ProviderId::Ollama => format!("{base_url}/v1/chat/completions"),
            _ => format!("{base_url}/chat/completions"),
        };

        Ok(Self {
            id,
            client: http_client(id)?,
            endpoint,
            api_key,
        })
    }

    /// OpenAI deprecated `max_tokens` and its newer models reject it; the
    /// other servers still expect the classic name.
    fn max_tokens_field(&self) -> &'static str {
        match self.id {
            ProviderId::Openai => "max_completion_tokens",
            _ => "max_tokens",
        }
    }
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    model: String,
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: ResponseUsage,
}

#[derive(Deserialize)]
struct Choice {
    message: ChoiceMessage,
}

#[derive(Deserialize)]
struct ChoiceMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize, Default)]
struct ResponseUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
}

#[async_trait]
impl Provider for OpenAiCompat {
    fn id(&self) -> ProviderId {
        self.id
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError> {
        let mut messages = Vec::with_capacity(request.messages.len() + 1);
        if let Some(system) = &request.system {
            messages.push(json!({ "role": "system", "content": system }));
        }
        messages.extend(
            request
                .messages
                .iter()
                .map(|m| json!({ "role": m.role.as_str(), "content": m.content })),
        );

        let mut body = Map::new();
        body.insert("model".into(), json!(request.model));
        body.insert("messages".into(), Value::Array(messages));
        body.insert(self.max_tokens_field().into(), json!(request.max_tokens));
        if let Some(temperature) = request.temperature {
            body.insert("temperature".into(), json!(temperature));
        }

        let mut call = self.client.post(&self.endpoint).json(&body);
        if let Some(key) = &self.api_key {
            call = call.bearer_auth(key.expose());
        }
        let response = call
            .send()
            .await
            .map_err(|error| ProviderError::Transport {
                provider: self.id,
                error,
            })?;
        let parsed: Response = check_status(self.id, response)
            .await?
            .json()
            .await
            .map_err(|error| ProviderError::BadResponse {
                provider: self.id,
                detail: error.to_string(),
            })?;

        let text = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.message.content)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| ProviderError::BadResponse {
                provider: self.id,
                detail: "the reply contained no message content".to_owned(),
            })?;

        Ok(Completion {
            text,
            usage: Usage {
                input_tokens: parsed.usage.prompt_tokens,
                output_tokens: parsed.usage.completion_tokens,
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

    const REPLY: &str = r#"{"model":"deepseek-chat","choices":[{"message":{"content":"pong"}}],
        "usage":{"prompt_tokens":7,"completion_tokens":2}}"#;

    fn config(base_url: &str) -> ProviderConfig {
        ProviderConfig {
            enabled: true,
            api_key: Some(Secret::new("sk-test")),
            base_url: Some(base_url.to_owned()),
            ..ProviderConfig::default()
        }
    }

    #[tokio::test]
    async fn sends_bearer_auth_and_parses_the_reply() {
        let server = MockServer::json(200, REPLY).await;
        let provider = OpenAiCompat::new(ProviderId::Deepseek, &config(&server.url())).unwrap();

        let request = CompletionRequest::new("deepseek-chat", "ping").with_system("be brief");
        let completion = provider.complete(&request).await.unwrap();

        assert_eq!(completion.text, "pong");
        assert_eq!(completion.usage.input_tokens, 7);
        assert_eq!(completion.usage.output_tokens, 2);

        let seen = server.requests();
        assert_eq!(seen[0].path, "/chat/completions");
        assert_eq!(seen[0].header("authorization"), Some("Bearer sk-test"));
        let body: serde_json::Value = serde_json::from_str(&seen[0].body).unwrap();
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "ping");
        assert_eq!(body["max_tokens"], CompletionRequest::DEFAULT_MAX_TOKENS);
        assert!(body.get("max_completion_tokens").is_none());
    }

    #[tokio::test]
    async fn openai_uses_max_completion_tokens() {
        let server = MockServer::json(200, REPLY).await;
        let provider = OpenAiCompat::new(ProviderId::Openai, &config(&server.url())).unwrap();

        provider
            .complete(&CompletionRequest::new("gpt-4o", "ping"))
            .await
            .unwrap();

        let body: serde_json::Value = serde_json::from_str(&server.requests()[0].body).unwrap();
        assert!(body.get("max_completion_tokens").is_some());
        assert!(body.get("max_tokens").is_none());
    }

    #[tokio::test]
    async fn ollama_needs_no_key_and_uses_the_v1_path() {
        let server = MockServer::json(200, REPLY).await;
        let config = ProviderConfig {
            enabled: true,
            base_url: Some(server.url()),
            ..ProviderConfig::default()
        };
        let provider = OpenAiCompat::new(ProviderId::Ollama, &config).unwrap();

        provider
            .complete(&CompletionRequest::new("qwen2.5-coder", "ping"))
            .await
            .unwrap();

        let seen = server.requests();
        assert_eq!(seen[0].path, "/v1/chat/completions");
        assert_eq!(seen[0].header("authorization"), None);
    }

    #[tokio::test]
    async fn a_null_message_is_a_bad_response() {
        let server = MockServer::json(200, r#"{"choices":[{"message":{"content":null}}]}"#).await;
        let provider = OpenAiCompat::new(ProviderId::Deepseek, &config(&server.url())).unwrap();

        let error = provider
            .complete(&CompletionRequest::new("m", "hi"))
            .await
            .unwrap_err();

        assert!(matches!(error, ProviderError::BadResponse { .. }));
    }

    #[tokio::test]
    async fn http_errors_are_reported_with_the_status() {
        let server = MockServer::json(401, r#"{"error":"bad key"}"#).await;
        let provider = OpenAiCompat::new(ProviderId::Gemini, &config(&server.url())).unwrap();

        let error = provider
            .complete(&CompletionRequest::new("m", "hi"))
            .await
            .unwrap_err();

        assert!(matches!(
            error,
            ProviderError::Api {
                provider: ProviderId::Gemini,
                status: 401,
                ..
            }
        ));
    }

    #[test]
    fn keyed_providers_require_a_key() {
        let config = ProviderConfig {
            enabled: true,
            base_url: Some("http://x".to_owned()),
            ..ProviderConfig::default()
        };
        assert!(matches!(
            OpenAiCompat::new(ProviderId::Openai, &config),
            Err(ProviderError::MissingApiKey(ProviderId::Openai))
        ));
    }
}
