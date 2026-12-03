//! What the shell remembers between goals.
//!
//! Each goal is planned and run on its own, so "the conversation" is just the
//! earlier goals and answers, sent along as context. That costs tokens on
//! every goal, which is why it is capped and why `/compact` exists.

use super::text::{approx_tokens, truncate};

/// An older answer is cut to this many characters when replayed.
const MAX_ANSWER_CHARS: usize = 3_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub goal: String,
    pub answer: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conversation {
    /// Written by `/compact`; stands in for everything before `turns`.
    summary: Option<String>,
    turns: Vec<Turn>,
}

impl Conversation {
    pub fn push(&mut self, goal: impl Into<String>, answer: impl Into<String>) {
        self.turns.push(Turn {
            goal: goal.into(),
            answer: answer.into(),
        });
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_empty(&self) -> bool {
        self.summary.is_none() && self.turns.is_empty()
    }

    pub fn turn_count(&self) -> usize {
        self.turns.len()
    }

    pub fn has_summary(&self) -> bool {
        self.summary.is_some()
    }

    /// Replaces the whole history with `summary`.
    pub fn compact(&mut self, summary: String) {
        self.summary = Some(summary);
        self.turns.clear();
    }

    /// Everything, as plain text, for the model that writes the summary.
    pub fn full_text(&self) -> String {
        let mut text = String::new();
        if let Some(summary) = &self.summary {
            text.push_str("Summary of earlier conversation:\n");
            text.push_str(summary);
            text.push_str("\n\n");
        }
        for turn in &self.turns {
            text.push_str(&format!(
                "User: {}\nAssistant: {}\n\n",
                turn.goal, turn.answer
            ));
        }
        text
    }

    /// The history that will actually be sent with the next goal: the summary,
    /// plus as many recent turns as fit in `budget_chars`.
    pub fn context(&self, budget_chars: usize) -> Option<String> {
        if self.is_empty() {
            return None;
        }

        let mut text = String::from("Earlier in this conversation (context only):\n");
        if let Some(summary) = &self.summary {
            text.push_str(&format!("Summary: {summary}\n"));
        }

        let mut budget = budget_chars.saturating_sub(text.chars().count());
        let mut recent = Vec::new();
        for turn in self.turns.iter().rev() {
            let block = format!(
                "User: {}\nAssistant: {}\n",
                turn.goal,
                truncate(&turn.answer, MAX_ANSWER_CHARS)
            );
            let cost = block.chars().count();
            if cost > budget {
                break;
            }
            budget -= cost;
            recent.push(block);
        }
        recent.reverse();
        for block in recent {
            text.push_str(&block);
        }
        Some(text)
    }

    /// Characters sent as context with the next goal.
    pub fn context_chars(&self, budget_chars: usize) -> usize {
        self.context(budget_chars)
            .map_or(0, |context| context.chars().count())
    }

    pub fn context_tokens(&self, budget_chars: usize) -> usize {
        approx_tokens(self.context_chars(budget_chars))
    }

    /// The prompt for the next goal: history, then the new request.
    pub fn compose(&self, goal: &str, budget_chars: usize) -> String {
        match self.context(budget_chars) {
            Some(context) => format!("{context}\n---\nCurrent request:\n{goal}"),
            None => goal.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the default config gives a big-window model (4k tokens).
    const BUDGET: usize = 16_000;

    #[test]
    fn an_empty_conversation_adds_nothing() {
        let conversation = Conversation::default();
        assert_eq!(conversation.compose("do it", BUDGET), "do it");
        assert_eq!(conversation.context_tokens(BUDGET), 0);
    }

    #[test]
    fn earlier_turns_come_first_then_the_new_goal() {
        let mut conversation = Conversation::default();
        conversation.push("add a login page", "Done: login.html");

        let prompt = conversation.compose("now add logout", BUDGET);

        let earlier = prompt.find("add a login page").unwrap();
        let current = prompt.find("now add logout").unwrap();
        assert!(earlier < current);
        assert!(prompt.contains("Current request:"));
    }

    #[test]
    fn old_turns_are_dropped_first_when_over_budget() {
        let mut conversation = Conversation::default();
        for index in 0..40 {
            conversation.push(format!("goal-{index}"), "x".repeat(2_000));
        }

        let context = conversation.context(BUDGET).unwrap();

        assert!(context.chars().count() <= BUDGET);
        assert!(context.contains("goal-39"), "the newest turn is kept");
        assert!(!context.contains("goal-0\n"), "the oldest turn is dropped");
    }

    #[test]
    fn a_smaller_budget_keeps_fewer_turns() {
        let mut conversation = Conversation::default();
        for index in 0..10 {
            conversation.push(format!("goal-{index}"), "x".repeat(1_000));
        }

        let roomy = conversation.context(16_000).unwrap();
        let tight = conversation.context(2_500).unwrap();

        assert!(tight.chars().count() <= 2_500);
        assert!(tight.chars().count() < roomy.chars().count());
        assert!(tight.contains("goal-9"), "the newest turn is kept");
        assert!(!tight.contains("goal-5\n"));
    }

    #[test]
    fn long_answers_are_cut_when_replayed() {
        let mut conversation = Conversation::default();
        conversation.push("g", "y".repeat(10_000));

        let context = conversation.context(BUDGET).unwrap();

        assert!(context.chars().count() < 4_000);
        assert!(context.contains('…'));
    }

    #[test]
    fn compact_replaces_the_turns_with_a_summary() {
        let mut conversation = Conversation::default();
        conversation.push("a", "b");
        conversation.compact("We built a login page.".into());

        assert_eq!(conversation.turn_count(), 0);
        assert!(conversation.has_summary());
        assert!(
            conversation
                .compose("next", BUDGET)
                .contains("We built a login page.")
        );
    }

    #[test]
    fn the_summary_survives_later_turns_in_the_text_for_the_next_compaction() {
        let mut conversation = Conversation::default();
        conversation.compact("S".into());
        conversation.push("q", "a");

        let text = conversation.full_text();

        assert!(text.contains("Summary of earlier conversation:\nS"));
        assert!(text.contains("User: q\nAssistant: a"));
    }

    #[test]
    fn clear_forgets_everything() {
        let mut conversation = Conversation::default();
        conversation.push("a", "b");
        conversation.compact("s".into());
        conversation.clear();

        assert!(conversation.is_empty());
    }
}
