//! Typed configuration schema: defaults, normalization and validation.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::secret::{REDACTED, Secret};
use crate::policy::{InteractionMode, PermissionMode};

/// Model used by the orchestrator unless the user changes it.
pub const DEFAULT_ORCHESTRATOR_MODEL: &str = "claude-opus-5-5";

/// Every AI backend `cwsh` knows how to talk to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Anthropic,
    Deepseek,
    Openai,
    Gemini,
    Junie,
    ClaudeCode,
    Antigravity,
    Ollama,
}

impl ProviderId {
    pub const ALL: [ProviderId; 8] = [
        Self::Anthropic,
        Self::Deepseek,
        Self::Openai,
        Self::Gemini,
        Self::Junie,
        Self::ClaudeCode,
        Self::Antigravity,
        Self::Ollama,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Deepseek => "deepseek",
            Self::Openai => "openai",
            Self::Gemini => "gemini",
            Self::Junie => "junie",
            Self::ClaudeCode => "claude_code",
            Self::Antigravity => "antigravity",
            Self::Ollama => "ollama",
        }
    }

    /// True when a call spends the user's Anthropic quota (the API or the
    /// Claude login behind Claude Code). Those are reserved for the
    /// orchestrator unless `orchestrator.allow_fallback` is set.
    pub fn spends_anthropic_quota(self) -> bool {
        matches!(self, Self::Anthropic | Self::ClaudeCode)
    }

    /// Whether this provider can plan and review as the orchestrator. Junie
    /// is an agent that edits files, not something that answers with a JSON
    /// plan.
    pub fn can_orchestrate(self) -> bool {
        self != Self::Junie
    }

    /// True for HTTP providers that authenticate with an API key.
    pub fn uses_api_key(self) -> bool {
        matches!(
            self,
            Self::Anthropic | Self::Deepseek | Self::Openai | Self::Gemini
        )
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// A provider or role name that does not exist.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown {kind} `{input}` (expected one of: {expected})")]
pub struct ParseIdError {
    kind: &'static str,
    input: String,
    expected: String,
}

impl FromStr for ProviderId {
    type Err = ParseIdError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|id| id.as_str() == input)
            .ok_or_else(|| ParseIdError {
                kind: "provider",
                input: input.to_owned(),
                expected: Self::ALL.map(Self::as_str).join(", "),
            })
    }
}

/// A job the orchestrator can hand to a swappable subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Coder,
    Architect,
    BlenderScript,
    QaTester,
    LocalBg,
}

impl Role {
    pub const ALL: [Role; 5] = [
        Self::Coder,
        Self::Architect,
        Self::BlenderScript,
        Self::QaTester,
        Self::LocalBg,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Coder => "coder",
            Self::Architect => "architect",
            Self::BlenderScript => "blender_script",
            Self::QaTester => "qa_tester",
            Self::LocalBg => "local_bg",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for Role {
    type Err = ParseIdError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|role| role.as_str() == input)
            .ok_or_else(|| ParseIdError {
                kind: "role",
                input: input.to_owned(),
                expected: Self::ALL.map(Self::as_str).join(", "),
            })
    }
}

/// The principal orchestrator: Claude Opus through the Anthropic API unless
/// the user points it elsewhere (for example at `claude_code`, to use the
/// Claude login already on the machine).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OrchestratorConfig {
    pub provider: ProviderId,
    pub model: String,
    /// Allow Anthropic models (API or Claude Code) to also serve worker roles
    /// (spends the subscription quota the shell is meant to protect). Off by
    /// default.
    pub allow_fallback: bool,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            provider: ProviderId::Anthropic,
            model: DEFAULT_ORCHESTRATOR_MODEL.to_owned(),
            allow_fallback: false,
        }
    }
}

/// Connection settings for one provider. Unused fields are simply omitted.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    pub enabled: bool,
    /// Key stored in the config file. Prefer `api_key_env` when possible.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<Secret>,
    /// Name of an environment variable holding the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Executable for subprocess providers (`junie`) or local runtimes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Maximum simultaneous requests (local models use 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<usize>,
}

impl ProviderConfig {
    /// Inline key first, then the environment variable. Empty values count as
    /// missing.
    pub fn resolve_api_key(&self) -> Option<Secret> {
        if let Some(key) = self.api_key.as_ref().filter(|key| !key.is_empty()) {
            return Some(key.clone());
        }
        let name = self.api_key_env.as_deref()?;
        std::env::var(name)
            .ok()
            .map(Secret::new)
            .filter(|key| !key.is_empty())
    }
}

/// Which provider and model currently serve a role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleAssignment {
    pub provider: ProviderId,
    pub model: String,
}

impl RoleAssignment {
    pub fn new(provider: ProviderId, model: &str) -> Self {
        Self {
            provider,
            model: model.to_owned(),
        }
    }
}

/// Named snapshot of orchestrator + role model assignments (`[profiles.<name>]`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelProfile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<RoleAssignment>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<Role, RoleAssignment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillsConfig {
    /// Overrides the default `<config dir>/skills`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModsConfig {
    /// Overrides the default `<config dir>/mods`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Per-mod switch toggled by `/mods toggle`. Missing means disabled.
    pub enabled: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpServerConfig {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpConfig {
    pub servers: BTreeMap<String, McpServerConfig>,
}

/// How much conversation history and how much of each result a prompt
/// carries. The model's context window can only lower these; see
/// `runtime::context`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextConfig {
    /// Tokens kept free for the model's reply when sizing a prompt.
    pub reserve_output_tokens: u32,
    /// Most tokens of earlier conversation sent with a goal, however large
    /// the window is. This is what keeps a long session from costing more
    /// and more.
    pub max_history_tokens: u32,
    /// Most of the window (in percent) the history may take.
    pub history_percent: u8,
    /// Context window in tokens per model, for models `cwsh` does not know,
    /// or to correct a built-in figure. Keys are `model` or `provider/model`.
    pub windows: BTreeMap<String, u64>,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            reserve_output_tokens: 4_096,
            max_history_tokens: 4_000,
            history_percent: 25,
            windows: BTreeMap::new(),
        }
    }
}

/// What to do when the provider serving a role has trouble of its own (rate
/// limit, server error, network, timeout). Only ever moves to a *different*
/// provider you listed yourself; it is not a way to rotate accounts of one
/// provider around its limits. Global config only: a project file cannot set it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FailoverConfig {
    pub enabled: bool,
    /// Per role, the providers to try next, in order.
    pub chains: BTreeMap<Role, Vec<RoleAssignment>>,
}

/// Configuration for TypeSafe AI System One (`jev`) decision model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SystemOneConfig {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<Secret>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    pub base_url: String,
    pub model: String,
    pub timeout_secs: u64,
}

impl Default for SystemOneConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: None,
            api_key_env: Some("TYPESAFE_API_KEY".to_owned()),
            base_url: "https://api.typesafe.ai".to_owned(),
            model: "jev-latest".to_owned(),
            timeout_secs: 15,
        }
    }
}

impl SystemOneConfig {
    pub fn resolve_api_key(&self) -> Option<Secret> {
        if let Some(key) = self.api_key.as_ref().filter(|key| !key.is_empty()) {
            return Some(key.clone());
        }
        let name = self.api_key_env.as_deref()?;
        std::env::var(name)
            .ok()
            .map(Secret::new)
            .filter(|key| !key.is_empty())
    }
}

/// Default interaction mode and ambiguity behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InteractionConfig {
    pub default_mode: InteractionMode,
    pub ask_when_ambiguous: bool,
}

impl Default for InteractionConfig {
    fn default() -> Self {
        Self {
            default_mode: InteractionMode::Auto,
            ask_when_ambiguous: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PermissionPolicyConfig {
    pub read_workspace: bool,
    pub research: bool,
    pub workspace_write: bool,
    pub command_execution: bool,
    pub external_upload: bool,
    pub install_dependencies: bool,
    pub delete_files: bool,
    pub privileged_commands: bool,
}

impl Default for PermissionPolicyConfig {
    fn default() -> Self {
        Self {
            read_workspace: true,
            research: true,
            workspace_write: false,
            command_execution: false,
            external_upload: false,
            install_dependencies: false,
            delete_files: false,
            privileged_commands: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkipConfig {
    pub scope: String,
    pub allow_read: bool,
    pub allow_tests: bool,
    pub allow_workspace_write: bool,
}

impl Default for SkipConfig {
    fn default() -> Self {
        Self {
            scope: "session".to_owned(),
            allow_read: true,
            allow_tests: false,
            allow_workspace_write: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConfirmationConfig {
    pub require_for_installation: bool,
    pub require_for_deletion: bool,
    pub require_for_external_upload: bool,
    pub require_for_global_changes: bool,
}

impl Default for ConfirmationConfig {
    fn default() -> Self {
        Self {
            require_for_installation: true,
            require_for_deletion: true,
            require_for_external_upload: true,
            require_for_global_changes: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PermissionsConfig {
    pub default_mode: PermissionMode,
    pub policy: PermissionPolicyConfig,
    pub skip: SkipConfig,
    pub confirmation: ConfirmationConfig,
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            default_mode: PermissionMode::Ask,
            policy: PermissionPolicyConfig::default(),
            skip: SkipConfig::default(),
            confirmation: ConfirmationConfig::default(),
        }
    }
}

pub const BUILTIN_THEMES: [&str; 6] = [
    "corewave-dark",
    "gentle",
    "gentle-neon",
    "rose-cute",
    "gentle-sexy",
    "minimal-mono",
];

pub fn is_builtin_theme(name: &str) -> bool {
    BUILTIN_THEMES.contains(&name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMode {
    #[default]
    Transparent,
    Tinted,
}

impl SurfaceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transparent => "transparent",
            Self::Tinted => "tinted",
        }
    }
}

impl fmt::Display for SurfaceMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for SurfaceMode {
    type Err = ParseIdError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.trim().to_ascii_lowercase().as_str() {
            "transparent" => Ok(Self::Transparent),
            "tinted" => Ok(Self::Tinted),
            _ => Err(ParseIdError {
                kind: "surface",
                input: input.to_owned(),
                expected: "transparent, tinted".to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardStyle {
    #[default]
    Rounded,
    Float,
    Plain,
}

impl CardStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rounded => "rounded",
            Self::Float => "float",
            Self::Plain => "plain",
        }
    }
}

impl fmt::Display for CardStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for CardStyle {
    type Err = ParseIdError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.trim().to_ascii_lowercase().as_str() {
            "rounded" => Ok(Self::Rounded),
            "float" => Ok(Self::Float),
            "plain" => Ok(Self::Plain),
            _ => Err(ParseIdError {
                kind: "style",
                input: input.to_owned(),
                expected: "rounded, float, plain".to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiDensity {
    #[default]
    Comfortable,
    Compact,
}

impl UiDensity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Comfortable => "comfortable",
            Self::Compact => "compact",
        }
    }
}

impl fmt::Display for UiDensity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for UiDensity {
    type Err = ParseIdError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.trim().to_ascii_lowercase().as_str() {
            "comfortable" => Ok(Self::Comfortable),
            "compact" => Ok(Self::Compact),
            _ => Err(ParseIdError {
                kind: "density",
                input: input.to_owned(),
                expected: "comfortable, compact".to_owned(),
            }),
        }
    }
}

/// Visual appearance of the interactive shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    pub theme: String,
    pub surface: SurfaceMode,
    pub card_style: CardStyle,
    pub density: UiDensity,
    pub show_rail: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: BUILTIN_THEMES[0].to_owned(),
            surface: SurfaceMode::Transparent,
            card_style: CardStyle::Rounded,
            density: UiDensity::Comfortable,
            show_rail: true,
        }
    }
}

/// The full, merged configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub orchestrator: OrchestratorConfig,
    pub context: ContextConfig,
    pub failover: FailoverConfig,
    pub system_one: SystemOneConfig,
    pub interaction: InteractionConfig,
    pub permissions: PermissionsConfig,
    pub ui: UiConfig,
    pub providers: BTreeMap<ProviderId, ProviderConfig>,
    pub roles: BTreeMap<Role, RoleAssignment>,
    pub profiles: BTreeMap<String, ModelProfile>,
    pub skills: SkillsConfig,
    pub mods: ModsConfig,
    pub mcp: McpConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            orchestrator: OrchestratorConfig::default(),
            context: ContextConfig::default(),
            failover: FailoverConfig::default(),
            system_one: SystemOneConfig::default(),
            interaction: InteractionConfig::default(),
            permissions: PermissionsConfig::default(),
            ui: UiConfig::default(),
            providers: default_providers(),
            roles: default_roles(),
            profiles: BTreeMap::new(),
            skills: SkillsConfig::default(),
            mods: ModsConfig::default(),
            mcp: McpConfig::default(),
        }
    }
}

fn default_providers() -> BTreeMap<ProviderId, ProviderConfig> {
    let api = |env: &str, url: &str, enabled: bool| ProviderConfig {
        enabled,
        api_key_env: Some(env.to_owned()),
        base_url: Some(url.to_owned()),
        ..ProviderConfig::default()
    };
    BTreeMap::from([
        (
            ProviderId::Anthropic,
            api("ANTHROPIC_API_KEY", "https://api.anthropic.com", true),
        ),
        (
            ProviderId::Deepseek,
            api("DEEPSEEK_API_KEY", "https://api.deepseek.com", false),
        ),
        (
            ProviderId::Openai,
            api("OPENAI_API_KEY", "https://api.openai.com/v1", false),
        ),
        (
            ProviderId::Gemini,
            api(
                "GEMINI_API_KEY",
                "https://generativelanguage.googleapis.com/v1beta/openai",
                false,
            ),
        ),
        (
            ProviderId::Junie,
            ProviderConfig {
                command: Some("junie".to_owned()),
                ..ProviderConfig::default()
            },
        ),
        (
            ProviderId::ClaudeCode,
            ProviderConfig {
                command: Some("claude".to_owned()),
                ..ProviderConfig::default()
            },
        ),
        (
            ProviderId::Antigravity,
            ProviderConfig {
                command: Some("agy".to_owned()),
                ..ProviderConfig::default()
            },
        ),
        (
            ProviderId::Ollama,
            ProviderConfig {
                base_url: Some("http://localhost:11434".to_owned()),
                command: Some("ollama".to_owned()),
                max_concurrency: Some(1),
                ..ProviderConfig::default()
            },
        ),
    ])
}

fn default_roles() -> BTreeMap<Role, RoleAssignment> {
    BTreeMap::from([
        (
            Role::Coder,
            RoleAssignment::new(ProviderId::Deepseek, "deepseek-chat"),
        ),
        (
            Role::Architect,
            RoleAssignment::new(ProviderId::Deepseek, "deepseek-reasoner"),
        ),
        (
            Role::BlenderScript,
            RoleAssignment::new(ProviderId::Junie, "default"),
        ),
        (
            Role::QaTester,
            RoleAssignment::new(ProviderId::Openai, "gpt-4o"),
        ),
        (
            Role::LocalBg,
            RoleAssignment::new(ProviderId::Ollama, "qwen2.5-coder"),
        ),
    ])
}

impl Config {
    /// Fills in any provider or role the user's file leaves out, so the rest
    /// of the program can index them without handling absence.
    pub fn normalize(&mut self) {
        for (id, provider) in default_providers() {
            self.providers.entry(id).or_insert(provider);
        }
        for (role, assignment) in default_roles() {
            self.roles.entry(role).or_insert(assignment);
        }
    }

    /// Hard errors. Returns every problem found, not just the first.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut problems = Vec::new();

        if self.orchestrator.model.trim().is_empty() {
            problems.push("orchestrator.model must not be empty".to_owned());
        }
        if !self.orchestrator.provider.can_orchestrate() {
            problems.push(format!(
                "orchestrator.provider cannot be `{}`: it edits files and cannot plan; \
                 use anthropic, claude_code, openai, gemini or deepseek",
                self.orchestrator.provider
            ));
        }

        if !(1..=100).contains(&self.context.history_percent) {
            problems.push("context.history_percent must be between 1 and 100".to_owned());
        }
        if self.context.max_history_tokens == 0 {
            problems.push("context.max_history_tokens must be at least 1".to_owned());
        }
        for (model, tokens) in &self.context.windows {
            if *tokens == 0 {
                problems.push(format!("context.windows.\"{model}\" must be at least 1"));
            }
        }

        for (role, chain) in &self.failover.chains {
            let primary = self.roles.get(role).map(|assignment| assignment.provider);
            let mut seen = Vec::new();
            for entry in chain {
                if entry.model.trim().is_empty() {
                    problems.push(format!("failover.chains.{role}: a model must not be empty"));
                }
                if Some(entry.provider) == primary {
                    problems.push(format!(
                        "failover.chains.{role} lists {}, which already serves {role}: \
                         failover goes to a different provider",
                        entry.provider
                    ));
                }
                if seen.contains(&entry.provider) {
                    problems.push(format!(
                        "failover.chains.{role} lists {} twice",
                        entry.provider
                    ));
                }
                seen.push(entry.provider);
                if entry.provider.spends_anthropic_quota() && !self.orchestrator.allow_fallback {
                    problems.push(format!(
                        "failover.chains.{role} uses {}, which is reserved for the \
                         orchestrator; set orchestrator.allow_fallback = true to allow it",
                        entry.provider
                    ));
                }
            }
        }

        for (id, provider) in &self.providers {
            if provider.max_concurrency == Some(0) {
                problems.push(format!("providers.{id}.max_concurrency must be at least 1"));
            }
        }

        for (role, assignment) in &self.roles {
            if assignment.model.trim().is_empty() {
                problems.push(format!("roles.{role}.model must not be empty"));
            }
            if assignment.provider.spends_anthropic_quota() && !self.orchestrator.allow_fallback {
                problems.push(format!(
                    "roles.{role} uses {}, which is reserved for the orchestrator; \
                     set orchestrator.allow_fallback = true to allow it",
                    assignment.provider
                ));
            }
        }

        if self.system_one.enabled && self.system_one.model.trim().is_empty() {
            problems.push("system_one.model must not be empty".to_owned());
        }
        if self.system_one.timeout_secs == 0 {
            problems.push("system_one.timeout_secs must be at least 1".to_owned());
        }
        if !is_builtin_theme(&self.ui.theme) {
            problems.push(format!(
                "ui.theme `{}` is not a known theme (expected one of: {})",
                self.ui.theme,
                BUILTIN_THEMES.join(", ")
            ));
        }

        for (name, profile) in &self.profiles {
            if !crate::extension::valid_name(name) {
                problems.push(format!(
                    "profiles.{name}: profile name must use lowercase letters, digits, `-` and `_`"
                ));
            }
            if let Some(orch) = &profile.orchestrator {
                if orch.model.trim().is_empty() {
                    problems.push(format!(
                        "profiles.{name}.orchestrator.model must not be empty"
                    ));
                }
                if !orch.provider.can_orchestrate() {
                    problems.push(format!(
                        "profiles.{name}.orchestrator.provider cannot be `{}`: it edits files and cannot plan",
                        orch.provider
                    ));
                }
            }
            for (role, assignment) in &profile.roles {
                if assignment.model.trim().is_empty() {
                    problems.push(format!(
                        "profiles.{name}.roles.{role}.model must not be empty"
                    ));
                }
                if assignment.provider.spends_anthropic_quota() && !self.orchestrator.allow_fallback
                {
                    problems.push(format!(
                        "profiles.{name}.roles.{role} uses {}, which is reserved for the orchestrator; \
                         set orchestrator.allow_fallback = true to allow it",
                        assignment.provider
                    ));
                }
            }
        }

        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    /// Non-fatal issues worth showing the user (`cwsh config check`).
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();

        let orchestrator = self.orchestrator.provider;
        if self
            .providers
            .get(&orchestrator)
            .is_some_and(|provider| !provider.enabled)
        {
            if self.system_one.enabled && self.system_one.resolve_api_key().is_none() {
                warnings.push(
                "system_one is enabled but no API key was found (set TYPESAFE_API_KEY or system_one.api_key)"
                    .to_owned(),
            );
            }

            warnings.push(format!(
                "providers.{orchestrator} is disabled; the orchestrator cannot run"
            ));
        }

        for (id, provider) in &self.providers {
            if provider.enabled
                && id.uses_api_key()
                && provider.resolve_api_key().is_none()
                && self.is_in_use(*id)
            {
                if self.system_one.enabled && self.system_one.resolve_api_key().is_none() {
                    warnings.push(
                "system_one is enabled but no API key was found (set TYPESAFE_API_KEY or system_one.api_key)"
                    .to_owned(),
            );
                }

                warnings.push(format!(
                    "providers.{id} is enabled but no API key was found (run /login or set the env var)"
                ));
            }
        }

        if self.failover.enabled && self.failover.chains.values().all(Vec::is_empty) {
            if self.system_one.enabled && self.system_one.resolve_api_key().is_none() {
                warnings.push(
                "system_one is enabled but no API key was found (set TYPESAFE_API_KEY or system_one.api_key)"
                    .to_owned(),
            );
            }

            warnings.push("failover.enabled is true but no failover.chains are set".into());
        }
        for (role, chain) in &self.failover.chains {
            for entry in chain {
                let enabled = self
                    .providers
                    .get(&entry.provider)
                    .is_some_and(|provider| provider.enabled);
                if !enabled {
                    if self.system_one.enabled && self.system_one.resolve_api_key().is_none() {
                        warnings.push(
                "system_one is enabled but no API key was found (set TYPESAFE_API_KEY or system_one.api_key)"
                    .to_owned(),
            );
                    }

                    warnings.push(format!(
                        "failover.chains.{role} lists `{}`, which is disabled",
                        entry.provider
                    ));
                }
            }
        }

        for (role, assignment) in &self.roles {
            let enabled = self
                .providers
                .get(&assignment.provider)
                .is_some_and(|provider| provider.enabled);
            if !enabled {
                if self.system_one.enabled && self.system_one.resolve_api_key().is_none() {
                    warnings.push(
                "system_one is enabled but no API key was found (set TYPESAFE_API_KEY or system_one.api_key)"
                    .to_owned(),
            );
                }

                warnings.push(format!(
                    "roles.{role} points to provider `{}`, which is disabled",
                    assignment.provider
                ));
            }
        }

        if self.system_one.enabled && self.system_one.resolve_api_key().is_none() {
            warnings.push(
                "system_one is enabled but no API key was found (set TYPESAFE_API_KEY or system_one.api_key)"
                    .to_owned(),
            );
        }

        warnings
    }

    /// Whether anything is pointed at `provider`: the orchestrator, a role or a
    /// failover entry. A provider nothing uses (Anthropic, once the
    /// orchestrator runs on Claude Code) is not worth a missing-key warning.
    fn is_in_use(&self, provider: ProviderId) -> bool {
        self.orchestrator.provider == provider
            || self.roles.values().any(|role| role.provider == provider)
            || self
                .failover
                .chains
                .values()
                .flatten()
                .any(|entry| entry.provider == provider)
    }

    /// A copy that is safe to print: inline API keys are masked.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        for provider in copy.providers.values_mut() {
            if provider.api_key.as_ref().is_some_and(|key| !key.is_empty()) {
                provider.api_key = Some(Secret::new(REDACTED));
            }
        }
        if copy
            .system_one
            .api_key
            .as_ref()
            .is_some_and(|key| !key.is_empty())
        {
            copy.system_one.api_key = Some(Secret::new(REDACTED));
        }
        copy
    }

    /// Applies a trusted-by-construction project overlay (roles only).
    pub fn apply_overlay(&mut self, overlay: ProjectOverlay) {
        self.roles.extend(overlay.roles);
    }
}

/// What a per-project `.corewave.toml` may change.
///
/// Deliberately limited to `roles`: a repository you just cloned must not be
/// able to redirect `base_url`, add MCP commands or read your API keys.
/// `deny_unknown_fields` turns any other section into a clear error.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectOverlay {
    pub roles: BTreeMap<Role, RoleAssignment>,
}
