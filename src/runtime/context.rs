//! How much a model can read, and how much of that each part of a prompt may
//! use.
//!
//! The window of a model only ever *lowers* what `cwsh` sends. The ceilings
//! (`context.max_history_tokens`, the forwarded-result cap) keep the cost of a
//! goal where it was; a model with a small window, such as a local one, gets
//! less so a prompt never overflows it. Token counts are estimates
//! (about four characters each), and so are the built-in windows: they are
//! conservative lower bounds, not a catalog. Set `[context.windows]` for the
//! exact figure of a model you rely on.

use crate::config::{ContextConfig, ProviderId};

/// Used for a model nothing is known about. Deliberately small.
pub const DEFAULT_WINDOW: u64 = 32_000;
/// Tokens kept for the system prompt and the standing instructions (mods).
pub const SYSTEM_OVERHEAD_TOKENS: u64 = 2_000;
/// Even a tiny window forwards this much of each result.
const MIN_PART_CHARS: usize = 500;
const CHARS_PER_TOKEN: usize = 4;

/// Where a window figure came from, so the user can tell a guess from a fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Set by the user in `[context.windows]`.
    Configured,
    /// A conservative lower bound built into `cwsh`.
    BuiltIn,
    /// Nothing is known about this model: [`DEFAULT_WINDOW`].
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub tokens: u64,
    pub source: Source,
}

/// The context window of `model` as served by `provider`.
pub fn window(provider: ProviderId, model: &str, config: &ContextConfig) -> Window {
    let configured = config
        .windows
        .get(&format!("{provider}/{model}"))
        .or_else(|| config.windows.get(model));
    if let Some(&tokens) = configured {
        return Window {
            tokens,
            source: Source::Configured,
        };
    }
    let built_in = |tokens| Window {
        tokens,
        source: Source::BuiltIn,
    };
    match (provider, model) {
        // The server decides, and a stock Ollama gives a small one.
        (ProviderId::Ollama, _) => built_in(4_096),
        (ProviderId::Anthropic | ProviderId::ClaudeCode, _) => built_in(200_000),
        (_, name) if name.starts_with("claude") => built_in(200_000),
        (_, name) if name.starts_with("gpt-4o") => built_in(128_000),
        (_, name) if name.starts_with("deepseek") => built_in(64_000),
        (_, name) if name.starts_with("gemini") => built_in(128_000),
        _ => Window {
            tokens: DEFAULT_WINDOW,
            source: Source::Unknown,
        },
    }
}

/// Tokens the window keeps free for the reply: the configured amount, but
/// never more than a quarter of a small window.
fn reserve(window: &Window, config: &ContextConfig) -> u64 {
    u64::from(config.reserve_output_tokens).min(window.tokens / 4)
}

/// Tokens of conversation history the next goal may carry.
pub fn history_tokens(window: &Window, config: &ContextConfig, goal_tokens: u64) -> u64 {
    let room = window
        .tokens
        .saturating_sub(reserve(window, config))
        .saturating_sub(SYSTEM_OVERHEAD_TOKENS)
        .saturating_sub(goal_tokens);
    let share = window.tokens * u64::from(config.history_percent) / 100;
    room.min(share).min(u64::from(config.max_history_tokens))
}

/// Characters each of `parts` (upstream results, task outputs) may use, given
/// `fixed_chars` of prompt that is not negotiable. Never more than `ceiling`
/// and never less than a few hundred, so something always gets through.
pub fn part_chars(
    window: &Window,
    config: &ContextConfig,
    fixed_chars: usize,
    parts: usize,
    ceiling: usize,
) -> usize {
    let room_tokens = window
        .tokens
        .saturating_sub(reserve(window, config))
        .saturating_sub(SYSTEM_OVERHEAD_TOKENS);
    let room_chars = usize::try_from(room_tokens)
        .unwrap_or(usize::MAX)
        .saturating_mul(CHARS_PER_TOKEN)
        .saturating_sub(fixed_chars);
    (room_chars / parts.max(1)).clamp(MIN_PART_CHARS, ceiling.max(MIN_PART_CHARS))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ContextConfig {
        ContextConfig::default()
    }

    #[test]
    fn a_configured_window_wins_and_the_provider_qualified_key_wins_over_the_bare_one() {
        let mut config = config();
        config.windows.insert("gpt-4o".into(), 10_000);
        let bare = window(ProviderId::Openai, "gpt-4o", &config);
        assert_eq!((bare.tokens, bare.source), (10_000, Source::Configured));

        config.windows.insert("openai/gpt-4o".into(), 20_000);
        let qualified = window(ProviderId::Openai, "gpt-4o", &config);
        assert_eq!(qualified.tokens, 20_000);
    }

    #[test]
    fn built_in_windows_are_conservative_and_marked_as_such() {
        for (provider, model, tokens) in [
            (ProviderId::Anthropic, "claude-opus-5-5", 200_000),
            (ProviderId::ClaudeCode, "default", 200_000),
            (ProviderId::Openai, "gpt-4o", 128_000),
            (ProviderId::Deepseek, "deepseek-chat", 64_000),
            (ProviderId::Gemini, "gemini-2.5-pro", 128_000),
            (ProviderId::Ollama, "qwen2.5-coder", 4_096),
        ] {
            let found = window(provider, model, &config());
            assert_eq!((found.tokens, found.source), (tokens, Source::BuiltIn));
        }
    }

    #[test]
    fn an_unknown_model_gets_the_small_default_and_says_so() {
        let found = window(ProviderId::Antigravity, "default", &config());
        assert_eq!(
            (found.tokens, found.source),
            (DEFAULT_WINDOW, Source::Unknown)
        );
    }

    #[test]
    fn a_big_window_keeps_the_cost_ceiling_so_goals_do_not_get_pricier() {
        let big = window(ProviderId::Anthropic, "claude-opus-5-5", &config());

        assert_eq!(history_tokens(&big, &config(), 100), 4_000);
    }

    #[test]
    fn a_small_window_lowers_the_budget_below_the_ceiling() {
        let small = window(ProviderId::Ollama, "qwen2.5-coder", &config());

        let budget = history_tokens(&small, &config(), 0);

        // 4096 - 1024 reserved - 2000 system = 1072, and a quarter is 1024.
        assert_eq!(budget, 1_024);
        assert!(budget < 4_000);
    }

    #[test]
    fn a_long_goal_leaves_less_room_for_history_and_never_underflows() {
        let small = window(ProviderId::Ollama, "m", &config());

        assert_eq!(history_tokens(&small, &config(), 900), 172);
        assert_eq!(history_tokens(&small, &config(), 1_000_000), 0);
    }

    #[test]
    fn the_user_can_raise_the_ceiling() {
        let mut config = config();
        config.max_history_tokens = 20_000;
        let big = window(ProviderId::Anthropic, "claude-opus-5-5", &config);

        assert_eq!(history_tokens(&big, &config, 0), 20_000);
    }

    #[test]
    fn results_are_forwarded_up_to_the_ceiling_on_a_big_window() {
        let big = window(ProviderId::Anthropic, "claude-opus-5-5", &config());

        assert_eq!(part_chars(&big, &config(), 1_000, 3, 6_000), 6_000);
    }

    #[test]
    fn results_are_clipped_to_what_a_small_window_can_hold() {
        let small = window(ProviderId::Ollama, "m", &config());

        // (4096 - 1024 - 2000) tokens * 4 chars = 4288, minus 1000 fixed, over 2.
        assert_eq!(part_chars(&small, &config(), 1_000, 2, 6_000), 1_644);
    }

    #[test]
    fn something_always_gets_through() {
        let small = window(ProviderId::Ollama, "m", &config());

        assert_eq!(part_chars(&small, &config(), 100_000, 12, 6_000), 500);
        assert_eq!(part_chars(&small, &config(), 0, 0, 6_000), 4_288);
    }
}
