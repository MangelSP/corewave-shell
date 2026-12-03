//! The `/model` picker: choose who to change (the orchestrator or a role),
//! then a provider, then a model.
//!
//! Like the login wizard it only collects answers and holds plain state, so
//! key events can drive it in tests. Applying the choice (validating it,
//! saving it, hot-swapping) is the runtime's job, through the same
//! `Swap` and `SetOrchestrator` effects that `/swap` and `/model <name>` use.
//!
//! It never invents models: the list comes from `runtime::catalog` plus
//! whatever is already configured, and any other name can be typed in.

use std::collections::BTreeMap;

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Style;
use ratatui_textarea::TextArea;

use crate::config::{Config, ProviderId, Role, RoleAssignment};
use crate::runtime::catalog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Orchestrator,
    Role(Role),
}

impl Target {
    pub fn label(self) -> String {
        match self {
            Self::Orchestrator => "orchestrator".to_owned(),
            Self::Role(role) => role.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Target,
    Provider,
    Model,
    /// Typing a model name that is not in the list.
    Custom,
}

/// What the user chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub target: Target,
    pub provider: ProviderId,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Cancel,
    Submit(Selection),
}

/// One row of the provider list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRow {
    pub id: ProviderId,
    /// Why it cannot be chosen for the current target; `None` when it can.
    pub problem: Option<String>,
    pub current: bool,
}

/// One row of the model list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRow {
    Model {
        name: String,
        current: bool,
    },
    /// "Type another name".
    Other,
}

pub struct ModelPicker {
    step: Step,
    targets: Vec<(Target, RoleAssignment)>,
    selected_target: usize,
    providers: Vec<ProviderRow>,
    selected_provider: usize,
    models: Vec<ModelRow>,
    selected_model: usize,
    input: TextArea<'static>,
    error: Option<String>,
    allow_fallback: bool,
    unavailable: BTreeMap<ProviderId, String>,
}

impl ModelPicker {
    pub fn new(config: &Config, unavailable: &BTreeMap<ProviderId, String>) -> Self {
        let mut targets = vec![(
            Target::Orchestrator,
            RoleAssignment {
                provider: config.orchestrator.provider,
                model: config.orchestrator.model.clone(),
            },
        )];
        for role in Role::ALL {
            if let Some(assignment) = config.roles.get(&role) {
                targets.push((Target::Role(role), assignment.clone()));
            }
        }
        Self {
            step: Step::Target,
            targets,
            selected_target: 0,
            providers: Vec::new(),
            selected_provider: 0,
            models: Vec::new(),
            selected_model: 0,
            input: single_line(),
            error: None,
            allow_fallback: config.orchestrator.allow_fallback,
            unavailable: unavailable.clone(),
        }
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn input(&self) -> &TextArea<'static> {
        &self.input
    }

    pub fn target(&self) -> Target {
        self.targets[self.selected_target].0
    }

    fn current(&self) -> &RoleAssignment {
        &self.targets[self.selected_target].1
    }

    /// The target rows: what is changed, and who serves it now.
    pub fn target_rows(&self) -> Vec<(Target, RoleAssignment)> {
        self.targets.clone()
    }

    pub fn selected(&self) -> usize {
        match self.step {
            Step::Target => self.selected_target,
            Step::Provider => self.selected_provider,
            Step::Model | Step::Custom => self.selected_model,
        }
    }

    pub fn provider_rows(&self) -> &[ProviderRow] {
        &self.providers
    }

    pub fn model_rows(&self) -> &[ModelRow] {
        &self.models
    }

    pub fn chosen_provider(&self) -> ProviderId {
        self.providers[self.selected_provider].id
    }

    /// Why `provider` cannot serve the current target, if it cannot.
    fn problem_with(&self, provider: ProviderId) -> Option<String> {
        let target = self.target();
        if target == Target::Orchestrator && !provider.can_orchestrate() {
            return Some("edits files, cannot plan".to_owned());
        }
        if matches!(target, Target::Role(_))
            && provider.spends_anthropic_quota()
            && !self.allow_fallback
        {
            return Some("reserved for the orchestrator".to_owned());
        }
        // Changing only the model of the orchestrator's own provider is
        // allowed even if it is down: the banner already says so.
        let keeps_provider = target == Target::Orchestrator && provider == self.current().provider;
        if !keeps_provider && let Some(reason) = self.unavailable.get(&provider) {
            let short = reason.split(" (").next().unwrap_or(reason);
            return Some(format!("unavailable: {short}"));
        }
        None
    }

    fn open_providers(&mut self) {
        let current = self.current().provider;
        self.providers = ProviderId::ALL
            .into_iter()
            .map(|id| ProviderRow {
                id,
                problem: self.problem_with(id),
                current: id == current,
            })
            .collect();
        self.selected_provider = self
            .providers
            .iter()
            .position(|row| row.current)
            .unwrap_or(0);
        self.error = None;
        self.step = Step::Provider;
    }

    fn open_models(&mut self) {
        let provider = self.chosen_provider();
        let current = self.current().clone();
        let mut names: Vec<String> = catalog::suggested(provider)
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        // What is configured now is always shown, even if it is not listed.
        if current.provider == provider && !names.contains(&current.model) {
            names.insert(0, current.model.clone());
        }
        self.models = names
            .into_iter()
            .map(|name| ModelRow::Model {
                current: current.provider == provider && current.model == name,
                name,
            })
            .collect();
        self.models.push(ModelRow::Other);
        self.selected_model = self
            .models
            .iter()
            .position(|row| matches!(row, ModelRow::Model { current: true, .. }))
            .unwrap_or(0);
        self.error = None;
        self.step = Step::Model;
    }

    /// Bracketed paste. Only the typing step takes text.
    pub fn paste(&mut self, text: &str) {
        if self.step == Step::Custom {
            self.input.insert_str(text.trim().replace(['\r', '\n'], ""));
            self.error = None;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        if self.step == Step::Custom {
            return self.handle_custom(key);
        }
        match key.code {
            KeyCode::Esc => match self.step {
                Step::Target => return Outcome::Cancel,
                Step::Provider => {
                    self.error = None;
                    self.step = Step::Target;
                }
                _ => {
                    self.error = None;
                    self.step = Step::Provider;
                }
            },
            KeyCode::Up | KeyCode::Char('k') => self.shift(-1),
            KeyCode::Down | KeyCode::Char('j') => self.shift(1),
            KeyCode::Enter => return self.enter(),
            _ => {}
        }
        Outcome::Continue
    }

    fn shift(&mut self, delta: isize) {
        let (selected, len) = match self.step {
            Step::Target => (&mut self.selected_target, self.targets.len()),
            Step::Provider => (&mut self.selected_provider, self.providers.len()),
            Step::Model => (&mut self.selected_model, self.models.len()),
            Step::Custom => return,
        };
        *selected = selected.saturating_add_signed(delta).min(len - 1);
        self.error = None;
    }

    fn enter(&mut self) -> Outcome {
        match self.step {
            Step::Target => self.open_providers(),
            Step::Provider => {
                if let Some(problem) = &self.providers[self.selected_provider].problem {
                    self.error = Some(format!(
                        "{} cannot be used for {}: {problem}.",
                        self.chosen_provider(),
                        self.target().label()
                    ));
                } else {
                    self.open_models();
                }
            }
            Step::Model => match &self.models[self.selected_model] {
                ModelRow::Model { name, .. } => {
                    return Outcome::Submit(Selection {
                        target: self.target(),
                        provider: self.chosen_provider(),
                        model: name.clone(),
                    });
                }
                ModelRow::Other => {
                    self.input = single_line();
                    self.error = None;
                    self.step = Step::Custom;
                }
            },
            Step::Custom => {}
        }
        Outcome::Continue
    }

    fn handle_custom(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc => {
                self.error = None;
                self.step = Step::Model;
            }
            KeyCode::Enter => {
                let name = self.input.lines().concat();
                let name = name.trim();
                if name.is_empty() {
                    self.error = Some("Type the model's name.".to_owned());
                } else if name.contains(char::is_whitespace) {
                    self.error = Some("A model name has no spaces.".to_owned());
                } else {
                    return Outcome::Submit(Selection {
                        target: self.target(),
                        provider: self.chosen_provider(),
                        model: name.to_owned(),
                    });
                }
            }
            _ => {
                self.input.input(key);
                self.error = None;
            }
        }
        Outcome::Continue
    }
}

fn single_line() -> TextArea<'static> {
    let mut input = TextArea::default();
    input.set_cursor_line_style(Style::default());
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::testutil::key;

    fn picker() -> ModelPicker {
        // Everything is ready except OpenAI and Ollama, as in a fresh setup.
        let unavailable = BTreeMap::from([
            (
                ProviderId::Openai,
                "provider `openai` is disabled (enable it)".to_owned(),
            ),
            (
                ProviderId::Ollama,
                "provider `ollama` is disabled (enable it)".to_owned(),
            ),
        ]);
        ModelPicker::new(&Config::default(), &unavailable)
    }

    fn press(picker: &mut ModelPicker, code: KeyCode) -> Outcome {
        picker.handle_key(key(code))
    }

    fn down(picker: &mut ModelPicker, times: usize) {
        for _ in 0..times {
            press(picker, KeyCode::Down);
        }
    }

    /// Opens the provider list for `target` (an index into the targets).
    fn at_providers(target: usize) -> ModelPicker {
        let mut picker = picker();
        down(&mut picker, target);
        press(&mut picker, KeyCode::Enter);
        assert_eq!(picker.step(), Step::Provider);
        picker
    }

    fn move_to(picker: &mut ModelPicker, provider: ProviderId) {
        while picker.chosen_provider() != provider {
            let before = picker.selected();
            press(picker, KeyCode::Down);
            assert_ne!(picker.selected(), before, "{provider} not in the list");
        }
    }

    #[test]
    fn it_starts_on_the_targets_with_the_orchestrator_first_and_who_serves_each() {
        let picker = picker();

        assert_eq!(picker.step(), Step::Target);
        let rows = picker.target_rows();
        assert_eq!(rows.len(), 1 + Role::ALL.len());
        assert_eq!(rows[0].0, Target::Orchestrator);
        assert_eq!(rows[0].1.provider, ProviderId::Anthropic);
        assert_eq!(rows[1].0, Target::Role(Role::Coder));
    }

    #[test]
    fn the_provider_list_opens_on_the_current_provider() {
        let picker = at_providers(0);

        assert_eq!(picker.chosen_provider(), ProviderId::Anthropic);
        assert!(picker.provider_rows()[picker.selected()].current);
    }

    #[test]
    fn choosing_a_provider_then_a_model_submits_the_selection() {
        let mut picker = at_providers(0);
        move_to(&mut picker, ProviderId::ClaudeCode);
        press(&mut picker, KeyCode::Enter);
        assert_eq!(picker.step(), Step::Model);
        // "default" is the first suggestion for claude_code.
        let outcome = press(&mut picker, KeyCode::Enter);

        assert_eq!(
            outcome,
            Outcome::Submit(Selection {
                target: Target::Orchestrator,
                provider: ProviderId::ClaudeCode,
                model: "default".to_owned(),
            })
        );
    }

    #[test]
    fn the_models_shown_are_the_suggestions_plus_the_one_in_use() {
        let mut config = Config::default();
        config.orchestrator.model = "my-private-model".to_owned();
        let mut picker = ModelPicker::new(&config, &BTreeMap::new());
        press(&mut picker, KeyCode::Enter);
        press(&mut picker, KeyCode::Enter);

        let names: Vec<_> = picker
            .model_rows()
            .iter()
            .map(|row| match row {
                ModelRow::Model { name, current } => {
                    format!("{name}{}", if *current { "*" } else { "" })
                }
                ModelRow::Other => "<other>".to_owned(),
            })
            .collect();
        assert_eq!(names[0], "my-private-model*");
        assert!(names.contains(&"claude-opus-5-5".to_owned()));
        assert_eq!(names.last().unwrap(), "<other>");
        // The in-use model is where the cursor starts.
        assert_eq!(picker.selected(), 0);
    }

    #[test]
    fn another_name_can_be_typed_but_not_an_empty_or_spaced_one() {
        let mut picker = at_providers(1);
        // coder is on deepseek; go to the last row, "type another name".
        press(&mut picker, KeyCode::Enter);
        let last = picker.model_rows().len() - 1;
        down(&mut picker, last);
        press(&mut picker, KeyCode::Enter);
        assert_eq!(picker.step(), Step::Custom);

        press(&mut picker, KeyCode::Enter);
        assert!(picker.error().unwrap().contains("Type the model"));
        picker.paste("two words");
        press(&mut picker, KeyCode::Enter);
        assert!(picker.error().unwrap().contains("no spaces"));

        // Clear and type a good one.
        picker.input = single_line();
        picker.paste("deepseek-v4");
        let outcome = press(&mut picker, KeyCode::Enter);

        assert_eq!(
            outcome,
            Outcome::Submit(Selection {
                target: Target::Role(Role::Coder),
                provider: ProviderId::Deepseek,
                model: "deepseek-v4".to_owned(),
            })
        );
    }

    #[test]
    fn a_provider_that_cannot_be_used_says_why_and_is_not_entered() {
        let mut picker = at_providers(0);
        move_to(&mut picker, ProviderId::Openai);

        press(&mut picker, KeyCode::Enter);

        assert_eq!(picker.step(), Step::Provider, "stays on the list");
        let error = picker.error().unwrap();
        assert!(
            error.contains("openai") && error.contains("unavailable"),
            "{error}"
        );
    }

    #[test]
    fn the_orchestrator_cannot_be_junie() {
        let mut picker = at_providers(0);
        move_to(&mut picker, ProviderId::Junie);

        press(&mut picker, KeyCode::Enter);

        assert!(picker.error().unwrap().contains("cannot plan"));
    }

    #[test]
    fn a_role_cannot_take_the_orchestrators_providers_without_the_opt_in() {
        // Role 1 is the coder.
        let mut picker = at_providers(1);
        move_to(&mut picker, ProviderId::ClaudeCode);
        press(&mut picker, KeyCode::Enter);
        assert!(
            picker
                .error()
                .unwrap()
                .contains("reserved for the orchestrator")
        );

        let mut config = Config::default();
        config.orchestrator.allow_fallback = true;
        let mut allowed = ModelPicker::new(&config, &BTreeMap::new());
        down(&mut allowed, 1);
        press(&mut allowed, KeyCode::Enter);
        move_to(&mut allowed, ProviderId::ClaudeCode);
        press(&mut allowed, KeyCode::Enter);
        assert_eq!(allowed.step(), Step::Model);
    }

    #[test]
    fn the_orchestrator_can_change_model_even_if_its_own_provider_is_down() {
        let down_anthropic = BTreeMap::from([(ProviderId::Anthropic, "no key".to_owned())]);
        let mut picker = ModelPicker::new(&Config::default(), &down_anthropic);
        press(&mut picker, KeyCode::Enter);

        press(&mut picker, KeyCode::Enter);

        assert_eq!(picker.step(), Step::Model);
    }

    #[test]
    fn escape_goes_back_one_step_and_cancels_from_the_first() {
        let mut picker = at_providers(0);
        press(&mut picker, KeyCode::Enter);
        assert_eq!(picker.step(), Step::Model);

        assert_eq!(press(&mut picker, KeyCode::Esc), Outcome::Continue);
        assert_eq!(picker.step(), Step::Provider);
        assert_eq!(press(&mut picker, KeyCode::Esc), Outcome::Continue);
        assert_eq!(picker.step(), Step::Target);
        assert_eq!(press(&mut picker, KeyCode::Esc), Outcome::Cancel);
    }

    #[test]
    fn the_cursor_stops_at_both_ends() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Up);
        assert_eq!(picker.selected(), 0);

        down(&mut picker, 50);
        assert_eq!(picker.selected(), picker.target_rows().len() - 1);
    }
}
