//! Commands run with a time limit: those a setting names to print a secret, a password or an
//! API key, and Claude Code's listing of its sessions. Each runs with no input and is ended,
//! with everything it started, if it takes too long, so a command that waits for someone to
//! answer it can't hold up everything after it.

use std::{
    io::{self, Read},
    os::unix::process::CommandExt,
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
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

/// Runs `command` with no input, in a process group of its own, for what it prints to stdout,
/// and to stderr if `command` pipes it; `None` if it has not ended within `limit`, when it and
/// everything it started are killed.
pub fn output(command: &mut Command, limit: Duration) -> io::Result<Option<Output>> {
    let deadline = Instant::now() + limit;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()?;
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
        let mark = tmp.path().join("alive");
        let command = format!("(sleep 2; touch '{}') & sleep 30", mark.display());
        let began = Instant::now();
        let e = printed(
            "[backup.remote] env-command",
            &command,
            Duration::from_millis(200),
        )
        .unwrap_err()
        .to_string();
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        assert!(e.contains("did not end within 0 seconds"), "{e}");
        thread::sleep(Duration::from_millis(2300));
        assert!(!mark.exists(), "what the command started outlived it");
    }

    #[test]
    fn a_command_that_ends_but_leaves_its_output_open_is_stopped() {
        let began = Instant::now();
        let e = printed("k", "sleep 30 & echo x", Duration::from_millis(200)).unwrap_err();
        assert!(began.elapsed() < Duration::from_secs(2));
        assert!(e.to_string().contains("did not end within"), "{e}");
    }
}
