//! What ends a harness's process when nobody else can: a program of its own beside it,
//! `ai thread guard`, as the one that conversed with it may be gone, however it ended.

use std::{
    io::{self, Read},
    thread::sleep,
    time::{Duration, Instant},
};

use crate::pid::Process;

/// How often it looks whether the process is still there.
const LOOK: Duration = Duration::from_millis(200);

/// Waits until `alive` ends, which is when the one that conversed with `process` has gone or has seen
/// it end. The input of `process` is closed by then too. It may finish what it does for `turn`, and is
/// ended after that, by force if it is still there after another `stay`.
pub fn guard(process: Process, turn: Duration, stay: Duration, alive: &mut dyn Read) {
    // An error ends the wait as the end does.
    let _ = io::copy(alive, &mut io::sink());
    for (wait, signal) in [(turn, libc::SIGTERM), (stay, libc::SIGKILL)] {
        let began = Instant::now();
        while began.elapsed() < wait {
            if !process.is_there() {
                return;
            }
            sleep(LOOK.min(wait));
        }
        process.signal(signal);
    }
}
