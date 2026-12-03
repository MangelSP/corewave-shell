//! The shell as a whole: keys in, effects and screens out.

use std::collections::BTreeMap;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind};
use ratatui::style::Color;

use super::app::{App, DetectMode, Effect, Entry, Kind, Mode, Msg, Snapshot};
use super::login::Submission;
use super::testutil::{
    alt, app, context, ctrl, input_text, key, press, screen, send, snapshot, write,
};
use super::{ui, views};
use crate::config::store::{KeyUpdate, ProviderUpdate};
use crate::config::{ProviderId, Role, Secret};
use crate::orchestrator::{self, Plan, Report, Task, TaskOutcome, TaskStatus, Verdict};
use crate::policy::intent::IntentOutcome;
use crate::policy::{InteractionMode, PermissionMode};
use crate::runtime::ProviderUsage;

fn report(answer: &str) -> Report {
    Report {
        plan: Plan::default(),
        outcomes: Vec::new(),
        verdict: None,
        answer: answer.to_owned(),
        revisions: 0,
    }
}

fn finish(app: &mut App, answer: &str) {
    app.update(Msg::RunFinished(Ok(Box::new(report(answer)))));
}

fn last(app: &App) -> &Entry {
    app.transcript.last().unwrap()
}

fn paste(app: &mut App, text: &str) {
    app.update(Msg::Term(Event::Paste(text.to_owned())));
}

fn info(app: &mut App, text: &str) {
    app.update(Msg::Info(text.to_owned()));
}

// --- goals ----------------------------------------------------------------

#[test]
fn a_goal_goes_to_the_orchestrator() {
    let mut app = app();
    app.interaction_mode = InteractionMode::Execute;
    app.permission_mode = PermissionMode::Auto;
    app.config.permissions.policy.workspace_write = true;

    let effects = send(&mut app, "build a login page");

    assert_eq!(
        effects,
        vec![Effect::RunGoal {
            prompt: "build a login page".into(),
            mode: InteractionMode::Execute,
            allow_workspace_write: true,
        }]
    );
    assert!(app.is_busy());
    assert_eq!(last(&app), &Entry::user("build a login page"));
    assert_eq!(input_text(&app), "");
}

#[test]
fn a_second_goal_waits_for_the_first() {
    let mut app = app();
    send(&mut app, "one");

    let effects = send(&mut app, "two");

    assert!(effects.is_empty());
    assert!(last(&app).text.contains("Still working"));
}

#[test]
fn without_a_working_orchestrator_the_goal_is_refused_with_the_way_out() {
    let mut app = app();
    let mut snap = snapshot();
    snap.unavailable
        .insert(ProviderId::Anthropic, "no API key found".into());
    app.update(Msg::Snapshot(Box::new(snap)));

    let effects = send(&mut app, "do something");

    assert!(effects.is_empty());
    assert!(!app.is_busy());
    assert_eq!(last(&app).kind, Kind::Error);
    assert!(last(&app).text.contains("no API key found"));
    assert!(last(&app).text.contains("/login"));
}

#[test]
fn the_answer_is_shown_and_remembered_for_the_next_goal() {
    let mut app = app();
    app.interaction_mode = InteractionMode::Execute;
    app.permission_mode = PermissionMode::Auto;
    app.config.permissions.policy.workspace_write = true;
    send(&mut app, "goal one");
    finish(&mut app, "answer one");

    assert_eq!(last(&app), &Entry::assistant("answer one"));
    assert!(!app.is_busy());

    let effects = send(&mut app, "goal two");
    let Effect::RunGoal { prompt, .. } = &effects[0] else {
        panic!("expected a run, got {effects:?}");
    };
    assert!(prompt.contains("goal one") && prompt.contains("answer one"));
    assert!(prompt.ends_with("Current request:\ngoal two"));
}

#[test]
fn a_failed_goal_is_reported_and_not_remembered() {
    let mut app = app();
    send(&mut app, "goal");

    app.update(Msg::RunFinished(Err("the provider timed out".into())));

    assert_eq!(last(&app), &Entry::error("the provider timed out"));
    assert!(!app.is_busy());
    assert!(app.conversation.is_empty());
}

#[test]
fn progress_updates_the_status_and_the_transcript() {
    let mut app = app();
    send(&mut app, "goal");

    app.update(Msg::Progress(orchestrator::Event::Planning));

    assert!(app.busy.as_ref().unwrap().label.contains("planning"));
    assert_eq!(last(&app).kind, Kind::Progress);
}

#[test]
fn the_report_lists_failures_and_the_verdict() {
    let task = |id: &str| Task {
        id: id.into(),
        role: Role::Coder,
        instruction: "x".into(),
        depends_on: Vec::new(),
    };
    let mut report = report("partial work");
    report.outcomes = vec![
        TaskOutcome {
            task: task("t1"),
            assignment: None,
            status: TaskStatus::Failed {
                error: "timeout".into(),
            },
        },
        TaskOutcome {
            task: task("t2"),
            assignment: None,
            status: TaskStatus::Skipped {
                reason: "t1 failed".into(),
            },
        },
    ];
    report.verdict = Some(Verdict {
        approved: false,
        feedback: "tests are missing".into(),
        redo: Vec::new(),
        answer: String::new(),
    });

    let entries = views::report_entries(&report);

    assert_eq!(entries[0].kind, Kind::Error);
    assert!(entries[0].text.contains("t1 (coder) failed: timeout"));
    assert_eq!(entries[1].kind, Kind::System);
    assert!(entries[1].text.contains("skipped"));
    assert_eq!(entries[2], Entry::assistant("partial work"));
    assert!(entries[3].text.contains("did not approve"));
    assert!(entries[3].text.contains("tests are missing"));
}

#[test]
fn an_approved_report_ends_with_a_summary_line() {
    let mut report = report("done");
    report.outcomes = vec![TaskOutcome {
        task: Task {
            id: "t1".into(),
            role: Role::Coder,
            instruction: "x".into(),
            depends_on: Vec::new(),
        },
        assignment: None,
        status: TaskStatus::Done {
            output: "ok".into(),
        },
    }];
    report.revisions = 1;

    let entries = views::report_entries(&report);

    assert_eq!(
        entries.last().unwrap(),
        &Entry::system("approved: 1 task(s), 1 revision(s)")
    );
}

// --- Ctrl+C, Ctrl+D, newlines ------------------------------------------------

#[test]
fn ctrl_c_cancels_the_run_and_ignores_its_late_result() {
    let mut app = app();
    send(&mut app, "goal");

    let effects = press(&mut app, ctrl('c'));
    assert_eq!(effects, vec![Effect::CancelTask]);
    assert!(!app.is_busy());

    let before = app.transcript.len();
    finish(&mut app, "too late");
    assert_eq!(app.transcript.len(), before);
    assert!(app.conversation.is_empty());
}

#[test]
fn ctrl_c_clears_the_input_then_asks_twice_before_quitting() {
    let mut app = app();
    write(&mut app, "half a thought");

    press(&mut app, ctrl('c'));
    assert_eq!(input_text(&app), "");
    assert!(!app.should_quit);

    press(&mut app, ctrl('c'));
    assert!(!app.should_quit);
    assert!(last(&app).text.contains("again to quit"));

    press(&mut app, ctrl('c'));
    assert!(app.should_quit);
}

#[test]
fn any_other_key_disarms_quitting() {
    let mut app = app();
    press(&mut app, ctrl('c'));
    write(&mut app, "x");
    press(&mut app, ctrl('c'));
    press(&mut app, ctrl('c'));
    assert!(!app.should_quit, "typing in between started over");
}

#[test]
fn ctrl_d_quits_only_from_an_empty_input() {
    let mut app = app();
    write(&mut app, "abc");
    press(&mut app, ctrl('d'));
    assert!(!app.should_quit);

    press(&mut app, ctrl('c'));
    press(&mut app, ctrl('d'));
    assert!(app.should_quit);
}

#[test]
fn alt_enter_adds_a_line_instead_of_sending() {
    let mut app = app();
    app.interaction_mode = InteractionMode::Execute;
    app.permission_mode = PermissionMode::Auto;
    app.config.permissions.policy.workspace_write = true;
    write(&mut app, "first");
    let effects = press(&mut app, alt(KeyCode::Enter));
    write(&mut app, "second");

    assert!(effects.is_empty());
    assert_eq!(input_text(&app), "first\nsecond");

    let effects = press(&mut app, key(KeyCode::Enter));
    assert_eq!(
        effects,
        vec![Effect::RunGoal {
            prompt: "first\nsecond".into(),
            mode: InteractionMode::Execute,
            allow_workspace_write: true,
        }]
    );
}

#[test]
fn ctrl_j_adds_a_line_where_alt_enter_is_not_available() {
    let mut app = app();
    write(&mut app, "a");

    let effects = press(&mut app, ctrl('j'));
    write(&mut app, "b");

    assert!(effects.is_empty());
    assert_eq!(input_text(&app), "a\nb");
}

#[test]
fn key_releases_are_ignored() {
    let mut app = app();
    let mut release = key(KeyCode::Char('a'));
    release.kind = KeyEventKind::Release;

    press(&mut app, release);

    assert_eq!(input_text(&app), "");
}

#[test]
fn pasted_text_lands_in_the_input_without_sending() {
    let mut app = app();

    paste(&mut app, "hello\r\nworld");

    assert_eq!(input_text(&app), "hello\nworld");
    assert!(!app.is_busy());
}

#[test]
fn a_tick_moves_the_spinner() {
    let mut app = app();
    app.update(Msg::Tick);
    assert_eq!(app.spinner, 1);
}

// --- history and the command popup -------------------------------------------------

#[test]
fn up_and_down_walk_through_earlier_lines() {
    let mut app = app();
    send(&mut app, "/cost");
    send(&mut app, "/context");
    write(&mut app, "draft");

    press(&mut app, key(KeyCode::Up));
    assert_eq!(input_text(&app), "/context");
    press(&mut app, key(KeyCode::Up));
    assert_eq!(input_text(&app), "/cost");
    press(&mut app, key(KeyCode::Up));
    assert_eq!(input_text(&app), "/cost", "stops at the oldest");
    press(&mut app, key(KeyCode::Down));
    assert_eq!(input_text(&app), "/context");
    press(&mut app, key(KeyCode::Down));
    assert_eq!(input_text(&app), "draft", "the draft comes back");
}

#[test]
fn tab_completes_the_highlighted_command() {
    let mut app = app();
    write(&mut app, "/co");
    assert_eq!(app.completions().len(), 4);

    press(&mut app, key(KeyCode::Down));
    press(&mut app, key(KeyCode::Tab));

    assert_eq!(input_text(&app), "/compact");
}

#[test]
fn a_command_that_takes_arguments_is_completed_with_a_space() {
    let mut app = app();
    write(&mut app, "/sw");
    press(&mut app, key(KeyCode::Tab));
    assert_eq!(input_text(&app), "/swap ");
    assert!(app.completions().is_empty());
}

#[test]
fn enter_on_a_partial_command_completes_it_instead_of_failing() {
    let mut app = app();
    write(&mut app, "/hel");

    let effects = press(&mut app, key(KeyCode::Enter));

    assert!(effects.is_empty());
    assert_eq!(input_text(&app), "/help");
    assert!(
        app.transcript.iter().all(|entry| entry.kind != Kind::User),
        "nothing was sent"
    );

    press(&mut app, key(KeyCode::Enter));
    assert!(last(&app).text.contains("Commands"));
}

// --- slash commands ------------------------------------------------------------------

#[test]
fn help_lists_every_command() {
    let mut app = app();
    send(&mut app, "/help");
    for command in super::slash::COMMANDS {
        assert!(last(&app).text.contains(command.usage), "{}", command.usage);
    }
}

#[test]
fn an_unknown_command_is_an_error_not_a_goal() {
    let mut app = app();

    let effects = send(&mut app, "/frobnicate");

    assert!(effects.is_empty());
    assert_eq!(last(&app).kind, Kind::Error);
    assert!(last(&app).text.contains("unknown command"));
}

#[test]
fn swap_asks_the_runtime_to_hot_swap() {
    let mut app = app();
    let effects = send(&mut app, "/swap coder openai gpt-4o");
    assert_eq!(
        effects,
        vec![Effect::Swap {
            role: Role::Coder,
            provider: ProviderId::Openai,
            model: "gpt-4o".into(),
        }]
    );
}

#[test]
fn a_bad_swap_says_what_is_wrong_and_changes_nothing() {
    let mut app = app();
    let effects = send(&mut app, "/swap boss openai gpt-4o");
    assert!(effects.is_empty());
    assert!(last(&app).text.contains("unknown role `boss`"));
}

#[test]
fn model_with_a_name_changes_the_orchestrator_and_list_shows_the_table() {
    let mut app = app();

    send(&mut app, "/model list");
    assert!(last(&app).text.contains("orchestrator"));
    assert!(last(&app).text.contains("deepseek-chat"));

    let effects = send(&mut app, "/model claude-opus-5-6");
    assert_eq!(
        effects,
        vec![Effect::SetOrchestrator {
            provider: None,
            model: "claude-opus-5-6".into()
        }]
    );
    assert!(
        matches!(app.mode, Mode::Chat),
        "a name never opens the picker"
    );
}

// --- the /model picker ------------------------------------------------------

fn tap(app: &mut App, codes: &[KeyCode]) -> Vec<Effect> {
    let mut effects = Vec::new();
    for code in codes {
        effects.extend(app.update(Msg::Term(Event::Key(key(*code)))));
    }
    effects
}

#[test]
fn model_alone_opens_the_picker_instead_of_printing_a_table() {
    let mut app = app();

    let effects = send(&mut app, "/model");

    assert!(effects.is_empty());
    assert!(matches!(app.mode, Mode::ModelPicker(_)));
}

#[test]
fn picking_a_provider_and_model_for_a_role_hot_swaps_it() {
    let mut app = app();
    send(&mut app, "/model");
    // coder (row 1) -> provider list opens on its current one, deepseek;
    // go to the next one (openai is not ready in the test snapshot? use deepseek).
    let effects = tap(
        &mut app,
        &[
            KeyCode::Down,  // coder
            KeyCode::Enter, // provider list
            KeyCode::Enter, // deepseek, kept
            KeyCode::Down,  // deepseek-reasoner
            KeyCode::Enter,
        ],
    );

    assert_eq!(
        effects,
        vec![Effect::Swap {
            role: Role::Coder,
            provider: ProviderId::Deepseek,
            model: "deepseek-reasoner".into()
        }]
    );
    assert!(matches!(app.mode, Mode::Chat));
}

#[test]
fn picking_the_orchestrator_sets_provider_and_model() {
    let mut app = app();
    send(&mut app, "/model");

    let effects = tap(
        &mut app,
        &[
            KeyCode::Enter, // orchestrator
            KeyCode::Enter, // anthropic, kept
            KeyCode::Down,  // claude-sonnet-5-5
            KeyCode::Enter,
        ],
    );

    assert_eq!(
        effects,
        vec![Effect::SetOrchestrator {
            provider: Some(ProviderId::Anthropic),
            model: "claude-sonnet-5-5".into()
        }]
    );
}

#[test]
fn choosing_what_is_already_set_changes_nothing() {
    let mut app = app();
    send(&mut app, "/model");

    let effects = tap(&mut app, &[KeyCode::Enter, KeyCode::Enter, KeyCode::Enter]);

    assert!(effects.is_empty());
    assert!(
        last(&app).text.contains("nothing changed"),
        "{}",
        last(&app).text
    );
    assert!(matches!(app.mode, Mode::Chat));
}

#[test]
fn escape_and_ctrl_c_leave_the_picker_without_changing_anything() {
    let mut app = app();
    send(&mut app, "/model");
    assert!(tap(&mut app, &[KeyCode::Esc]).is_empty());
    assert!(matches!(app.mode, Mode::Chat));
    assert!(last(&app).text.contains("Nothing changed"));

    send(&mut app, "/model");
    app.update(Msg::Term(Event::Key(ctrl('c'))));
    assert!(matches!(app.mode, Mode::Chat));
}

#[test]
fn the_picker_is_drawn_with_who_serves_each_target() {
    let mut app = app();
    send(&mut app, "/model");

    let text = screen(&mut app, 100, 24);

    assert!(text.contains("What do you want to change?"), "{text}");
    assert!(text.contains("orchestrator"), "{text}");
    assert!(text.contains("anthropic/claude-opus-5-5"), "{text}");
    assert!(text.contains("coder"), "{text}");
}

#[test]
fn the_roles_table_flags_unavailable_providers() {
    let mut snap = snapshot();
    snap.unavailable
        .insert(ProviderId::Deepseek, "no API key found".into());

    let text = views::roles(&snap.config, &snap.unavailable);

    let coder = text.lines().find(|line| line.starts_with("coder")).unwrap();
    assert!(coder.contains("unavailable: no API key found"), "{coder}");
    let qa = text
        .lines()
        .find(|line| line.starts_with("qa_tester"))
        .unwrap();
    assert!(qa.ends_with("ready"), "{qa}");
}

#[test]
fn cost_reports_what_the_providers_counted() {
    let mut app = app();
    let mut snap = snapshot();
    snap.usage.insert(
        ProviderId::Deepseek,
        ProviderUsage {
            calls: 3,
            failures: 1,
            input_tokens: 1200,
            output_tokens: 345,
            ..ProviderUsage::default()
        },
    );
    app.update(Msg::Snapshot(Box::new(snap)));

    send(&mut app, "/cost");

    let text = &last(&app).text;
    assert!(text.contains("deepseek") && text.contains("1200") && text.contains("345"));
}

#[test]
fn cost_before_any_call_says_so() {
    let mut app = app();
    send(&mut app, "/cost");
    assert!(last(&app).text.contains("Nothing spent"));
}

#[test]
fn context_counts_the_conversation_that_will_be_sent() {
    let mut app = app();
    send(&mut app, "goal");
    finish(&mut app, "an answer");

    send(&mut app, "/context");

    assert!(last(&app).text.contains("1 earlier goal(s)"));
    assert!(last(&app).text.contains("about"));
}

#[test]
fn clear_forgets_the_conversation_and_the_screen() {
    let mut app = app();
    send(&mut app, "goal");
    finish(&mut app, "answer");

    send(&mut app, "/clear");

    assert!(app.conversation.is_empty());
    assert!(
        app.transcript
            .iter()
            .all(|e| e.kind == Kind::System || e.kind == Kind::Error)
    );
    assert!(app.transcript[0].text.contains("cwsh test"));
}

#[test]
fn clear_and_compact_wait_for_a_run_in_progress() {
    let mut app = app();
    send(&mut app, "goal");

    assert!(send(&mut app, "/clear").is_empty());
    assert!(last(&app).text.contains("Wait for"));
    assert!(send(&mut app, "/compact").is_empty());
    assert!(last(&app).text.contains("Wait for"));
    assert!(app.is_busy());
}

#[test]
fn compact_has_nothing_to_do_on_an_empty_conversation() {
    let mut app = app();
    assert!(send(&mut app, "/compact").is_empty());
    assert!(last(&app).text.contains("Nothing to compact"));
}

#[test]
fn compact_sends_the_history_and_swaps_in_the_summary() {
    let mut app = app();
    send(&mut app, "make a parser");
    finish(&mut app, "Here is the parser, in parser.rs");

    let effects = send(&mut app, "/compact");
    let Effect::Compact { history } = &effects[0] else {
        panic!("expected a compaction, got {effects:?}");
    };
    assert!(history.contains("make a parser") && history.contains("parser.rs"));
    assert!(app.is_busy());

    app.update(Msg::Compacted(Ok("Built parser.rs.".into())));

    assert!(!app.is_busy());
    assert!(app.conversation.has_summary());
    assert_eq!(app.conversation.turn_count(), 0);
    assert!(last(&app).text.starts_with("Compacted"));
}

#[test]
fn a_failed_compaction_keeps_the_conversation() {
    let mut app = app();
    send(&mut app, "goal");
    finish(&mut app, "answer");
    send(&mut app, "/compact");

    app.update(Msg::Compacted(Err("rate limited".into())));

    assert!(!app.is_busy());
    assert_eq!(app.conversation.turn_count(), 1);
    assert!(last(&app).text.contains("rate limited"));
}

#[test]
fn skills_and_mods_are_listed_by_the_runner() {
    let mut app = app();
    assert_eq!(send(&mut app, "/skills"), vec![Effect::ListSkills]);
    assert_eq!(send(&mut app, "/mods"), vec![Effect::ListMods]);
}

#[test]
fn toggling_a_mod_is_a_request_to_the_runner() {
    let mut app = app();
    assert_eq!(
        send(&mut app, "/mods toggle tests-first"),
        vec![Effect::ToggleMod("tests-first".into())]
    );
}

#[test]
fn a_bad_skill_or_mod_name_never_reaches_the_runner() {
    let mut app = app();
    assert!(send(&mut app, "/skills run ../../etc/passwd").is_empty());
    assert!(last(&app).text.contains("not a valid skill name"));
    assert!(send(&mut app, "/mods toggle Bad Name").is_empty());
    assert_eq!(last(&app).kind, Kind::Error);
}

#[test]
fn running_a_skill_asks_for_it_then_sends_it_as_a_goal() {
    let mut app = app();
    app.interaction_mode = InteractionMode::Execute;
    app.permission_mode = PermissionMode::Auto;
    app.config.permissions.policy.workspace_write = true;

    let effects = send(&mut app, "/skills run review src/lib.rs");
    assert_eq!(
        effects,
        vec![Effect::RunSkill {
            name: "review".into(),
            args: "src/lib.rs".into()
        }]
    );
    assert!(!app.is_busy(), "nothing runs until the skill is read");

    let effects = app.update(Msg::SkillReady {
        label: "/skills run review src/lib.rs".into(),
        prompt: "Run the user's skill `review`:\n\nLook at it.".into(),
    });
    assert_eq!(
        effects,
        vec![Effect::RunGoal {
            prompt: "Run the user's skill `review`:\n\nLook at it.".into(),
            mode: InteractionMode::Execute,
            allow_workspace_write: true,
        }]
    );
    assert!(app.is_busy());

    // The conversation remembers the command, not the whole skill text.
    finish(&mut app, "reviewed");
    let effects = send(&mut app, "next");
    let Effect::RunGoal { prompt, .. } = &effects[0] else {
        panic!("expected a run");
    };
    assert!(prompt.contains("/skills run review src/lib.rs"));
    assert!(!prompt.contains("Look at it."));
}

#[test]
fn a_skill_is_refused_up_front_while_busy_or_without_an_orchestrator() {
    let mut app = app();
    send(&mut app, "goal");
    assert!(send(&mut app, "/skills run review").is_empty());
    assert!(last(&app).text.contains("Still working"));

    let mut app = self::app();
    let mut snap = snapshot();
    snap.unavailable
        .insert(ProviderId::Anthropic, "no API key found".into());
    app.update(Msg::Snapshot(Box::new(snap)));
    assert!(send(&mut app, "/skills run review").is_empty());
    assert!(last(&app).text.contains("/login"));
}

#[test]
fn a_skill_that_arrives_while_busy_does_not_start_a_second_run() {
    let mut app = app();
    send(&mut app, "/skills run review");
    send(&mut app, "something else");
    assert!(app.is_busy());

    let effects = app.update(Msg::SkillReady {
        label: "x".into(),
        prompt: "y".into(),
    });

    assert!(effects.is_empty());
    assert!(last(&app).text.contains("Still working"));
}

#[test]
fn mcp_lists_configured_servers() {
    let mut snap = snapshot();
    snap.config.mcp.servers.insert(
        "files".into(),
        crate::config::McpServerConfig {
            enabled: true,
            command: Some("mcp-files".into()),
            args: vec!["--root".into(), ".".into()],
        },
    );

    let text = views::mcp(&snap.config);

    assert!(text.contains("files") && text.contains("enabled"));
    assert!(text.contains("mcp-files --root ."));
}

#[test]
fn config_commands_show_paths_and_a_masked_config() {
    let mut app = app();
    let mut snap = snapshot();
    snap.config
        .providers
        .get_mut(&ProviderId::Openai)
        .unwrap()
        .api_key = Some(Secret::new("sk-must-not-appear"));
    app.update(Msg::Snapshot(Box::new(snap)));

    send(&mut app, "/config path");
    assert_eq!(last(&app).text, "/tmp/cwsh-test/config.toml");

    send(&mut app, "/config");
    assert!(last(&app).text.contains("Global config:"));
    assert!(last(&app).text.contains("/config edit"));

    send(&mut app, "/config show");
    assert!(last(&app).text.contains("[providers.openai]"));
    assert!(!last(&app).text.contains("sk-must-not-appear"));
    assert!(last(&app).text.contains("<redacted>"));
}

#[test]
fn quit_quits() {
    let mut app = app();
    send(&mut app, "/quit");
    assert!(app.should_quit);
}

// --- /login ---------------------------------------------------------------------------

fn start_login(app: &mut App) {
    send(app, "/login");
    assert!(matches!(app.mode, Mode::Login(_)));
}

#[test]
fn login_collects_a_key_and_asks_for_it_to_be_saved() {
    let mut app = app();
    start_login(&mut app);

    press(&mut app, key(KeyCode::Down)); // deepseek
    press(&mut app, key(KeyCode::Enter)); // how to get the key
    press(&mut app, key(KeyCode::Enter)); // paste it
    paste(&mut app, "sk-123");
    let effects = press(&mut app, key(KeyCode::Enter));

    assert_eq!(
        effects,
        vec![Effect::SaveLogin(Submission {
            provider: ProviderId::Deepseek,
            update: ProviderUpdate {
                enabled: Some(true),
                key: KeyUpdate::Inline(Secret::new("sk-123")),
                ..ProviderUpdate::default()
            },
            env_var: None,
        })]
    );
    assert!(matches!(app.mode, Mode::Chat));
}

#[test]
fn the_key_never_reaches_the_transcript_or_the_screen() {
    let mut app = app();
    start_login(&mut app);
    press(&mut app, key(KeyCode::Down));
    press(&mut app, key(KeyCode::Enter));
    press(&mut app, key(KeyCode::Enter));
    paste(&mut app, "sk-super-secret");

    let masked = screen(&mut app, 100, 30);
    assert!(masked.contains("API key for deepseek"));
    assert!(masked.contains("•••••"));
    assert!(!masked.contains("sk-super-secret"));

    press(&mut app, key(KeyCode::Enter));
    let after = screen(&mut app, 100, 30);
    assert!(!after.contains("sk-super-secret"));
    assert!(
        app.transcript
            .iter()
            .all(|entry| !entry.text.contains("sk-super-secret"))
    );
}

#[test]
fn escape_and_ctrl_c_leave_the_wizard_without_saving() {
    for leave in [key(KeyCode::Esc), ctrl('c')] {
        let mut app = app();
        start_login(&mut app);

        let effects = press(&mut app, leave);

        assert!(effects.is_empty());
        assert!(matches!(app.mode, Mode::Chat));
        assert_eq!(last(&app).text, "Login cancelled.");
    }
}

// --- /config edit ---------------------------------------------------------------------

const VALID: &str = "[orchestrator]\nmodel = \"claude-opus-5-5\"\n";

fn open_editor(app: &mut App, text: &str) {
    let effects = send(app, "/config edit");
    assert_eq!(effects, vec![Effect::OpenEditor]);
    app.update(Msg::EditorLoaded(Ok(text.to_owned())));
    assert!(matches!(app.mode, Mode::Editor(_)));
}

fn editor_error(app: &App) -> Option<String> {
    match &app.mode {
        Mode::Editor(editor) => editor.error().map(str::to_owned),
        _ => None,
    }
}

#[test]
fn the_editor_saves_valid_text_and_closes_when_it_is_applied() {
    let mut app = app();
    open_editor(&mut app, VALID);

    let effects = press(&mut app, ctrl('s'));
    assert_eq!(effects, vec![Effect::SaveConfig(VALID.to_owned())]);

    app.update(Msg::ConfigSaved(Ok(None)));
    assert!(matches!(app.mode, Mode::Chat));
    assert!(
        last(&app)
            .text
            .starts_with("Saved /tmp/cwsh-test/config.toml")
    );
}

#[test]
fn the_editor_refuses_invalid_text_and_stays_open() {
    let mut app = app();
    open_editor(&mut app, VALID);
    write(&mut app, "oops");

    let effects = press(&mut app, ctrl('s'));

    assert!(effects.is_empty(), "nothing is sent to be written");
    assert!(editor_error(&app).unwrap().contains("TOML"));
    assert!(matches!(app.mode, Mode::Editor(_)));
}

#[test]
fn a_write_error_keeps_the_editor_open_with_the_reason() {
    let mut app = app();
    open_editor(&mut app, VALID);
    press(&mut app, ctrl('s'));

    app.update(Msg::ConfigSaved(Err("permission denied".into())));

    assert_eq!(editor_error(&app).as_deref(), Some("permission denied"));
}

#[test]
fn a_saved_file_that_cannot_be_applied_still_closes_the_editor_with_a_warning() {
    let mut app = app();
    open_editor(&mut app, VALID);
    press(&mut app, ctrl('s'));

    app.update(Msg::ConfigSaved(Ok(Some("applying it failed".into()))));

    assert!(matches!(app.mode, Mode::Chat));
    assert_eq!(last(&app), &Entry::error("applying it failed"));
}

#[test]
fn escape_closes_a_clean_editor_and_asks_before_discarding_changes() {
    let mut app = app();
    open_editor(&mut app, VALID);
    press(&mut app, key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Chat));

    open_editor(&mut app, VALID);
    write(&mut app, "x");
    press(&mut app, key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Editor(_)));
    press(&mut app, key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Chat));
}

#[test]
fn an_unreadable_file_is_reported_without_opening_the_editor() {
    let mut app = app();
    send(&mut app, "/config edit");

    app.update(Msg::EditorLoaded(Err("permission denied".into())));

    assert!(matches!(app.mode, Mode::Chat));
    assert_eq!(last(&app), &Entry::error("permission denied"));
}

#[test]
fn a_broken_config_starts_the_shell_in_the_editor_with_the_problem_showing() {
    let app = App::recovering(
        context(),
        snapshot(),
        "[orchestrator\n",
        "invalid TOML in /tmp/cwsh-test/config.toml".into(),
    );

    assert_eq!(
        editor_error(&app).as_deref(),
        Some("invalid TOML in /tmp/cwsh-test/config.toml")
    );
    assert!(
        app.transcript
            .iter()
            .any(|e| e.text.contains("could not be loaded"))
    );
}

// --- the screen -----------------------------------------------------------------------

fn terminal(width: u16, height: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(width, height)).unwrap()
}

#[test]
fn the_header_shows_the_version_and_who_serves_each_role() {
    let mut app = app();

    let text = screen(&mut app, 120, 24);

    for expected in [
        "cwsh test",
        "/work/project",
        "opus anthropic",
        "coder deepseek",
        "architect deepseek",
        "blender junie",
        "qa openai",
        "local ollama",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
}

#[test]
fn a_provider_that_cannot_run_has_a_red_marker() {
    let mut app = app();
    let mut snap = snapshot();
    snap.unavailable
        .insert(ProviderId::Deepseek, "disabled".into());
    app.update(Msg::Snapshot(Box::new(snap)));
    let mut terminal = terminal(120, 24);
    terminal.draw(|frame| ui::draw(frame, &mut app)).unwrap();
    let buffer = terminal.backend().buffer();

    let row: Vec<&str> = (0..120).map(|x| buffer[(x, 1)].symbol()).collect();
    let line = row.concat();
    let marker_of = |chip: &str| {
        let at = line.find(chip).unwrap();
        let column = line[..at].chars().count() - 2;
        buffer[(u16::try_from(column).unwrap(), 1)].fg
    };

    assert_eq!(marker_of("coder deepseek"), Color::Red);
    assert_eq!(marker_of("qa openai"), Color::Green);
}

#[test]
fn typing_a_slash_opens_the_command_popup() {
    let mut app = app();
    write(&mut app, "/co");

    let text = screen(&mut app, 100, 24);

    for command in ["/config", "/compact", "/context", "/cost"] {
        assert!(text.contains(command), "missing {command}");
    }
    assert!(text.contains("Show the configuration"));
    assert!(!text.contains("/login"));
}

#[test]
fn while_working_the_status_line_says_what_and_how_to_stop() {
    let mut app = app();
    send(&mut app, "goal");
    app.update(Msg::Progress(orchestrator::Event::Validating));

    let text = screen(&mut app, 100, 24);

    assert!(text.contains("is validating"), "{text}");
    assert!(text.contains("Ctrl+C cancels"));
    assert!(text.contains("next goal"), "the input is relabelled");
}

#[test]
fn the_newest_lines_show_and_page_up_goes_back_in_time() {
    let mut app = app();
    for number in 0..80 {
        info(&mut app, &format!("line {number}"));
    }

    let bottom = screen(&mut app, 80, 24);
    assert!(bottom.contains("line 79"));
    assert!(!bottom.contains("line 0\n"));

    for _ in 0..30 {
        press(&mut app, key(KeyCode::PageUp));
    }
    let top = screen(&mut app, 80, 24);
    assert!(
        top.contains("cwsh test"),
        "the very first entry is reachable:\n{top}"
    );
    assert!(top.contains("scrolled up"));
    assert!(
        app.scroll < 300,
        "scrolling stops at the top, got {}",
        app.scroll
    );

    press(&mut app, key(KeyCode::Esc));
    assert!(screen(&mut app, 80, 24).contains("line 79"));
}

#[test]
fn long_lines_wrap_to_the_width_and_lose_nothing() {
    let mut app = app();
    let words: Vec<String> = (0..40).map(|n| format!("word{n}")).collect();
    info(&mut app, &words.join(" "));

    let text = screen(&mut app, 40, 24);

    assert!(text.contains("word39"), "{text}");
    assert!(text.lines().all(|line| line.chars().count() <= 40));
}

#[test]
fn the_login_wizard_lists_the_providers_and_hides_the_key() {
    let mut app = app();
    start_login(&mut app);

    let text = screen(&mut app, 100, 30);

    assert!(text.contains("Which provider"));
    for provider in ProviderId::ALL {
        assert!(text.contains(provider.as_str()), "missing {provider}");
    }
    assert!(text.contains("▸ anthropic"));
}

#[test]
fn the_editor_shows_the_file_the_path_and_why_it_was_not_saved() {
    let mut app = app();
    open_editor(&mut app, "[orchestrator]\nmodel = \n");
    press(&mut app, ctrl('s'));

    let text = screen(&mut app, 100, 30);

    assert!(text.contains("/config edit"));
    assert!(text.contains("config.toml"));
    assert!(text.contains("[orchestrator]"));
    assert!(text.contains("not saved: fix this first"));
    assert!(text.contains("TOML"));
}

#[test]
fn a_config_that_did_not_load_says_so_instead_of_claiming_a_failed_save() {
    let mut app = App::recovering(
        context(),
        snapshot(),
        "[orchestrator\n",
        "TOML parse error at line 1".into(),
    );

    let text = screen(&mut app, 100, 30);

    assert!(text.contains("your config did not load"), "{text}");
    assert!(!text.contains("not saved"));
    assert!(text.contains("TOML parse error at line 1"));
}

#[test]
fn nothing_panics_on_a_tiny_terminal_in_any_mode() {
    let sizes = [(1, 1), (10, 3), (20, 6), (30, 10), (60, 12)];
    for (width, height) in sizes {
        let mut chat = app();
        write(&mut chat, "/co");
        info(&mut chat, &"x ".repeat(200));
        screen(&mut chat, width, height);

        let mut login = app();
        start_login(&mut login);
        screen(&mut login, width, height);
        press(&mut login, key(KeyCode::Enter));
        press(&mut login, key(KeyCode::Enter));
        screen(&mut login, width, height);

        let mut editing = app();
        open_editor(&mut editing, "[orchestrator\n");
        press(&mut editing, ctrl('s'));
        screen(&mut editing, width, height);
    }
}

#[test]
fn the_snapshot_type_is_cloneable_for_the_banner() {
    // `/clear` rebuilds the banner from the live state.
    let snap: Snapshot = snapshot();
    let _ = BTreeMap::<ProviderId, String>::new();
    assert!(!views::banner(&snap, "test").is_empty());
}

#[test]
fn the_orchestrator_problem_does_not_say_run_login_twice() {
    let missing_key = "no API key for `anthropic` (run /login or set its api_key_env variable)";
    let text = views::orchestrator_problem(ProviderId::Anthropic, missing_key);
    assert_eq!(text.matches("/login").count(), 1, "{text}");

    let disabled = "provider `claude_code` is disabled (enable it in the config)";
    let text = views::orchestrator_problem(ProviderId::ClaudeCode, disabled);
    assert!(text.contains("/model <provider> <model>"), "{text}");
}

#[test]
fn detect_asks_the_runner_to_look_and_apply_asks_it_to_enable() {
    let mut app = app();

    assert_eq!(
        send(&mut app, "/detect"),
        vec![Effect::Detect(DetectMode::Show)]
    );
    assert_eq!(
        send(&mut app, "/detect apply"),
        vec![Effect::Detect(DetectMode::Apply)]
    );
}

#[test]
fn setup_is_needed_only_when_the_orchestrator_cannot_run() {
    let mut app = app();
    assert!(!app.needs_setup());

    let mut snap = snapshot();
    snap.unavailable
        .insert(ProviderId::Anthropic, "no API key".into());
    app.update(Msg::Snapshot(Box::new(snap)));

    assert!(app.needs_setup());
}

// --- the history budget follows the orchestrator's window --------------------

#[test]
fn a_big_window_keeps_the_usual_history_budget() {
    let app = app();

    // 4,000 tokens, as before this was model-aware.
    assert_eq!(app.history_budget_chars(""), 16_000);
}

#[test]
fn a_small_window_shrinks_the_history_budget() {
    let mut app = app();
    app.config
        .context
        .windows
        .insert(app.config.orchestrator.model.clone(), 6_000);

    let budget = app.history_budget_chars("");

    // 6000 - 1500 reserved - 2000 system = 2500 tokens of room, but 25% of the
    // window is 1500 tokens, and that is what binds.
    assert_eq!(budget, 6_000);
    // A goal long enough to eat into the room leaves less for history.
    assert!(app.history_budget_chars(&"x".repeat(8_000)) < budget);
}

#[test]
fn context_shows_the_window_and_where_the_figure_comes_from() {
    let mut app = app();

    send(&mut app, "/context");
    let built_in = last(&app).text.clone();
    assert!(
        built_in.contains("Window of anthropic/claude-opus-5-5"),
        "{built_in}"
    );
    assert!(built_in.contains("conservative built-in"), "{built_in}");

    app.config
        .context
        .windows
        .insert("claude-opus-5-5".into(), 123_456);
    send(&mut app, "/context");
    assert!(
        last(&app)
            .text
            .contains("123456 tokens, set in [context.windows]")
    );

    app.config.orchestrator.model = "mystery-model".into();
    app.config.orchestrator.provider = ProviderId::Antigravity;
    send(&mut app, "/context");
    assert!(
        last(&app)
            .text
            .contains("nothing is known about this model")
    );
}

#[test]
fn context_warns_when_history_is_close_to_its_budget() {
    let mut app = app();
    app.config.orchestrator.provider = ProviderId::Ollama;
    app.config.orchestrator.model = "tiny".into();
    for index in 0..10 {
        app.conversation
            .push(format!("goal {index}"), "y".repeat(2_000));
    }

    send(&mut app, "/context");

    assert!(
        last(&app).text.contains("close to its budget"),
        "{}",
        last(&app).text
    );
}

// --- Feature 5.3: modes and permissions ------------------------------------

#[test]
fn mode_and_permission_slash_commands_update_state_and_status_bar() {
    let mut app = app();
    assert_eq!(app.interaction_mode, InteractionMode::Auto);
    assert_eq!(app.permission_mode, PermissionMode::Ask);

    send(&mut app, "/research");
    assert_eq!(app.interaction_mode, InteractionMode::Research);

    send(&mut app, "/plan");
    assert_eq!(app.interaction_mode, InteractionMode::Plan);

    send(&mut app, "/execute");
    assert_eq!(app.interaction_mode, InteractionMode::Execute);

    send(&mut app, "/chat");
    assert_eq!(app.interaction_mode, InteractionMode::Chat);

    send(&mut app, "/mode auto");
    assert_eq!(app.interaction_mode, InteractionMode::Auto);

    send(&mut app, "/permissions skip");
    assert_eq!(app.permission_mode, PermissionMode::Skip);

    send(&mut app, "/permissions status");
    assert!(last(&app).text.contains("Permissions: `skip`"));

    send(&mut app, "/permissions reset");
    assert_eq!(app.interaction_mode, InteractionMode::Auto);
    assert_eq!(app.permission_mode, PermissionMode::Ask);

    let rendered = screen(&mut app, 100, 24);
    assert!(rendered.contains("MODE:auto"), "{rendered}");
    assert!(rendered.contains("PERM:ask"), "{rendered}");
}

#[test]
fn auto_mode_classifies_then_asks_before_executing_under_ask_permissions() {
    let mut app = app();
    let effects = send(&mut app, "Implementa algo");
    assert!(matches!(
        effects.as_slice(),
        [Effect::ClassifyAndRun { .. }]
    ));

    let effects = app.update(Msg::Classified {
        label: "Implementa algo".into(),
        prompt: "Implementa algo".into(),
        outcome: IntentOutcome::Resolved {
            mode: InteractionMode::Execute,
            high_risk: false,
            via_jev: false,
        },
    });
    assert!(effects.is_empty());
    assert!(!app.is_busy());
    assert!(last(&app).text.contains("[y/N]"));

    let confirmed = send(&mut app, "y");
    assert_eq!(
        confirmed,
        vec![Effect::RunGoal {
            prompt: "Implementa algo".into(),
            mode: InteractionMode::Execute,
            allow_workspace_write: true,
        }]
    );
}

#[test]
fn cancel_command_aborts_active_task() {
    let mut app = app();
    send(&mut app, "/chat");
    send(&mut app, "Hola");
    assert!(app.is_busy());

    let effects = send(&mut app, "/cancel");
    assert_eq!(effects, vec![Effect::CancelTask]);
    assert!(!app.is_busy());
}

// --- Feature 5.2: Universal Context & Media Bridge -------------------------

#[test]
fn attach_attachments_and_media_setup_commands_produce_expected_effects() {
    let mut app = app();

    let e1 = send(&mut app, "/attach file README.md");
    assert!(matches!(e1.as_slice(), [Effect::Attach(_)]));

    let e2 = send(&mut app, "/attachments clear");
    assert!(matches!(e2.as_slice(), [Effect::Attachments(_)]));

    let e3 = send(&mut app, "/media setup");
    assert_eq!(e3, vec![Effect::MediaSetup]);

    app.update(Msg::AttachmentsUpdated(vec![
        crate::media::AttachmentSummary {
            id: "res-1".into(),
            name: "shot.png".into(),
            kind: crate::media::detect::MediaKind::Image,
            size_bytes: 128,
            status: "OCR completed".into(),
            estimated_tokens: 10,
        },
    ]));
    let rendered = screen(&mut app, 100, 24);
    assert!(rendered.contains("ATTACH:1"), "{rendered}");
}

// --- Feature 5.4-A: Theme Engine & Chrome ----------------------------------

#[test]
fn theme_command_updates_ui_config_and_emits_set_ui() {
    let mut app = app();

    let list_effects = send(&mut app, "/theme");
    assert!(list_effects.is_empty());
    assert!(last(&app).text.contains("corewave-dark"));

    let preset_effects = send(&mut app, "/theme gentle-neon");
    assert_eq!(app.config.ui.theme, "gentle-neon");
    assert_eq!(
        preset_effects,
        vec![Effect::SetUi(crate::config::store::UiUpdate {
            theme: Some("gentle-neon".into()),
            ..Default::default()
        })]
    );

    let surface_effects = send(&mut app, "/theme surface tinted");
    assert_eq!(app.config.ui.surface, crate::config::SurfaceMode::Tinted);
    assert_eq!(
        surface_effects,
        vec![Effect::SetUi(crate::config::store::UiUpdate {
            surface: Some(crate::config::SurfaceMode::Tinted),
            ..Default::default()
        })]
    );

    let style_effects = send(&mut app, "/theme style float");
    assert_eq!(app.config.ui.card_style, crate::config::CardStyle::Float);
    assert_eq!(
        style_effects,
        vec![Effect::SetUi(crate::config::store::UiUpdate {
            card_style: Some(crate::config::CardStyle::Float),
            ..Default::default()
        })]
    );

    let density_effects = send(&mut app, "/theme density compact");
    assert_eq!(app.config.ui.density, crate::config::UiDensity::Compact);
    assert_eq!(
        density_effects,
        vec![Effect::SetUi(crate::config::store::UiUpdate {
            density: Some(crate::config::UiDensity::Compact),
            ..Default::default()
        })]
    );
}

#[test]
fn gentle_neon_tinted_surface_and_float_style_render_expected_colors() {
    let mut app = app();
    send(&mut app, "/theme gentle-neon");
    send(&mut app, "/theme surface tinted");
    send(&mut app, "/theme style float");

    let mut term = terminal(100, 24);
    term.draw(|frame| ui::draw(frame, &mut app)).unwrap();
    let buffer = term.backend().buffer();

    // Tinted surface applies gentle-neon's RGB surface_bg to the background.
    assert_eq!(buffer[(0, 0)].bg, Color::Rgb(0, 240, 255));
    assert_eq!(buffer[(99, 23)].bg, Color::Rgb(14, 16, 28));
}

#[test]
fn compact_density_omits_blank_separator_between_turns() {
    let mut comfortable = app();
    comfortable.transcript = vec![Entry::user("one"), Entry::assistant("two")];
    let out_comfortable = screen(&mut comfortable, 80, 12);

    let mut compact = app();
    compact.transcript = vec![Entry::user("one"), Entry::assistant("two")];
    send(&mut compact, "/theme density compact");
    // Reset transcript to just the two turns for a direct comparison.
    compact.transcript = vec![Entry::user("one"), Entry::assistant("two")];
    let out_compact = screen(&mut compact, 80, 12);

    assert!(
        out_comfortable.contains("❯ one\n\n◆ two"),
        "{out_comfortable}"
    );
    assert!(out_compact.contains("❯ one\n◆ two"), "{out_compact}");
}

// --- Feature 5.4-B: Command Palette, Model Profiles & Confirm Modal --------

#[test]
fn ctrl_p_opens_palette_filters_and_runs_command() {
    let mut app = app();
    press(&mut app, ctrl('p'));
    assert!(matches!(app.mode, Mode::Palette(_)));

    let rendered = screen(&mut app, 100, 24);
    assert!(rendered.contains("Command Palette"), "{rendered}");

    write(&mut app, "gentle-sexy");
    let effects = press(&mut app, key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Chat));
    assert_eq!(app.config.ui.theme, "gentle-sexy");
    assert_eq!(
        effects,
        vec![Effect::SetUi(crate::config::store::UiUpdate {
            theme: Some("gentle-sexy".into()),
            ..Default::default()
        })]
    );
}

#[test]
fn profile_slash_commands_emit_expected_effects() {
    let mut app = app();

    let list = send(&mut app, "/profile");
    assert!(list.is_empty());
    assert!(last(&app).text.contains("No saved profiles"));

    assert_eq!(
        send(&mut app, "/profile save fast"),
        vec![Effect::SaveProfile("fast".into())]
    );
    assert_eq!(
        send(&mut app, "/profile use fast"),
        vec![Effect::ApplyProfile("fast".into())]
    );
    assert_eq!(
        send(&mut app, "/profile delete fast"),
        vec![Effect::DeleteProfile("fast".into())]
    );
}

#[test]
fn confirm_modal_renders_and_supports_arrow_toggle_and_esc() {
    let mut app = app();
    send(&mut app, "/auto");
    send(&mut app, "Implementa algo");
    app.update(Msg::Classified {
        label: "Implementa algo".into(),
        prompt: "Implementa algo".into(),
        outcome: IntentOutcome::Resolved {
            mode: InteractionMode::Execute,
            high_risk: false,
            via_jev: false,
        },
    });
    assert!(matches!(app.mode, Mode::Confirm(_)));

    let rendered = screen(&mut app, 80, 20);
    assert!(rendered.contains("Confirmation required"), "{rendered}");
    assert!(rendered.contains("Allow once"), "{rendered}");
    assert!(rendered.contains("Cancel"), "{rendered}");

    // Toggle from Cancel (default) to Allow once and press Enter.
    press(&mut app, key(KeyCode::Left));
    let effects = press(&mut app, key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Chat));
    assert_eq!(
        effects,
        vec![Effect::RunGoal {
            prompt: "Implementa algo".into(),
            mode: InteractionMode::Execute,
            allow_workspace_write: true,
        }]
    );
}

#[test]
fn gentle_theme_renders_authentic_rgb_palette() {
    let mut app = app();
    send(&mut app, "/theme gentle");
    send(&mut app, "/theme surface tinted");

    let mut term = terminal(100, 24);
    term.draw(|frame| ui::draw(frame, &mut app)).unwrap();
    let buffer = term.backend().buffer();

    assert_eq!(buffer[(0, 0)].bg, Color::Rgb(127, 180, 202));
    assert_eq!(buffer[(99, 23)].bg, Color::Rgb(6, 8, 15));
}

// --- Feature 5.4-C: Live Activity Rail & Lazy Git Changes Viewer ----------

#[test]
fn activity_rail_renders_live_tasks_on_wide_terminal_and_hides_when_disabled() {
    let mut app = app();
    app.update(Msg::Progress(orchestrator::Event::Planning));
    app.update(Msg::Progress(orchestrator::Event::PlanReady {
        tasks: vec![
            orchestrator::TaskSummary {
                id: "t1".into(),
                role: Role::Coder,
                instruction: "Write theme module".into(),
            },
            orchestrator::TaskSummary {
                id: "t2".into(),
                role: Role::QaTester,
                instruction: "Add unit tests".into(),
            },
        ],
    }));
    app.update(Msg::Progress(orchestrator::Event::TaskStarted {
        id: "t1".into(),
        role: Role::Coder,
    }));
    app.update(Msg::Progress(orchestrator::Event::TaskFinished {
        id: "t1".into(),
        success: true,
    }));

    let wide = screen(&mut app, 110, 24);
    assert!(wide.contains("Activity"), "{wide}");
    assert!(wide.contains("✓ [coder] t1"), "{wide}");
    assert!(wide.contains("○ [qa] t2"), "{wide}");

    let narrow = screen(&mut app, 80, 24);
    assert!(!narrow.contains("Activity"), "{narrow}");

    send(&mut app, "/theme rail off");
    let wide_off = screen(&mut app, 110, 24);
    assert!(!wide_off.contains("Activity"), "{wide_off}");
}

#[test]
fn alt_g_and_changes_command_open_viewer_and_render_diff() {
    let mut app = app();
    let effects = press(&mut app, alt(KeyCode::Char('g')));
    assert_eq!(effects, vec![Effect::LoadGitChanges]);
    assert!(matches!(app.mode, Mode::Changes(_)));

    let diff_effects = app.update(Msg::GitChangesLoaded(Ok(vec![
        super::changes::ChangeEntry {
            status: "M".into(),
            path: "src/main.rs".into(),
            untracked: false,
        },
    ])));
    assert_eq!(
        diff_effects,
        vec![Effect::LoadGitDiff {
            path: "src/main.rs".into(),
            untracked: false,
        }]
    );

    app.update(Msg::GitDiffLoaded {
        path: "src/main.rs".into(),
        result: Ok(vec![
            "@@ -1,2 +1,3 @@".into(),
            "-old line".into(),
            "+new line".into(),
        ]),
    });
    let rendered = screen(&mut app, 100, 24);
    assert!(rendered.contains("Git Changes (Alt+G)"), "{rendered}");
    assert!(rendered.contains("src/main.rs"), "{rendered}");
    assert!(rendered.contains("+new line"), "{rendered}");

    press(&mut app, key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Chat));

    let cmd_effects = send(&mut app, "/changes");
    assert_eq!(cmd_effects, vec![Effect::LoadGitChanges]);
    assert!(matches!(app.mode, Mode::Changes(_)));
}

// --- Feature 5.4-D: Cost USD, sub pricing & ctx gauge ----------------------

#[test]
fn cost_displays_sub_tag_and_usd_estimates() {
    let mut app = app();
    let mut snap = snapshot();
    snap.usage.insert(
        ProviderId::ClaudeCode,
        ProviderUsage {
            calls: 1,
            failures: 0,
            input_tokens: 1_000,
            output_tokens: 200,
            reported_cost_micro_usd: 15_000,
            estimated_cost_micro_usd: 15_000,
        },
    );
    snap.usage.insert(
        ProviderId::Deepseek,
        ProviderUsage {
            calls: 2,
            failures: 0,
            input_tokens: 100_000,
            output_tokens: 20_000,
            reported_cost_micro_usd: 0,
            estimated_cost_micro_usd: 49_000,
        },
    );
    app.update(Msg::Snapshot(Box::new(snap)));
    send(&mut app, "/cost");

    let text = &last(&app).text;
    assert!(text.contains("$0.0150 (sub)"), "{text}");
    assert!(text.contains("~$0.0490"), "{text}");
}

#[test]
fn status_bar_shows_ctx_gauge_when_conversation_has_turns() {
    let mut app = app();
    app.conversation.push("hello", "world ".repeat(200));

    let rendered = screen(&mut app, 100, 24);
    assert!(rendered.contains("ctx ["), "{rendered}");
    assert!(rendered.contains('%'), "{rendered}");
}

#[test]
fn live_usage_and_cost_render_in_status_bar_and_activity_rail_and_update_on_snapshot() {
    let mut app = app();
    app.update(Msg::Progress(crate::orchestrator::Event::PlanReady {
        tasks: vec![crate::orchestrator::TaskSummary {
            id: "t1".into(),
            role: Role::Coder,
            instruction: "implement live usage".into(),
        }],
    }));

    let empty = screen(&mut app, 120, 35);
    assert!(empty.contains("Usage (live)"), "{empty}");
    assert!(empty.contains("No calls yet"), "{empty}");
    assert!(!empty.contains("tok:"), "{empty}");

    let mut snap = snapshot();
    snap.usage.insert(
        ProviderId::Deepseek,
        crate::runtime::ProviderUsage {
            calls: 2,
            failures: 0,
            input_tokens: 4_000,
            output_tokens: 2_200,
            reported_cost_micro_usd: 0,
            estimated_cost_micro_usd: 8_400,
        },
    );
    snap.usage.insert(
        ProviderId::ClaudeCode,
        crate::runtime::ProviderUsage {
            calls: 1,
            failures: 0,
            input_tokens: 1_000,
            output_tokens: 500,
            reported_cost_micro_usd: 12_000,
            estimated_cost_micro_usd: 12_000,
        },
    );
    app.update(Msg::Snapshot(Box::new(snap)));

    let rendered = screen(&mut app, 120, 35);
    assert!(rendered.contains("tok:7.7k"), "{rendered}");
    assert!(rendered.contains("$0.0084+$0.0120(sub)"), "{rendered}");
    assert!(rendered.contains("Calls: 3"), "{rendered}");
    assert!(rendered.contains("deepseek"), "{rendered}");
    assert!(rendered.contains("claude_code"), "{rendered}");
}
