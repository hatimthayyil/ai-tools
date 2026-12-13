//! A question `ai` asks on a terminal: a list to choose one item from, drawn on stderr.

use std::{
    fmt::Display,
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use dialoguer::{Select, console::Term};

/// Whether a [`select`] is showing, with the terminal's cursor hidden.
static SHOWING: AtomicBool = AtomicBool::new(false);

/// Asks `prompt` on stderr with `items` to choose from, the first highlighted: the index of the
/// one chosen, or `None` when the user quits with Esc or q. Ctrl-C ends `ai` with SIGINT, as
/// anywhere else, and the signal's handler shows the cursor the list hid ([`show_cursor`]).
pub fn select<T: Display>(prompt: &str, items: &[T]) -> Result<Option<usize>> {
    SHOWING.store(true, Ordering::SeqCst);
    let picked = Select::new()
        .with_prompt(prompt)
        .items(items)
        .default(0)
        .interact_opt();
    SHOWING.store(false, Ordering::SeqCst);
    if picked.is_err() {
        // The list returns its errors with the cursor still hidden.
        let _ = Term::stderr().show_cursor();
    }
    Ok(picked?)
}

/// Shows the terminal's cursor again if a [`select`] is showing, for the handler of a signal
/// that ends `ai`: the list reads Ctrl-C as a key and raises SIGINT with the cursor hidden.
/// Async-signal-safe.
pub fn show_cursor() {
    const SHOW: &[u8] = b"\x1b[?25h";
    if SHOWING.load(Ordering::SeqCst) {
        // SAFETY: write is async-signal-safe, and `SHOW` is valid for its whole length.
        unsafe { libc::write(libc::STDERR_FILENO, SHOW.as_ptr().cast(), SHOW.len()) };
    }
}
