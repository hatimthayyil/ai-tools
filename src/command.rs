//! Programs `ai` runs in a process group of their own, which end when `ai` does, and commands
//! run with a time limit: those a setting names to print a secret, a password or an API key,
//! and Claude Code's listing of its sessions. Each command runs with no input and is ended, with
//! everything it started, if it takes too long, so a command that waits for someone to answer
//! it can't hold up everything after it.

use std::{
    io::{self, Read},
    os::unix::process::CommandExt,
    process::{Child, Command, Output, Stdio},
    sync::{
        atomic::{AtomicI32, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};

/// How long a command may take: enough for a key store to answer, or for a touch of a hardware
/// key, and short enough that a run with no one there fails soon.
pub const LIMIT: Duration = Duration::from_secs(60);

/// What the command of the setting `key` printed, as text, if it ended well within `limit`.
/// Its errors name the setting and the command, never what it printed: that is a secret.
pub fn printed(key: &str, command: &str, limit: Duration) -> Result<String> {
    let says = || format!("`{key} = {command:?}`");
    let mut sh = Command::new("sh");
    sh.args(["-c", command]).stderr(Stdio::inherit());
    let Some(o) = output(&mut sh, limit).with_context(|| format!("Cannot run {}.", says()))? else {
        bail!(
            "{} did not end within {} seconds, so it was stopped. It must print without \
             waiting for anyone to answer it.",
            says(),
            limit.as_secs()
        );
    };
    if !o.status.success() {
        bail!("{} failed: {}.", says(), o.status);
    }
    String::from_utf8(o.stdout)
        .map_err(|_| anyhow!("{} printed something that is not text.", says()))
}

/// The process groups [`Group`]s hold, 0 in a free slot. A signal handler reads them, so they
/// are atomics rather than behind a lock.
static GROUPS: [AtomicI32; 64] = [const { AtomicI32::new(0) }; 64];

/// Has what `command` starts run in a process group of its own, out of reach of the signals the
/// terminal sends `ai`'s group; [`Group`] has it killed when `ai` ends. On Linux the kernel
/// also kills the program, though not what it started, when the thread that started it ends,
/// so even when `ai` is killed by a signal it cannot catch.
pub fn own_group(command: &mut Command) {
    command.process_group(0);
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: prctl and getppid are async-signal-safe, and the closure touches no other
        // state.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                // A parent that died before prctl sends no signal.
                if libc::getppid() != parent {
                    return Err(io::Error::other("ai has ended"));
                }
                Ok(())
            });
        }
    }
}

/// The spawns [`spawn_held`] has begun and not yet left.
static SPAWNING: AtomicUsize = AtomicUsize::new(0);

/// The terminating signal `ai` is ending of, 0 until one arrives ([`ending`]).
static ENDING: AtomicI32 = AtomicI32::new(0);

/// Marks `ai` as ending of `sig`, for a handler of terminating signals, and returns whether it
/// may end `ai` now. While a spawn is between its fork and its [`Group`], it may not: the last
/// such spawn to leave raises `sig` again once its group is held, and a spawn that begins after
/// this starts no program. Async-signal-safe.
pub fn ending(sig: libc::c_int) -> bool {
    ENDING.store(sig, Ordering::SeqCst);
    SPAWNING.load(Ordering::SeqCst) == 0
}

/// Spawns `command`, which [`own_group`] set up, and holds the group it leads, so that a
/// terminating signal that arrives at any point of this has [`kill_groups`] kill that group.
pub fn spawn_held(command: &mut Command) -> io::Result<(Child, Group)> {
    SPAWNING.fetch_add(1, Ordering::SeqCst);
    let spawned = (ENDING.load(Ordering::SeqCst) == 0).then(|| -> io::Result<_> {
        let mut child = command.spawn()?;
        let group = Group::hold(&child).inspect_err(|_| end(&mut child))?;
        Ok((child, group))
    });
    let last = SPAWNING.fetch_sub(1, Ordering::SeqCst) == 1;
    let sig = ENDING.load(Ordering::SeqCst);
    if last && sig != 0 {
        // SAFETY: raise takes a signal number; this one is a terminating signal a handler took.
        unsafe {
            libc::raise(sig);
        }
    }
    match spawned {
        Some(spawned) => spawned,
        // `ai` dies of the signal once the last spawn in flight holds its group.
        None => loop {
            thread::park();
        },
    }
}

/// The process group of a running child that [`own_group`] set up: until this is dropped,
/// [`kill_groups`] kills it with everything in it.
pub struct Group(&'static AtomicI32);

impl Group {
    /// Holds the process group `child` leads.
    fn hold(child: &Child) -> io::Result<Group> {
        let pgid = child.id() as i32;
        GROUPS
            .iter()
            .find(|g| {
                g.compare_exchange(0, pgid, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            })
            .map(Group)
            .ok_or_else(|| {
                io::Error::other(format!(
                    "ai runs {} programs in groups of their own already",
                    GROUPS.len()
                ))
            })
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.0.store(0, Ordering::SeqCst);
    }
}

/// Kills every process group a [`Group`] holds, with everything in it: for `ai`'s exit and its
/// handlers of terminating signals, as it is async-signal-safe.
pub fn kill_groups() {
    for g in &GROUPS {
        let pgid = g.load(Ordering::SeqCst);
        if pgid != 0 {
            // SAFETY: killpg is async-signal-safe and touches no memory, whatever the id. The id
            // is a child's group, held from the child's spawn until just after it is reaped.
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
}

/// Runs `command` with no input, in a process group of its own ([`own_group`]), for what it
/// prints to stdout, and to stderr if `command` pipes it; `None` if it has not ended within
/// `limit`, when it and everything it started are killed.
pub fn output(command: &mut Command, limit: Duration) -> io::Result<Option<Output>> {
    let deadline = Instant::now() + limit;
    own_group(command);
    let (mut child, _group) = spawn_held(command.stdin(Stdio::null()).stdout(Stdio::piped()))?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let left = || deadline.saturating_duration_since(Instant::now());
    // The output ends once the command and everything it started have let go of it.
    let (Ok(out), Ok(err)) = (stdout.recv_timeout(left()), stderr.recv_timeout(left())) else {
        end(&mut child);
        return Ok(None);
    };
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() >= deadline {
            end(&mut child);
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(10));
    };
    Ok(Some(Output {
        status,
        stdout: out?,
        stderr: err?,
    }))
}

/// Everything `pipe` gives until it ends, read on a thread of its own; nothing without a pipe.
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = match pipe {
            Some(mut p) => p.read_to_end(&mut bytes).map(|_| bytes),
            None => Ok(bytes),
        };
        let _ = tx.send(read);
    });
    rx
}

/// Kills `child` and everything it started in its process group, and reaps it.
fn end(child: &mut Child) {
    // SAFETY: killpg takes a process group id and a signal; the group is the child's own, made
    // at its spawn, and the child is not reaped yet, so the id still names it.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_command_prints_its_secret() {
        let out = printed("[backup] password-command", "printf 'a b\\n'", LIMIT).unwrap();
        assert_eq!(out, "a b\n");
    }

    #[test]
    fn a_failing_command_is_named_without_what_it_printed() {
        let e = printed("[backup] password-command", "echo hunter2; exit 7", LIMIT)
            .unwrap_err()
            .to_string();
        assert!(e.contains("`[backup] password-command = \"echo hunter2; exit 7\"` failed"));
        assert!(e.contains("exit status: 7"), "{e}");
    }

    #[test]
    fn a_command_that_hangs_is_stopped_with_what_it_started() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pid = tmp.path().join("pid");
        // What it starts in the background tells its pid; both would run for ten minutes.
        let command = format!("sleep 600 & echo $! > '{}'; sleep 600", pid.display());
        // A busy machine may stop the shell before it started anything: then again, with longer.
        let mut limit = Duration::from_millis(200);
        let started = loop {
            let began = Instant::now();
            let e = printed("[backup.remote] env-command", &command, limit)
                .unwrap_err()
                .to_string();
            assert!(
                began.elapsed() < Duration::from_secs(60),
                "it waited for the command: {:?}",
                began.elapsed()
            );
            assert!(e.contains("did not end within"), "{e}");
            if let Some(p) = fs::read_to_string(&pid)
                .ok()
                .and_then(|p| p.trim().parse().ok())
            {
                break p;
            }
            limit *= 2;
            assert!(limit < Duration::from_secs(60), "the shell never started");
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while !ended(started) {
            if Instant::now() >= deadline {
                // SAFETY: kill takes a pid and a signal; the pid is the sleep this test started.
                unsafe { libc::kill(started, libc::SIGKILL) };
                panic!("what the command started outlived it");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Whether process `pid` has ended: gone, or a zombie not yet reaped.
    fn ended(pid: libc::pid_t) -> bool {
        #[cfg(target_os = "linux")]
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
            return stat
                .rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'));
        }
        // SAFETY: kill with signal 0 sends nothing; it tells whether the process is there.
        unsafe { libc::kill(pid, 0) != 0 }
    }

    #[test]
    fn a_command_that_ends_but_leaves_its_output_open_is_stopped() {
        let began = Instant::now();
        let e = printed("k", "sleep 600 & echo x", Duration::from_millis(200)).unwrap_err();
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "it waited for what the command started: {:?}",
            began.elapsed()
        );
        assert!(e.to_string().contains("did not end within"), "{e}");
    }
}
