//! `RuntimeManager`: who serves each role right now, and how many requests may
//! run at once.
//!
//! - **Hot-swap.** Role assignments live behind an `Arc<RwLock<..>>`.
//!   [`RuntimeManager::swap`] changes one and persists it to `config.toml`
//!   without a restart. Calls already in flight finish on the provider they
//!   started with; the next call sees the new one.
//! - **Local models.** Every provider has a `tokio::sync::Semaphore`
//!   (Ollama defaults to 1 permit) so a CPU-only server is never saturated.
//! - **CLI tools.** Providers that edit files (Junie) also take a per-workspace
//!   `Mutex`, so two agents never write the same directory at once.
//!
//! Lock order is always workspace mutex, then semaphore. A request that waits
//! for a directory therefore never holds a concurrency slot.

pub mod context;
mod locks;
mod usage;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use thiserror::Error;
use tokio::sync::{RwLock, Semaphore};

use crate::config::store::{self, Loaded};
use crate::config::{Config, ConfigError, ProviderId, Role, RoleAssignment};
use crate::providers::{self, Completion, CompletionRequest, Provider, ProviderError};

pub use usage::ProviderUsage;

use locks::WorkspaceLocks;
use usage::UsageTracker;

/// Simultaneous requests per provider unless `max_concurrency` says otherwise.
const DEFAULT_CONCURRENCY: usize = 4;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Provider(#[from] ProviderError),

    #[error(transparent)]
    Config(#[from] ConfigError),

    #[error("provider `{provider}` is not available: {reason}")]
    Unavailable {
        provider: ProviderId,
        reason: String,
    },

    #[error("cannot swap: {0}")]
    InvalidSwap(String),

    #[error("invalid orchestrator: {0}")]
    InvalidOrchestrator(String),
}

/// What a successful [`RuntimeManager::swap`] changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapOutcome {
    pub role: Role,
    pub previous: RoleAssignment,
    pub current: RoleAssignment,
    /// Something the user should know, e.g. a project file that will win.
    pub note: Option<String>,
}

/// A finished role call plus who answered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleOutput {
    pub assignment: RoleAssignment,
    pub completion: Completion,
}

struct State {
    config: Config,
    providers: BTreeMap<ProviderId, Arc<dyn Provider>>,
    /// Why a provider has no instance (disabled, missing key, ...).
    unavailable: BTreeMap<ProviderId, String>,
    gates: BTreeMap<ProviderId, Arc<Semaphore>>,
}

impl State {
    /// Builds every enabled provider; failures become `unavailable` reasons
    /// instead of aborting, so one missing key never blocks the rest.
    fn build(config: Config) -> Self {
        let mut providers = BTreeMap::new();
        let mut unavailable = BTreeMap::new();
        for id in ProviderId::ALL {
            let Some(provider_config) = config.providers.get(&id) else {
                continue;
            };
            match providers::build(id, provider_config) {
                Ok(provider) => {
                    providers.insert(id, provider);
                }
                Err(error) => {
                    unavailable.insert(id, error.to_string());
                }
            }
        }
        Self::assemble(config, providers, unavailable)
    }

    fn assemble(
        config: Config,
        providers: BTreeMap<ProviderId, Arc<dyn Provider>>,
        unavailable: BTreeMap<ProviderId, String>,
    ) -> Self {
        let gates = providers
            .keys()
            .map(|&id| {
                let limit = config
                    .providers
                    .get(&id)
                    .and_then(|provider| provider.max_concurrency)
                    .unwrap_or_else(|| default_concurrency(id));
                (id, Arc::new(Semaphore::new(limit)))
            })
            .collect();
        Self {
            config,
            providers,
            unavailable,
            gates,
        }
    }

    fn target(&self, id: ProviderId) -> Result<Target, RuntimeError> {
        match (self.providers.get(&id), self.gates.get(&id)) {
            (Some(provider), Some(gate)) => Ok(Target {
                provider: Arc::clone(provider),
                gate: Arc::clone(gate),
            }),
            _ => Err(RuntimeError::Unavailable {
                provider: id,
                reason: self
                    .unavailable
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| format!("provider `{id}` is not configured")),
            }),
        }
    }
}

/// Local and agentic backends are serialized by default.
fn default_concurrency(id: ProviderId) -> usize {
    match id {
        ProviderId::Ollama | ProviderId::Junie => 1,
        // Each call is a whole `claude` process on the user's own login.
        ProviderId::ClaudeCode | ProviderId::Antigravity => 2,
        _ => DEFAULT_CONCURRENCY,
    }
}

struct Target {
    provider: Arc<dyn Provider>,
    gate: Arc<Semaphore>,
}

struct Inner {
    /// File that `swap` persists to.
    config_path: PathBuf,
    /// A `.corewave.toml` in effect, if any. Mentioned when a swap may be
    /// overridden by it on the next start.
    project_file: Option<PathBuf>,
    state: RwLock<State>,
    locks: WorkspaceLocks,
    usage: UsageTracker,
}

/// Cheap to clone: every clone shares the same state.
#[derive(Clone)]
pub struct RuntimeManager {
    inner: Arc<Inner>,
}

impl RuntimeManager {
    pub fn new(loaded: &Loaded) -> Self {
        Self::from_state(
            loaded.global_path.clone(),
            loaded.project_path.clone(),
            State::build(loaded.config.clone()),
        )
    }

    /// Test seam: use ready-made providers instead of building real ones.
    #[cfg(test)]
    pub(crate) fn with_providers(
        config: Config,
        config_path: PathBuf,
        providers: Vec<Arc<dyn Provider>>,
    ) -> Self {
        let providers: BTreeMap<_, _> = providers.into_iter().map(|p| (p.id(), p)).collect();
        let unavailable = ProviderId::ALL
            .into_iter()
            .filter(|id| !providers.contains_key(id))
            .map(|id| (id, format!("provider `{id}` was not provided")))
            .collect();
        Self::from_state(
            config_path,
            None,
            State::assemble(config, providers, unavailable),
        )
    }

    fn from_state(config_path: PathBuf, project_file: Option<PathBuf>, state: State) -> Self {
        Self {
            inner: Arc::new(Inner {
                config_path,
                project_file,
                state: RwLock::new(state),
                locks: WorkspaceLocks::default(),
                usage: UsageTracker::default(),
            }),
        }
    }

    /// Replaces the whole configuration (after `/login` or `/config edit`).
    /// Providers are rebuilt; calls in flight keep the instances they hold.
    pub async fn reload(&self, config: Config) {
        *self.inner.state.write().await = State::build(config);
    }

    pub async fn config(&self) -> Config {
        self.inner.state.read().await.config.clone()
    }

    pub async fn assignments(&self) -> BTreeMap<Role, RoleAssignment> {
        self.inner.state.read().await.config.roles.clone()
    }

    /// Why each provider is unusable right now (empty when all are fine).
    pub async fn unavailable(&self) -> BTreeMap<ProviderId, String> {
        self.inner.state.read().await.unavailable.clone()
    }

    pub fn usage(&self) -> BTreeMap<ProviderId, ProviderUsage> {
        self.inner.usage.snapshot()
    }

    pub async fn orchestrator_model(&self) -> String {
        self.orchestrator().await.model
    }

    /// Who plans and reviews right now.
    pub async fn orchestrator(&self) -> RoleAssignment {
        let state = self.inner.state.read().await;
        RoleAssignment {
            provider: state.config.orchestrator.provider,
            model: state.config.orchestrator.model.clone(),
        }
    }

    /// Points `role` at another provider and model, and saves it.
    ///
    /// Validated first, then written to disk, then applied in memory, so a
    /// failure at any step leaves memory and disk as they were.
    pub async fn swap(
        &self,
        role: Role,
        provider: ProviderId,
        model: &str,
    ) -> Result<SwapOutcome, RuntimeError> {
        let model = model.trim();
        if model.is_empty() {
            return Err(RuntimeError::InvalidSwap(
                "the model must not be empty".into(),
            ));
        }

        // Held until the end, so two swaps cannot interleave.
        let mut state = self.inner.state.write().await;

        if provider.spends_anthropic_quota() && !state.config.orchestrator.allow_fallback {
            return Err(RuntimeError::InvalidSwap(format!(
                "{provider} is reserved for the orchestrator; set \
                 orchestrator.allow_fallback = true to use it for a role"
            )));
        }
        state.target(provider)?;

        let path = self.inner.config_path.clone();
        let saved_model = model.to_owned();
        tokio::task::spawn_blocking(move || store::set_role(&path, role, provider, &saved_model))
            .await
            .expect("the config writer panicked")?;

        let current = RoleAssignment {
            provider,
            model: model.to_owned(),
        };
        let previous = state
            .config
            .roles
            .insert(role, current.clone())
            .expect("normalize() guarantees every role is assigned");

        let note = self.inner.project_file.as_ref().map(|file| {
            format!(
                "{} is active; if it sets roles.{role}, it overrides this swap on the next start",
                file.display()
            )
        });
        Ok(SwapOutcome {
            role,
            previous,
            current,
            note,
        })
    }

    /// Changes the orchestrator's model, and its provider when one is given,
    /// and saves it. Returns what it was before. Same order as
    /// [`RuntimeManager::swap`]: validate, write, apply.
    pub async fn set_orchestrator(
        &self,
        provider: Option<ProviderId>,
        model: &str,
    ) -> Result<RoleAssignment, RuntimeError> {
        let model = model.trim();
        if model.is_empty() {
            return Err(RuntimeError::InvalidOrchestrator(
                "the model must not be empty".into(),
            ));
        }

        let mut state = self.inner.state.write().await;

        let current = state.config.orchestrator.provider;
        let provider = provider.unwrap_or(current);
        if !provider.can_orchestrate() {
            return Err(RuntimeError::InvalidOrchestrator(format!(
                "{provider} edits files and cannot plan; use anthropic, claude_code, \
                 openai, gemini or deepseek"
            )));
        }
        if provider != current {
            // Moving to another provider needs it to work; a model change
            // does not (the banner already says when the current one cannot).
            state.target(provider)?;
        }

        let path = self.inner.config_path.clone();
        let saved_model = model.to_owned();
        tokio::task::spawn_blocking(move || {
            store::set_orchestrator(&path, Some(provider), &saved_model)
        })
        .await
        .expect("the config writer panicked")?;

        let previous = RoleAssignment {
            provider: current,
            model: std::mem::replace(&mut state.config.orchestrator.model, model.to_owned()),
        };
        state.config.orchestrator.provider = provider;
        Ok(previous)
    }

    /// Switches a mod on or off and saves it. Same order as
    /// [`RuntimeManager::swap`]: write, then apply.
    pub async fn set_mod_enabled(&self, name: &str, enabled: bool) -> Result<(), RuntimeError> {
        let mut state = self.inner.state.write().await;

        let path = self.inner.config_path.clone();
        let saved_name = name.to_owned();
        tokio::task::spawn_blocking(move || store::set_mod_enabled(&path, &saved_name, enabled))
            .await
            .expect("the config writer panicked")?;

        state.config.mods.enabled.insert(name.to_owned(), enabled);
        Ok(())
    }

    /// Runs `request` on whoever serves `role`. The request's `model` is
    /// replaced by the role's model.
    pub async fn run_role(
        &self,
        role: Role,
        mut request: CompletionRequest,
    ) -> Result<RoleOutput, RuntimeError> {
        // Resolve under the read lock, then release it before any I/O so a
        // swap never waits for a slow model.
        let (assignment, target) = {
            let state = self.inner.state.read().await;
            let assignment = state
                .config
                .roles
                .get(&role)
                .cloned()
                .expect("normalize() guarantees every role is assigned");
            let target = state.target(assignment.provider)?;
            (assignment, target)
        };
        request.model.clone_from(&assignment.model);
        let completion = self.execute(target, request).await?;
        Ok(RoleOutput {
            assignment,
            completion,
        })
    }

    /// Runs `request` on the orchestrator (`orchestrator.provider`, whatever
    /// `allow_fallback` says). The request's `model` is replaced by
    /// `orchestrator.model`.
    pub async fn run_orchestrator(
        &self,
        mut request: CompletionRequest,
    ) -> Result<Completion, RuntimeError> {
        let target = {
            let state = self.inner.state.read().await;
            request.model.clone_from(&state.config.orchestrator.model);
            state.target(state.config.orchestrator.provider)?
        };
        self.execute(target, request).await
    }

    async fn execute(
        &self,
        target: Target,
        request: CompletionRequest,
    ) -> Result<Completion, RuntimeError> {
        let Target { provider, gate } = target;
        let id = provider.id();

        let _workspace = if provider.mutates_workspace() {
            Some(self.inner.locks.lock(request.workspace.as_deref()).await)
        } else {
            None
        };
        let _permit = gate
            .acquire_owned()
            .await
            .expect("provider semaphores are never closed");

        match provider.complete(&request).await {
            Ok(completion) => {
                self.inner.usage.record_success(id, completion.usage);
                Ok(completion)
            }
            Err(error) => {
                self.inner.usage.record_failure(id);
                Err(error.into())
            }
        }
    }
}

#[cfg(test)]
mod tests;
