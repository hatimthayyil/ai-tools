//! A question `ai` asks on a terminal: a list to choose one item from, or one to answer yes or no, drawn on
//! stderr.

use std::{
    fmt::Display,
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use dialoguer::{Confirm, Select, console::Term};

/// Whether a question is showing, with the terminal's cursor hidden.
static SHOWING: AtomicBool = AtomicBool::new(false);

/// Asks `prompt` on stderr with `items` to choose from, the first highlighted: the index of the
/// one chosen, or `None` when the user quits with Esc or q.
pub fn select<T: Display>(prompt: &str, items: &[T]) -> Result<Option<usize>> {
    let list = Select::new().with_prompt(prompt).items(items).default(0);
    showing(|| list.interact_opt())
}

/// Asks `prompt` on stderr, one line, to answer yes or no: `true` only when the user types y and then Enter,
/// as Enter alone is no.
pub fn agree(prompt: &str) -> Result<bool> {
    let question = Confirm::new()
        .with_prompt(prompt)
        .default(false)
        .wait_for_newline(true);
    showing(|| question.interact())
}

/// Runs `ask`, which shows a question. Ctrl-C ends `ai` with SIGINT, as anywhere else, and the signal's
/// handler shows the cursor the question hid ([`show_cursor`]).
fn showing<T>(ask: impl FnOnce() -> dialoguer::Result<T>) -> Result<T> {
    SHOWING.store(true, Ordering::SeqCst);
    let answer = ask();
    SHOWING.store(false, Ordering::SeqCst);
    if answer.is_err() {
        // A question returns its errors with the cursor still hidden.
        let _ = Term::stderr().show_cursor();
    }
    Ok(answer?)
}

/// Shows the terminal's cursor again if a question is showing, for the handler of a signal
/// that ends `ai`: the question reads Ctrl-C as a key and raises SIGINT with the cursor hidden.
/// Async-signal-safe.
pub fn show_cursor() {
    const SHOW: &[u8] = b"\x1b[?25h";
    if SHOWING.load(Ordering::SeqCst) {
        // SAFETY: write is async-signal-safe, and `SHOW` is valid for its whole length.
        unsafe { libc::write(libc::STDERR_FILENO, SHOW.as_ptr().cast(), SHOW.len()) };
    }
}
