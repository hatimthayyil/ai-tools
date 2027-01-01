//! The agent's process: its start, its end, and that nothing of it stays when this program is gone.

use std::{
    io,
    process::{Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, ChildStdin, ChildStdout},
    task::JoinHandle,
    time::timeout,
};

use crate::Error;

/// How long an agent may take to end once its input has closed, which is how the protocol tells it to.
const GRACE: Duration = Duration::from_secs(5);

/// How long it may take to end once it has been sent SIGTERM, until it is killed.
const TERM: Duration = Duration::from_secs(3);

/// How long is waited for the rest of an output whose process has ended.
pub const REST: Duration = Duration::from_secs(2);

/// How much of the end of its error output is kept.
const KEPT: usize = 4096;

/// The program that ends the agent when nobody else can. It leads the agent's process group, so that
/// the group is there, and its id is no other group's, for as long as the guard is. Its input is held by
/// this program alone, and closes when the [`Process`] is dropped or this program ends, however that
/// comes. The agent's input closes at the same moment, so it has the same time to end by itself as in
/// [`Process::end`].
const GUARD: &str = "trap '' HUP INT TERM; read -r _; sleep 5; kill -TERM 0; sleep 3; kill -KILL 0";

/// A running agent, with whatever it started in its process group. Dropped before [`Process::end`]
/// has seen it out, it is left to the guard.
pub struct Process {
    child: Child,
    guard: Child,
    group: Pid,
}

/// The pipes of an agent.
pub struct Pipes {
    pub input: ChildStdin,
    pub output: ChildStdout,
    pub errors: Errors,
}

impl Process {
    /// Starts `command`.
    pub fn start(mut command: Command) -> Result<(Process, Pipes), Error> {
        let program = command.get_program().to_string_lossy().into_owned();
        // To the system, a missing directory is the same error as a missing program.
        if let Some(dir) = command.get_current_dir().filter(|dir| !dir.is_dir()) {
            return Err(Error::Directory(dir.to_path_buf()));
        }
        let failed = |program: &str, e: io::Error| Error::Start {
            program: program.to_owned(),
            cause: Arc::new(e),
        };
        let guard = tokio::process::Command::new("/bin/sh")
            .args(["-c", GUARD])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| failed("/bin/sh", e))?;
        let group = group(&guard).map_err(|e| failed("/bin/sh", e))?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let spawned = tokio::process::Command::from(command)
            .process_group(group.as_raw_pid())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) => {
                let _ = kill_process_group(group, Signal::KILL);
                return Err(match e.kind() {
                    io::ErrorKind::NotFound => Error::Missing(program),
                    _ => failed(&program, e),
                });
            }
        };
        let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (Some(input), Some(output), Some(errors)) = pipes else {
            unreachable!("all three were asked for");
        };
        let process = Process {
            child,
            guard,
            group,
        };
        let pipes = Pipes {
            input,
            output,
            errors: Errors::read(errors),
        };
        Ok((process, pipes))
    }

    /// Waits until the agent ends by itself.
    pub async fn exited(&mut self) {
        // An error is told by `end`, which waits again.
        let _ = self.child.wait().await;
    }

    /// Sees the agent out, whose input has been closed: it may take [`GRACE`] to end by itself, and is made
    /// to after that. What it leaves running is killed. Tells how it ended, and whether it was made to.
    pub async fn end(mut self) -> io::Result<(ExitStatus, bool)> {
        let (status, forced) = match timeout(GRACE, self.child.wait()).await {
            Ok(status) => (status?, false),
            Err(_) => {
                self.signal(Signal::TERM);
                let status = match timeout(TERM, self.child.wait()).await {
                    Ok(status) => status?,
                    Err(_) => {
                        self.signal(Signal::KILL);
                        self.child.wait().await?
                    }
                };
                (status, true)
            }
        };
        self.signal(Signal::KILL);
        // The group is the guard's until it has been waited for.
        self.guard.wait().await?;
        Ok((status, forced))
    }

    fn signal(&self, signal: Signal) {
        // The guard is in the group, so there is one to signal.
        let _ = kill_process_group(self.group, signal);
    }
}

/// The process group that `guard` leads.
fn group(guard: &Child) -> io::Result<Pid> {
    let id = guard.id().and_then(|id| i32::try_from(id).ok());
    id.and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("it has no process id"))
}

/// The end of an agent's error output, read as it comes, so that the agent never waits for a reader.
pub struct Errors {
    kept: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl Errors {
    fn read(mut errors: impl AsyncRead + Unpin + Send + 'static) -> Errors {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let to = kept.clone();
        let reader = tokio::spawn(async move {
            let mut piece = vec![0; KEPT];
            // An error ends it as the end does.
            while let Ok(n @ 1..) = errors.read(&mut piece).await {
                let mut kept = to.lock().unwrap_or_else(PoisonError::into_inner);
                kept.extend_from_slice(&piece[..n]);
                let over = kept.len().saturating_sub(KEPT);
                kept.drain(..over);
            }
        });
        Errors { kept, reader }
    }

    /// The last of them, once the agent has ended.
    pub async fn said(mut self) -> String {
        if timeout(REST, &mut self.reader).await.is_err() {
            self.reader.abort();
        }
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&kept).trim().to_owned()
    }
}
