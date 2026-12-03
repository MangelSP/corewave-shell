use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::config::store::DEFAULT_TEMPLATE;
use crate::providers::testutil::FakeProvider;

/// Providers every default role points at, plus the orchestrator's.
struct Fakes {
    anthropic: Arc<FakeProvider>,
    deepseek: Arc<FakeProvider>,
    openai: Arc<FakeProvider>,
    ollama: Arc<FakeProvider>,
    junie: Arc<FakeProvider>,
}

impl Fakes {
    fn new() -> Self {
        Self {
            anthropic: FakeProvider::new(ProviderId::Anthropic).shared(),
            deepseek: FakeProvider::new(ProviderId::Deepseek).shared(),
            openai: FakeProvider::new(ProviderId::Openai).shared(),
            ollama: FakeProvider::new(ProviderId::Ollama).shared(),
            junie: FakeProvider::new(ProviderId::Junie).mutating().shared(),
        }
    }

    fn all(&self) -> Vec<Arc<dyn Provider>> {
        vec![
            self.anthropic.clone(),
            self.deepseek.clone(),
            self.openai.clone(),
            self.ollama.clone(),
            self.junie.clone(),
        ]
    }

    fn manager(&self, dir: &tempfile::TempDir) -> RuntimeManager {
        manager(Config::default(), dir, self.all())
    }
}

fn manager(
    config: Config,
    dir: &tempfile::TempDir,
    providers: Vec<Arc<dyn Provider>>,
) -> RuntimeManager {
    RuntimeManager::with_providers(config, dir.path().join("config.toml"), providers)
}

fn request(prompt: &str) -> CompletionRequest {
    CompletionRequest::new("ignored", prompt)
}

#[tokio::test]
async fn a_role_runs_on_its_assigned_provider_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    let runtime = fakes.manager(&dir);

    let output = runtime
        .run_role(Role::Coder, request("hello"))
        .await
        .unwrap();

    assert_eq!(output.assignment.provider, ProviderId::Deepseek);
    assert_eq!(output.completion.text, "deepseek:deepseek-chat:hello");
    assert_eq!(fakes.deepseek.calls().len(), 1);
    assert!(fakes.openai.calls().is_empty());
}

#[tokio::test]
async fn swap_redirects_later_calls_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    let runtime = fakes.manager(&dir);

    let outcome = runtime
        .swap(Role::Coder, ProviderId::Openai, "gpt-4o-mini")
        .await
        .unwrap();
    assert_eq!(outcome.previous.provider, ProviderId::Deepseek);
    assert_eq!(outcome.current.model, "gpt-4o-mini");

    let output = runtime.run_role(Role::Coder, request("hi")).await.unwrap();
    assert_eq!(output.completion.text, "openai:gpt-4o-mini:hi");

    // It survives a restart: a fresh load of the file sees the swap.
    let loaded = store::load(&dir.path().join("config.toml"), dir.path()).unwrap();
    let saved = &loaded.config.roles[&Role::Coder];
    assert_eq!(saved.provider, ProviderId::Openai);
    assert_eq!(saved.model, "gpt-4o-mini");
}

#[tokio::test]
async fn swap_keeps_the_users_comments_and_other_roles() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, DEFAULT_TEMPLATE).unwrap();
    let fakes = Fakes::new();
    let runtime = fakes.manager(&dir);

    runtime
        .swap(Role::QaTester, ProviderId::Deepseek, "deepseek-chat")
        .await
        .unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# The principal orchestrator plans, splits work"));
    assert!(text.contains("# --- Roles"));
    let config = store::parse_config(&text, Some(&path)).unwrap();
    assert_eq!(config.roles[&Role::QaTester].provider, ProviderId::Deepseek);
    assert_eq!(config.roles[&Role::Coder].provider, ProviderId::Deepseek);
    assert_eq!(config.roles[&Role::LocalBg].provider, ProviderId::Ollama);
}

#[tokio::test]
async fn swap_creates_the_file_when_there_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    let runtime = fakes.manager(&dir);
    let path = dir.path().join("config.toml");
    assert!(!path.exists());

    runtime
        .swap(Role::Architect, ProviderId::Openai, "o3")
        .await
        .unwrap();

    assert!(path.is_file());
}

#[tokio::test]
async fn anthropic_is_refused_for_roles_unless_fallback_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    let runtime = fakes.manager(&dir);

    let error = runtime
        .swap(Role::Coder, ProviderId::Anthropic, "claude-sonnet-5-5")
        .await
        .unwrap_err();
    assert!(matches!(error, RuntimeError::InvalidSwap(_)), "{error}");
    assert!(!dir.path().join("config.toml").exists());
    assert_eq!(
        runtime.assignments().await[&Role::Coder].provider,
        ProviderId::Deepseek
    );

    // The opt-in must be in the file too: set_role validates what it writes.
    let mut config = Config::default();
    config.orchestrator.allow_fallback = true;
    store::save(&config, &dir.path().join("config.toml")).unwrap();
    let allowed = manager(config, &dir, fakes.all());
    allowed
        .swap(Role::Coder, ProviderId::Anthropic, "claude-sonnet-5-5")
        .await
        .unwrap();
}

#[tokio::test]
async fn swapping_to_an_unavailable_provider_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    // Gemini has no instance in this runtime.
    let runtime = fakes.manager(&dir);

    let error = runtime
        .swap(Role::Coder, ProviderId::Gemini, "gemini-2.5-pro")
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        RuntimeError::Unavailable {
            provider: ProviderId::Gemini,
            ..
        }
    ));
    assert!(!dir.path().join("config.toml").exists());
    assert_eq!(
        runtime.assignments().await[&Role::Coder].provider,
        ProviderId::Deepseek
    );
}

#[tokio::test]
async fn an_empty_model_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    let error = runtime
        .swap(Role::Coder, ProviderId::Openai, "   ")
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::InvalidSwap(_)));
}

#[tokio::test]
async fn a_failed_write_leaves_memory_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    // The "file" is a directory, so persisting must fail.
    let runtime =
        RuntimeManager::with_providers(Config::default(), dir.path().to_path_buf(), fakes.all());

    let error = runtime
        .swap(Role::Coder, ProviderId::Openai, "gpt-4o")
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::Config(_)), "{error}");
    assert_eq!(
        runtime.assignments().await[&Role::Coder].provider,
        ProviderId::Deepseek
    );
}

#[tokio::test]
async fn a_call_in_flight_finishes_on_the_old_provider_after_a_swap() {
    let dir = tempfile::tempdir().unwrap();
    let slow_deepseek = FakeProvider::new(ProviderId::Deepseek)
        .delayed(Duration::from_millis(150))
        .shared();
    let openai = FakeProvider::new(ProviderId::Openai).shared();
    let runtime = manager(
        Config::default(),
        &dir,
        vec![slow_deepseek.clone(), openai.clone()],
    );

    let in_flight = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.run_role(Role::Coder, request("old")).await }
    });
    tokio::time::sleep(Duration::from_millis(30)).await;

    runtime
        .swap(Role::Coder, ProviderId::Openai, "gpt-4o")
        .await
        .unwrap();
    let after = runtime.run_role(Role::Coder, request("new")).await.unwrap();

    assert_eq!(after.completion.text, "openai:gpt-4o:new");
    let before = in_flight.await.unwrap().unwrap();
    assert_eq!(before.completion.text, "deepseek:deepseek-chat:old");
}

#[tokio::test]
async fn ollama_is_limited_to_one_request_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let ollama = FakeProvider::new(ProviderId::Ollama)
        .delayed(Duration::from_millis(30))
        .shared();
    let runtime = manager(Config::default(), &dir, vec![ollama.clone()]);

    let calls = (0..5).map(|n| {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .run_role(Role::LocalBg, request(&format!("job {n}")))
                .await
        })
    });
    for call in calls.collect::<Vec<_>>() {
        call.await.unwrap().unwrap();
    }

    assert_eq!(ollama.calls().len(), 5);
    assert_eq!(ollama.peak_concurrency(), 1);
}

#[tokio::test]
async fn max_concurrency_comes_from_the_config() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config
        .providers
        .get_mut(&ProviderId::Deepseek)
        .unwrap()
        .max_concurrency = Some(2);
    let deepseek = FakeProvider::new(ProviderId::Deepseek)
        .delayed(Duration::from_millis(40))
        .shared();
    let runtime = manager(config, &dir, vec![deepseek.clone()]);

    let calls: Vec<_> = (0..6)
        .map(|n| {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .run_role(Role::Coder, request(&format!("job {n}")))
                    .await
            })
        })
        .collect();
    for call in calls {
        call.await.unwrap().unwrap();
    }

    assert_eq!(deepseek.peak_concurrency(), 2);
}

/// Junie edits files, so two runs in the same directory must not overlap even
/// when the concurrency limit would allow it.
#[tokio::test]
async fn agents_never_share_a_workspace_but_may_share_the_machine() {
    let work = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config
        .providers
        .get_mut(&ProviderId::Junie)
        .unwrap()
        .max_concurrency = Some(4);

    let run = |workspace: PathBuf, junie: Arc<FakeProvider>| {
        let runtime = manager(config.clone(), &dir, vec![junie]);
        async move {
            let jobs: Vec<_> = (0..3)
                .map(|n| {
                    let runtime = runtime.clone();
                    let workspace = workspace.clone();
                    tokio::spawn(async move {
                        runtime
                            .run_role(
                                Role::BlenderScript,
                                request(&format!("job {n}")).with_workspace(Some(workspace)),
                            )
                            .await
                    })
                })
                .collect();
            for job in jobs {
                job.await.unwrap().unwrap();
            }
        }
    };

    let same_dir = FakeProvider::new(ProviderId::Junie)
        .mutating()
        .delayed(Duration::from_millis(30))
        .shared();
    run(work.path().to_path_buf(), same_dir.clone()).await;
    assert_eq!(same_dir.peak_concurrency(), 1);

    // Different directories run side by side.
    let two_dirs = FakeProvider::new(ProviderId::Junie)
        .mutating()
        .delayed(Duration::from_millis(60))
        .shared();
    let runtime = manager(config.clone(), &dir, vec![two_dirs.clone()]);
    let jobs: Vec<_> = [work.path(), other.path()]
        .into_iter()
        .map(|path| {
            let runtime = runtime.clone();
            let path = path.to_path_buf();
            tokio::spawn(async move {
                runtime
                    .run_role(
                        Role::BlenderScript,
                        request("job").with_workspace(Some(path)),
                    )
                    .await
            })
        })
        .collect();
    for job in jobs {
        job.await.unwrap().unwrap();
    }
    assert_eq!(two_dirs.peak_concurrency(), 2);
}

#[tokio::test]
async fn the_orchestrator_ignores_allow_fallback_and_uses_its_own_model() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    let runtime = fakes.manager(&dir);
    assert!(!runtime.config().await.orchestrator.allow_fallback);

    let completion = runtime.run_orchestrator(request("plan")).await.unwrap();

    assert_eq!(completion.text, "anthropic:claude-opus-5-5:plan");
    assert_eq!(runtime.orchestrator_model().await, "claude-opus-5-5");
}

#[tokio::test]
async fn a_missing_provider_explains_why() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = manager(Config::default(), &dir, vec![]);

    let error = runtime
        .run_role(Role::Coder, request("hi"))
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::Unavailable { .. }));
    assert!(error.to_string().contains("deepseek"));
}

#[tokio::test]
async fn usage_counts_calls_tokens_and_failures() {
    let dir = tempfile::tempdir().unwrap();
    let deepseek = FakeProvider::new(ProviderId::Deepseek)
        .scripted(vec![Ok("fine"), Err("boom")])
        .shared();
    let runtime = manager(Config::default(), &dir, vec![deepseek]);

    runtime.run_role(Role::Coder, request("a")).await.unwrap();
    runtime
        .run_role(Role::Coder, request("b"))
        .await
        .unwrap_err();

    let usage = runtime.usage()[&ProviderId::Deepseek];
    assert_eq!(usage.calls, 2);
    assert_eq!(usage.failures, 1);
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 5);
}

#[tokio::test]
async fn reload_applies_a_new_config() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    let mut config = runtime.config().await;
    config.orchestrator.model = "claude-opus-5-6".to_owned();
    runtime.reload(config).await;

    assert_eq!(runtime.orchestrator_model().await, "claude-opus-5-6");
}

#[tokio::test]
async fn the_orchestrator_model_can_be_changed_and_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    let previous = runtime
        .set_orchestrator(None, "  claude-opus-5-6 ")
        .await
        .unwrap();

    assert_eq!(previous.provider, ProviderId::Anthropic);
    assert_eq!(previous.model, "claude-opus-5-5");
    assert_eq!(runtime.orchestrator_model().await, "claude-opus-5-6");
    assert_eq!(runtime.orchestrator().await.provider, ProviderId::Anthropic);
    let saved = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(saved.contains("model = \"claude-opus-5-6\""), "{saved}");
}

#[tokio::test]
async fn an_empty_orchestrator_model_is_rejected_and_nothing_changes() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    let error = runtime.set_orchestrator(None, "  ").await.unwrap_err();

    assert!(matches!(error, RuntimeError::InvalidOrchestrator(_)));
    assert_eq!(runtime.orchestrator_model().await, "claude-opus-5-5");
    assert!(!dir.path().join("config.toml").exists());
}

#[tokio::test]
async fn the_orchestrator_can_move_to_another_provider_and_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::new();
    let claude_code = FakeProvider::new(ProviderId::ClaudeCode).shared();
    let mut providers = fakes.all();
    providers.push(claude_code.clone());
    let runtime = manager(Config::default(), &dir, providers);

    let previous = runtime
        .set_orchestrator(Some(ProviderId::ClaudeCode), "claude-opus-5-5")
        .await
        .unwrap();

    assert_eq!(previous.provider, ProviderId::Anthropic);
    let completion = runtime.run_orchestrator(request("plan")).await.unwrap();
    assert_eq!(completion.text, "claude_code:claude-opus-5-5:plan");
    assert_eq!(claude_code.calls().len(), 1);
    assert!(fakes.anthropic.calls().is_empty());
    let saved = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(saved.contains("provider = \"claude_code\""), "{saved}");

    // A later model change keeps the provider it was moved to.
    runtime
        .set_orchestrator(None, "claude-opus-5-6")
        .await
        .unwrap();
    assert_eq!(
        runtime.orchestrator().await.provider,
        ProviderId::ClaudeCode
    );
}

#[tokio::test]
async fn moving_the_orchestrator_to_an_unavailable_provider_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    let error = runtime
        .set_orchestrator(Some(ProviderId::ClaudeCode), "claude-opus-5-5")
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::Unavailable { .. }), "{error}");
    assert_eq!(runtime.orchestrator().await.provider, ProviderId::Anthropic);
    assert!(!dir.path().join("config.toml").exists());
}

#[tokio::test]
async fn junie_cannot_be_the_orchestrator() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    let error = runtime
        .set_orchestrator(Some(ProviderId::Junie), "default")
        .await
        .unwrap_err();

    assert!(
        matches!(error, RuntimeError::InvalidOrchestrator(_)),
        "{error}"
    );
    assert!(!dir.path().join("config.toml").exists());
}

#[tokio::test]
async fn claude_code_is_reserved_for_the_orchestrator_like_the_api() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    let error = runtime
        .swap(Role::Coder, ProviderId::ClaudeCode, "claude-sonnet-5-5")
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::InvalidSwap(_)), "{error}");
    assert!(error.to_string().contains("claude_code"), "{error}");
}

#[tokio::test]
async fn a_mod_can_be_switched_on_and_off_and_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Fakes::new().manager(&dir);

    runtime.set_mod_enabled("tests-first", true).await.unwrap();
    assert!(runtime.config().await.mods.enabled["tests-first"]);
    let saved = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(saved.contains("tests-first = true"), "{saved}");

    runtime.set_mod_enabled("tests-first", false).await.unwrap();
    assert!(!runtime.config().await.mods.enabled["tests-first"]);
}

#[tokio::test]
async fn a_failed_write_leaves_the_mod_switch_untouched() {
    let dir = tempfile::tempdir().unwrap();
    // The "file" is a directory, so persisting must fail.
    let runtime = RuntimeManager::with_providers(
        Config::default(),
        dir.path().to_path_buf(),
        Fakes::new().all(),
    );

    let error = runtime.set_mod_enabled("m", true).await.unwrap_err();

    assert!(matches!(error, RuntimeError::Config(_)), "{error}");
    assert!(runtime.config().await.mods.enabled.is_empty());
}

// --- failover ---------------------------------------------------------------

fn failover_config(chain: Vec<RoleAssignment>) -> Config {
    let mut config = Config::default();
    config.failover.enabled = true;
    config.failover.chains.insert(Role::Coder, chain);
    config
}

fn openai_backup() -> RoleAssignment {
    RoleAssignment {
        provider: ProviderId::Openai,
        model: "gpt-4o".to_owned(),
    }
}

/// The coder's provider (deepseek) fails with `status`; openai is a healthy
/// backup. Returns the manager and both fakes.
fn flaky_coder(
    config: Config,
    status: u16,
) -> (
    RuntimeManager,
    Arc<FakeProvider>,
    Arc<FakeProvider>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let deepseek = FakeProvider::new(ProviderId::Deepseek)
        .failing_with_http(status)
        .shared();
    let openai = FakeProvider::new(ProviderId::Openai).shared();
    let runtime = manager(config, &dir, vec![deepseek.clone(), openai.clone()]);
    (runtime, deepseek, openai, dir)
}

#[tokio::test]
async fn trouble_with_the_provider_moves_the_call_to_the_next_one() {
    let (runtime, deepseek, openai, _dir) =
        flaky_coder(failover_config(vec![openai_backup()]), 429);

    let output = runtime
        .run_role(Role::Coder, request("hello"))
        .await
        .unwrap();

    assert_eq!(output.assignment, openai_backup());
    assert_eq!(output.completion.text, "openai:gpt-4o:hello");
    assert_eq!(output.failed_over.len(), 1);
    assert_eq!(
        output.failed_over[0].assignment.provider,
        ProviderId::Deepseek
    );
    assert!(output.failed_over[0].reason.contains("429"));
    assert_eq!(deepseek.calls().len(), 1);
    assert_eq!(openai.calls().len(), 1);
    // /cost sees both: the failure and the success.
    let usage = runtime.usage();
    assert_eq!(usage[&ProviderId::Deepseek].failures, 1);
    assert_eq!(usage[&ProviderId::Openai].calls, 1);
}

#[tokio::test]
async fn failover_stays_off_unless_enabled_even_with_a_chain() {
    let mut config = failover_config(vec![openai_backup()]);
    config.failover.enabled = false;
    let (runtime, _deepseek, openai, _dir) = flaky_coder(config, 429);

    let error = runtime
        .run_role(Role::Coder, request("hi"))
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::Provider(_)), "{error}");
    assert!(openai.calls().is_empty());
}

#[tokio::test]
async fn a_bad_key_or_request_is_reported_not_worked_around() {
    for status in [400, 401, 403] {
        let (runtime, _deepseek, openai, _dir) =
            flaky_coder(failover_config(vec![openai_backup()]), status);

        let error = runtime
            .run_role(Role::Coder, request("hi"))
            .await
            .unwrap_err();

        assert!(
            matches!(error, RuntimeError::Provider(_)),
            "{status}: {error}"
        );
        assert!(openai.calls().is_empty(), "{status} must not fail over");
    }
}

#[tokio::test]
async fn when_every_provider_has_trouble_the_error_names_them_all() {
    let dir = tempfile::tempdir().unwrap();
    let deepseek = FakeProvider::new(ProviderId::Deepseek)
        .failing_with_http(503)
        .shared();
    let openai = FakeProvider::new(ProviderId::Openai)
        .failing_with_http(429)
        .shared();
    let runtime = manager(
        failover_config(vec![openai_backup()]),
        &dir,
        vec![deepseek, openai],
    );

    let error = runtime
        .run_role(Role::Coder, request("hi"))
        .await
        .unwrap_err();

    assert!(
        matches!(error, RuntimeError::FailedEverywhere { .. }),
        "{error}"
    );
    let message = error.to_string();
    assert!(
        message.contains("deepseek") && message.contains("503"),
        "{message}"
    );
    assert!(
        message.contains("openai") && message.contains("429"),
        "{message}"
    );
}

#[tokio::test]
async fn a_fallback_that_cannot_run_is_skipped_and_the_original_error_returned() {
    let dir = tempfile::tempdir().unwrap();
    let deepseek = FakeProvider::new(ProviderId::Deepseek)
        .failing_with_http(500)
        .shared();
    // openai is in the chain but was never built (disabled, no key...).
    let runtime = manager(failover_config(vec![openai_backup()]), &dir, vec![deepseek]);

    let error = runtime
        .run_role(Role::Coder, request("hi"))
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::Provider(_)), "{error}");
}

#[tokio::test]
async fn a_provider_is_never_tried_twice_so_it_cannot_become_a_retry_loop() {
    // Not valid on disk, but a swap can leave a chain like this behind.
    let own = RoleAssignment {
        provider: ProviderId::Deepseek,
        model: "deepseek-reasoner".to_owned(),
    };
    let (runtime, deepseek, openai, _dir) =
        flaky_coder(failover_config(vec![own, openai_backup()]), 429);

    let output = runtime.run_role(Role::Coder, request("hi")).await.unwrap();

    assert_eq!(output.assignment.provider, ProviderId::Openai);
    assert_eq!(deepseek.calls().len(), 1);
    assert_eq!(openai.calls().len(), 1);
}

#[tokio::test]
async fn a_role_without_a_chain_behaves_as_before() {
    let mut config = Config::default();
    config.failover.enabled = true;
    config
        .failover
        .chains
        .insert(Role::Architect, vec![openai_backup()]);
    let (runtime, _deepseek, openai, _dir) = flaky_coder(config, 429);

    let error = runtime
        .run_role(Role::Coder, request("hi"))
        .await
        .unwrap_err();

    assert!(matches!(error, RuntimeError::Provider(_)), "{error}");
    assert!(openai.calls().is_empty());
}
