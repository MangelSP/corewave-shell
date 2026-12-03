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

/// Aggregated session usage across all providers for live TUI display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageTotals {
    pub calls: u64,
    pub failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub api_cost_micro_usd: u64,
    pub sub_cost_micro_usd: u64,
}

impl UsageTotals {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

/// Summarizes per-provider usage into API vs subscription totals.
pub fn summarize(usage: &BTreeMap<ProviderId, ProviderUsage>) -> UsageTotals {
    let mut totals = UsageTotals::default();
    for (&id, entry) in usage {
        totals.calls = totals.calls.saturating_add(entry.calls);
        totals.failures = totals.failures.saturating_add(entry.failures);
        totals.input_tokens = totals.input_tokens.saturating_add(entry.input_tokens);
        totals.output_tokens = totals.output_tokens.saturating_add(entry.output_tokens);
        let cost = entry.effective_cost_micro_usd();
        if is_subscription_provider(id) {
            totals.sub_cost_micro_usd = totals.sub_cost_micro_usd.saturating_add(cost);
        } else {
            totals.api_cost_micro_usd = totals.api_cost_micro_usd.saturating_add(cost);
        }
    }
    totals
}

/// Formats token counts compactly (`850`, `6.2k`, `48k`, `1.2M`).
pub fn format_compact_tokens(n: u64) -> String {
    if n < 1_000 {
        format!("{n}")
    } else if n < 10_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n < 1_000_000 {
        format!("{}k", n / 1_000)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// Formats combined API and subscription costs for compact live display.
pub fn format_live_cost(totals: &UsageTotals) -> String {
    match (totals.api_cost_micro_usd, totals.sub_cost_micro_usd) {
        (api, sub) if api > 0 && sub > 0 => format!("{}+{}(sub)", format_usd(api), format_usd(sub)),
        (api, _) if api > 0 => format_usd(api),
        (_, sub) if sub > 0 => format!("{}(sub)", format_usd(sub)),
        _ => "$0.0000".to_owned(),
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

    #[test]
    fn summarize_and_live_format_handle_api_sub_mixed_and_zero() {
        let mut map = BTreeMap::new();
        assert_eq!(format_live_cost(&summarize(&map)), "$0.0000");

        map.insert(
            ProviderId::Deepseek,
            ProviderUsage {
                calls: 2,
                failures: 0,
                input_tokens: 4_000,
                output_tokens: 2_200,
                reported_cost_micro_usd: 0,
                estimated_cost_micro_usd: 8_400,
            },
        );
        let api_only = summarize(&map);
        assert_eq!(api_only.total_tokens(), 6_200);
        assert_eq!(format_compact_tokens(api_only.total_tokens()), "6.2k");
        assert_eq!(format_live_cost(&api_only), "$0.0084");

        map.insert(
            ProviderId::ClaudeCode,
            ProviderUsage {
                calls: 1,
                failures: 0,
                input_tokens: 1_000,
                output_tokens: 500,
                reported_cost_micro_usd: 12_000,
                estimated_cost_micro_usd: 12_000,
            },
        );
        let mixed = summarize(&map);
        assert_eq!(mixed.calls, 3);
        assert_eq!(mixed.api_cost_micro_usd, 8_400);
        assert_eq!(mixed.sub_cost_micro_usd, 12_000);
        assert_eq!(format_live_cost(&mixed), "$0.0084+$0.0120(sub)");

        map.remove(&ProviderId::Deepseek);
        let sub_only = summarize(&map);
        assert_eq!(format_live_cost(&sub_only), "$0.0120(sub)");

        assert_eq!(format_compact_tokens(850), "850");
        assert_eq!(format_compact_tokens(48_200), "48k");
        assert_eq!(format_compact_tokens(1_250_000), "1.2M");
    }
}
