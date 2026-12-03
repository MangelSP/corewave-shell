//! Text for the informational commands. Pure functions: data in, text out.

use std::collections::BTreeMap;

use super::app::{Entry, Snapshot};
use super::conversation::Conversation;
use super::slash::COMMANDS;
use super::text::approx_tokens;
use crate::config::{Config, ProviderId, Role};
use crate::orchestrator::{Report, TaskStatus};
use crate::runtime::context::{Source, Window};
use crate::runtime::{ProviderUsage, format_usd, is_subscription_provider};

pub fn help() -> String {
    let mut text = String::from(
        "Type a goal and Claude Opus plans it, hands the pieces to your subagents and checks \
         the result.\n\nCommands\n",
    );
    for command in COMMANDS {
        text.push_str(&format!("  {:<32} {}\n", command.usage, command.summary));
    }
    text.push_str(
        "\nKeys\n  Enter send    Alt+Enter or Ctrl+J new line    Tab complete    PgUp/PgDn scroll\n  \
         Ctrl+C cancel the run, clear the input, or (twice) quit    Ctrl+D quit",
    );
    text
}

/// Who serves each role right now, and whether they can.
pub fn roles(config: &Config, unavailable: &BTreeMap<ProviderId, String>) -> String {
    let state = |provider: ProviderId| match unavailable.get(&provider) {
        None => "ready".to_owned(),
        Some(reason) => format!("unavailable: {reason}"),
    };

    let mut lines = vec![format!(
        "{:<15} {:<12} {:<24} STATUS",
        "ROLE", "PROVIDER", "MODEL"
    )];
    lines.push(format!(
        "{:<15} {:<12} {:<24} {}",
        "orchestrator",
        config.orchestrator.provider,
        config.orchestrator.model,
        state(config.orchestrator.provider)
    ));
    for role in Role::ALL {
        if let Some(assignment) = config.roles.get(&role) {
            lines.push(format!(
                "{:<15} {:<12} {:<24} {}",
                role,
                assignment.provider,
                assignment.model,
                state(assignment.provider)
            ));
        }
    }
    lines.join("\n")
}

pub fn cost(usage: &BTreeMap<ProviderId, ProviderUsage>) -> String {
    if usage.is_empty() {
        return "Nothing spent yet in this session.".to_owned();
    }
    let mut lines = vec![format!(
        "{:<12} {:>6} {:>7} {:>11} {:>11}  {}",
        "PROVIDER", "CALLS", "FAILED", "TOKENS IN", "TOKENS OUT", "COST"
    )];
    for (provider, used) in usage {
        let cost_col = if *provider == ProviderId::Ollama {
            "local ($0)".to_owned()
        } else if is_subscription_provider(*provider) {
            if used.reported_cost_micro_usd > 0 {
                format!("{} (sub)", format_usd(used.reported_cost_micro_usd))
            } else if used.estimated_cost_micro_usd > 0 {
                format!("~{} (sub)", format_usd(used.estimated_cost_micro_usd))
            } else {
                "sub".to_owned()
            }
        } else if used.effective_cost_micro_usd() > 0 {
            format!("~{}", format_usd(used.effective_cost_micro_usd()))
        } else {
            "—".to_owned()
        };
        lines.push(format!(
            "{provider:<12} {:>6} {:>7} {:>11} {:>11}  {cost_col}",
            used.calls, used.failures, used.input_tokens, used.output_tokens
        ));
    }
    lines.push("Counted since this shell started. `~` = estimated API rate; `(sub)` = covered by CLI login.".to_owned());
    lines.join("\n")
}

/// What `/context` needs to know about the orchestrator's limits.
pub struct Limits {
    /// `provider/model`, for display.
    pub orchestrator: String,
    pub window: Window,
    /// Most characters of history the next goal may carry.
    pub budget_chars: usize,
}

fn describe_window(window: &Window) -> String {
    let tokens = window.tokens;
    match window.source {
        Source::Configured => format!("{tokens} tokens, set in [context.windows]"),
        Source::BuiltIn => format!(
            "about {tokens} tokens (a conservative built-in figure; set [context.windows] \
             to correct it)"
        ),
        Source::Unknown => format!(
            "{tokens} tokens: nothing is known about this model, so a cautious default is \
             used; set [context.windows] to the real figure"
        ),
    }
}

pub fn context(
    conversation: &Conversation,
    usage: &BTreeMap<ProviderId, ProviderUsage>,
    limits: &Limits,
) -> String {
    let sent = conversation.context_tokens(limits.budget_chars);
    let cap = approx_tokens(limits.budget_chars);
    let (tokens_in, tokens_out) = usage.values().fold((0, 0), |(i, o), used| {
        (i + used.input_tokens, o + used.output_tokens)
    });

    let mut lines = vec![
        format!(
            "Conversation: {} earlier goal(s){}",
            conversation.turn_count(),
            if conversation.has_summary() {
                ", plus a summary"
            } else {
                ""
            }
        ),
        format!(
            "Window of {}: {}",
            limits.orchestrator,
            describe_window(&limits.window)
        ),
        format!("Sent with the next goal: about {sent} tokens (budget about {cap})"),
        format!("This session so far: {tokens_in} tokens in, {tokens_out} tokens out"),
    ];
    if sent * 100 >= cap * 80 && sent > 0 {
        lines.push(
            "History is close to its budget, so older turns are being dropped: /compact \
             summarizes it, /clear forgets it."
                .to_owned(),
        );
    }
    lines.join("\n")
}

pub fn config_summary(
    config: &Config,
    global_path: &std::path::Path,
    project_path: Option<&std::path::Path>,
) -> String {
    let mut lines = Vec::new();
    if global_path.is_file() {
        lines.push(format!("Global config:  {}", global_path.display()));
    } else {
        lines.push(format!(
            "Global config:  {} (not created yet; /login or /config edit will)",
            global_path.display()
        ));
    }
    lines.push(match project_path {
        Some(path) => format!("Project config: {}", path.display()),
        None => "Project config: none".to_owned(),
    });
    lines.push(format!(
        "Orchestrator:   {}/{} (Anthropic quota for roles: {})",
        config.orchestrator.provider,
        config.orchestrator.model,
        if config.orchestrator.allow_fallback {
            "allowed"
        } else {
            "off"
        }
    ));

    let warnings = config.warnings();
    if warnings.is_empty() {
        lines.push("No problems found.".to_owned());
    } else {
        lines.push("Warnings:".to_owned());
        lines.extend(warnings.into_iter().map(|warning| format!("  - {warning}")));
    }
    lines.push("/config edit changes it here; /config show prints it all.".to_owned());
    lines.join("\n")
}

/// The effective configuration with API keys masked.
pub fn config_show(config: &Config) -> String {
    toml::to_string_pretty(&config.redacted())
        .unwrap_or_else(|error| format!("could not print the configuration: {error}"))
        .trim_end()
        .to_owned()
}

pub fn mcp(config: &Config) -> String {
    if config.mcp.servers.is_empty() {
        return "No MCP servers configured. Add [mcp.servers.<name>] to the config. \
                cwsh only lists them: it does not run an MCP client yet."
            .to_owned();
    }
    let mut lines = vec![
        "Configured MCP servers (listed only: cwsh does not run an MCP client yet):".to_owned(),
    ];
    for (name, server) in &config.mcp.servers {
        let command = server.command.as_deref().unwrap_or("(no command)");
        lines.push(format!(
            "  {name:<16} {:<9} {command} {}",
            if server.enabled {
                "enabled"
            } else {
                "disabled"
            },
            server.args.join(" ")
        ));
    }
    lines.join("\n")
}

/// What to show when a goal finishes: problems, the answer, the verdict.
pub fn report_entries(report: &Report) -> Vec<Entry> {
    let mut entries = Vec::new();

    for outcome in &report.outcomes {
        match &outcome.status {
            TaskStatus::Done { .. } => {}
            TaskStatus::Failed { error } => entries.push(Entry::error(format!(
                "task {} ({}) failed: {error}",
                outcome.task.id, outcome.task.role
            ))),
            TaskStatus::Skipped { reason } => entries.push(Entry::system(format!(
                "task {} ({}) skipped: {reason}",
                outcome.task.id, outcome.task.role
            ))),
        }
    }

    entries.push(Entry::assistant(report.answer.clone()));

    if report.outcomes.is_empty() {
        return entries;
    }
    let tasks = report.outcomes.len();
    let revisions = report.revisions;
    if report.approved() {
        entries.push(Entry::system(format!(
            "approved: {tasks} task(s), {revisions} revision(s)"
        )));
    } else {
        let feedback = report
            .verdict
            .as_ref()
            .map(|verdict| verdict.feedback.trim())
            .filter(|feedback| !feedback.is_empty())
            .unwrap_or("no reason given");
        entries.push(Entry::error(format!(
            "the orchestrator did not approve this result: {feedback}"
        )));
    }
    entries
}

/// Why the orchestrator cannot run, and what to do about it. The reason
/// already says "run /login" for a missing key, so that is not repeated.
pub fn orchestrator_problem(provider: ProviderId, reason: &str) -> String {
    let hint = if reason.contains("/login") {
        String::new()
    } else if provider.uses_api_key() {
        format!(" Use /login to connect {provider}.")
    } else {
        format!(" Use /login to enable {provider}, or pick another with /model <provider> <model>.")
    };
    format!("The orchestrator cannot run: {reason}.{hint}")
}

pub fn banner(snapshot: &Snapshot, version: &str) -> Vec<Entry> {
    let mut entries = vec![Entry::system(format!(
        "cwsh {version}: {} orchestrates your subagents. Type a goal, or /help.",
        snapshot.config.orchestrator.model
    ))];
    if let Some(reason) = snapshot
        .unavailable
        .get(&snapshot.config.orchestrator.provider)
    {
        entries.push(Entry::error(orchestrator_problem(
            snapshot.config.orchestrator.provider,
            reason,
        )));
    }
    let warnings = snapshot.config.warnings().len();
    if warnings > 0 {
        entries.push(Entry::system(format!(
            "{warnings} configuration warning(s). /config shows them."
        )));
    }
    entries
}
