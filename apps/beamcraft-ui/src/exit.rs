// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Why the interactive window ended (issue 849). The app records the reason where it knows it,
//! and a window that ends normally prints one `window_closed` JSON line on stdout before the
//! process exits, so a launcher reading the log tells a user quit from a crash. A panic keeps
//! its message and a non-zero exit status, a signal leaves no line at all, and every scripted
//! reply (`--screenshot`, `--metrics`, `--perf-run`, `--window-shot`, `--self-test`) is printed
//! instead of this line.
//!
//! The line is printed in the app's `on_exit`, not in `main`: the macOS Cmd+Q teardown
//! (`applicationWillTerminate:`) ends the process inside winit, and `eframe::run_native` never
//! returns to `main` — only `on_exit` runs there.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The reason the interactive window ended, recorded where it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitCause {
    /// The user asked the window to close: the close button, or a close request the app saw.
    CloseButton,
    /// The window loop ended with no close request the app saw: Cmd+Q or a menu quit.
    QuitCommand,
}

static CAUSE: Mutex<Option<ExitCause>> = Mutex::new(None);
static INTERACTIVE: AtomicBool = AtomicBool::new(false);
static PRINTED: AtomicBool = AtomicBool::new(false);

/// Marks the run as an interactive window whose reply is the exit line itself: the start page
/// and the plain store or source window. Scripted replies (`--perf-run`, `--window-shot`) stay
/// non-interactive and keep printing exactly their own lines.
pub fn set_interactive(interactive: bool) {
    INTERACTIVE.store(interactive, Ordering::Release);
}

/// Records why the interactive window ended; the first record wins, so the frame that saw the
/// close request keeps its cause over the end-of-loop fallback.
pub fn record(cause: ExitCause) {
    let Ok(mut slot) = CAUSE.lock() else {
        return;
    };
    if slot.is_none() {
        *slot = Some(cause);
    }
}

/// The one stdout line for a window that ended normally (exit code 0): the recorded cause, or
/// `unknown` when nothing recorded one. A user quit carries `"by":"user"`; an unknown cause
/// never claims one.
pub fn exit_line() -> String {
    let cause = CAUSE.lock().ok().and_then(|mut slot| slot.take());
    match cause {
        Some(ExitCause::CloseButton) => {
            "{\"outcome\":\"window_closed\",\"by\":\"user\",\"cause\":\"close_button\"}".to_owned()
        }
        Some(ExitCause::QuitCommand) => {
            "{\"outcome\":\"window_closed\",\"by\":\"user\",\"cause\":\"quit_command\"}".to_owned()
        }
        None => "{\"outcome\":\"window_closed\",\"cause\":\"unknown\"}".to_owned(),
    }
}

/// Prints the exit line once, before the process dies; called in the app's `on_exit`, because
/// the Cmd+Q teardown never returns to `main`. A non-interactive run never prints here, so a
/// scripted reply keeps its own line; a second call never prints twice.
pub fn print_exit_line() {
    if !INTERACTIVE.load(Ordering::Acquire) || PRINTED.swap(true, Ordering::AcqRel) {
        return;
    }
    println!("{}", exit_line());
}

/// Whether the exit line already went to stdout: `main` prints only when `on_exit` did not.
pub fn printed() -> bool {
    PRINTED.load(Ordering::Acquire)
}
