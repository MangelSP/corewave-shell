//! The orchestrator: Claude Opus plans, delegates, validates.
//!
//! One [`Orchestrator::run`] is:
//!
//! 1. **Plan.** Opus splits the goal into tasks, each for one role.
//! 2. **Execute.** Tasks run on the subagents currently assigned to their
//!    roles, in parallel when independent. A task whose dependency failed is
//!    skipped. The runtime enforces the concurrency limits.
//! 3. **Validate.** Opus reviews the results. If it asks for changes, the
//!    named tasks (and everything downstream) are redone once with its
//!    feedback, then reviewed again.
//!
//! Opus is the only caller that is never delegated: planning and validation
//! always go through `RuntimeManager::run_orchestrator`.

mod plan;
mod prompts;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinSet;

pub use plan::{Plan, Task, Verdict};

use crate::config::{ProviderId, Role, RoleAssignment};
use crate::mods::Mod;
use crate::policy::InteractionMode;
use crate::providers::{CompletionRequest, Message};
use crate::runtime::context;
use crate::runtime::{FailedAttempt, RuntimeError, RuntimeManager};

/// How many times the reviewer may send work back. Each round spends quota.
pub const MAX_REVISIONS: u32 = 1;
/// How many times a malformed JSON reply is sent back for repair.
const MAX_REPAIRS: usize = 1;
const PLAN_MAX_TOKENS: u32 = 4096;
const REVIEW_MAX_TOKENS: u32 = 4096;

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),

    #[error("the orchestrator's {what} was not usable: {detail}")]
    BadReply { what: &'static str, detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatus {
    Done { output: String },
    Failed { error: String },
    Skipped { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutcome {
    pub task: Task,
    /// Who served the task. `None` when it never reached a provider.
    pub assignment: Option<RoleAssignment>,
    pub status: TaskStatus,
}

/// Compact summary of a planned task for live UI progress tracking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSummary {
    pub id: String,
    pub role: Role,
    pub instruction: String,
}

/// Progress notifications, so a UI can show what is happening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Planning,
    Planned {
        tasks: usize,
    },
    PlanReady {
        tasks: Vec<TaskSummary>,
    },
    TaskStarted {
        id: String,
        role: Role,
    },
    TaskFinished {
        id: String,
        success: bool,
    },
    /// A role's provider had trouble of its own, so another served the task.
    FailedOver {
        id: String,
        role: Role,
        from: ProviderId,
        to: ProviderId,
        reason: String,
    },
    Validating,
    Revising {
        tasks: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub plan: Plan,
    /// In plan order.
    pub outcomes: Vec<TaskOutcome>,
    /// `None` when Opus answered directly and there was nothing to review.
    pub verdict: Option<Verdict>,
    /// The reply for the user.
    pub answer: String,
    /// How many times work was sent back.
    pub revisions: u32,
}

impl Report {
    pub fn approved(&self) -> bool {
        self.verdict.as_ref().is_none_or(|verdict| verdict.approved)
    }
}

pub struct Orchestrator {
    runtime: RuntimeManager,
    events: Option<UnboundedSender<Event>>,
    /// Enabled mods: standing instructions added to the prompts.
    mods: Vec<Mod>,
}

impl Orchestrator {
    pub fn new(runtime: RuntimeManager) -> Self {
        Self {
            runtime,
            events: None,
            mods: Vec::new(),
        }
    }

    /// Adds standing instructions to the planner, the reviewer and the
    /// subagents whose role each one applies to.
    pub fn with_mods(mut self, mods: Vec<Mod>) -> Self {
        self.mods = mods;
        self
    }

    pub fn with_events(mut self, events: UnboundedSender<Event>) -> Self {
        self.events = Some(events);
        self
    }

    /// How many characters of each result to forward to `who`: what its
    /// context window can hold after `fixed_chars` of prompt, shared among
    /// `parts` results, and never more than [`prompts::MAX_FORWARDED`].
    async fn forward_limit(&self, who: &RoleAssignment, fixed_chars: usize, parts: usize) -> usize {
        let config = self.runtime.config().await;
        let window = context::window(who.provider, &who.model, &config.context);
        context::part_chars(
            &window,
            &config.context,
            fixed_chars,
            parts,
            prompts::MAX_FORWARDED,
        )
    }

    fn emit(&self, event: Event) {
        if let Some(events) = &self.events {
            // A closed receiver just means nobody is watching.
            let _ = events.send(event);
        }
    }

    #[allow(dead_code)]
    pub async fn run(
        &self,
        goal: &str,
        workspace: Option<PathBuf>,
    ) -> Result<Report, OrchestratorError> {
        self.run_mode(goal, workspace, InteractionMode::Execute, true)
            .await
    }

    /// Runs `goal` respecting the resolved [`InteractionMode`] and whether
    /// workspace writes are authorized by the active permission policy.
    pub async fn run_mode(
        &self,
        goal: &str,
        workspace: Option<PathBuf>,
        mode: InteractionMode,
        allow_workspace_write: bool,
    ) -> Result<Report, OrchestratorError> {
        let all_mods: Vec<&Mod> = self.mods.iter().collect();
        match mode {
            InteractionMode::Chat => {
                return self.run_direct(goal, prompts::CHAT_SYSTEM, &all_mods).await;
            }
            InteractionMode::Research => {
                return self
                    .run_direct(goal, prompts::RESEARCH_SYSTEM, &all_mods)
                    .await;
            }
            InteractionMode::Plan => {
                return self
                    .run_direct(goal, prompts::PLAN_ONLY_SYSTEM, &all_mods)
                    .await;
            }
            InteractionMode::Execute | InteractionMode::Auto => {}
        }

        let effective_workspace = if allow_workspace_write {
            workspace
        } else {
            None
        };

        self.emit(Event::Planning);
        let role_workspace = self.runtime.role_workspace_access().await;
        let planner = prompts::planner(&role_workspace, effective_workspace.is_some(), &all_mods);
        let reviewer = prompts::with_standing(prompts::REVIEWER, &all_mods);
        let plan: Plan = self
            .ask_json(
                "plan",
                &planner,
                prompts::plan_request(goal),
                PLAN_MAX_TOKENS,
                Plan::validate,
            )
            .await?;
        self.emit(Event::Planned {
            tasks: plan.tasks.len(),
        });

        if plan.tasks.is_empty() {
            let answer = plan.direct_answer.clone().unwrap_or_default();
            return Ok(Report {
                plan,
                outcomes: Vec::new(),
                verdict: None,
                answer,
                revisions: 0,
            });
        }

        let summaries = plan
            .tasks
            .iter()
            .map(|task| {
                let first_line = task.instruction.lines().next().unwrap_or("").trim();
                let short: String = first_line.chars().take(120).collect();
                TaskSummary {
                    id: task.id.clone(),
                    role: task.role,
                    instruction: short,
                }
            })
            .collect();
        self.emit(Event::PlanReady { tasks: summaries });

        let everything: BTreeSet<String> = plan.tasks.iter().map(|t| t.id.clone()).collect();
        let mut finished = self
            .execute(
                &plan,
                BTreeMap::new(),
                everything,
                &BTreeMap::new(),
                effective_workspace.as_ref(),
            )
            .await;

        let mut revisions = 0;
        let verdict = loop {
            self.emit(Event::Validating);
            let review_limit = {
                let fixed = goal.len()
                    + plan.summary.len()
                    + plan
                        .tasks
                        .iter()
                        .map(|t| t.instruction.len())
                        .sum::<usize>();
                self.forward_limit(&self.runtime.orchestrator().await, fixed, plan.tasks.len())
                    .await
            };
            let verdict: Verdict = self
                .ask_json(
                    "review",
                    &reviewer,
                    prompts::review_request(goal, &plan, &finished, review_limit),
                    REVIEW_MAX_TOKENS,
                    |_| Ok(()),
                )
                .await?;
            if verdict.approved || revisions >= MAX_REVISIONS {
                break verdict;
            }

            let redo = plan.with_dependents(&verdict.redo);
            if redo.is_empty() {
                // Not approved, but nothing nameable to redo.
                break verdict;
            }
            revisions += 1;
            self.emit(Event::Revising { tasks: redo.len() });

            let assignments = self.runtime.assignments().await;
            let mut rework: BTreeMap<String, String> = BTreeMap::new();
            for id in &redo {
                let previous = match finished.get(id).map(|outcome| &outcome.status) {
                    Some(TaskStatus::Done { output }) => Some(output.as_str()),
                    _ => None,
                };
                let limit = match plan.tasks.iter().find(|task| &task.id == id) {
                    Some(task) => {
                        self.forward_limit(&assignments[&task.role], task.instruction.len(), 2)
                            .await
                    }
                    None => prompts::MAX_FORWARDED,
                };
                rework.insert(id.clone(), prompts::rework_note(&verdict, previous, limit));
            }
            finished = self
                .execute(&plan, finished, redo, &rework, effective_workspace.as_ref())
                .await;
        };

        let outcomes: Vec<TaskOutcome> = plan
            .tasks
            .iter()
            .filter_map(|task| finished.remove(&task.id))
            .collect();
        let answer = final_answer(&verdict, &outcomes);
        Ok(Report {
            plan,
            outcomes,
            verdict: Some(verdict),
            answer,
            revisions,
        })
    }

    async fn run_direct(
        &self,
        goal: &str,
        base_system: &str,
        mods: &[&Mod],
    ) -> Result<Report, OrchestratorError> {
        let system = prompts::with_standing(base_system, mods);
        let request = CompletionRequest::new("", goal)
            .with_system(system)
            .with_max_tokens(PLAN_MAX_TOKENS);
        let completion = self.runtime.run_orchestrator(request).await?;
        let answer = completion.text.trim().to_owned();
        Ok(Report {
            plan: Plan {
                summary: String::new(),
                direct_answer: Some(answer.clone()),
                tasks: Vec::new(),
            },
            outcomes: Vec::new(),
            verdict: None,
            answer,
            revisions: 0,
        })
    }

    /// Asks Opus for a JSON object of type `T`. A reply that does not parse or
    /// fails `check` is sent back once with the problem spelled out.
    async fn ask_json<T: DeserializeOwned>(
        &self,
        what: &'static str,
        system: &str,
        user: String,
        max_tokens: u32,
        check: impl Fn(&T) -> Result<(), String>,
    ) -> Result<T, OrchestratorError> {
        let mut messages = vec![Message::user(user)];
        let mut problem = String::new();
        for attempt in 0..=MAX_REPAIRS {
            let request = CompletionRequest::chat("", messages.clone())
                .with_system(system)
                .with_max_tokens(max_tokens);
            let completion = self.runtime.run_orchestrator(request).await?;

            match plan::parse_json::<T>(&completion.text).and_then(|value| {
                check(&value)?;
                Ok(value)
            }) {
                Ok(value) => return Ok(value),
                Err(error) => {
                    if attempt < MAX_REPAIRS {
                        messages.push(Message::assistant(completion.text));
                        messages.push(Message::user(prompts::repair_request(&error)));
                    }
                    problem = error;
                }
            }
        }
        Err(OrchestratorError::BadReply {
            what,
            detail: problem,
        })
    }

    /// Runs the `pending` tasks as soon as their dependencies are done and
    /// returns the outcomes of every task. `finished` carries the results of
    /// tasks that are not being redone.
    async fn execute(
        &self,
        plan: &Plan,
        mut finished: BTreeMap<String, TaskOutcome>,
        mut pending: BTreeSet<String>,
        rework: &BTreeMap<String, String>,
        workspace: Option<&PathBuf>,
    ) -> BTreeMap<String, TaskOutcome> {
        let mut started = BTreeSet::new();
        let mut running = JoinSet::new();

        loop {
            let ready: Vec<&Task> = plan
                .tasks
                .iter()
                .filter(|task| pending.contains(&task.id) && !started.contains(&task.id))
                .filter(|task| {
                    task.depends_on
                        .iter()
                        .all(|dep| finished.contains_key(dep) && !pending.contains(dep))
                })
                .collect();
            let had_ready = !ready.is_empty();

            for task in ready {
                started.insert(task.id.clone());

                let blocked_by = task
                    .depends_on
                    .iter()
                    .find(|dep| !matches!(finished[dep.as_str()].status, TaskStatus::Done { .. }));
                if let Some(dependency) = blocked_by {
                    pending.remove(&task.id);
                    finished.insert(
                        task.id.clone(),
                        TaskOutcome {
                            task: task.clone(),
                            assignment: None,
                            status: TaskStatus::Skipped {
                                reason: format!("dependency `{dependency}` did not finish"),
                            },
                        },
                    );
                    self.emit(Event::TaskFinished {
                        id: task.id.clone(),
                        success: false,
                    });
                    continue;
                }

                let upstream: Vec<(String, String)> = task
                    .depends_on
                    .iter()
                    .filter_map(|dep| match &finished[dep.as_str()].status {
                        TaskStatus::Done { output } => Some((dep.clone(), output.clone())),
                        _ => None,
                    })
                    .collect();
                self.emit(Event::TaskStarted {
                    id: task.id.clone(),
                    role: task.role,
                });
                let for_role: Vec<&Mod> = self
                    .mods
                    .iter()
                    .filter(|item| item.applies_to(task.role))
                    .collect();
                let rework_note = rework.get(&task.id).cloned();
                let limit = {
                    let who = self.runtime.assignments().await[&task.role].clone();
                    let fixed =
                        task.instruction.len() + rework_note.as_ref().map_or(0, String::len);
                    self.forward_limit(&who, fixed, upstream.len()).await
                };
                running.spawn(run_task(
                    self.runtime.clone(),
                    task.clone(),
                    prompts::worker_system(task.role, &for_role),
                    upstream,
                    rework_note,
                    workspace.cloned(),
                    limit,
                ));
            }

            if running.is_empty() {
                if had_ready {
                    // Everything that was ready got skipped; skipping may
                    // have unblocked more tasks, so look again.
                    continue;
                }
                break;
            }
            let (outcome, failed_over) = running
                .join_next()
                .await
                .expect("the set is not empty")
                .expect("a task panicked");
            for attempt in failed_over {
                if let Some(served_by) = &outcome.assignment {
                    self.emit(Event::FailedOver {
                        id: outcome.task.id.clone(),
                        role: outcome.task.role,
                        from: attempt.assignment.provider,
                        to: served_by.provider,
                        reason: attempt.reason,
                    });
                }
            }
            self.emit(Event::TaskFinished {
                id: outcome.task.id.clone(),
                success: matches!(outcome.status, TaskStatus::Done { .. }),
            });
            pending.remove(&outcome.task.id);
            finished.insert(outcome.task.id.clone(), outcome);
        }
        finished
    }
}

async fn run_task(
    runtime: RuntimeManager,
    task: Task,
    system: String,
    upstream: Vec<(String, String)>,
    rework: Option<String>,
    workspace: Option<PathBuf>,
    limit: usize,
) -> (TaskOutcome, Vec<FailedAttempt>) {
    let request = CompletionRequest::new(
        "",
        prompts::task_prompt(&task, &upstream, rework.as_deref(), limit),
    )
    .with_system(system)
    .with_workspace(workspace);

    match runtime.run_role(task.role, request).await {
        Ok(output) => (
            TaskOutcome {
                task,
                assignment: Some(output.assignment),
                status: TaskStatus::Done {
                    output: output.completion.text,
                },
            },
            output.failed_over,
        ),
        Err(error) => (
            TaskOutcome {
                task,
                assignment: None,
                status: TaskStatus::Failed {
                    error: error.to_string(),
                },
            },
            Vec::new(),
        ),
    }
}

/// Opus's synthesis when it wrote one, otherwise the raw results.
fn final_answer(verdict: &Verdict, outcomes: &[TaskOutcome]) -> String {
    if !verdict.answer.trim().is_empty() {
        return verdict.answer.trim().to_owned();
    }
    outcomes
        .iter()
        .filter_map(|outcome| match &outcome.status {
            TaskStatus::Done { output } => Some(format!("## {}\n{output}", outcome.task.id)),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests;
