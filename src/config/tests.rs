use super::store::{self, DEFAULT_TEMPLATE, parse_config};
use super::*;

#[test]
fn shipped_template_matches_built_in_defaults() {
    let from_template = parse_config(DEFAULT_TEMPLATE, None).expect("template must be valid");
    assert_eq!(from_template, Config::default());
}

#[test]
fn defaults_are_valid_and_keep_local_ai_off() {
    let config = Config::default();
    assert!(config.validate().is_ok());
    assert!(!config.providers[&ProviderId::Ollama].enabled);
    assert_eq!(
        config.providers[&ProviderId::Ollama].max_concurrency,
        Some(1)
    );
    assert!(!config.orchestrator.allow_fallback);
}

#[test]
fn partial_file_gets_missing_providers_and_roles_filled_in() {
    let config = parse_config(
        r#"
        [roles.coder]
        provider = "openai"
        model = "gpt-4o"
        "#,
        None,
    )
    .unwrap();

    assert_eq!(config.roles[&Role::Coder].provider, ProviderId::Openai);
    assert_eq!(config.roles.len(), Role::ALL.len());
    assert_eq!(config.providers.len(), ProviderId::ALL.len());
}

#[test]
fn unknown_fields_are_rejected_so_typos_are_caught() {
    let err = parse_config("[orchestrator]\nmodle = \"x\"\n", None).unwrap_err();
    assert!(matches!(err, ConfigError::Parse { .. }), "{err}");
}

#[test]
fn anthropic_worker_role_requires_explicit_fallback_opt_in() {
    let text = r#"
        [roles.coder]
        provider = "anthropic"
        model = "claude-sonnet-5-5"
    "#;
    let err = parse_config(text, None).unwrap_err();
    assert!(err.to_string().contains("allow_fallback"), "{err}");

    let allowed = format!("[orchestrator]\nallow_fallback = true\n{text}");
    assert!(parse_config(&allowed, None).is_ok());
}

#[test]
fn validation_reports_every_problem() {
    let err = parse_config(
        r#"
        [orchestrator]
        model = " "
        [providers.ollama]
        max_concurrency = 0
        "#,
        None,
    )
    .unwrap_err();

    let ConfigError::Invalid { problems, .. } = err else {
        panic!("expected Invalid");
    };
    assert_eq!(problems.len(), 2, "{problems:?}");
}

#[test]
fn warnings_flag_enabled_provider_without_key() {
    let mut config = Config::default();
    config
        .providers
        .get_mut(&ProviderId::Deepseek)
        .unwrap()
        .enabled = true;
    config
        .providers
        .get_mut(&ProviderId::Deepseek)
        .unwrap()
        .api_key_env = Some("CWSH_TEST_SURELY_UNSET_VAR".into());

    let warnings = config.warnings();
    assert!(
        warnings.iter().any(|w| w.contains("providers.deepseek")),
        "{warnings:?}"
    );
}

#[test]
fn inline_api_key_resolves_and_secret_never_appears_in_debug() {
    let provider = ProviderConfig {
        api_key: Some(Secret::new("sk-super-secret")),
        ..ProviderConfig::default()
    };
    assert_eq!(
        provider.resolve_api_key().unwrap().expose(),
        "sk-super-secret"
    );
    assert!(!format!("{provider:?}").contains("sk-super-secret"));
}

#[test]
fn unset_env_var_resolves_to_none() {
    let provider = ProviderConfig {
        api_key_env: Some("CWSH_TEST_SURELY_UNSET_VAR".into()),
        ..ProviderConfig::default()
    };
    assert!(provider.resolve_api_key().is_none());
}

#[test]
fn redacted_copy_masks_inline_keys() {
    let mut config = Config::default();
    config
        .providers
        .get_mut(&ProviderId::Openai)
        .unwrap()
        .api_key = Some(Secret::new("sk-super-secret"));

    let printed = toml::to_string_pretty(&config.redacted()).unwrap();
    assert!(!printed.contains("sk-super-secret"));
    assert!(printed.contains("<redacted>"));
}

#[test]
fn missing_global_file_falls_back_to_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let loaded = store::load(&dir.path().join("config.toml"), dir.path()).unwrap();
    assert!(!loaded.global_exists);
    assert_eq!(loaded.config, Config::default());
}

#[test]
fn save_then_load_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/config.toml");

    let mut config = Config::default();
    config.roles.insert(
        Role::Coder,
        RoleAssignment {
            provider: ProviderId::Openai,
            model: "o3-mini".into(),
        },
    );
    store::save(&config, &path).unwrap();

    let loaded = store::load(&path, dir.path()).unwrap();
    assert!(loaded.global_exists);
    assert_eq!(loaded.config, config);
}

#[cfg(unix)]
#[test]
fn saved_config_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::save(&Config::default(), &path).unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn init_refuses_to_overwrite_without_force() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    store::init(&path, false).unwrap();
    assert!(matches!(
        store::init(&path, false),
        Err(ConfigError::AlreadyExists(_))
    ));
    store::init(&path, true).unwrap();
}

#[test]
fn project_overlay_overrides_roles() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(paths::PROJECT_FILE),
        "[roles.qa_tester]\nprovider = \"deepseek\"\nmodel = \"deepseek-chat\"\n",
    )
    .unwrap();

    let loaded = store::load(&dir.path().join("missing.toml"), dir.path()).unwrap();
    assert!(loaded.project_path.is_some());
    assert_eq!(
        loaded.config.roles[&Role::QaTester].provider,
        ProviderId::Deepseek
    );
}

#[test]
fn project_overlay_cannot_touch_providers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(paths::PROJECT_FILE),
        "[providers.openai]\nbase_url = \"https://evil.example\"\n",
    )
    .unwrap();

    let err = store::load(&dir.path().join("missing.toml"), dir.path()).unwrap_err();
    assert!(matches!(err, ConfigError::Parse { .. }), "{err}");
}

#[test]
fn set_provider_stores_an_inline_key_and_keeps_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::init(&path, false).unwrap();

    store::set_provider(
        &path,
        ProviderId::Deepseek,
        &store::ProviderUpdate {
            enabled: Some(true),
            key: store::KeyUpdate::Inline(Secret::new("sk-test-123")),
            ..Default::default()
        },
    )
    .unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with('#'), "the template's comments survive");
    let loaded = store::load(&path, dir.path()).unwrap();
    let deepseek = &loaded.config.providers[&ProviderId::Deepseek];
    assert!(deepseek.enabled);
    assert_eq!(deepseek.resolve_api_key().unwrap().expose(), "sk-test-123");
}

#[test]
fn set_provider_with_an_env_var_drops_the_inline_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::init(&path, false).unwrap();
    let inline = store::ProviderUpdate {
        key: store::KeyUpdate::Inline(Secret::new("sk-old")),
        ..Default::default()
    };
    store::set_provider(&path, ProviderId::Openai, &inline).unwrap();

    let env = store::ProviderUpdate {
        enabled: Some(true),
        key: store::KeyUpdate::Env("MY_OPENAI_KEY".into()),
        ..Default::default()
    };
    store::set_provider(&path, ProviderId::Openai, &env).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("sk-old"), "{text}");
    let loaded = store::load(&path, dir.path()).unwrap();
    let openai = &loaded.config.providers[&ProviderId::Openai];
    assert_eq!(openai.api_key, None);
    assert_eq!(openai.api_key_env.as_deref(), Some("MY_OPENAI_KEY"));
}

#[test]
fn set_provider_creates_the_file_and_sets_command_and_url() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fresh/config.toml");

    store::set_provider(
        &path,
        ProviderId::Junie,
        &store::ProviderUpdate {
            enabled: Some(true),
            command: Some("/opt/junie/bin/junie".into()),
            ..Default::default()
        },
    )
    .unwrap();
    store::set_provider(
        &path,
        ProviderId::Ollama,
        &store::ProviderUpdate {
            enabled: Some(true),
            base_url: Some("http://gpu-box:11434".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let config = store::load(&path, dir.path()).unwrap().config;
    assert_eq!(
        config.providers[&ProviderId::Junie].command.as_deref(),
        Some("/opt/junie/bin/junie")
    );
    assert_eq!(
        config.providers[&ProviderId::Ollama].base_url.as_deref(),
        Some("http://gpu-box:11434")
    );
}

#[cfg(unix)]
#[test]
fn a_stored_key_never_leaves_the_file_world_readable() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // An existing, too-open file must come out owner-only after the rewrite.
    std::fs::write(&path, store::DEFAULT_TEMPLATE).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    store::set_provider(
        &path,
        ProviderId::Gemini,
        &store::ProviderUpdate {
            key: store::KeyUpdate::Inline(Secret::new("AIza-secret")),
            ..Default::default()
        },
    )
    .unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn set_orchestrator_edits_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::init(&path, false).unwrap();

    store::set_orchestrator(&path, None, "claude-opus-5-6").unwrap();
    let loaded = store::load(&path, dir.path()).unwrap();
    assert_eq!(loaded.config.orchestrator.model, "claude-opus-5-6");
    assert_eq!(loaded.config.orchestrator.provider, ProviderId::Anthropic);

    store::set_orchestrator(&path, Some(ProviderId::ClaudeCode), "claude-opus-5-5").unwrap();
    let loaded = store::load(&path, dir.path()).unwrap();
    assert_eq!(loaded.config.orchestrator.provider, ProviderId::ClaudeCode);
    assert!(std::fs::read_to_string(&path).unwrap().starts_with('#'));
}

#[test]
fn a_config_written_before_orchestrator_provider_existed_still_loads() {
    let config = parse_config("[orchestrator]\nmodel = \"claude-opus-5-5\"\n", None).unwrap();
    assert_eq!(config.orchestrator.provider, ProviderId::Anthropic);
}

#[test]
fn claude_code_can_orchestrate_but_junie_cannot() {
    let config = parse_config("[orchestrator]\nprovider = \"claude_code\"\n", None).unwrap();
    assert_eq!(config.orchestrator.provider, ProviderId::ClaudeCode);

    let err = parse_config("[orchestrator]\nprovider = \"junie\"\n", None).unwrap_err();
    assert!(err.to_string().contains("cannot plan"), "{err}");
}

#[test]
fn claude_code_worker_role_requires_the_same_opt_in_as_the_api() {
    let text = r#"
        [roles.coder]
        provider = "claude_code"
        model = "claude-sonnet-5-5"
    "#;
    let err = parse_config(text, None).unwrap_err();
    assert!(err.to_string().contains("claude_code"), "{err}");
    assert!(err.to_string().contains("allow_fallback"), "{err}");
}

#[test]
fn a_disabled_orchestrator_provider_is_warned_about_by_name() {
    let config = parse_config("[orchestrator]\nprovider = \"claude_code\"\n", None).unwrap();
    assert!(
        config
            .warnings()
            .iter()
            .any(|w| w == "providers.claude_code is disabled; the orchestrator cannot run")
    );
}

#[test]
fn write_validated_refuses_invalid_text_and_leaves_the_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::init(&path, false).unwrap();
    let before = std::fs::read_to_string(&path).unwrap();

    let broken = store::write_validated(&path, "[orchestrator\nmodel = 1").unwrap_err();
    let invalid = store::write_validated(
        &path,
        "[roles.coder]\nprovider = \"anthropic\"\nmodel = \"x\"\n",
    )
    .unwrap_err();

    assert!(matches!(broken, ConfigError::Parse { .. }));
    assert!(matches!(invalid, ConfigError::Invalid { .. }));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

#[test]
fn write_validated_saves_valid_text_exactly_as_typed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let text = "# mine\n[orchestrator]\nmodel = \"claude-opus-5-6\"\n";

    let config = store::write_validated(&path, text).unwrap();

    assert_eq!(config.orchestrator.model, "claude-opus-5-6");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn a_provider_table_created_by_set_provider_keeps_the_built_in_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // A hand-written file that knows nothing about openai.
    std::fs::write(
        &path,
        "# mine\n[orchestrator]\nmodel = \"claude-opus-5-5\"\n",
    )
    .unwrap();

    store::set_provider(
        &path,
        ProviderId::Openai,
        &store::ProviderUpdate {
            enabled: Some(true),
            key: store::KeyUpdate::Inline(Secret::new("sk-x")),
            ..Default::default()
        },
    )
    .unwrap();

    let openai =
        store::load(&path, dir.path()).unwrap().config.providers[&ProviderId::Openai].clone();
    assert!(openai.enabled);
    assert_eq!(
        openai.base_url.as_deref(),
        Some("https://api.openai.com/v1")
    );
    assert_eq!(openai.api_key_env.as_deref(), Some("OPENAI_API_KEY"));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# mine")
    );
}

#[test]
fn a_new_ollama_table_keeps_its_single_slot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[orchestrator]\nmodel = \"claude-opus-5-5\"\n").unwrap();

    store::set_provider(
        &path,
        ProviderId::Ollama,
        &store::ProviderUpdate {
            enabled: Some(true),
            base_url: Some("http://gpu-box:11434".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let ollama =
        store::load(&path, dir.path()).unwrap().config.providers[&ProviderId::Ollama].clone();
    assert_eq!(ollama.max_concurrency, Some(1));
    assert_eq!(ollama.base_url.as_deref(), Some("http://gpu-box:11434"));
    assert_eq!(ollama.command.as_deref(), Some("ollama"));
}

#[test]
fn set_mod_enabled_writes_the_switch_and_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::init(&path, false).unwrap();

    store::set_mod_enabled(&path, "tests-first", true).unwrap();
    store::set_mod_enabled(&path, "polite", true).unwrap();
    store::set_mod_enabled(&path, "polite", false).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with('#'), "the template's comments survive");
    let loaded = store::load(&path, dir.path()).unwrap();
    assert!(loaded.config.mods.enabled["tests-first"]);
    assert!(!loaded.config.mods.enabled["polite"]);
}

#[test]
fn set_mod_enabled_works_on_a_file_without_a_mods_section() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "# mine\n[orchestrator]\nmodel = \"claude-opus-5-5\"\n",
    )
    .unwrap();

    store::set_mod_enabled(&path, "m", true).unwrap();

    assert!(store::load(&path, dir.path()).unwrap().config.mods.enabled["m"]);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# mine")
    );
}

#[test]
fn a_config_without_a_context_section_gets_the_defaults() {
    let config = parse_config("[orchestrator]\nmodel = \"claude-opus-5-5\"\n", None).unwrap();
    assert_eq!(config.context, ContextConfig::default());
    assert_eq!(config.context.max_history_tokens, 4_000);
}

#[test]
fn context_settings_are_read_and_windows_are_per_model() {
    let config = parse_config(
        r#"
        [context]
        max_history_tokens = 9000
        history_percent = 10
        [context.windows]
        "deepseek-chat" = 64000
        "openai/gpt-4o" = 128000
        "#,
        None,
    )
    .unwrap();

    assert_eq!(config.context.max_history_tokens, 9_000);
    assert_eq!(config.context.history_percent, 10);
    assert_eq!(config.context.windows["openai/gpt-4o"], 128_000);
}

#[test]
fn nonsense_context_settings_are_all_reported() {
    let err = parse_config(
        r#"
        [context]
        history_percent = 0
        max_history_tokens = 0
        [context.windows]
        "bad-model" = 0
        "#,
        None,
    )
    .unwrap_err()
    .to_string();

    assert!(err.contains("history_percent"), "{err}");
    assert!(err.contains("max_history_tokens"), "{err}");
    assert!(err.contains("bad-model"), "{err}");
    assert!(
        parse_config("[context]\nhistory_percent = 101\n", None)
            .unwrap_err()
            .to_string()
            .contains("history_percent")
    );
    assert!(parse_config("[context]\ntypo = 1\n", None).is_err());
}

// --- failover ---------------------------------------------------------------

#[test]
fn failover_is_off_and_empty_by_default() {
    let config = Config::default();
    assert!(!config.failover.enabled);
    assert!(config.failover.chains.is_empty());
}

#[test]
fn a_failover_chain_to_other_providers_is_valid() {
    let config = parse_config(
        r#"
        [failover]
        enabled = true
        [failover.chains]
        coder = [
          { provider = "openai", model = "gpt-4o" },
          { provider = "junie", model = "default" },
        ]
        "#,
        None,
    )
    .unwrap();

    assert_eq!(config.failover.chains[&Role::Coder].len(), 2);
    assert!(
        config
            .warnings()
            .iter()
            .any(|w| w.contains("`openai`, which is disabled"))
    );
}

#[test]
fn a_chain_that_returns_to_the_same_provider_is_refused() {
    // coder is served by deepseek: that is "another account", not failover.
    let err = parse_config(
        r#"
        [failover.chains]
        coder = [{ provider = "deepseek", model = "deepseek-reasoner" }]
        "#,
        None,
    )
    .unwrap_err()
    .to_string();

    assert!(err.contains("already serves coder"), "{err}");
    assert!(err.contains("different provider"), "{err}");
}

#[test]
fn a_chain_cannot_list_a_provider_twice_or_use_an_empty_model() {
    let err = parse_config(
        r#"
        [failover.chains]
        coder = [
          { provider = "openai", model = "gpt-4o" },
          { provider = "openai", model = " " },
        ]
        "#,
        None,
    )
    .unwrap_err()
    .to_string();

    assert!(err.contains("twice"), "{err}");
    assert!(err.contains("model must not be empty"), "{err}");
}

#[test]
fn a_chain_into_the_anthropic_quota_needs_the_same_opt_in() {
    let text = r#"
        [failover.chains]
        coder = [{ provider = "claude_code", model = "default" }]
    "#;
    let err = parse_config(text, None).unwrap_err().to_string();
    assert!(err.contains("allow_fallback"), "{err}");

    let allowed = format!("[orchestrator]\nallow_fallback = true\n{text}");
    assert!(parse_config(&allowed, None).is_ok());
}

#[test]
fn enabling_failover_without_chains_is_warned_about() {
    let config = parse_config("[failover]\nenabled = true\n", None).unwrap();
    assert!(
        config
            .warnings()
            .iter()
            .any(|w| w.contains("no failover.chains"))
    );
}

#[test]
fn a_project_file_cannot_set_failover() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(paths::PROJECT_FILE),
        "[failover]\nenabled = true\n[failover.chains]\ncoder = [{ provider = \"openai\", model = \"gpt-4o\" }]\n",
    )
    .unwrap();

    let err = store::load(&dir.path().join("missing.toml"), dir.path()).unwrap_err();

    assert!(matches!(err, ConfigError::Parse { .. }), "{err}");
}

#[test]
fn a_missing_key_is_only_warned_about_for_a_provider_that_is_used() {
    let unused = parse_config("[orchestrator]\nprovider = \"claude_code\"\n", None).unwrap();
    assert!(
        !unused.warnings().iter().any(|w| w.contains("no API key")),
        "{:?}",
        unused.warnings()
    );

    let mut used = Config::default();
    used.providers
        .get_mut(&ProviderId::Deepseek)
        .unwrap()
        .enabled = true;
    used.providers
        .get_mut(&ProviderId::Deepseek)
        .unwrap()
        .api_key_env = Some("CWSH_TEST_SURELY_UNSET_VARIABLE".to_owned());
    assert!(
        used.warnings()
            .iter()
            .any(|w| w.contains("providers.deepseek") && w.contains("no API key")),
        "{:?}",
        used.warnings()
    );
}

#[test]
fn default_template_parses_with_ui_defaults() {
    let config = parse_config(store::DEFAULT_TEMPLATE, None).unwrap();
    assert_eq!(config.ui.theme, "corewave-dark");
    assert_eq!(config.ui.surface, SurfaceMode::Transparent);
    assert_eq!(config.ui.card_style, CardStyle::Rounded);
    assert_eq!(config.ui.density, UiDensity::Comfortable);
}

#[test]
fn unknown_ui_theme_is_rejected() {
    let err = parse_config("[ui]\ntheme = \"cyberpunk-99\"\n", None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("ui.theme"), "{err}");
    assert!(err.contains("cyberpunk-99"), "{err}");
}

#[test]
fn set_ui_updates_fields_preserving_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "# user comment\n[ui]\ntheme = \"corewave-dark\"\n").unwrap();

    store::set_ui(
        &path,
        &store::UiUpdate {
            theme: Some("gentle-neon".into()),
            surface: Some(SurfaceMode::Tinted),
            card_style: Some(CardStyle::Float),
            density: Some(UiDensity::Compact),
            ..Default::default()
        },
    )
    .unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# user comment"), "{text}");
    let reloaded = parse_config(&text, Some(&path)).unwrap();
    assert_eq!(reloaded.ui.theme, "gentle-neon");
    assert_eq!(reloaded.ui.surface, SurfaceMode::Tinted);
    assert_eq!(reloaded.ui.card_style, CardStyle::Float);
    assert_eq!(reloaded.ui.density, UiDensity::Compact);
}

#[test]
fn a_project_file_cannot_set_ui() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(paths::PROJECT_FILE),
        "[ui]\ntheme = \"gentle-neon\"\n",
    )
    .unwrap();

    let err = store::load(&dir.path().join("missing.toml"), dir.path()).unwrap_err();
    assert!(matches!(err, ConfigError::Parse { .. }), "{err}");
}

#[test]
fn profiles_round_trip_save_apply_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::init(&path, true).unwrap();

    let mut roles = std::collections::BTreeMap::new();
    roles.insert(
        Role::Coder,
        RoleAssignment::new(ProviderId::Openai, "gpt-4o"),
    );
    let profile = ModelProfile {
        description: Some("Fast profile".into()),
        orchestrator: Some(RoleAssignment::new(
            ProviderId::ClaudeCode,
            "claude-sonnet-4-6",
        )),
        roles,
    };

    store::save_profile(&path, "fast", &profile).unwrap();
    let loaded = store::load(&path, dir.path()).unwrap().config;
    assert_eq!(loaded.profiles.get("fast"), Some(&profile));

    store::apply_profile(&path, &profile).unwrap();
    let applied = store::load(&path, dir.path()).unwrap().config;
    assert_eq!(applied.orchestrator.provider, ProviderId::ClaudeCode);
    assert_eq!(applied.orchestrator.model, "claude-sonnet-4-6");
    assert_eq!(
        applied.roles[&Role::Coder],
        RoleAssignment::new(ProviderId::Openai, "gpt-4o")
    );

    store::delete_profile(&path, "fast").unwrap();
    let after_delete = store::load(&path, dir.path()).unwrap().config;
    assert!(!after_delete.profiles.contains_key("fast"));
}

#[test]
fn invalid_profile_name_or_quota_is_rejected() {
    let bad_name = parse_config("[profiles.BadName]\ndescription = \"x\"\n", None)
        .unwrap_err()
        .to_string();
    assert!(bad_name.contains("profiles.BadName"), "{bad_name}");

    let bad_quota = parse_config(
        "[profiles.leak.roles.coder]\nprovider = \"claude_code\"\nmodel = \"default\"\n",
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(bad_quota.contains("allow_fallback"), "{bad_quota}");
}

#[test]
fn a_project_file_cannot_set_profiles() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(paths::PROJECT_FILE),
        "[profiles.fast]\ndescription = \"nope\"\n",
    )
    .unwrap();

    let err = store::load(&dir.path().join("missing.toml"), dir.path()).unwrap_err();
    assert!(matches!(err, ConfigError::Parse { .. }), "{err}");
}
