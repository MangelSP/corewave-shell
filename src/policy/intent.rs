//! Intent classification for `InteractionMode::Auto`.
//!
//! Uses a fast local heuristic for obvious greetings and conversational
//! questions, and optionally consults TypeSafe AI's Jev (`DecisionEngine`)
//! when enabled so simple messages never trigger multi-agent planning.

use std::collections::BTreeMap;

use super::InteractionMode;
use crate::providers::typesafe::{DecisionEngine, Question};

/// Outcome of classifying a user prompt in `Auto` mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentOutcome {
    Resolved {
        mode: InteractionMode,
        high_risk: bool,
        via_jev: bool,
    },
    Ambiguous {
        prompt: String,
    },
}

/// Classifies `input` into a concrete [`InteractionMode`].
pub async fn classify(
    input: &str,
    engine: Option<&dyn DecisionEngine>,
    ask_when_ambiguous: bool,
) -> IntentOutcome {
    let trimmed = input.trim();
    if is_obvious_chat(trimmed) {
        return IntentOutcome::Resolved {
            mode: InteractionMode::Chat,
            high_risk: false,
            via_jev: false,
        };
    }

    if let Some(jev) = engine
        && let Some(outcome) = classify_with_jev(trimmed, jev, ask_when_ambiguous).await
    {
        return outcome;
    }

    classify_heuristic(trimmed, ask_when_ambiguous)
}

async fn classify_with_jev(
    input: &str,
    jev: &dyn DecisionEngine,
    ask_when_ambiguous: bool,
) -> Option<IntentOutcome> {
    let questions = BTreeMap::from([
        (
            "intent".to_owned(),
            Question::choice(
                "Classify the user's message: `chat` for greetings or general questions, \
                 `research` for investigating/comparing options without editing files, \
                 `plan` for designing an implementation plan without editing files, \
                 `execute` for implementing/editing/fixing/running commands, or \
                 `ambiguous` if the intent is genuinely unclear.",
                vec![
                    "chat".to_owned(),
                    "research".to_owned(),
                    "plan".to_owned(),
                    "execute".to_owned(),
                    "ambiguous".to_owned(),
                ],
            ),
        ),
        (
            "is_high_risk".to_owned(),
            Question::noul(
                "Does this request ask to delete files, install software, run privileged \
                 commands, modify global configuration, or access credentials?",
            ),
        ),
    ]);

    let response = jev.decide(input, questions).await.ok()?;
    let choice = response.answers.get("intent")?.as_choice()?;
    let high_risk = response
        .answers
        .get("is_high_risk")
        .and_then(|a| a.as_noul())
        .is_some_and(|score| score >= 0.7);

    match choice {
        "chat" => Some(IntentOutcome::Resolved {
            mode: InteractionMode::Chat,
            high_risk,
            via_jev: true,
        }),
        "research" => Some(IntentOutcome::Resolved {
            mode: InteractionMode::Research,
            high_risk,
            via_jev: true,
        }),
        "plan" => Some(IntentOutcome::Resolved {
            mode: InteractionMode::Plan,
            high_risk,
            via_jev: true,
        }),
        "execute" => Some(IntentOutcome::Resolved {
            mode: InteractionMode::Execute,
            high_risk,
            via_jev: true,
        }),
        "ambiguous" if ask_when_ambiguous => Some(IntentOutcome::Ambiguous {
            prompt: "Your request could be answered as a question, researched, or executed. \
                     Use `/chat`, `/research`, `/plan`, or `/execute` (or clarify what you want)."
                .to_owned(),
        }),
        _ => Some(IntentOutcome::Resolved {
            mode: InteractionMode::Chat,
            high_risk,
            via_jev: true,
        }),
    }
}

fn is_obvious_chat(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    if words.is_empty() {
        return true;
    }
    const GREETINGS: &[&str] = &[
        "hola",
        "buenas",
        "buenos dias",
        "buenas tardes",
        "buenas noches",
        "hi",
        "hello",
        "hey",
        "gracias",
        "thanks",
        "thank you",
        "ok",
        "listo",
        "dale",
    ];
    if GREETINGS.contains(&lower.trim_end_matches(['!', '.', '?'])) {
        return true;
    }
    if words.len() <= 4
        && GREETINGS.contains(&words[0].trim_end_matches([',', '!', '.']))
        && !has_action_verb(&lower)
    {
        return true;
    }
    false
}

fn has_action_verb(lower: &str) -> bool {
    const VERBS: &[&str] = &[
        "implement",
        "implementa",
        "edit",
        "edita",
        "fix",
        "arregla",
        "create",
        "crea",
        "add",
        "agrega",
        "delete",
        "borra",
        "elimina",
        "run",
        "corre",
        "ejecuta",
        "refactor",
        "plan",
        "planifica",
        "investiga",
        "research",
    ];
    VERBS.iter().any(|verb| lower.contains(verb))
}

fn classify_heuristic(input: &str, ask_when_ambiguous: bool) -> IntentOutcome {
    let lower = input.to_ascii_lowercase();

    let high_risk = [
        "rm -rf", "sudo", "delete ", "elimina ", "borra ", "install ", "instala ",
    ]
    .iter()
    .any(|cue| lower.contains(cue));

    let plan_cues = [
        "crea un plan",
        "create a plan",
        "make a plan",
        "prepara un plan",
        "planifica",
        "diseña",
        "design a ",
    ];
    if plan_cues.iter().any(|cue| lower.contains(cue)) {
        return IntentOutcome::Resolved {
            mode: InteractionMode::Plan,
            high_risk: false,
            via_jev: false,
        };
    }

    let research_cues = [
        "investiga",
        "research",
        "compara ",
        "compare ",
        "analiza ",
        "analyze ",
        "revisa ",
        "check why",
        "por qué",
        "why is ",
    ];
    if research_cues.iter().any(|cue| lower.contains(cue)) {
        return IntentOutcome::Resolved {
            mode: InteractionMode::Research,
            high_risk: false,
            via_jev: false,
        };
    }

    let execute_cues = [
        "implementa",
        "implement ",
        "edita ",
        "edit ",
        "modifica ",
        "modify ",
        "arregla ",
        "fix ",
        "agrega ",
        "add ",
        "crea ",
        "create ",
        "refactor",
        "corre los tests",
        "run tests",
        "ejecuta ",
    ];
    if execute_cues.iter().any(|cue| lower.contains(cue)) {
        return IntentOutcome::Resolved {
            mode: InteractionMode::Execute,
            high_risk,
            via_jev: false,
        };
    }

    let chat_cues = [
        "qué es ",
        "what is ",
        "qué diferencia",
        "what's the difference",
        "explícame",
        "explain ",
        "cómo funciona",
        "how does ",
        "quién eres",
        "who are you",
    ];
    if chat_cues.iter().any(|cue| lower.contains(cue)) || input.ends_with('?') {
        return IntentOutcome::Resolved {
            mode: InteractionMode::Chat,
            high_risk: false,
            via_jev: false,
        };
    }

    if ask_when_ambiguous && input.split_whitespace().count() <= 3 {
        return IntentOutcome::Ambiguous {
            prompt: "I'm not sure whether you want a conversation, research, a plan, or code \
                     changes. Clarify or pick `/chat`, `/research`, `/plan`, or `/execute`."
                .to_owned(),
        };
    }

    IntentOutcome::Resolved {
        mode: InteractionMode::Chat,
        high_risk,
        via_jev: false,
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;
    use crate::providers::Usage;
    use crate::providers::typesafe::{Answer, SystemOneError, SystemOneResponse};

    #[derive(Debug)]
    struct FakeJev {
        choice: &'static str,
        risk: f64,
    }

    #[async_trait]
    impl DecisionEngine for FakeJev {
        async fn decide(
            &self,
            _state: &str,
            _questions: BTreeMap<String, Question>,
        ) -> Result<SystemOneResponse, SystemOneError> {
            Ok(SystemOneResponse {
                model: "jev-latest".to_owned(),
                answers: BTreeMap::from([
                    (
                        "intent".to_owned(),
                        Answer::Choice {
                            choice: self.choice.to_owned(),
                            probabilities: BTreeMap::new(),
                        },
                    ),
                    ("is_high_risk".to_owned(), Answer::Noul { noul: self.risk }),
                ]),
                usage: Usage::default(),
            })
        }
    }

    #[tokio::test]
    async fn greetings_stay_in_chat_without_calling_jev() {
        for greeting in ["Hola", "hola!", "Hi there", "Gracias"] {
            let outcome = classify(greeting, None, true).await;
            assert_eq!(
                outcome,
                IntentOutcome::Resolved {
                    mode: InteractionMode::Chat,
                    high_risk: false,
                    via_jev: false,
                },
                "greeting={greeting}"
            );
        }
    }

    #[tokio::test]
    async fn jev_decision_routes_intent_and_flags_high_risk() {
        let jev = FakeJev {
            choice: "execute",
            risk: 0.91,
        };
        let outcome = classify("delete all temp logs and rebuild", Some(&jev), true).await;
        assert_eq!(
            outcome,
            IntentOutcome::Resolved {
                mode: InteractionMode::Execute,
                high_risk: true,
                via_jev: true,
            }
        );
    }

    #[tokio::test]
    async fn ambiguous_jev_result_asks_when_enabled() {
        let jev = FakeJev {
            choice: "ambiguous",
            risk: 0.0,
        };
        let outcome = classify("auth", Some(&jev), true).await;
        assert!(matches!(outcome, IntentOutcome::Ambiguous { .. }));
    }

    #[tokio::test]
    async fn heuristic_classifies_research_plan_and_execute() {
        assert_eq!(
            classify("Investiga las mejores alternativas de cache", None, true).await,
            IntentOutcome::Resolved {
                mode: InteractionMode::Research,
                high_risk: false,
                via_jev: false,
            }
        );
        assert_eq!(
            classify("Crea un plan para soportar sesiones", None, true).await,
            IntentOutcome::Resolved {
                mode: InteractionMode::Plan,
                high_risk: false,
                via_jev: false,
            }
        );
        assert_eq!(
            classify("Implementa autenticación JWT", None, true).await,
            IntentOutcome::Resolved {
                mode: InteractionMode::Execute,
                high_risk: false,
                via_jev: false,
            }
        );
    }
}
