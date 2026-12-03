//! The shell's state and what happens when something occurs.
//!
//! [`App::update`] takes a [`Msg`] (a key, a progress event, a finished task)
//! and returns [`Effect`]s: the things that need I/O. It never touches the
//! disk, the network or the terminal itself, so the whole shell can be driven
//! by tests.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::style::Style;
use ratatui_textarea::TextArea;

use super::changes::{ChangeEntry, ChangesAction, ChangesViewer};
use super::conversation::Conversation;
use super::editor::{self, ConfigEditor};
use super::login::{self, LoginWizard, Submission};
use super::palette::{CommandPalette, PaletteAction};
use super::picker::{self, ModelPicker, Target};
use super::slash::{
    self, AttachTarget, AttachmentsAction, Command, CommandInfo, ConfigAction, DetectAction,
    ModsAction, PermissionsAction, ProfileAction, SkillsAction, ThemeAction,
};
use super::theme::{self, Theme};
use super::views;
use crate::commands::describe;
use crate::config::store::UiUpdate;
use crate::config::{Config, ProviderId, Role};
use crate::media::AttachmentSummary;
use crate::orchestrator::{self, Report};
use crate::policy::intent::IntentOutcome;
use crate::policy::{
    ActionCategory, InteractionMode, PermissionMode, PolicyDecision, PolicyEngine,
};
use crate::runtime::ProviderUsage;
use crate::runtime::context::{self, Window};

/// Lines moved by PageUp / PageDown.
const PAGE: usize = 10;

#[derive(Debug, Clone)]
pub struct ShellContext {
    pub global_path: PathBuf,
    pub cwd: PathBuf,
    pub project_path: Option<PathBuf>,
    pub version: &'static str,
}

/// What the runtime knows right now, copied so the screen can show it
/// without waiting on a lock.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub config: Config,
    pub unavailable: BTreeMap<ProviderId, String>,
    pub usage: BTreeMap<ProviderId, ProviderUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User,
    Assistant,
    System,
    Error,
    /// Live progress of a run. Quieter than the rest.
    Progress,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub text: String,
}

impl Entry {
    fn new(kind: Kind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self::new(Kind::User, text)
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::new(Kind::Assistant, text)
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self::new(Kind::System, text)
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self::new(Kind::Error, text)
    }

    pub fn progress(text: impl Into<String>) -> Self {
        Self::new(Kind::Progress, text)
    }
}

pub enum Mode {
    Chat,
    Login(Box<LoginWizard>),
    ModelPicker(Box<ModelPicker>),
    Editor(Box<ConfigEditor>),
    Palette(Box<CommandPalette>),
    Confirm(Box<ConfirmModal>),
    Changes(Box<ChangesViewer>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveTaskState {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTask {
    pub id: String,
    pub role: Role,
    pub instruction: String,
    pub state: LiveTaskState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmModal {
    pub label: String,
    pub prompt: String,
    pub mode: InteractionMode,
    pub reason: String,
    pub allow_selected: bool,
}

pub struct Busy {
    pub label: String,
    pub since: Instant,
}

/// Everything that can happen to the shell.
#[derive(Debug)]
pub enum Msg {
    Term(Event),
    Tick,
    Progress(orchestrator::Event),
    Snapshot(Box<Snapshot>),
    RunFinished(Result<Box<Report>, String>),
    Compacted(Result<String, String>),
    EditorLoaded(Result<String, String>),
    /// `Ok(warning)`: written; the warning says what went wrong applying it.
    ConfigSaved(Result<Option<String>, String>),
    /// A skill was read and is ready to be sent as a goal.
    SkillReady {
        label: String,
        prompt: String,
    },
    /// Intent classification finished for an `Auto` prompt.
    Classified {
        label: String,
        prompt: String,
        outcome: IntentOutcome,
    },
    AttachmentsUpdated(Vec<AttachmentSummary>),
    GitChangesLoaded(Result<Vec<ChangeEntry>, String>),
    GitDiffLoaded {
        path: String,
        result: Result<Vec<String>, String>,
    },
    Info(String),
    Failure(String),
}

/// Work for the outside world, decided by the app and done by the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    ClassifyAndRun {
        label: String,
        prompt: String,
        raw_input: String,
    },
    RunGoal {
        prompt: String,
        mode: InteractionMode,
        allow_workspace_write: bool,
    },
    CancelTask,
    Swap {
        role: Role,
        provider: ProviderId,
        model: String,
    },
    SetOrchestrator {
        provider: Option<ProviderId>,
        model: String,
    },
    SaveLogin(Submission),
    OpenEditor,
    SaveConfig(String),
    Compact {
        history: String,
    },
    ListSkills,
    /// The runner reads the skill and answers with `Msg::SkillReady`.
    RunSkill {
        name: String,
        args: String,
    },
    ListMods,
    ToggleMod(String),
    Detect(DetectMode),
    Attach(AttachTarget),
    Attachments(AttachmentsAction),
    MediaSetup,
    SetUi(UiUpdate),
    ApplyProfile(String),
    SaveProfile(String),
    DeleteProfile(String),
    LoadGitChanges,
    LoadGitDiff {
        path: String,
        untracked: bool,
    },
}

/// How much of the findings `Effect::Detect` reports, and whether it acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectMode {
    /// One line, shown on start when nothing can orchestrate yet.
    Hint,
    Show,
    Apply,
}

pub struct App {
    pub ctx: ShellContext,
    pub config: Config,
    pub unavailable: BTreeMap<ProviderId, String>,
    pub usage: BTreeMap<ProviderId, ProviderUsage>,
    pub mode: Mode,
    pub interaction_mode: InteractionMode,
    pub permission_mode: PermissionMode,
    pub attachments: Vec<AttachmentSummary>,
    pub transcript: Vec<Entry>,
    pub input: TextArea<'static>,
    /// Lines the transcript is scrolled up from the bottom.
    pub scroll: usize,
    pub busy: Option<Busy>,
    pub spinner: usize,
    pub conversation: Conversation,
    pub should_quit: bool,
    /// Which row of the command popup is highlighted.
    pub completion: usize,
    history: Vec<String>,
    history_pos: Option<usize>,
    history_draft: String,
    quit_armed: bool,
    /// The goal being worked on, saved to the conversation when it finishes.
    pending_goal: Option<String>,
    pub live_tasks: Vec<LiveTask>,
    pub phase_label: Option<String>,
}

impl App {
    pub fn new(ctx: ShellContext, snapshot: Snapshot) -> Self {
        let transcript = views::banner(&snapshot, ctx.version);
        let interaction_mode = snapshot.config.interaction.default_mode;
        let permission_mode = snapshot.config.permissions.default_mode;
        Self {
            ctx,
            config: snapshot.config,
            unavailable: snapshot.unavailable,
            usage: snapshot.usage,
            mode: Mode::Chat,
            interaction_mode,
            permission_mode,
            attachments: Vec::new(),
            transcript,
            input: new_input(),
            scroll: 0,
            busy: None,
            spinner: 0,
            conversation: Conversation::default(),
            should_quit: false,
            completion: 0,
            history: Vec::new(),
            history_pos: None,
            history_draft: String::new(),
            quit_armed: false,
            pending_goal: None,
            live_tasks: Vec::new(),
            phase_label: None,
        }
    }

    /// Starts with the config editor open on a file that would not load.
    pub fn recovering(ctx: ShellContext, snapshot: Snapshot, text: &str, problem: String) -> Self {
        let mut app = Self::new(ctx, snapshot);
        app.transcript.push(Entry::error(
            "Your config could not be loaded, so the editor is open. Fix it and press Ctrl+S.",
        ));
        let dim = Theme::resolve(&app.config.ui.theme).dim;
        app.mode = Mode::Editor(Box::new(ConfigEditor::open(
            app.ctx.global_path.clone(),
            text,
            Some(problem),
            dim,
        )));
        app
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Commands matching what is typed, while the input is a lone slash word.
    pub fn completions(&self) -> Vec<&'static CommandInfo> {
        // While walking through history the arrows belong to the history.
        if !matches!(self.mode, Mode::Chat) || self.history_pos.is_some() {
            return Vec::new();
        }
        match self.input.lines() {
            [line] => slash::completions(line),
            _ => Vec::new(),
        }
    }

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Term(event) => self.on_term(event),
            Msg::Tick => {
                self.spinner = self.spinner.wrapping_add(1);
                Vec::new()
            }
            Msg::Progress(event) => {
                self.on_progress(&event);
                if !matches!(event, orchestrator::Event::PlanReady { .. }) {
                    let line = describe(&event, &self.config.orchestrator.model);
                    if let Some(busy) = &mut self.busy {
                        busy.label.clone_from(&line);
                    }
                    self.push(Entry::progress(line));
                }
                Vec::new()
            }
            Msg::Snapshot(snapshot) => {
                self.config = snapshot.config;
                self.unavailable = snapshot.unavailable;
                self.usage = snapshot.usage;
                Vec::new()
            }
            Msg::RunFinished(result) => self.on_run_finished(result),
            Msg::Compacted(result) => self.on_compacted(result),
            Msg::EditorLoaded(result) => {
                match result {
                    Ok(text) => {
                        let dim = Theme::resolve(&self.config.ui.theme).dim;
                        self.mode = Mode::Editor(Box::new(ConfigEditor::open(
                            self.ctx.global_path.clone(),
                            &text,
                            None,
                            dim,
                        )));
                    }
                    Err(error) => self.push(Entry::error(error)),
                }
                Vec::new()
            }
            Msg::ConfigSaved(result) => {
                match result {
                    Ok(warning) => {
                        self.mode = Mode::Chat;
                        self.push(Entry::system(format!(
                            "Saved {} and applied it.",
                            self.ctx.global_path.display()
                        )));
                        if let Some(warning) = warning {
                            self.push(Entry::error(warning));
                        }
                    }
                    Err(error) => match &mut self.mode {
                        Mode::Editor(editor) => editor.save_failed(error),
                        _ => self.push(Entry::error(error)),
                    },
                }
                Vec::new()
            }
            Msg::SkillReady { label, prompt } => self.start_run(label, &prompt),
            Msg::Classified {
                label,
                prompt,
                outcome,
            } => self.on_classified(label, prompt, outcome),
            Msg::AttachmentsUpdated(list) => {
                self.attachments = list;
                Vec::new()
            }
            Msg::GitChangesLoaded(result) => {
                if let Mode::Changes(viewer) = &mut self.mode
                    && let Some((path, untracked)) = viewer.set_entries(result)
                {
                    return vec![Effect::LoadGitDiff { path, untracked }];
                }
                Vec::new()
            }
            Msg::GitDiffLoaded { path, result } => {
                if let Mode::Changes(viewer) = &mut self.mode {
                    viewer.set_diff(path, result);
                }
                Vec::new()
            }
            Msg::Info(text) => {
                self.push(Entry::system(text));
                Vec::new()
            }
            Msg::Failure(text) => {
                self.push(Entry::error(text));
                Vec::new()
            }
        }
    }

    fn push(&mut self, entry: Entry) {
        self.transcript.push(entry);
    }

    // --- terminal input -------------------------------------------------

    fn on_term(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            Event::Paste(text) => {
                self.on_paste(&text);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn on_paste(&mut self, text: &str) {
        match &mut self.mode {
            Mode::Chat => {
                self.input.insert_str(text.replace('\r', ""));
                self.after_edit();
            }
            Mode::Login(wizard) => wizard.paste(text),
            Mode::ModelPicker(picker) => picker.paste(text),
            Mode::Editor(editor) => editor.paste(text),
            Mode::Palette(_) | Mode::Confirm(_) | Mode::Changes(_) => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match &mut self.mode {
            Mode::Chat => self.chat_key(key),
            Mode::Login(wizard) => {
                let ctrl_c = is_ctrl(&key, 'c');
                let outcome = if ctrl_c {
                    login::Outcome::Cancel
                } else {
                    wizard.handle_key(key)
                };
                self.after_login(outcome)
            }
            Mode::ModelPicker(picker) => {
                let outcome = if is_ctrl(&key, 'c') {
                    picker::Outcome::Cancel
                } else {
                    picker.handle_key(key)
                };
                self.after_picker(outcome)
            }
            Mode::Editor(editor) => match editor.handle_key(key) {
                editor::Outcome::Continue => Vec::new(),
                editor::Outcome::Save(text) => vec![Effect::SaveConfig(text)],
                editor::Outcome::Close => {
                    self.mode = Mode::Chat;
                    Vec::new()
                }
            },
            Mode::Palette(palette) => match palette.handle_key(key) {
                PaletteAction::Continue => Vec::new(),
                PaletteAction::Close => {
                    self.mode = Mode::Chat;
                    Vec::new()
                }
                PaletteAction::Run(cmd) => {
                    self.mode = Mode::Chat;
                    self.submit_line(cmd)
                }
            },
            Mode::Confirm(_) => self.confirm_key(key),
            Mode::Changes(viewer) => match viewer.handle_key(key) {
                ChangesAction::Continue => Vec::new(),
                ChangesAction::Close => {
                    self.mode = Mode::Chat;
                    Vec::new()
                }
                ChangesAction::Refresh => vec![Effect::LoadGitChanges],
                ChangesAction::LoadDiff { path, untracked } => {
                    vec![Effect::LoadGitDiff { path, untracked }]
                }
            },
        }
    }

    fn confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Mode::Confirm(modal) = &mut self.mode else {
            return Vec::new();
        };
        if is_ctrl(&key, 'c') || key.code == KeyCode::Esc {
            self.mode = Mode::Chat;
            self.push(Entry::system("Action cancelled."));
            return Vec::new();
        }
        match key.code {
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Tab
            | KeyCode::BackTab => {
                modal.allow_selected = !modal.allow_selected;
                Vec::new()
            }
            KeyCode::Char('y' | 'Y') => {
                modal.allow_selected = true;
                Vec::new()
            }
            KeyCode::Char('n' | 'N') => {
                modal.allow_selected = false;
                Vec::new()
            }
            KeyCode::Enter => {
                let Mode::Confirm(modal) = std::mem::replace(&mut self.mode, Mode::Chat) else {
                    return Vec::new();
                };
                if modal.allow_selected {
                    self.pending_goal = Some(modal.label);
                    self.busy = Some(Busy {
                        label: "Starting...".to_owned(),
                        since: Instant::now(),
                    });
                    vec![Effect::RunGoal {
                        prompt: modal.prompt,
                        mode: modal.mode,
                        allow_workspace_write: true,
                    }]
                } else {
                    self.push(Entry::system("Action cancelled."));
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    fn after_picker(&mut self, outcome: picker::Outcome) -> Vec<Effect> {
        match outcome {
            picker::Outcome::Continue => Vec::new(),
            picker::Outcome::Cancel => {
                self.mode = Mode::Chat;
                self.push(Entry::system("Nothing changed."));
                Vec::new()
            }
            picker::Outcome::Submit(choice) => {
                self.mode = Mode::Chat;
                let current = match choice.target {
                    Target::Orchestrator => (
                        self.config.orchestrator.provider,
                        self.config.orchestrator.model.clone(),
                    ),
                    Target::Role(role) => self
                        .config
                        .roles
                        .get(&role)
                        .map(|a| (a.provider, a.model.clone()))
                        .unwrap_or((choice.provider, String::new())),
                };
                if current == (choice.provider, choice.model.clone()) {
                    self.push(Entry::system(format!(
                        "{} already uses {}/{}; nothing changed.",
                        choice.target.label(),
                        choice.provider,
                        choice.model
                    )));
                    return Vec::new();
                }
                match choice.target {
                    Target::Orchestrator => vec![Effect::SetOrchestrator {
                        provider: Some(choice.provider),
                        model: choice.model,
                    }],
                    Target::Role(role) => vec![Effect::Swap {
                        role,
                        provider: choice.provider,
                        model: choice.model,
                    }],
                }
            }
        }
    }

    fn after_login(&mut self, outcome: login::Outcome) -> Vec<Effect> {
        match outcome {
            login::Outcome::Continue => Vec::new(),
            login::Outcome::Cancel => {
                self.mode = Mode::Chat;
                self.push(Entry::system("Login cancelled."));
                Vec::new()
            }
            login::Outcome::Submit(submission) => {
                self.mode = Mode::Chat;
                vec![Effect::SaveLogin(submission)]
            }
        }
    }

    fn chat_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if is_ctrl(&key, 'c') {
            return self.ctrl_c();
        }
        if is_ctrl(&key, 'd') && self.input_text().is_empty() {
            self.should_quit = true;
            return Vec::new();
        }
        self.quit_armed = false;

        // Terminals that do not send Alt+Enter still have this one.
        if is_ctrl(&key, 'j') {
            self.input.insert_newline();
            self.after_edit();
            return Vec::new();
        }
        if is_ctrl(&key, 'p') {
            self.mode = Mode::Palette(Box::new(CommandPalette::new(&self.config)));
            return Vec::new();
        }
        if key.modifiers.contains(KeyModifiers::ALT) && matches!(key.code, KeyCode::Char('g' | 'G'))
        {
            self.mode = Mode::Changes(Box::new(ChangesViewer::loading()));
            return vec![Effect::LoadGitChanges];
        }

        let popup = self.completions();
        let wants_newline = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT);
        let single_line = self.input.lines().len() == 1;

        match key.code {
            KeyCode::Enter if wants_newline => {
                self.input.insert_newline();
                self.after_edit();
            }
            KeyCode::Enter => {
                let selected = popup.get(self.completion.min(popup.len().saturating_sub(1)));
                if let Some(command) = selected
                    && self.input_text().trim() != format!("/{}", command.name)
                {
                    self.complete(command);
                    return Vec::new();
                }
                return self.submit();
            }
            KeyCode::Tab if !popup.is_empty() => {
                let index = self.completion.min(popup.len() - 1);
                self.complete(popup[index]);
            }
            KeyCode::Up if !popup.is_empty() => {
                self.completion = self.completion.saturating_sub(1);
            }
            KeyCode::Down if !popup.is_empty() => {
                self.completion = (self.completion + 1).min(popup.len() - 1);
            }
            KeyCode::Up if single_line && self.input.cursor().0 == 0 => self.history_back(),
            KeyCode::Down if single_line && self.history_pos.is_some() => self.history_forward(),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_add(PAGE),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(PAGE),
            KeyCode::Esc => self.scroll = 0,
            _ => {
                self.input.input(key);
                self.after_edit();
            }
        }
        Vec::new()
    }

    fn ctrl_c(&mut self) -> Vec<Effect> {
        if self.busy.is_some() {
            self.busy = None;
            self.pending_goal = None;
            self.push(Entry::system(
                "Cancelled. Calls already made still count toward /cost.",
            ));
            return vec![Effect::CancelTask];
        }
        if !self.input_text().is_empty() {
            self.set_input("");
            self.quit_armed = false;
        } else if self.quit_armed {
            self.should_quit = true;
        } else {
            self.quit_armed = true;
            self.push(Entry::system("Press Ctrl+C again to quit (or Ctrl+D)."));
        }
        Vec::new()
    }

    // --- the input box --------------------------------------------------

    fn input_text(&self) -> String {
        self.input.lines().join("\n")
    }

    fn set_input(&mut self, text: &str) {
        self.input = new_input();
        self.input.insert_str(text);
        self.after_edit();
    }

    fn after_edit(&mut self) {
        self.completion = 0;
        self.history_pos = None;
    }

    fn complete(&mut self, command: &CommandInfo) {
        let takes_arguments = command.usage.len() > command.name.len() + 1;
        let text = if takes_arguments {
            format!("/{} ", command.name)
        } else {
            format!("/{}", command.name)
        };
        self.set_input(&text);
    }

    fn history_back(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let position = match self.history_pos {
            None => {
                self.history_draft = self.input_text();
                self.history.len() - 1
            }
            Some(position) => position.saturating_sub(1),
        };
        self.show_history(position);
    }

    fn history_forward(&mut self) {
        match self.history_pos {
            Some(position) if position + 1 < self.history.len() => self.show_history(position + 1),
            Some(_) => {
                let draft = std::mem::take(&mut self.history_draft);
                self.set_input(&draft);
            }
            None => {}
        }
    }

    fn show_history(&mut self, position: usize) {
        let text = self.history[position].clone();
        self.set_input(&text);
        self.history_pos = Some(position);
    }

    fn remember(&mut self, line: &str) {
        if self.history.last().map(String::as_str) != Some(line) {
            self.history.push(line.to_owned());
        }
    }

    // --- sending ----------------------------------------------------------

    fn submit(&mut self) -> Vec<Effect> {
        let line = self.input_text().trim().to_owned();
        if line.is_empty() {
            return Vec::new();
        }
        self.remember(&line);
        self.set_input("");
        self.scroll = 0;
        self.submit_line(line)
    }

    fn submit_line(&mut self, line: String) -> Vec<Effect> {
        self.push(Entry::user(line.clone()));

        if line.starts_with('/') {
            match slash::parse(&line) {
                Ok(command) => self.run_command(command),
                Err(error) => {
                    self.push(Entry::error(error.to_string()));
                    Vec::new()
                }
            }
        } else {
            self.start_goal(line)
        }
    }

    /// The context window of whoever plans and reviews right now.
    pub fn orchestrator_window(&self) -> Window {
        context::window(
            self.config.orchestrator.provider,
            &self.config.orchestrator.model,
            &self.config.context,
        )
    }

    /// Characters of earlier conversation the goal `goal` may carry: what the
    /// orchestrator's window allows, never more than the configured ceiling.
    pub fn history_budget_chars(&self, goal: &str) -> usize {
        let goal_tokens =
            u64::try_from(super::text::approx_tokens(goal.chars().count())).unwrap_or(u64::MAX);
        let tokens = context::history_tokens(
            &self.orchestrator_window(),
            &self.config.context,
            goal_tokens,
        );
        usize::try_from(tokens)
            .unwrap_or(usize::MAX)
            .saturating_mul(4)
    }

    /// Tokens of history that would go with the next goal.
    pub fn context_tokens(&self) -> usize {
        self.conversation
            .context_tokens(self.history_budget_chars(""))
    }

    /// True when nothing can orchestrate yet, so the shell should look for
    /// tools that could.
    pub fn needs_setup(&self) -> bool {
        self.orchestrator_problem().is_some()
    }

    /// The reason the orchestrator cannot be used, if it cannot.
    fn orchestrator_problem(&self) -> Option<String> {
        let provider = self.config.orchestrator.provider;
        self.unavailable
            .get(&provider)
            .map(|reason| views::orchestrator_problem(provider, reason))
    }

    fn start_goal(&mut self, goal: String) -> Vec<Effect> {
        let text = goal.clone();
        self.start_run(goal, &text)
    }

    /// Sends `text` to the orchestrator. `label` is what the conversation
    /// remembers about it (the goal as typed, or the skill command).
    fn start_run(&mut self, label: String, text: &str) -> Vec<Effect> {
        if self.busy.is_some() {
            self.push(Entry::system(
                "Still working on the last goal. Ctrl+C cancels it.",
            ));
            return Vec::new();
        }
        if let Some(problem) = self.orchestrator_problem() {
            self.push(Entry::error(problem));
            return Vec::new();
        }
        let prompt = self
            .conversation
            .compose(text, self.history_budget_chars(text));
        if self.interaction_mode == InteractionMode::Auto {
            self.pending_goal = Some(label.clone());
            self.busy = Some(Busy {
                label: "Classifying intent...".to_owned(),
                since: Instant::now(),
            });
            return vec![Effect::ClassifyAndRun {
                label,
                prompt,
                raw_input: text.to_owned(),
            }];
        }
        self.dispatch_mode(label, prompt, self.interaction_mode, false)
    }

    fn on_classified(
        &mut self,
        label: String,
        prompt: String,
        outcome: IntentOutcome,
    ) -> Vec<Effect> {
        // Ignore if cancelled while classifying.
        if self.pending_goal.is_none() {
            return Vec::new();
        }
        match outcome {
            IntentOutcome::Ambiguous { prompt: question } => {
                self.busy = None;
                self.pending_goal = None;
                self.push(Entry::system(question));
                Vec::new()
            }
            IntentOutcome::Resolved {
                mode, high_risk, ..
            } => self.dispatch_mode(label, prompt, mode, high_risk),
        }
    }

    fn dispatch_mode(
        &mut self,
        label: String,
        prompt: String,
        resolved_mode: InteractionMode,
        high_risk: bool,
    ) -> Vec<Effect> {
        let policy = PolicyEngine::new(self.permission_mode, self.config.permissions.clone());
        if high_risk {
            match policy.evaluate(resolved_mode, ActionCategory::HighRisk) {
                PolicyDecision::Deny { reason } => {
                    self.busy = None;
                    self.pending_goal = None;
                    self.push(Entry::error(format!("Blocked: {reason}")));
                    return Vec::new();
                }
                PolicyDecision::RequireConfirmation { reason } => {
                    self.busy = None;
                    self.pending_goal = None;
                    self.push(Entry::system(format!("{reason}\nProceed? [y/N]")));
                    self.mode = Mode::Confirm(Box::new(ConfirmModal {
                        label,
                        prompt,
                        mode: resolved_mode,
                        reason,
                        allow_selected: false,
                    }));
                    return Vec::new();
                }
                PolicyDecision::Allow => {}
            }
        }

        let allow_workspace_write = if resolved_mode == InteractionMode::Execute {
            match policy.allows_workspace_write(resolved_mode) {
                PolicyDecision::Allow => true,
                PolicyDecision::RequireConfirmation { reason } => {
                    self.busy = None;
                    self.pending_goal = None;
                    self.push(Entry::system(format!(
                        "{reason}\nProceed with workspace write access? [y/N]"
                    )));
                    self.mode = Mode::Confirm(Box::new(ConfirmModal {
                        label,
                        prompt,
                        mode: resolved_mode,
                        reason,
                        allow_selected: false,
                    }));
                    return Vec::new();
                }
                PolicyDecision::Deny { reason } => {
                    self.push(Entry::system(format!(
                        "{reason} Running without workspace write access."
                    )));
                    false
                }
            }
        } else {
            false
        };

        self.pending_goal = Some(label);
        self.busy = Some(Busy {
            label: format!("Running ({resolved_mode})..."),
            since: Instant::now(),
        });
        vec![Effect::RunGoal {
            prompt,
            mode: resolved_mode,
            allow_workspace_write,
        }]
    }

    fn on_run_finished(&mut self, result: Result<Box<Report>, String>) -> Vec<Effect> {
        // A run that was cancelled may still report in; ignore it.
        let Some(goal) = self.pending_goal.take() else {
            return Vec::new();
        };
        self.busy = None;
        self.phase_label = None;
        match result {
            Ok(report) => {
                for entry in views::report_entries(&report) {
                    self.push(entry);
                }
                self.conversation.push(goal, report.answer.clone());
            }
            Err(error) => self.push(Entry::error(error)),
        }
        Vec::new()
    }

    fn on_compacted(&mut self, result: Result<String, String>) -> Vec<Effect> {
        if self.busy.take().is_none() {
            return Vec::new();
        }
        match result {
            Ok(summary) => {
                let before = self.context_tokens();
                self.conversation.compact(summary);
                let after = self.context_tokens();
                self.push(Entry::system(format!(
                    "Compacted: about {before} tokens became about {after}."
                )));
            }
            Err(error) => self.push(Entry::error(format!("Could not compact: {error}"))),
        }
        Vec::new()
    }

    // --- slash commands -------------------------------------------------

    fn run_command(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::Help => self.say(views::help()),
            Command::Login => {
                self.mode = Mode::Login(Box::new(LoginWizard::new(&self.config)));
                Vec::new()
            }
            Command::Config(action) => self.run_config(action),
            Command::Model(None) => {
                self.mode =
                    Mode::ModelPicker(Box::new(ModelPicker::new(&self.config, &self.unavailable)));
                Vec::new()
            }
            Command::ModelList => self.say(views::roles(&self.config, &self.unavailable)),
            Command::Model(Some(change)) => vec![Effect::SetOrchestrator {
                provider: change.provider,
                model: change.model,
            }],
            Command::Swap {
                role,
                provider,
                model,
            } => vec![Effect::Swap {
                role,
                provider,
                model,
            }],
            Command::Clear => {
                if self.refuse_while_busy("clear") {
                    return Vec::new();
                }
                self.conversation.clear();
                self.live_tasks.clear();
                self.phase_label = None;
                self.transcript = views::banner(
                    &Snapshot {
                        config: self.config.clone(),
                        unavailable: self.unavailable.clone(),
                        usage: self.usage.clone(),
                    },
                    self.ctx.version,
                );
                self.scroll = 0;
                Vec::new()
            }
            Command::Compact => self.start_compact(),
            Command::Context => self.say(views::context(
                &self.conversation,
                &self.usage,
                &views::Limits {
                    orchestrator: format!(
                        "{}/{}",
                        self.config.orchestrator.provider, self.config.orchestrator.model
                    ),
                    window: self.orchestrator_window(),
                    budget_chars: self.history_budget_chars(""),
                },
            )),
            Command::Cost => self.say(views::cost(&self.usage)),
            Command::Skills(SkillsAction::List) => vec![Effect::ListSkills],
            Command::Skills(SkillsAction::Run { name, args }) => {
                // Fail now, not after reading the file, if it cannot run.
                if self.busy.is_some() {
                    return self.say("Still working on the last goal. Ctrl+C cancels it.".into());
                }
                if let Some(problem) = self.orchestrator_problem() {
                    self.push(Entry::error(problem));
                    return Vec::new();
                }
                vec![Effect::RunSkill { name, args }]
            }
            Command::Mods(ModsAction::List) => vec![Effect::ListMods],
            Command::Mods(ModsAction::Toggle(name)) => vec![Effect::ToggleMod(name)],
            Command::Detect(action) => vec![Effect::Detect(match action {
                DetectAction::Show => DetectMode::Show,
                DetectAction::Apply => DetectMode::Apply,
            })],
            Command::Mcp => self.say(views::mcp(&self.config)),
            Command::Mode(None) => self.say(format!(
                "Interaction mode: `{}` (permissions: `{}`).",
                self.interaction_mode, self.permission_mode
            )),
            Command::Mode(Some(mode)) => {
                self.interaction_mode = mode;
                self.say(format!("Interaction mode set to `{mode}`."))
            }
            Command::Permissions(PermissionsAction::Status) => self.say(format!(
                "Permissions: `{}` (interaction: `{}`; workspace_write={}, command_execution={}, delete_files={}).",
                self.permission_mode,
                self.interaction_mode,
                self.config.permissions.policy.workspace_write,
                self.config.permissions.policy.command_execution,
                self.config.permissions.policy.delete_files,
            )),
            Command::Permissions(PermissionsAction::Set(perm)) => {
                self.permission_mode = perm;
                self.say(format!("Permission mode set to `{perm}`."))
            }
            Command::Permissions(PermissionsAction::Reset) => {
                self.interaction_mode = InteractionMode::Auto;
                self.permission_mode = PermissionMode::Ask;
                if matches!(self.mode, Mode::Confirm(_)) {
                    self.mode = Mode::Chat;
                }
                self.say("Reset interaction mode to `auto` and permissions to `ask`.".to_owned())
            }
            Command::Cancel => {
                if matches!(self.mode, Mode::Confirm(_)) {
                    self.mode = Mode::Chat;
                }
                if self.busy.is_some() {
                    self.busy = None;
                    self.pending_goal = None;
                    self.phase_label = None;
                    self.push(Entry::system("Cancelled active task."));
                    vec![Effect::CancelTask]
                } else {
                    self.say("Nothing running to cancel.".to_owned())
                }
            }
            Command::Attach(target) => vec![Effect::Attach(target)],
            Command::Attachments(action) => vec![Effect::Attachments(action)],
            Command::MediaSetup => vec![Effect::MediaSetup],
            Command::Theme(action) => match action {
                ThemeAction::List => self.say(theme::describe(&self.config.ui)),
                ThemeAction::SetPreset(name) => {
                    self.config.ui.theme = name.clone();
                    vec![Effect::SetUi(UiUpdate {
                        theme: Some(name),
                        ..Default::default()
                    })]
                }
                ThemeAction::SetSurface(surface) => {
                    self.config.ui.surface = surface;
                    vec![Effect::SetUi(UiUpdate {
                        surface: Some(surface),
                        ..Default::default()
                    })]
                }
                ThemeAction::SetCardStyle(card_style) => {
                    self.config.ui.card_style = card_style;
                    vec![Effect::SetUi(UiUpdate {
                        card_style: Some(card_style),
                        ..Default::default()
                    })]
                }
                ThemeAction::SetDensity(density) => {
                    self.config.ui.density = density;
                    vec![Effect::SetUi(UiUpdate {
                        density: Some(density),
                        ..Default::default()
                    })]
                }
                ThemeAction::SetShowRail(show_rail) => {
                    self.config.ui.show_rail = show_rail;
                    vec![Effect::SetUi(UiUpdate {
                        show_rail: Some(show_rail),
                        ..Default::default()
                    })]
                }
            },
            Command::Changes => {
                self.mode = Mode::Changes(Box::new(ChangesViewer::loading()));
                vec![Effect::LoadGitChanges]
            }
            Command::Palette => {
                self.mode = Mode::Palette(Box::new(CommandPalette::new(&self.config)));
                Vec::new()
            }
            Command::Profile(action) => match action {
                ProfileAction::List => self.say(describe_profiles(&self.config)),
                ProfileAction::Use(name) => vec![Effect::ApplyProfile(name)],
                ProfileAction::Save(name) => vec![Effect::SaveProfile(name)],
                ProfileAction::Delete(name) => vec![Effect::DeleteProfile(name)],
            },
            Command::Quit => {
                self.should_quit = true;
                Vec::new()
            }
        }
    }

    fn say(&mut self, text: String) -> Vec<Effect> {
        self.push(Entry::system(text));
        Vec::new()
    }

    fn run_config(&mut self, action: ConfigAction) -> Vec<Effect> {
        match action {
            ConfigAction::Summary => self.say(views::config_summary(
                &self.config,
                &self.ctx.global_path,
                self.ctx.project_path.as_deref(),
            )),
            ConfigAction::Show => self.say(views::config_show(&self.config)),
            ConfigAction::Path => self.say(self.ctx.global_path.display().to_string()),
            ConfigAction::Edit => vec![Effect::OpenEditor],
        }
    }

    fn refuse_while_busy(&mut self, what: &str) -> bool {
        if self.busy.is_some() {
            self.push(Entry::system(format!(
                "Wait for the current work to finish before /{what}, or cancel it with Ctrl+C."
            )));
            return true;
        }
        false
    }

    fn start_compact(&mut self) -> Vec<Effect> {
        if self.refuse_while_busy("compact") {
            return Vec::new();
        }
        if self.conversation.is_empty() {
            return self.say("Nothing to compact yet.".to_owned());
        }
        if let Some(problem) = self.orchestrator_problem() {
            self.push(Entry::error(problem));
            return Vec::new();
        }
        self.busy = Some(Busy {
            label: "Summarizing the conversation...".to_owned(),
            since: Instant::now(),
        });
        vec![Effect::Compact {
            history: self.conversation.full_text(),
        }]
    }

    fn on_progress(&mut self, event: &orchestrator::Event) {
        match event {
            orchestrator::Event::Planning => {
                self.live_tasks.clear();
                self.phase_label = Some("Planning...".to_owned());
            }
            orchestrator::Event::Planned { tasks } => {
                self.phase_label = Some(if *tasks == 0 {
                    "Answering directly".to_owned()
                } else {
                    format!("Running {tasks} task(s)")
                });
            }
            orchestrator::Event::PlanReady { tasks } => {
                self.live_tasks = tasks
                    .iter()
                    .map(|t| LiveTask {
                        id: t.id.clone(),
                        role: t.role,
                        instruction: t.instruction.clone(),
                        state: LiveTaskState::Pending,
                    })
                    .collect();
            }
            orchestrator::Event::TaskStarted { id, .. } => {
                if let Some(task) = self.live_tasks.iter_mut().find(|t| t.id == *id) {
                    task.state = LiveTaskState::Running;
                }
            }
            orchestrator::Event::TaskFinished { id, success } => {
                if let Some(task) = self.live_tasks.iter_mut().find(|t| t.id == *id) {
                    task.state = if *success {
                        LiveTaskState::Done
                    } else {
                        LiveTaskState::Failed
                    };
                }
            }
            orchestrator::Event::Validating => {
                self.phase_label = Some("Validating...".to_owned());
            }
            orchestrator::Event::Revising { tasks } => {
                self.phase_label = Some(format!("Revising {tasks} task(s)"));
            }
            orchestrator::Event::FailedOver { .. } => {}
        }
    }
}

fn new_input() -> TextArea<'static> {
    let mut input = TextArea::default();
    input.set_cursor_line_style(Style::default());
    input.set_placeholder_text("Describe a goal, or type / for commands");
    input
}

fn is_ctrl(key: &KeyEvent, letter: char) -> bool {
    key.code == KeyCode::Char(letter) && key.modifiers.contains(KeyModifiers::CONTROL)
}

fn describe_profiles(config: &Config) -> String {
    if config.profiles.is_empty() {
        return "No saved profiles yet.\nUse `/profile save <name>` to snapshot your current orchestrator and role models.".to_owned();
    }
    let mut out = String::from("Saved model profiles:\n");
    for (name, profile) in &config.profiles {
        let orch = profile
            .orchestrator
            .as_ref()
            .map(|o| format!("orch={}/{}", o.provider, o.model))
            .unwrap_or_default();
        let desc = profile.description.as_deref().unwrap_or("");
        out.push_str(&format!(
            "  - {name:<14} ({} roles{}) {}\n",
            profile.roles.len(),
            if orch.is_empty() {
                String::new()
            } else {
                format!(", {orch}")
            },
            desc
        ));
    }
    out.push_str("\nUsage: /profile [use <name> | save <name> | delete <name>]");
    out
}
