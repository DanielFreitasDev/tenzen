//! Terminal harness — raw mode, alt screen, and a panic-safe restore.
//!
//! All five screens enter raw mode and the alternate screen for the
//! duration of their input loop. The panic hook (installed at most once
//! per process) restores both before the default hook prints the panic,
//! so a crash inside the TUI does not leave the terminal unusable.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Enters raw mode + alternate screen and installs the panic hook the
/// first time it is called. Subsequent calls only re-enter the screen
/// modes — the panic hook is set once and chains to the previous hook.
pub(crate) fn install() -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    if !INSTALLED.swap(true, Ordering::SeqCst) {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            prev(info);
        }));
    }
    Ok(())
}

/// Leaves the alternate screen and disables raw mode. Errors are
/// swallowed: this is also the panic-hook restore path and a partial
/// restore is better than a panic-in-panic.
pub(crate) fn restore() {
    let mut stdout = io::stdout();
    let _ = execute!(stdout, LeaveAlternateScreen);
    let _ = disable_raw_mode();
    let _ = stdout.flush();
}

/// RAII guard that restores the terminal on drop.
pub(crate) struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore();
    }
}
