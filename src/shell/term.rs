//! Putting the terminal into TUI mode and reading keys from it.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste};
use ratatui::crossterm::execute;
use tokio::sync::mpsc::UnboundedSender;

use super::app::Msg;

/// How often the reader checks whether it should stop.
const POLL: Duration = Duration::from_millis(100);

/// Puts the terminal back as it was when dropped, also on early returns.
pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        ratatui::restore();
    }
}

/// Raw mode, alternate screen and bracketed paste (so a pasted API key
/// arrives as one event instead of a stream of key presses).
pub fn enter() -> io::Result<(DefaultTerminal, Guard)> {
    let terminal = ratatui::try_init()?;
    let guard = Guard;

    // ratatui's own panic hook restores the screen; this one first turns
    // paste mode off, which it does not know about.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        previous(info);
    }));

    execute!(io::stdout(), EnableBracketedPaste)?;
    Ok((terminal, guard))
}

/// Forwards terminal events to the shell from a thread of its own, because
/// reading them blocks.
pub struct Reader {
    stop: Arc<AtomicBool>,
}

impl Reader {
    pub fn spawn(sender: UnboundedSender<Msg>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match event::poll(POLL) {
                    Ok(true) => match event::read() {
                        Ok(event) => {
                            if sender.send(Msg::Term(event)).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    },
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        });
        Self { stop }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
