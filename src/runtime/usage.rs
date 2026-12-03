//! Per-provider call, token, and cost counters (feeds `/cost` and `/context`).

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::config::ProviderId;
use crate::providers::Usage;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderUsage {
    pub calls: u64,
    pub failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reported_cost_micro_usd: u64,
    pub estimated_cost_micro_usd: u64,
}

impl ProviderUsage {
    pub fn effective_cost_micro_usd(&self) -> u64 {
        if self.reported_cost_micro_usd > 0 {
            self.reported_cost_micro_usd
        } else {
            self.estimated_cost_micro_usd
        }
    }
}

pub fn is_subscription_provider(id: ProviderId) -> bool {
    matches!(
        id,
        ProviderId::ClaudeCode | ProviderId::Antigravity | ProviderId::Junie
    )
}

/// Estimates API-equivalent cost in micro-USD from a built-in per-1M-token
/// rate table. Note that `$1 / 1M tokens == 1 micro-USD / token`.
pub fn estimate_micro_usd(
    provider: ProviderId,
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
) -> Option<u64> {
    if provider == ProviderId::Ollama {
        return Some(0);
    }
    let m = model.to_ascii_lowercase();
    let (in_per_m, out_per_m) = if m.contains("opus") {
        (15.0, 75.0)
    } else if m.contains("sonnet") {
        (3.0, 15.0)
    } else if m.contains("haiku") {
        (0.80, 4.0)
    } else if m.contains("deepseek-reasoner") {
        (0.55, 2.19)
    } else if m.contains("deepseek") {
        (0.27, 1.10)
    } else if m.contains("gpt-4o-mini") {
        (0.15, 0.60)
    } else if m.contains("gpt-4o") || m.contains("gpt-5") || m.contains("o3") {
        (2.50, 10.0)
    } else if m.contains("gemini-2.5-pro") {
        (1.25, 10.0)
    } else if m.contains("gemini") {
        (0.15, 0.60)
    } else {
        return None;
    };

    let total = (input_tokens as f64) * in_per_m + (output_tokens as f64) * out_per_m;
    if !total.is_finite() || total <= 0.0 {
        Some(0)
    } else {
        Some(total.round() as u64)
    }
}

pub fn format_usd(micro_usd: u64) -> String {
    let dollars = (micro_usd as f64) / 1_000_000.0;
    if dollars < 1.0 {
        format!("${dollars:.4}")
    } else {
        format!("${dollars:.2}")
    }
}

#[derive(Debug, Default)]
pub struct UsageTracker {
    totals: Mutex<BTreeMap<ProviderId, ProviderUsage>>,
}

impl UsageTracker {
    pub fn record_success(&self, id: ProviderId, model: &str, usage: Usage) {
        let mut totals = self.totals.lock().expect("usage lock poisoned");
        let entry = totals.entry(id).or_default();
        entry.calls += 1;
        entry.input_tokens += usage.input_tokens;
        entry.output_tokens += usage.output_tokens;
        entry.reported_cost_micro_usd += usage.cost_micro_usd;
        if usage.cost_micro_usd > 0 {
            entry.estimated_cost_micro_usd += usage.cost_micro_usd;
        } else if let Some(est) =
            estimate_micro_usd(id, model, usage.input_tokens, usage.output_tokens)
        {
            entry.estimated_cost_micro_usd += est;
        }
    }

    pub fn record_failure(&self, id: ProviderId) {
        let mut totals = self.totals.lock().expect("usage lock poisoned");
        let entry = totals.entry(id).or_default();
        entry.calls += 1;
        entry.failures += 1;
    }

    pub fn snapshot(&self) -> BTreeMap<ProviderId, ProviderUsage> {
        self.totals.lock().expect("usage lock poisoned").clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_known_models_and_formats_usd() {
        // 1M opus input ($15) + 1M opus output ($75) = $90.00
        let est = estimate_micro_usd(
            ProviderId::Anthropic,
            "claude-opus-5-5",
            1_000_000,
            1_000_000,
        )
        .unwrap();
        assert_eq!(est, 90_000_000);
        assert_eq!(format_usd(est), "$90.00");
        assert_eq!(format_usd(4_250), "$0.0043");
        assert_eq!(
            estimate_micro_usd(ProviderId::Ollama, "qwen2.5-coder", 5_000, 500),
            Some(0)
        );
        assert_eq!(
            estimate_micro_usd(ProviderId::Openai, "mystery-model", 100, 100),
            None
        );
    }

    #[test]
    fn record_success_prefers_reported_cost_and_falls_back_to_estimate() {
        let tracker = UsageTracker::default();
        tracker.record_success(
            ProviderId::ClaudeCode,
            "claude-opus-5-5",
            Usage {
                input_tokens: 1_000,
                output_tokens: 500,
                cost_micro_usd: 12_345,
            },
        );
        tracker.record_success(
            ProviderId::Deepseek,
            "deepseek-chat",
            Usage {
                input_tokens: 1_000_000,
                output_tokens: 1_000_000,
                cost_micro_usd: 0,
            },
        );
        let snap = tracker.snapshot();
        assert_eq!(
            snap[&ProviderId::ClaudeCode].effective_cost_micro_usd(),
            12_345
        );
        assert_eq!(snap[&ProviderId::Deepseek].reported_cost_micro_usd, 0);
        assert_eq!(
            snap[&ProviderId::Deepseek].effective_cost_micro_usd(),
            1_370_000
        );
        assert!(is_subscription_provider(ProviderId::ClaudeCode));
        assert!(!is_subscription_provider(ProviderId::Anthropic));
    }
}
