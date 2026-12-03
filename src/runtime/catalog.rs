//! Models `cwsh` can suggest per provider.
//!
//! This is a short list, not a catalog of what a provider offers. Each name
//! is one the shipped defaults or the project already rely on; `cwsh` has no
//! way to ask a provider which models your account may use without spending
//! quota, so nothing here is checked against your account. A model that is not
//! listed can always be typed in. `default` means "let the tool choose" for
//! the providers that run a command-line tool.

use crate::config::ProviderId;

/// Names worth suggesting for `provider`, in display order.
pub fn suggested(provider: ProviderId) -> &'static [&'static str] {
    match provider {
        ProviderId::Anthropic => &["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"],
        ProviderId::ClaudeCode => &[
            "default",
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
        ],
        ProviderId::Deepseek => &["deepseek-chat", "deepseek-reasoner"],
        ProviderId::Openai => &["gpt-4o"],
        ProviderId::Junie | ProviderId::Antigravity => &["default"],
        ProviderId::Ollama => &["qwen2.5-coder"],
        // No name here is one this project can vouch for: type it in.
        ProviderId::Gemini => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_has_an_answer_and_names_are_unique() {
        for provider in ProviderId::ALL {
            let names = suggested(provider);
            let mut sorted = names.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), names.len(), "{provider} repeats a name");
            assert!(names.iter().all(|name| !name.trim().is_empty()));
        }
    }

    #[test]
    fn the_shipped_defaults_are_all_suggested() {
        let config = crate::config::Config::default();
        assert!(
            suggested(config.orchestrator.provider).contains(&config.orchestrator.model.as_str())
        );
        for (role, assignment) in &config.roles {
            assert!(
                suggested(assignment.provider).contains(&assignment.model.as_str()),
                "{role}: {}/{}",
                assignment.provider,
                assignment.model
            );
        }
    }
}
