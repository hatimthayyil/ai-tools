//! A process of this machine, told from a later one that the system gave the same id.

use std::{fs, io};

use serde::{Deserialize, Serialize};

/// A process, by its id and its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    pub id: u32,
    /// When it started, in the kernel's ticks since the machine did; 0 where only Linux would tell. It
    /// stays when the process becomes another program.
    pub started: u64,
}

impl Process {
    /// The process that has `id` now; `None` when none has, or one that has ended.
    pub fn of(id: u32) -> Option<Process> {
        started(id).map(|started| Process { id, started })
    }

    /// This process.
    pub fn this() -> io::Result<Process> {
        Process::of(std::process::id())
            .ok_or_else(|| io::Error::other("This process has no start."))
    }

    /// Whether it still runs.
    pub fn is_there(&self) -> bool {
        Process::of(self.id) == Some(*self)
    }

    /// Sends it `signal`, if it still runs.
    pub fn signal(&self, signal: libc::c_int) {
        if self.is_there() {
            // SAFETY: kill takes a process id and a signal, and touches no memory.
            unsafe { libc::kill(self.id as libc::pid_t, signal) };
        }
    }
}

/// The start of the process `id`, as `/proc` tells it: the 22nd field of its `stat`, of which the
/// second, the program's name, can hold spaces and brackets. A zombie has ended.
#[cfg(target_os = "linux")]
fn started(id: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

#[cfg(not(target_os = "linux"))]
fn started(id: u32) -> Option<u64> {
    // SAFETY: kill with signal 0 sends nothing; it tells whether the process is there.
    (unsafe { libc::kill(id as libc::pid_t, 0) } == 0).then_some(0)
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    #[test]
    fn a_process_is_there_until_it_ends_and_is_not_another_with_its_id() {
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let it = Process::of(child.id()).unwrap();
        assert!(it.is_there());
        let earlier = Process {
            started: it.started.wrapping_sub(1),
            ..it
        };
        assert!(!earlier.is_there());
        earlier.signal(libc::SIGKILL);
        assert!(it.is_there(), "the signal was for the earlier one");
        it.signal(libc::SIGKILL);
        child.wait().unwrap();
        assert!(!it.is_there());
    }
}
