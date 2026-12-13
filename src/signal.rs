//! What a signal that ends `ai`, or its exit, leaves behind.

use std::{io, mem::MaybeUninit, ptr};

use ai_tools::{command, prompt};

/// The signals git removes its lock files on before it dies of them.
const TERMINATING: [libc::c_int; 4] = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM];

/// Has each terminating signal kill the programs `ai` runs in process groups of their own
/// ([`command::kill_groups`]) and remove the lock files gix holds (git's `config.lock`, while
/// `ai` rewrites a git config) before the signal ends `ai` as it would have, as git's own
/// handlers do: an interrupted write then leaves no lock to refuse every later one. Ctrl-C at a
/// question on the terminal leaves the cursor shown ([`prompt::show_cursor`]). A signal
/// ignored when `ai` starts stays ignored, so `nohup` and a shell's background jobs keep their
/// meaning. Has `ai`'s exit kill those programs too.
///
/// SIGKILL cannot be caught, so a lock can still be left behind, and what those programs
/// started can run on; the error of the next write names the lock.
pub fn clean_up_on_termination() -> io::Result<()> {
    // SAFETY: `at_exit` takes no arguments and does not unwind.
    if unsafe { libc::atexit(at_exit) } != 0 {
        return Err(io::Error::other("atexit refused a handler"));
    }
    // With no file to remove yet, this only makes gix's registry, so the handler never does.
    gix::tempfile::registry::cleanup_tempfiles_signal_safe();
    for sig in TERMINATING {
        let mut current = MaybeUninit::<libc::sigaction>::uninit();
        // SAFETY: a null new action only reads the current one into `current`.
        if unsafe { libc::sigaction(sig, ptr::null(), current.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: sigaction succeeded, so it filled `current`.
        if unsafe { current.assume_init() }.sa_sigaction == libc::SIG_IGN {
            continue;
        }
        // SAFETY: an all-zero sigaction is a valid one: no flags and an empty mask.
        let mut action: libc::sigaction = unsafe { MaybeUninit::zeroed().assume_init() };
        action.sa_sigaction = clean_up as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // The handler returns while a spawn is in flight, so the calls it interrupts restart.
        action.sa_flags = libc::SA_RESTART;
        // SAFETY: `action` is initialised and `clean_up` does only async-signal-safe work.
        if unsafe { libc::sigaction(sig, &action, ptr::null_mut()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

extern "C" fn at_exit() {
    command::kill_groups();
}

/// Kills the process groups `ai` runs, removes gix's files and shows the cursor a question on
/// the terminal hid ([`prompt::show_cursor`]), then dies of `sig`: the signal stays blocked while
/// this runs, so the one raised here arrives as it returns, with the default action back in
/// place. While a program is being spawned, this returns at once, and the spawn raises `sig`
/// again once it holds the program's group ([`command::ending`]).
extern "C" fn clean_up(sig: libc::c_int) {
    if !command::ending(sig) {
        return;
    }
    command::kill_groups();
    gix::tempfile::registry::cleanup_tempfiles_signal_safe();
    prompt::show_cursor();
    // SAFETY: signal and raise are async-signal-safe.
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}
