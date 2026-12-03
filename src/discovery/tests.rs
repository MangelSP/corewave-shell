use super::*;

fn tool(label: &'static str, provider: Option<ProviderId>, login: Login) -> Found {
    Found {
        label,
        provider,
        path: PathBuf::from(format!("/bin/{}", label.to_lowercase())),
        on_path: true,
        version: Some("1.0.0".to_owned()),
        login,
    }
}

fn claude(login: Login) -> Found {
    tool("Claude Code", Some(ProviderId::ClaudeCode), login)
}

fn junie() -> Found {
    tool("JetBrains Junie", Some(ProviderId::Junie), Login::Unknown)
}

/// Anthropic cannot run (no key), everything else is up to the config.
fn no_anthropic_key() -> BTreeMap<ProviderId, String> {
    BTreeMap::from([(ProviderId::Anthropic, "no API key".to_owned())])
}

#[test]
fn versions_are_found_in_each_tools_own_format() {
    for (text, expected) in [
        ("2.1.333 (Claude Code)\n", Some("2.1.333")),
        ("codex-cli 0.166.0\n", Some("0.166.0")),
        (
            "Junie 26.11.4 (4231.3) (pid=37047): log file: /x\nJunie version: 26.11.4\n",
            Some("26.11.4"),
        ),
        ("\n\n1.5.22\n", Some("1.5.22")),
        ("no digits here\n", None),
        ("", None),
    ] {
        assert_eq!(extract_version(text).as_deref(), expected, "{text:?}");
    }
}

// --- the plan ---------------------------------------------------------------

#[test]
fn a_signed_in_claude_code_is_enabled_and_becomes_the_orchestrator() {
    let plan = plan(
        &[claude(Login::SignedIn)],
        &Config::default(),
        &no_anthropic_key(),
    );

    assert_eq!(
        plan.enable,
        vec![Enable {
            provider: ProviderId::ClaudeCode,
            command: None
        }]
    );
    assert_eq!(plan.orchestrator, Some(ProviderId::ClaudeCode));
}

#[test]
fn a_working_orchestrator_is_left_alone() {
    let plan = plan(
        &[claude(Login::SignedIn)],
        &Config::default(),
        &BTreeMap::new(),
    );

    assert_eq!(plan.orchestrator, None);
    // It is still offered as a provider.
    assert_eq!(plan.enable.len(), 1);
}

#[test]
fn a_claude_code_that_is_not_signed_in_is_not_enabled_and_the_user_is_told() {
    let plan = plan(
        &[claude(Login::NotSignedIn)],
        &Config::default(),
        &no_anthropic_key(),
    );

    assert!(plan.is_empty());
    assert!(plan.suggestions[0].contains("not signed in"), "{plan:?}");
}

#[test]
fn what_is_already_enabled_is_not_enabled_again() {
    let mut config = Config::default();
    config
        .providers
        .get_mut(&ProviderId::Junie)
        .unwrap()
        .enabled = true;

    let plan = plan(&[junie()], &config, &BTreeMap::new());

    assert!(plan.enable.is_empty());
}

#[test]
fn a_tool_without_an_adapter_is_listed_but_never_enabled() {
    let agy = tool("Antigravity", None, Login::Unknown);

    let plan = plan(&[agy], &Config::default(), &no_anthropic_key());

    assert!(plan.is_empty());
}

#[test]
fn a_tool_outside_path_is_enabled_with_its_real_location() {
    let mut off_path = claude(Login::SignedIn);
    off_path.on_path = false;
    off_path.path = PathBuf::from("/opt/tools/claude");

    let plan = plan(&[off_path], &Config::default(), &BTreeMap::new());

    assert_eq!(plan.enable[0].command.as_deref(), Some("/opt/tools/claude"));
}

#[test]
fn junie_is_suggested_for_roles_nobody_serves_but_nothing_is_reassigned() {
    let plan = plan(&[junie()], &Config::default(), &BTreeMap::new());

    let suggestions = plan.suggestions.join("\n");
    for role in ["coder", "architect", "qa_tester"] {
        assert!(
            suggestions.contains(&format!("/swap {role} junie default")),
            "{suggestions}"
        );
    }
    // Already Junie's, and the local-model role is not an agent's.
    assert!(!suggestions.contains("blender_script"), "{suggestions}");
    assert!(!suggestions.contains("local_bg"), "{suggestions}");
}

#[test]
fn the_description_says_what_would_and_what_did_happen() {
    let plan = plan(
        &[claude(Login::SignedIn)],
        &Config::default(),
        &no_anthropic_key(),
    );

    assert!(describe(&plan, false).contains("Would enable claude_code"));
    assert!(describe(&plan, true).contains("Enabled claude_code"));
    assert!(describe(&plan, true).contains("Moved the orchestrator to claude_code"));
    assert_eq!(describe(&ApplyPlan::default(), true), "Nothing to change.");
}

#[test]
fn the_hint_names_what_was_found_and_is_absent_when_nothing_was() {
    assert_eq!(hint(&[]), None);

    let text = hint(&[claude(Login::SignedIn), junie()]).unwrap();
    assert!(text.contains("Claude Code 1.0.0 (signed in)"), "{text}");
    assert!(text.contains("JetBrains Junie 1.0.0"), "{text}");
    assert!(text.contains("/detect apply"), "{text}");
}

#[test]
fn the_table_shows_the_state_of_each_provider() {
    let mut config = Config::default();
    config
        .providers
        .get_mut(&ProviderId::ClaudeCode)
        .unwrap()
        .enabled = true;
    let agy = tool("Antigravity", None, Login::Unknown);

    let text = table(&[claude(Login::SignedIn), agy], &config);

    assert!(text.contains("claude_code (enabled)"), "{text}");
    assert!(text.contains("no cwsh adapter yet"), "{text}");
    assert!(text.contains("signed in"), "{text}");
    assert!(table(&[], &config).starts_with("No known AI tools found"));
}

#[test]
fn applying_writes_the_config_and_keeps_its_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    store::init(&path, false).unwrap();
    let plan = ApplyPlan {
        enable: vec![
            Enable {
                provider: ProviderId::ClaudeCode,
                command: Some("/opt/tools/claude".to_owned()),
            },
            Enable {
                provider: ProviderId::Junie,
                command: None,
            },
        ],
        orchestrator: Some(ProviderId::ClaudeCode),
        suggestions: Vec::new(),
    };

    write(&path, &plan, "claude-opus-5-5").unwrap();

    let config = store::load(&path, dir.path()).unwrap().config;
    let claude = &config.providers[&ProviderId::ClaudeCode];
    assert!(claude.enabled);
    assert_eq!(claude.command.as_deref(), Some("/opt/tools/claude"));
    assert!(config.providers[&ProviderId::Junie].enabled);
    assert_eq!(config.orchestrator.provider, ProviderId::ClaudeCode);
    assert!(std::fs::read_to_string(&path).unwrap().starts_with('#'));
}

// --- finding tools on disk --------------------------------------------------

#[cfg(unix)]
mod on_disk {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn stub(dir: &Path, name: &str, body: &str) {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn search(path: &Path, extra: &[&Path]) -> Search {
        Search {
            path: path.as_os_str().to_owned(),
            extra_dirs: extra.iter().map(|dir| dir.to_path_buf()).collect(),
            timeout: Duration::from_secs(5),
        }
    }

    const CLAUDE: &str = r#"case "$1" in
  --version) echo "2.1.333 (Claude Code)" ;;
  auth) echo '{"loggedIn": true, "authMethod": "claude.ai"}' ;;
esac"#;

    #[tokio::test]
    async fn tools_on_path_are_found_with_version_and_login_in_a_stable_order() {
        let dir = tempfile::tempdir().unwrap();
        stub(dir.path(), "claude", CLAUDE);
        stub(dir.path(), "codex", "echo 'codex-cli 0.166.0'");
        stub(dir.path(), "junie", "echo 'Junie 26.11.4 (4231.3)'");

        let found = detect(&search(dir.path(), &[])).await;

        let names: Vec<_> = found.iter().map(|tool| tool.label).collect();
        assert_eq!(names, ["Claude Code", "JetBrains Junie", "OpenAI Codex"]);
        assert_eq!(found[0].version.as_deref(), Some("2.1.333"));
        assert_eq!(found[0].login, Login::SignedIn);
        assert_eq!(found[1].version.as_deref(), Some("26.11.4"));
        assert_eq!(found[1].login, Login::Unknown);
        assert!(found.iter().all(|tool| tool.on_path));
    }

    #[tokio::test]
    async fn a_file_that_is_not_executable_is_not_a_tool() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("claude"), "not a program").unwrap();

        assert!(detect(&search(dir.path(), &[])).await.is_empty());
    }

    #[tokio::test]
    async fn a_claude_that_is_signed_out_is_reported_as_such() {
        let dir = tempfile::tempdir().unwrap();
        stub(
            dir.path(),
            "claude",
            r#"case "$1" in --version) echo 2.0.0 ;; auth) echo '{"loggedIn": false}' ;; esac"#,
        );

        let found = detect(&search(dir.path(), &[])).await;

        assert_eq!(found[0].login, Login::NotSignedIn);
    }

    #[tokio::test]
    async fn a_tool_in_an_extra_directory_is_found_but_not_on_path() {
        let empty = tempfile::tempdir().unwrap();
        let extra = tempfile::tempdir().unwrap();
        stub(extra.path(), "junie", "echo 'Junie 1.2.3'");

        let found = detect(&search(empty.path(), &[extra.path()])).await;

        assert_eq!(found.len(), 1);
        assert!(!found[0].on_path);
        assert_eq!(found[0].path, extra.path().join("junie"));
    }

    #[tokio::test]
    async fn path_wins_over_the_extra_directories() {
        let on_path = tempfile::tempdir().unwrap();
        let extra = tempfile::tempdir().unwrap();
        stub(on_path.path(), "junie", "echo 'Junie 1.0.0'");
        stub(extra.path(), "junie", "echo 'Junie 2.0.0'");

        let found = detect(&search(on_path.path(), &[extra.path()])).await;

        assert_eq!(found[0].version.as_deref(), Some("1.0.0"));
        assert!(found[0].on_path);
    }

    #[tokio::test]
    async fn a_tool_that_hangs_is_still_listed_without_a_version() {
        let dir = tempfile::tempdir().unwrap();
        stub(dir.path(), "junie", "sleep 30");
        let mut search = search(dir.path(), &[]);
        search.timeout = Duration::from_millis(200);

        let found = detect(&search).await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].version, None);
    }

    #[tokio::test]
    async fn a_tool_whose_version_query_fails_is_still_listed() {
        let dir = tempfile::tempdir().unwrap();
        stub(dir.path(), "junie", "exit 1");

        let found = detect(&search(dir.path(), &[])).await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].version, None);
    }
}
