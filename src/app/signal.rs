//! The signals that end `ai app`, held back until it has ended the conversations that it started.

use std::{io, mem::MaybeUninit, ptr};

use anyhow::{Context, Result};
use tokio::signal::unix::{Signal, SignalKind, signal};

/// The signals that end `ai`, as `src/signal.rs` has them.
const ENDING: [libc::c_int; 4] = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM];

/// Takes the signals in place of the handlers that `ai` has for them, until those are put back.
pub struct Signals {
    taken: Vec<Taken>,
}

struct Taken {
    number: libc::c_int,
    before: libc::sigaction,
    comes: Signal,
}

/// A signal that came.
pub struct Came(libc::c_int);

impl Signals {
    /// Inside a runtime. A signal that is ignored stays so.
    pub fn new() -> Result<Signals> {
        let mut taken = Vec::new();
        for number in ENDING {
            let before = act(number, None).context("Cannot read how a signal is handled.")?;
            if before.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            // tokio's handler calls the one that it finds, which would end `ai` at once.
            // SAFETY: an all-zero sigaction is the default action: no handler, no flags, an empty mask.
            act(
                number,
                Some(&unsafe { MaybeUninit::zeroed().assume_init() }),
            )?;
            let comes = signal(SignalKind::from_raw(number)).context("Cannot handle a signal.")?;
            taken.push(Taken {
                number,
                before,
                comes,
            });
        }
        Ok(Signals { taken })
    }

    /// Waits for the first of them.
    pub async fn next(&mut self) -> Came {
        std::future::poll_fn(|cx| {
            let came = self.taken.iter_mut().find_map(|t| {
                let came = t.comes.poll_recv(cx).is_ready();
                came.then_some(Came(t.number))
            });
            came.map_or(std::task::Poll::Pending, std::task::Poll::Ready)
        })
        .await
    }

    /// Gives the signals back to the handlers that `ai` had for them.
    pub fn put_back(&self) {
        for t in &self.taken {
            // It fails for no signal that it took.
            let _ = act(t.number, Some(&t.before));
        }
    }
}

impl Came {
    /// Has the signal come again, which ends `ai` once the handlers are [put back](Signals::put_back).
    pub fn raise(self) {
        // SAFETY: it takes a number and touches no memory.
        unsafe { libc::raise(self.0) };
    }
}

/// How the signal `number` was handled, and has it handled by `new` from now on, if there is one.
fn act(number: libc::c_int, new: Option<&libc::sigaction>) -> io::Result<libc::sigaction> {
    let mut before = MaybeUninit::uninit();
    let new = new.map_or(ptr::null(), ptr::from_ref);
    // SAFETY: `new` is null or an action that was read or is the default, and `before` has room for one.
    match unsafe { libc::sigaction(number, new, before.as_mut_ptr()) } {
        // SAFETY: it succeeded, so it filled `before`.
        0 => Ok(unsafe { before.assume_init() }),
        _ => Err(io::Error::last_os_error()),
    }
}
