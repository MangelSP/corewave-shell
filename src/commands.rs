//! Non-interactive subcommands: `roles`, `swap`, `detect` and `run`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tokio::sync::mpsc;

use crate::config::{ProviderId, Role, store};
use crate::discovery::{self, Search};
use crate::mods;
use crate::orchestrator::{Event, Orchestrator, Report, TaskStatus};
use crate::runtime::RuntimeManager;

fn runtime(global_path: &Path) -> Result<RuntimeManager> {
    let cwd = std::env::current_dir().context("could not read the current directory")?;
    let loaded = store::load(global_path, &cwd)?;
    Ok(RuntimeManager::new(&loaded))
}

pub async fn roles(global_path: &Path) -> Result<()> {
    let runtime = runtime(global_path)?;
    let assignments = runtime.assignments().await;
    let unavailable = runtime.unavailable().await;

    let orchestrator = runtime.orchestrator().await;

    println!("{:<15} {:<12} {:<22} STATUS", "ROLE", "PROVIDER", "MODEL");
    println!(
        "{:<15} {:<12} {:<22} {}",
        "orchestrator",
        orchestrator.provider,
        orchestrator.model,
        status(&unavailable, orchestrator.provider)
    );
    for role in Role::ALL {
        let assignment = &assignments[&role];
        println!(
            "{:<15} {:<12} {:<22} {}",
            role,
            assignment.provider,
            assignment.model,
            status(&unavailable, assignment.provider)
        );
    }
    Ok(())
}

fn status(
    unavailable: &std::collections::BTreeMap<ProviderId, String>,
    provider: ProviderId,
) -> String {
    match unavailable.get(&provider) {
        None => "ready".to_owned(),
        Some(reason) => format!("unavailable: {reason}"),
    }
}

pub async fn swap(global_path: &Path, role: Role, provider: ProviderId, model: &str) -> Result<()> {
    let outcome = runtime(global_path)?.swap(role, provider, model).await?;
    println!(
        "{role}: {}/{} -> {}/{}",
        outcome.previous.provider,
        outcome.previous.model,
        outcome.current.provider,
        outcome.current.model
    );
    println!("saved to {}", global_path.display());
    if let Some(note) = outcome.note {
        eprintln!("note: {note}");
    }
    Ok(())
}

/// Lists the AI tools found on this machine and, with `apply`, enables the
/// ones `cwsh` can use.
pub async fn detect(global_path: &Path, apply: bool) -> Result<()> {
    let runtime = runtime(global_path)?;
    let config = runtime.config().await;
    let found = discovery::detect(&Search::from_env()).await;
    println!("{}", discovery::table(&found, &config));
    if found.is_empty() {
        return Ok(());
    }

    let plan = discovery::plan(&found, &config, &runtime.unavailable().await);
    println!();
    if !apply {
        println!("{}", discovery::describe(&plan, false));
        if !plan.is_empty() {
            println!("\nRun `cwsh detect --apply` to do it.");
        }
        return Ok(());
    }
    discovery::write(global_path, &plan, &config.orchestrator.model)
        .context("could not save the configuration")?;
    println!("{}", discovery::describe(&plan, true));
    Ok(())
}

pub async fn run(
    global_path: &Path,
    goal: &str,
    workspace: Option<PathBuf>,
    mode: Option<crate::policy::InteractionMode>,
    permissions: Option<crate::policy::PermissionMode>,
) -> Result<()> {
    let runtime = runtime(global_path)?;
    let config = runtime.config().await;
    let perm_mode = permissions.unwrap_or(config.permissions.default_mode);
    let policy = crate::policy::PolicyEngine::new(perm_mode, config.permissions.clone());
    let mode = mode.unwrap_or(crate::policy::InteractionMode::Execute);
    let allow_write = policy.allows_workspace_write(mode).is_allowed();

    let workspace = match workspace {
        Some(path) => Some(path),
        None => Some(std::env::current_dir().context("could not read the current directory")?),
    };

    let (sender, mut receiver) = mpsc::unbounded_channel();
    let model = runtime.orchestrator_model().await;
    let progress = tokio::spawn(async move {
        while let Some(event) = receiver.recv().await {
            eprintln!("{}", describe(&event, &model));
        }
    });

    let active = mods::active(&config);
    for warning in &active.warnings {
        eprintln!("warning: {warning}");
    }
    let result = Orchestrator::new(runtime.clone())
        .with_mods(active.mods)
        .with_events(sender)
        .run_mode(goal, workspace, mode, allow_write)
        .await;
    // The orchestrator owned the only sender, so the printer ends on its own.
    let _ = progress.await;
    let report = result?;

    println!("{}", report.answer);
    print_summary(&report);
    print_usage(&runtime);

    if !report.approved() {
        bail!("the orchestrator did not approve the result (see the summary above)");
    }
    Ok(())
}

pub(crate) fn describe(event: &Event, model: &str) -> String {
    match event {
        Event::Planning => format!("[plan] {model} is planning..."),
        Event::Planned { tasks } => format!("[plan] {tasks} task(s)"),
        Event::PlanReady { tasks } => format!("[plan] {} task(s) queued", tasks.len()),
        Event::TaskStarted { id, role } => format!("[task {id}] {role} started"),
        Event::TaskFinished { id, success } => {
            let state = if *success { "done" } else { "failed" };
            format!("[task {id}] {state}")
        }
        Event::FailedOver {
            id,
            role,
            from,
            to,
            reason,
        } => {
            let reason: String = reason.chars().take(120).collect();
            format!("[task {id}] {role}: {from} had trouble ({reason}); {to} took over")
        }
        Event::Validating => format!("[review] {model} is validating..."),
        Event::Revising { tasks } => format!("[review] sending {tasks} task(s) back"),
    }
}

fn print_summary(report: &Report) {
    if report.outcomes.is_empty() {
        return;
    }
    eprintln!("\n--- tasks ---");
    for outcome in &report.outcomes {
        let who = outcome
            .assignment
            .as_ref()
            .map_or_else(String::new, |a| format!("{}/{}", a.provider, a.model));
        let state = match &outcome.status {
            TaskStatus::Done { .. } => "ok".to_owned(),
            TaskStatus::Failed { error } => format!("FAILED: {error}"),
            TaskStatus::Skipped { reason } => format!("skipped: {reason}"),
        };
        eprintln!(
            "{:<6} {:<15} {:<28} {state}",
            outcome.task.id, outcome.task.role, who
        );
    }
    eprintln!(
        "revisions: {}   approved: {}",
        report.revisions,
        if report.approved() { "yes" } else { "no" }
    );
}

fn print_usage(runtime: &RuntimeManager) {
    eprintln!("\n--- usage ---");
    for (provider, usage) in runtime.usage() {
        eprintln!(
            "{provider:<10} calls {:<3} failed {:<3} tokens in {:<7} out {}",
            usage.calls, usage.failures, usage.input_tokens, usage.output_tokens
        );
    }
}
