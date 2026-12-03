//! The embedded `/config edit` editor.
//!
//! It edits the text of the global config file. Ctrl+S validates it as a
//! complete configuration first: invalid text is never written, the error is
//! shown and the cursor jumps to the offending spot when TOML reports one.

use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Style};
use ratatui_textarea::{CursorMove, TextArea};

use crate::config::ConfigError;
use crate::config::store;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    /// Valid text the shell should write and apply.
    Save(String),
    Close,
}

pub struct ConfigEditor {
    path: PathBuf,
    textarea: TextArea<'static>,
    /// The text as opened, with a final newline, to tell if anything changed.
    original: String,
    error: Option<String>,
    /// The error came from loading the file, not from a failed save.
    load_problem: bool,
    notice: Option<String>,
    saving: bool,
    discard_armed: bool,
}

impl ConfigEditor {
    /// `error` is shown straight away (used when the file was already invalid
    /// at startup).
    pub fn open(path: PathBuf, text: &str, error: Option<String>, dim: Color) -> Self {
        let mut textarea = TextArea::new(text.lines().map(str::to_owned).collect());
        textarea.set_tab_length(2);
        textarea.set_cursor_line_style(Style::default());
        textarea.set_line_number_style(Style::default().fg(dim));
        Self {
            path,
            textarea,
            original: with_final_newline(text),
            load_problem: error.is_some(),
            error,
            notice: None,
            saving: false,
            discard_armed: false,
        }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    pub fn textarea(&self) -> &TextArea<'static> {
        &self.textarea
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// True while the error shown is why the file would not load at startup.
    pub fn is_load_problem(&self) -> bool {
        self.load_problem
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn is_saving(&self) -> bool {
        self.saving
    }

    pub fn is_dirty(&self) -> bool {
        self.text() != self.original
    }

    /// The buffer as file contents.
    pub fn text(&self) -> String {
        with_final_newline(&self.textarea.lines().join("\n"))
    }

    pub fn paste(&mut self, text: &str) {
        if !self.saving {
            self.textarea.insert_str(text.replace('\r', ""));
            self.discard_armed = false;
            self.notice = None;
        }
    }

    /// The write failed: keep the text, show why.
    pub fn save_failed(&mut self, message: String) {
        self.saving = false;
        self.load_problem = false;
        self.error = Some(message);
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        if self.saving {
            return Outcome::Continue;
        }

        let ctrl_s =
            key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl_s {
            return self.try_save();
        }

        if key.code == KeyCode::Esc {
            if self.is_dirty() && !self.discard_armed {
                self.discard_armed = true;
                self.notice = Some(
                    "Unsaved changes. Press Esc again to discard them, or Ctrl+S to save.".into(),
                );
                return Outcome::Continue;
            }
            return Outcome::Close;
        }

        self.discard_armed = false;
        self.notice = None;
        self.textarea.input(key);
        Outcome::Continue
    }

    fn try_save(&mut self) -> Outcome {
        let text = self.text();
        match store::parse_config(&text, Some(&self.path)) {
            Ok(_) => {
                self.error = None;
                self.notice = None;
                self.saving = true;
                Outcome::Save(text)
            }
            Err(error) => {
                self.jump_to(&error, &text);
                self.load_problem = false;
                self.error = Some(error.to_string());
                Outcome::Continue
            }
        }
    }

    /// Puts the cursor where TOML says the syntax error is.
    fn jump_to(&mut self, error: &ConfigError, text: &str) {
        let ConfigError::Parse { error, .. } = error else {
            return;
        };
        let Some(span) = error.span() else {
            return;
        };
        let before = &text[..span.start.min(text.len())];
        let row = before.matches('\n').count();
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |line| line.chars().count());
        self.textarea
            .move_cursor(CursorMove::Jump(row as u16, column as u16));
    }
}

fn with_final_newline(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::testutil::{ctrl, key, type_text};

    const VALID: &str = "[orchestrator]\nmodel = \"claude-opus-5-5\"\n";

    fn editor(text: &str) -> ConfigEditor {
        ConfigEditor::open(
            PathBuf::from("/tmp/config.toml"),
            text,
            None,
            Color::DarkGray,
        )
    }

    #[test]
    fn opening_is_not_a_change() {
        let editor = editor(VALID);
        assert!(!editor.is_dirty());
        assert_eq!(editor.text(), VALID);
    }

    #[test]
    fn a_file_without_a_final_newline_is_not_dirty_either() {
        let editor = editor("[orchestrator]\nmodel = \"x\"");
        assert!(!editor.is_dirty());
    }

    #[test]
    fn typing_makes_it_dirty() {
        let mut editor = editor(VALID);
        type_text(&mut editor.textarea, "# ");
        assert!(editor.is_dirty());
        assert!(editor.text().starts_with("# [orchestrator]"));
    }

    #[test]
    fn ctrl_s_on_valid_text_asks_to_save_it() {
        let mut editor = editor(VALID);
        type_text(&mut editor.textarea, "# note\n");

        let outcome = editor.handle_key(ctrl('s'));

        assert_eq!(outcome, Outcome::Save(format!("# note\n{VALID}")));
        assert!(editor.is_saving());
        assert_eq!(editor.error(), None);
    }

    #[test]
    fn ctrl_s_on_broken_toml_saves_nothing_and_jumps_to_the_error() {
        let mut editor = editor("[orchestrator]\nmodel = \n");

        let outcome = editor.handle_key(ctrl('s'));

        assert_eq!(outcome, Outcome::Continue);
        assert!(!editor.is_saving());
        assert!(
            editor.error().unwrap().contains("TOML"),
            "{:?}",
            editor.error()
        );
        assert_eq!(editor.textarea.cursor().0, 1);
    }

    #[test]
    fn ctrl_s_on_a_semantically_invalid_config_reports_the_problems() {
        let mut editor = editor("[roles.coder]\nprovider = \"anthropic\"\nmodel = \"x\"\n");

        let outcome = editor.handle_key(ctrl('s'));

        assert_eq!(outcome, Outcome::Continue);
        assert!(
            editor
                .error()
                .unwrap()
                .contains("reserved for the orchestrator")
        );
    }

    #[test]
    fn a_later_valid_save_clears_the_error() {
        let mut editor = editor("[orchestrator\n");
        editor.handle_key(ctrl('s'));
        assert!(editor.error().is_some());

        editor.textarea = TextArea::new(VALID.lines().map(str::to_owned).collect());
        let outcome = editor.handle_key(ctrl('s'));

        assert!(matches!(outcome, Outcome::Save(_)));
        assert_eq!(editor.error(), None);
    }

    #[test]
    fn escape_closes_at_once_when_nothing_changed() {
        let mut editor = editor(VALID);
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Close);
    }

    #[test]
    fn escape_with_changes_needs_a_second_press() {
        let mut editor = editor(VALID);
        type_text(&mut editor.textarea, "x");

        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Continue);
        assert!(editor.notice().unwrap().contains("Unsaved"));
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Close);
    }

    #[test]
    fn typing_disarms_the_discard_confirmation() {
        let mut editor = editor(VALID);
        type_text(&mut editor.textarea, "x");
        editor.handle_key(key(KeyCode::Esc));

        editor.handle_key(key(KeyCode::Char('y')));

        assert_eq!(editor.notice(), None);
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Continue);
    }

    #[test]
    fn keys_are_ignored_while_a_save_is_in_flight() {
        let mut editor = editor(VALID);
        editor.handle_key(ctrl('s'));
        let before = editor.text();

        editor.handle_key(key(KeyCode::Char('z')));
        editor.paste("junk");

        assert_eq!(editor.text(), before);
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Continue);
    }

    #[test]
    fn a_failed_save_keeps_the_text_and_shows_why() {
        let mut editor = editor(VALID);
        editor.handle_key(ctrl('s'));

        editor.save_failed("disk full".into());

        assert!(!editor.is_saving());
        assert_eq!(editor.error(), Some("disk full"));
        assert!(matches!(editor.handle_key(ctrl('s')), Outcome::Save(_)));
    }

    #[test]
    fn pasting_inserts_text_and_drops_carriage_returns() {
        let mut editor = editor("");
        editor.paste("a = 1\r\nb = 2");
        assert_eq!(editor.text(), "a = 1\nb = 2\n");
    }

    #[test]
    fn it_can_open_with_an_error_already_showing() {
        let editor = ConfigEditor::open(
            PathBuf::from("c.toml"),
            "x",
            Some("bad".into()),
            Color::DarkGray,
        );
        assert_eq!(editor.error(), Some("bad"));
        assert!(editor.is_load_problem());
    }

    #[test]
    fn a_failed_save_is_no_longer_a_load_problem() {
        let mut editor = ConfigEditor::open(
            PathBuf::from("c.toml"),
            "[x\n",
            Some("bad".into()),
            Color::DarkGray,
        );

        editor.handle_key(ctrl('s'));

        assert!(editor.error().is_some());
        assert!(!editor.is_load_problem());
    }
}
