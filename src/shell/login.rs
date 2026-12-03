//! The `/login` wizard: pick a provider, say where its key lives, save.
//!
//! The wizard only collects answers. Writing the config and reloading the
//! providers is the shell's job, so everything here is plain state that can be
//! driven by key events in tests.

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Style;
use ratatui_textarea::TextArea;

use crate::config::store::{KeyUpdate, ProviderUpdate};
use crate::config::{Config, ProviderConfig, ProviderId, Secret};

const MASK: char = '•';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Provider,
    /// Only for providers that use an API key.
    Method,
    Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Paste the key; it is stored in the config file.
    Key,
    /// Name an environment variable that holds it.
    Env,
}

/// What to ask on the last step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub title: String,
    pub hint: String,
    pub masked: bool,
}

/// A finished wizard: what to save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    pub provider: ProviderId,
    pub update: ProviderUpdate,
    /// Env var the user named, so the shell can warn when it is not set.
    pub env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Cancel,
    Submit(Submission),
}

pub struct LoginWizard {
    step: Step,
    providers: Vec<(ProviderId, ProviderConfig)>,
    selected: usize,
    method: Method,
    input: TextArea<'static>,
    error: Option<String>,
}

impl LoginWizard {
    pub fn new(config: &Config) -> Self {
        let providers = ProviderId::ALL
            .into_iter()
            .map(|id| (id, config.providers.get(&id).cloned().unwrap_or_default()))
            .collect();
        Self {
            step: Step::Provider,
            providers,
            selected: 0,
            method: Method::Key,
            input: single_line(false),
            error: None,
        }
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn method(&self) -> Method {
        self.method
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn input(&self) -> &TextArea<'static> {
        &self.input
    }

    pub fn provider(&self) -> ProviderId {
        self.providers[self.selected].0
    }

    /// One row of the provider list: name and current state.
    pub fn rows(&self) -> Vec<(ProviderId, String)> {
        self.providers
            .iter()
            .map(|(id, config)| (*id, status(*id, config)))
            .collect()
    }

    pub fn prompt(&self) -> Prompt {
        let id = self.provider();
        if id.uses_api_key() {
            return match self.method {
                Method::Env => Prompt {
                    title: format!("Environment variable that holds the {id} key"),
                    hint: "The variable's name (for example DEEPSEEK_API_KEY), not the key.".into(),
                    masked: false,
                },
                Method::Key => Prompt {
                    title: format!("API key for {id}"),
                    hint: "Paste it. It stays hidden and is saved in your config file, owner-only."
                        .into(),
                    masked: true,
                },
            };
        }
        match id {
            ProviderId::Ollama => Prompt {
                title: "Ollama base URL".into(),
                hint: "Where the server listens, for example http://localhost:11434.".into(),
                masked: false,
            },
            _ => Prompt {
                title: format!("Command that runs {id}"),
                hint: "A name on your PATH or a full path to the executable.".into(),
                masked: false,
            },
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        match self.step {
            Step::Provider | Step::Method => self.handle_choice(key),
            Step::Value => self.handle_value(key),
        }
    }

    /// Bracketed paste. Only the last step takes text.
    pub fn paste(&mut self, text: &str) {
        if self.step != Step::Value {
            return;
        }
        // One line only: a pasted newline must not split a key.
        self.input.insert_str(text.trim().replace(['\r', '\n'], ""));
        self.error = None;
    }

    fn handle_choice(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc => {
                if self.step == Step::Provider {
                    return Outcome::Cancel;
                }
                self.step = Step::Provider;
            }
            KeyCode::Up | KeyCode::Char('k') => self.shift(-1),
            KeyCode::Down | KeyCode::Char('j') => self.shift(1),
            KeyCode::Enter => match self.step {
                Step::Provider if self.provider().uses_api_key() => {
                    self.method = Method::Key;
                    self.step = Step::Method;
                }
                _ => self.enter_value(),
            },
            _ => {}
        }
        Outcome::Continue
    }

    fn shift(&mut self, delta: isize) {
        match self.step {
            Step::Provider => {
                let last = self.providers.len() - 1;
                self.selected = self.selected.saturating_add_signed(delta).min(last);
            }
            Step::Method => {
                self.method = match self.method {
                    Method::Key => Method::Env,
                    Method::Env => Method::Key,
                };
            }
            Step::Value => {}
        }
    }

    fn enter_value(&mut self) {
        let prompt = self.prompt();
        let config = &self.providers[self.selected].1;
        let prefill = match (self.provider(), self.method) {
            (id, Method::Env) if id.uses_api_key() => config.api_key_env.clone(),
            (id, Method::Key) if id.uses_api_key() => None,
            (ProviderId::Ollama, _) => config.base_url.clone(),
            _ => config.command.clone(),
        };
        self.input = single_line(prompt.masked);
        if let Some(text) = prefill {
            self.input.insert_str(text);
        }
        self.error = None;
        self.step = Step::Value;
    }

    fn handle_value(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc => {
                self.step = if self.provider().uses_api_key() {
                    Step::Method
                } else {
                    Step::Provider
                };
                self.input = single_line(false);
                self.error = None;
            }
            // Any modifier: a newline must never reach a one-line field.
            KeyCode::Enter => match self.validate() {
                Ok(submission) => return Outcome::Submit(submission),
                Err(message) => self.error = Some(message),
            },
            _ => {
                self.input.input(key);
                self.error = None;
            }
        }
        Outcome::Continue
    }

    fn validate(&self) -> Result<Submission, String> {
        let provider = self.provider();
        let value = self.input.lines().concat();
        let value = value.trim();

        if provider.uses_api_key() {
            return match self.method {
                Method::Key => {
                    if value.is_empty() {
                        return Err("Paste your API key.".into());
                    }
                    if value.contains(char::is_whitespace) {
                        return Err("A key has no spaces. Paste only the key.".into());
                    }
                    Ok(Submission {
                        provider,
                        update: ProviderUpdate {
                            enabled: Some(true),
                            key: KeyUpdate::Inline(Secret::new(value)),
                            ..ProviderUpdate::default()
                        },
                        env_var: None,
                    })
                }
                Method::Env => {
                    if !is_env_name(value) {
                        return Err(
                            "Use letters, digits and underscores, not starting with a digit."
                                .into(),
                        );
                    }
                    Ok(Submission {
                        provider,
                        update: ProviderUpdate {
                            enabled: Some(true),
                            key: KeyUpdate::Env(value.to_owned()),
                            ..ProviderUpdate::default()
                        },
                        env_var: Some(value.to_owned()),
                    })
                }
            };
        }

        if provider == ProviderId::Ollama {
            if !(value.starts_with("http://") || value.starts_with("https://")) {
                return Err("The URL must start with http:// or https://.".into());
            }
            return Ok(Submission {
                provider,
                update: ProviderUpdate {
                    enabled: Some(true),
                    base_url: Some(value.to_owned()),
                    ..ProviderUpdate::default()
                },
                env_var: None,
            });
        }

        if value.is_empty() {
            return Err("Enter the command to run.".into());
        }
        Ok(Submission {
            provider,
            update: ProviderUpdate {
                enabled: Some(true),
                command: Some(value.to_owned()),
                ..ProviderUpdate::default()
            },
            env_var: None,
        })
    }
}

fn single_line(masked: bool) -> TextArea<'static> {
    let mut input = TextArea::default();
    input.set_cursor_line_style(Style::default());
    if masked {
        input.set_mask_char(MASK);
    }
    input
}

fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn status(id: ProviderId, config: &ProviderConfig) -> String {
    if id.uses_api_key() {
        match (config.enabled, config.resolve_api_key().is_some()) {
            (true, true) => "ready",
            (false, true) => "key found, disabled",
            (_, false) => "no key",
        }
    } else if config.enabled {
        "enabled"
    } else {
        "disabled"
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;

    use super::*;
    use crate::shell::testutil::{key, type_text};

    fn wizard() -> LoginWizard {
        LoginWizard::new(&Config::default())
    }

    /// Opens the wizard on `provider` and moves to its last step.
    fn at_value(provider: ProviderId, method: Method) -> LoginWizard {
        let mut wizard = wizard();
        let index = ProviderId::ALL
            .iter()
            .position(|id| *id == provider)
            .unwrap();
        for _ in 0..index {
            wizard.handle_key(key(KeyCode::Down));
        }
        wizard.handle_key(key(KeyCode::Enter));
        if provider.uses_api_key() {
            if method == Method::Env {
                wizard.handle_key(key(KeyCode::Down));
            }
            wizard.handle_key(key(KeyCode::Enter));
        }
        assert_eq!(wizard.step(), Step::Value);
        wizard
    }

    fn submitted(outcome: Outcome) -> Submission {
        match outcome {
            Outcome::Submit(submission) => submission,
            other => panic!("expected a submission, got {other:?}"),
        }
    }

    #[test]
    fn lists_every_provider_with_its_state() {
        // Do not depend on the keys of whoever runs the tests.
        let mut config = Config::default();
        for provider in config.providers.values_mut() {
            provider.api_key_env = Some("CWSH_TEST_SURELY_UNSET_VARIABLE".into());
        }
        let rows = LoginWizard::new(&config).rows();
        assert_eq!(rows.len(), ProviderId::ALL.len());
        assert!(rows.contains(&(ProviderId::Deepseek, "no key".to_owned())));
        assert!(rows.contains(&(ProviderId::Ollama, "disabled".to_owned())));
    }

    #[test]
    fn a_pasted_key_is_saved_inline_and_enables_the_provider() {
        let mut wizard = at_value(ProviderId::Deepseek, Method::Key);
        assert!(wizard.prompt().masked);

        wizard.paste("sk-secret-123\n");
        let submission = submitted(wizard.handle_key(key(KeyCode::Enter)));

        assert_eq!(submission.provider, ProviderId::Deepseek);
        assert_eq!(submission.update.enabled, Some(true));
        assert_eq!(
            submission.update.key,
            KeyUpdate::Inline(Secret::new("sk-secret-123"))
        );
        assert_eq!(submission.env_var, None);
    }

    #[test]
    fn the_key_field_is_masked_on_screen() {
        let mut wizard = at_value(ProviderId::Openai, Method::Key);
        type_text(&mut wizard.input, "sk-abc");

        assert_eq!(wizard.input().mask_char(), Some(MASK));
    }

    #[test]
    fn an_empty_key_or_one_with_spaces_is_refused_with_a_reason() {
        let mut wizard = at_value(ProviderId::Openai, Method::Key);
        assert_eq!(wizard.handle_key(key(KeyCode::Enter)), Outcome::Continue);
        assert_eq!(wizard.error(), Some("Paste your API key."));

        wizard.paste("Bearer sk-abc");
        assert_eq!(wizard.handle_key(key(KeyCode::Enter)), Outcome::Continue);
        assert!(wizard.error().unwrap().contains("no spaces"));
    }

    #[test]
    fn an_env_var_is_saved_by_name_and_prefilled_from_the_config() {
        let mut wizard = at_value(ProviderId::Gemini, Method::Env);
        assert!(!wizard.prompt().masked);
        assert_eq!(wizard.input().lines(), ["GEMINI_API_KEY"]);

        let submission = submitted(wizard.handle_key(key(KeyCode::Enter)));

        assert_eq!(
            submission.update.key,
            KeyUpdate::Env("GEMINI_API_KEY".into())
        );
        assert_eq!(submission.env_var.as_deref(), Some("GEMINI_API_KEY"));
    }

    #[test]
    fn env_var_names_are_checked() {
        for bad in ["", "1KEY", "MY KEY", "KEY-1", "sk-abc=="] {
            let mut wizard = at_value(ProviderId::Openai, Method::Env);
            wizard.input = single_line(false);
            wizard.paste(bad);
            assert_eq!(
                wizard.handle_key(key(KeyCode::Enter)),
                Outcome::Continue,
                "{bad:?} should be refused"
            );
            assert!(wizard.error().is_some());
        }
    }

    #[test]
    fn junie_asks_for_its_command_and_skips_the_method_step() {
        let mut wizard = at_value(ProviderId::Junie, Method::Key);
        assert_eq!(wizard.input().lines(), ["junie"]);
        wizard.input = single_line(false);
        wizard.paste("/opt/junie/bin/junie");

        let submission = submitted(wizard.handle_key(key(KeyCode::Enter)));

        assert_eq!(
            submission.update.command.as_deref(),
            Some("/opt/junie/bin/junie")
        );
        assert_eq!(submission.update.key, KeyUpdate::Keep);
    }

    #[test]
    fn ollama_asks_for_a_url() {
        let mut wizard = at_value(ProviderId::Ollama, Method::Key);
        assert_eq!(wizard.input().lines(), ["http://localhost:11434"]);

        wizard.input = single_line(false);
        wizard.paste("gpu-box:11434");
        assert_eq!(wizard.handle_key(key(KeyCode::Enter)), Outcome::Continue);
        assert!(wizard.error().unwrap().contains("http"));

        wizard.input = single_line(false);
        wizard.paste("http://gpu-box:11434");
        let submission = submitted(wizard.handle_key(key(KeyCode::Enter)));
        assert_eq!(
            submission.update.base_url.as_deref(),
            Some("http://gpu-box:11434")
        );
    }

    #[test]
    fn escape_goes_back_one_step_and_leaves_from_the_first() {
        let mut wizard = at_value(ProviderId::Deepseek, Method::Key);

        assert_eq!(wizard.handle_key(key(KeyCode::Esc)), Outcome::Continue);
        assert_eq!(wizard.step(), Step::Method);
        assert_eq!(wizard.handle_key(key(KeyCode::Esc)), Outcome::Continue);
        assert_eq!(wizard.step(), Step::Provider);
        assert_eq!(wizard.handle_key(key(KeyCode::Esc)), Outcome::Cancel);
    }

    #[test]
    fn going_back_does_not_keep_a_half_typed_key() {
        let mut wizard = at_value(ProviderId::Deepseek, Method::Key);
        wizard.paste("sk-half");
        wizard.handle_key(key(KeyCode::Esc));
        wizard.handle_key(key(KeyCode::Enter));

        assert_eq!(wizard.input().lines(), [""]);
    }

    #[test]
    fn the_selection_stays_inside_the_list() {
        let mut wizard = wizard();
        wizard.handle_key(key(KeyCode::Up));
        assert_eq!(wizard.selected(), 0);
        for _ in 0..20 {
            wizard.handle_key(key(KeyCode::Down));
        }
        assert_eq!(wizard.selected(), ProviderId::ALL.len() - 1);
    }

    #[test]
    fn enter_with_any_modifier_never_inserts_a_newline() {
        let mut wizard = at_value(ProviderId::Openai, Method::Key);
        wizard.paste("sk-abc");

        let alt_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
        let outcome = wizard.handle_key(alt_enter);

        assert!(matches!(outcome, Outcome::Submit(_)));
        assert_eq!(wizard.input().lines().len(), 1);
    }

    #[test]
    fn a_pasted_multi_line_blob_stays_on_one_line() {
        let mut wizard = at_value(ProviderId::Openai, Method::Env);
        wizard.input = single_line(false);

        wizard.paste("MY_KEY\r\nsecond line");

        assert_eq!(wizard.input().lines().len(), 1);
    }

    #[test]
    fn the_debug_output_of_a_submission_hides_the_key() {
        let mut wizard = at_value(ProviderId::Openai, Method::Key);
        wizard.paste("sk-very-secret");
        let submission = submitted(wizard.handle_key(key(KeyCode::Enter)));

        assert!(!format!("{submission:?}").contains("sk-very-secret"));
    }
}
