//! Helpers for driving the shell with key events in tests.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui_textarea::TextArea;

use super::app::{App, Effect, Msg, ShellContext, Snapshot};
use super::ui;
use crate::config::Config;

pub fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

pub fn alt(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

/// Types `text` one key at a time, like a person would.
pub fn type_text(input: &mut TextArea<'static>, text: &str) {
    for c in text.chars() {
        input.input(key(KeyCode::Char(c)));
    }
}

pub fn context() -> ShellContext {
    ShellContext {
        global_path: PathBuf::from("/tmp/cwsh-test/config.toml"),
        cwd: PathBuf::from("/work/project"),
        project_path: None,
        version: "test",
    }
}

pub fn snapshot() -> Snapshot {
    Snapshot {
        config: Config::default(),
        unavailable: BTreeMap::new(),
        usage: BTreeMap::new(),
    }
}

pub fn app() -> App {
    App::new(context(), snapshot())
}

pub fn press(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    app.update(Msg::Term(Event::Key(key)))
}

/// Types characters without pressing Enter.
pub fn write(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, key(KeyCode::Char(c)));
    }
}

/// Types a line and presses Enter.
pub fn send(app: &mut App, text: &str) -> Vec<Effect> {
    write(app, text);
    press(app, key(KeyCode::Enter))
}

pub fn input_text(app: &App) -> String {
    app.input.lines().join("\n")
}

/// What the terminal would show, as plain text.
pub fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| ui::draw(frame, app)).unwrap();
    ui::screen_text(terminal.backend().buffer())
}
