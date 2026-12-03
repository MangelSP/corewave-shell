//! Feature 5.3 — Interaction modes & permission control.
//!
//! Keeps two orthogonal axes separate:
//! - [`InteractionMode`]: what kind of work the user wants (`chat`, `research`,
//!   `plan`, `execute`, `auto`).
//! - [`PermissionMode`]: what actions `cwsh` may perform without asking (`ask`,
//!   `auto`, `plan`, `skip`).
//!
//! **Non-escalation invariant:** the interaction mode can never grant
//! permissions denied by the active permission policy, and project config
//! (`.corewave.toml`) can never elevate global permissions or disable mandatory
//! security restrictions.

pub mod intent;

use std::fmt;
use std::str::FromStr;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::config::{PermissionsConfig, ProviderId};

/// What kind of response/workflow the user wants for a prompt.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    ValueEnum,
    Default,
)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    Chat,
    Research,
    Plan,
    Execute,
    #[default]
    Auto,
}

impl InteractionMode {
    pub const ALL: [Self; 5] = [
        Self::Chat,
        Self::Research,
        Self::Plan,
        Self::Execute,
        Self::Auto,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Research => "research",
            Self::Plan => "plan",
            Self::Execute => "execute",
            Self::Auto => "auto",
        }
    }
}

impl fmt::Display for InteractionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for InteractionMode {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.as_str().eq_ignore_ascii_case(input.trim()))
            .ok_or_else(|| {
                format!(
                    "unknown interaction mode `{input}` (expected: {})",
                    Self::ALL.map(Self::as_str).join(", ")
                )
            })
    }
}

/// How `cwsh` authorizes mutating or sensitive actions.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    ValueEnum,
    Default,
)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Ask,
    Auto,
    Plan,
    Skip,
}

impl PermissionMode {
    pub const ALL: [Self; 4] = [Self::Ask, Self::Auto, Self::Plan, Self::Skip];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Plan => "plan",
            Self::Skip => "skip",
        }
    }
}

impl fmt::Display for PermissionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for PermissionMode {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.as_str().eq_ignore_ascii_case(input.trim()))
            .ok_or_else(|| {
                format!(
                    "unknown permission mode `{input}` (expected: {})",
                    Self::ALL.map(Self::as_str).join(", ")
                )
            })
    }
}

/// Classification of an operation requested by the orchestrator or a worker.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionCategory {
    ReadOnly,
    Research,
    WorkspaceWrite,
    CommandExecution,
    ExternalAction,
    HighRisk,
}

/// Result of intersecting interaction mode, permission policy, and security rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    RequireConfirmation { reason: String },
    Deny { reason: String },
}

impl PolicyDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// Evaluates whether an action may proceed under the active mode and policy.
#[derive(Debug, Clone)]
pub struct PolicyEngine {
    pub permission_mode: PermissionMode,
    pub config: PermissionsConfig,
}

impl PolicyEngine {
    pub fn new(permission_mode: PermissionMode, config: PermissionsConfig) -> Self {
        Self {
            permission_mode,
            config,
        }
    }

    /// Evaluates `action` under `resolved_mode` (which must be concrete, not `Auto`).
    pub fn evaluate(
        &self,
        resolved_mode: InteractionMode,
        action: ActionCategory,
    ) -> PolicyDecision {
        // 1. Interaction mode ceiling: chat, research, and plan never mutate or run commands.
        match resolved_mode {
            InteractionMode::Chat => match action {
                ActionCategory::ReadOnly => {
                    if self.config.policy.read_workspace {
                        PolicyDecision::Allow
                    } else {
                        PolicyDecision::Deny {
                            reason: "workspace reading is disabled by policy".to_owned(),
                        }
                    }
                }
                _ => PolicyDecision::Deny {
                    reason: format!("interaction mode `chat` does not allow {action:?}"),
                },
            },
            InteractionMode::Research | InteractionMode::Plan => match action {
                ActionCategory::ReadOnly => {
                    if self.config.policy.read_workspace {
                        PolicyDecision::Allow
                    } else {
                        PolicyDecision::Deny {
                            reason: "workspace reading is disabled by policy".to_owned(),
                        }
                    }
                }
                ActionCategory::Research => {
                    if self.config.policy.research {
                        PolicyDecision::Allow
                    } else {
                        PolicyDecision::Deny {
                            reason: "research is disabled by policy".to_owned(),
                        }
                    }
                }
                _ => PolicyDecision::Deny {
                    reason: format!(
                        "interaction mode `{resolved_mode}` is read-only and blocks mutating actions"
                    ),
                },
            },
            InteractionMode::Execute | InteractionMode::Auto => self.evaluate_execute(action),
        }
    }

    fn evaluate_execute(&self, action: ActionCategory) -> PolicyDecision {
        // High-risk actions NEVER bypass confirmation via `skip` or `auto`.
        if action == ActionCategory::HighRisk {
            return match self.permission_mode {
                PermissionMode::Plan => PolicyDecision::Deny {
                    reason: "permission mode `plan` is read-only".to_owned(),
                },
                PermissionMode::Ask | PermissionMode::Auto | PermissionMode::Skip => {
                    PolicyDecision::RequireConfirmation {
                        reason: "high-risk operation requires explicit confirmation".to_owned(),
                    }
                }
            };
        }

        if action == ActionCategory::ReadOnly {
            return if self.config.policy.read_workspace {
                PolicyDecision::Allow
            } else {
                PolicyDecision::Deny {
                    reason: "workspace reading is disabled by policy".to_owned(),
                }
            };
        }

        if action == ActionCategory::Research {
            return if self.config.policy.research {
                PolicyDecision::Allow
            } else {
                PolicyDecision::Deny {
                    reason: "research is disabled by policy".to_owned(),
                }
            };
        }

        // Mutating / command / external actions: check permission mode first.
        match self.permission_mode {
            PermissionMode::Plan => PolicyDecision::Deny {
                reason: "permission mode `plan` blocks file edits and mutable commands".to_owned(),
            },
            PermissionMode::Ask => PolicyDecision::RequireConfirmation {
                reason: format!(
                    "permission mode `ask` requires confirmation for `{}`",
                    action_label(action)
                ),
            },
            PermissionMode::Auto => match action {
                ActionCategory::WorkspaceWrite if self.config.policy.workspace_write => {
                    PolicyDecision::Allow
                }
                ActionCategory::CommandExecution if self.config.policy.command_execution => {
                    PolicyDecision::Allow
                }
                ActionCategory::ExternalAction
                    if self.config.policy.external_upload
                        && !self.config.confirmation.require_for_external_upload =>
                {
                    PolicyDecision::Allow
                }
                _ => PolicyDecision::RequireConfirmation {
                    reason: format!(
                        "`{}` is not pre-authorized in `[permissions.policy]`",
                        action_label(action)
                    ),
                },
            },
            PermissionMode::Skip => match action {
                ActionCategory::WorkspaceWrite if self.config.skip.allow_workspace_write => {
                    PolicyDecision::Allow
                }
                ActionCategory::CommandExecution if self.config.skip.allow_tests => {
                    PolicyDecision::Allow
                }
                ActionCategory::ExternalAction => PolicyDecision::RequireConfirmation {
                    reason: "external uploads always require explicit consent".to_owned(),
                },
                _ => PolicyDecision::RequireConfirmation {
                    reason: format!("`skip` scope does not cover `{}`", action_label(action)),
                },
            },
        }
    }

    /// True if workers in `execute` mode may write to the project workspace without asking,
    /// or after the user confirmed the operation.
    pub fn allows_workspace_write(&self, mode: InteractionMode) -> PolicyDecision {
        self.evaluate(mode, ActionCategory::WorkspaceWrite)
    }

    /// Checks whether a provider can participate in the given mode.
    /// Text-only providers can always participate in `chat`/`research`/`plan`.
    #[allow(dead_code)]
    pub fn provider_summary(provider: ProviderId, mutates_workspace: bool) -> &'static str {
        if mutates_workspace {
            "workspace-capable"
        } else {
            let _ = provider;
            "text-only"
        }
    }
}

fn action_label(action: ActionCategory) -> &'static str {
    match action {
        ActionCategory::ReadOnly => "read_workspace",
        ActionCategory::Research => "research",
        ActionCategory::WorkspaceWrite => "workspace_write",
        ActionCategory::CommandExecution => "command_execution",
        ActionCategory::ExternalAction => "external_upload",
        ActionCategory::HighRisk => "high_risk",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_engine(mode: PermissionMode) -> PolicyEngine {
        PolicyEngine::new(mode, PermissionsConfig::default())
    }

    #[test]
    fn chat_research_and_plan_never_allow_workspace_writes_even_under_skip() {
        for perm in PermissionMode::ALL {
            let engine = default_engine(perm);
            for mode in [
                InteractionMode::Chat,
                InteractionMode::Research,
                InteractionMode::Plan,
            ] {
                assert!(
                    matches!(
                        engine.evaluate(mode, ActionCategory::WorkspaceWrite),
                        PolicyDecision::Deny { .. }
                    ),
                    "mode={mode}, perm={perm}"
                );
                assert!(
                    matches!(
                        engine.evaluate(mode, ActionCategory::CommandExecution),
                        PolicyDecision::Deny { .. }
                    ),
                    "mode={mode}, perm={perm}"
                );
            }
        }
    }

    #[test]
    fn execute_with_plan_permissions_blocks_writes() {
        let engine = default_engine(PermissionMode::Plan);
        assert!(matches!(
            engine.evaluate(InteractionMode::Execute, ActionCategory::WorkspaceWrite),
            PolicyDecision::Deny { .. }
        ));
    }

    #[test]
    fn execute_with_ask_requires_confirmation_for_writes() {
        let engine = default_engine(PermissionMode::Ask);
        assert!(matches!(
            engine.evaluate(InteractionMode::Execute, ActionCategory::WorkspaceWrite),
            PolicyDecision::RequireConfirmation { .. }
        ));
        assert_eq!(
            engine.evaluate(InteractionMode::Execute, ActionCategory::ReadOnly),
            PolicyDecision::Allow
        );
    }

    #[test]
    fn skip_never_bypasses_high_risk_or_external_upload() {
        let mut config = PermissionsConfig::default();
        config.skip.allow_workspace_write = true;
        config.skip.allow_tests = true;
        let engine = PolicyEngine::new(PermissionMode::Skip, config);

        assert_eq!(
            engine.evaluate(InteractionMode::Execute, ActionCategory::WorkspaceWrite),
            PolicyDecision::Allow
        );
        assert!(matches!(
            engine.evaluate(InteractionMode::Execute, ActionCategory::HighRisk),
            PolicyDecision::RequireConfirmation { .. }
        ));
        assert!(matches!(
            engine.evaluate(InteractionMode::Execute, ActionCategory::ExternalAction),
            PolicyDecision::RequireConfirmation { .. }
        ));
    }
}
