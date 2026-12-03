//! Interactive TUI shell, slash commands and the embedded config editor.
//!
//! - [`app`]: all state and every reaction to a key or an event. No I/O.
//! - [`ui`]: draws that state with ratatui.
//! - [`runner`]: does the I/O the app asks for and reports back.
//! - [`slash`], [`login`], [`editor`], [`conversation`], [`views`]: the pieces
//!   the app is made of.
//!
//! The loop in [`run`] only moves messages between them.

mod app;
mod changes;
mod conversation;
mod editor;
mod login;
mod palette;
mod picker;
mod runner;
mod slash;
mod term;
#[cfg(test)]
mod testutil;
mod text;
mod theme;
mod ui;
mod views;

use std::io::{self, IsTerminal};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::sync::mpsc;

use app::{App, DetectMode, Effect, Msg, ShellContext};
use runner::Runner;

use crate::config::store::{self, Loaded};
use crate::config::{Config, ConfigError};
use crate::policy::{InteractionMode, PermissionMode};
use crate::runtime::RuntimeManager;

/// How often the spinner and elapsed time move while work is running.
const TICK: Duration = Duration::from_millis(100);

pub async fn run(
    global_path: &Path,
    mode: Option<InteractionMode>,
    permissions: Option<PermissionMode>,
) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("cwsh needs an interactive terminal; in scripts use `cwsh run <goal>`");
    }

    let cwd = std::env::current_dir().context("could not read the current directory")?;
    let (loaded, problem) = load_or_recover(global_path, &cwd)?;

    let runtime = RuntimeManager::new(&loaded);
    let ctx = ShellContext {
        global_path: loaded.global_path.clone(),
        cwd,
        project_path: loaded.project_path.clone(),
        version: env!("CARGO_PKG_VERSION"),
    };
    let snapshot = runner::snapshot(&runtime).await;
    let mut app = match problem {
        None => App::new(ctx.clone(), snapshot),
        Some(problem) => {
            let text = std::fs::read_to_string(&ctx.global_path).unwrap_or_default();
            App::recovering(ctx.clone(), snapshot, &text, problem)
        }
    };
    if let Some(m) = mode {
        app.interaction_mode = m;
    }
    if let Some(p) = permissions {
        app.permission_mode = p;
    }

    event_loop(app, runtime, ctx).await
}

/// A global config that does not load must not lock the user out of the shell
/// that can fix it: start on defaults with the editor open. Any other failure
/// (a broken project file, an unreadable directory) is reported normally.
fn load_or_recover(global_path: &Path, cwd: &Path) -> Result<(Loaded, Option<String>)> {
    match store::load(global_path, cwd) {
        Ok(loaded) => Ok((loaded, None)),
        Err(error) if is_in_file(&error, global_path) => {
            let loaded = Loaded {
                config: Config::default(),
                global_path: global_path.to_path_buf(),
                global_exists: true,
                project_path: None,
            };
            Ok((loaded, Some(error.to_string())))
        }
        Err(error) => Err(error.into()),
    }
}

fn is_in_file(error: &ConfigError, file: &Path) -> bool {
    match error {
        ConfigError::Parse { path, .. } | ConfigError::Invalid { path, .. } => {
            path.as_deref() == Some(file)
        }
        _ => false,
    }
}

async fn event_loop(mut app: App, runtime: RuntimeManager, ctx: ShellContext) -> Result<()> {
    let (sender, mut receiver) = mpsc::unbounded_channel::<Msg>();
    let (mut terminal, _restore) = term::enter().context("could not set up the terminal")?;
    let _reader = term::Reader::spawn(sender.clone());
    let mut runner = Runner::new(runtime, ctx, sender);
    if app.needs_setup() {
        runner.execute(Effect::Detect(DetectMode::Hint));
    }

    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        terminal.draw(|frame| ui::draw(frame, &mut app))?;

        let first = tokio::select! {
            msg = receiver.recv() => msg,
            _ = ticker.tick(), if app.is_busy() => Some(Msg::Tick),
        };
        let Some(first) = first else { break };

        // Handle everything that piled up (a paste, a burst of progress)
        // before drawing again.
        let mut batch = vec![first];
        while let Ok(msg) = receiver.try_recv() {
            batch.push(msg);
        }
        for msg in batch {
            for effect in app.update(msg) {
                runner.execute(effect);
            }
        }

        if app.should_quit {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
