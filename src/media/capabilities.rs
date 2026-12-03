//! Provider & model multimodal capabilities.
//!
//! Explicitly separates what a model supports from what the CLI/API adapter
//! can actually transmit (for example, `claude_code` runs with `--tools ""`
//! as a text-only planner, whereas `anthropic` API accepts image blocks).

use crate::config::ProviderId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCapabilities {
    pub supports_text: bool,
    pub supports_images: bool,
    pub supports_documents: bool,
    pub supports_video: bool,
    pub supports_audio: bool,
    pub supports_structured_input: bool,
    pub max_input_size: Option<usize>,
}

impl Default for ModelCapabilities {
    fn default() -> Self {
        Self {
            supports_text: true,
            supports_images: false,
            supports_documents: false,
            supports_video: false,
            supports_audio: false,
            supports_structured_input: false,
            max_input_size: None,
        }
    }
}

pub fn capabilities_for(provider: ProviderId, model: &str) -> ModelCapabilities {
    let lower = model.to_ascii_lowercase();
    match provider {
        ProviderId::Anthropic => ModelCapabilities {
            supports_text: true,
            supports_images: true,
            supports_documents: true,
            supports_structured_input: true,
            ..ModelCapabilities::default()
        },
        ProviderId::Openai => ModelCapabilities {
            supports_text: true,
            supports_images: lower.contains("gpt-4o") || lower.contains("vision"),
            supports_structured_input: true,
            ..ModelCapabilities::default()
        },
        ProviderId::Gemini => ModelCapabilities {
            supports_text: true,
            supports_images: lower.contains("gemini"),
            supports_video: lower.contains("gemini-2") || lower.contains("gemini-1.5"),
            supports_audio: lower.contains("gemini-2") || lower.contains("gemini-1.5"),
            ..ModelCapabilities::default()
        },
        // CLI-only / text-only adapters in cwsh:
        ProviderId::ClaudeCode => ModelCapabilities {
            supports_text: true,
            supports_structured_input: true,
            ..ModelCapabilities::default()
        },
        ProviderId::Antigravity | ProviderId::Junie => ModelCapabilities {
            supports_text: true,
            max_input_size: Some(100_000),
            ..ModelCapabilities::default()
        },
        ProviderId::Deepseek => ModelCapabilities::default(),
        ProviderId::Ollama => ModelCapabilities {
            supports_text: true,
            supports_images: lower.contains("llava") || lower.contains("vision"),
            ..ModelCapabilities::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_api_vision_from_text_only_cli_adapters() {
        assert!(capabilities_for(ProviderId::Anthropic, "claude-opus-5-5").supports_images);
        assert!(!capabilities_for(ProviderId::ClaudeCode, "claude-opus-5-5").supports_images);
        assert!(!capabilities_for(ProviderId::Deepseek, "deepseek-chat").supports_images);
        assert!(capabilities_for(ProviderId::Openai, "gpt-4o").supports_images);
        assert!(!capabilities_for(ProviderId::Ollama, "qwen2.5-coder").supports_images);
        assert!(capabilities_for(ProviderId::Ollama, "llava:13b").supports_images);
    }
}
