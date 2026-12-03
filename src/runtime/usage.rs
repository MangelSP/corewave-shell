//! Per-provider call and token counters (feeds `/cost` and `/context`).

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
}

#[derive(Debug, Default)]
pub struct UsageTracker {
    totals: Mutex<BTreeMap<ProviderId, ProviderUsage>>,
}

impl UsageTracker {
    pub fn record_success(&self, id: ProviderId, usage: Usage) {
        let mut totals = self.totals.lock().expect("usage lock poisoned");
        let entry = totals.entry(id).or_default();
        entry.calls += 1;
        entry.input_tokens += usage.input_tokens;
        entry.output_tokens += usage.output_tokens;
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
