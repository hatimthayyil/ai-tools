//! The process of a conversation: its start, its lines, its end, and the sync after each turn; and
//! beside it the program that ends it if this one is gone ([`super::guard`]).

use std::{
    env, fmt,
    fs::File,
    io,
    os::unix::fs::FileExt,
    process::{Command, ExitStatus, Stdio},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin},
    sync::{Mutex, mpsc, oneshot},
    task::{JoinSet, spawn_blocking},
    time::{Instant, sleep, sleep_until, timeout},
};

use super::{
    Limits, Shared, Why,
    place::{self, Place},
    state::ToStore,
};
use crate::{
    error,
    harness::{Env, Harness},
    pid::Process,
    settings_file::Homes,
};

/// How long a process may take to say that it listens. `ai thread resume` first asks the harness which
/// sessions run, for up to a minute.
const START: Duration = Duration::from_secs(90);

/// How long is waited for the rest once a process has ended, or has closed its input or its output: for
/// the lines it wrote last, or for its end.
const REST: Duration = Duration::from_secs(2);

/// How long a sync may take. It waits for its turn when another one writes to the thread.
const SYNC: Duration = Duration::from_secs(60);

/// The waits before each sync after a turn. The harness writes the turn's end to the session's file
/// some hundredths of a second after it tells it, and a busy machine takes longer.
const WAITS: [Duration; 5] = [
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_millis(1000),
    Duration::from_millis(2000),
];

/// How much of the end of a process's error output is told.
const SAID: u64 = 4096;

/// Of which thread the conversation is, and how it is run.
#[derive(Clone)]
pub struct Of {
    pub homes: Homes,
    pub ai: Arc<dyn Fn() -> Command + Send + Sync>,
    pub limits: Limits,
    pub project: String,
    pub thread: String,
}

/// Runs a conversation from its start to its end, and to the last sync after it.
pub async fn run(shared: Arc<Shared>, of: Of) {
    let started = start(&shared, &of).await;
    let mut syncs = JoinSet::new();
    match started {
        Err(e) => {
            shared.change(|s| s.over(Why::NotStarted, None, error::line(&e)));
        }
        Ok(started) => converse(&shared, &of, started, &mut syncs).await,
    }
    while syncs.join_next().await.is_some() {}
    shared.change(|s| s.finished());
}

/// A process that runs.
struct Started {
    place: Place,
    child: Child,
    process: Process,
    guard: Child,
    /// Its error output, to which it only adds. A file, as it can go on writing to one when this
    /// program has ended.
    errors: File,
    /// Told when its input takes no more.
    is_deaf: oneshot::Receiver<()>,
}

/// Starts `ai thread resume` for the thread's newest session, which becomes its harness.
async fn start(shared: &Shared, of: &Of) -> Result<Started> {
    let mut place = {
        let of = of.clone();
        spawn_blocking(move || place::find(&of.homes, &of.project, &of.thread)).await??
    };
    let Some(wire) = place.harness.adapter().wire() else {
        bail!(
            "Thread {}'s newest session is a {} one, and ai converses with no {1} session yet.",
            of.thread,
            place.harness
        );
    };
    let errors = tempfile::Builder::new().append(true).tempfile();
    let errors = errors.context("Cannot make a file for the session's errors.")?;
    // Without its name, so that it goes with the last process that has it open.
    let errors = errors.into_file();
    let mut resume = ai(of, &place);
    // Only its process: a sync can start `ai`'s own summariser, which may be set to use a key.
    remove(&mut resume, |name| wire.diverts(name));
    resume
        .args(["thread", "resume", &of.thread, "--harness"])
        .args([place.harness.name(), "--continue-only", "--"])
        .args(wire.args())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(errors.try_clone().context("Cannot share a file.")?);
    in_own_session(&mut resume);
    let mut child = tokio::process::Command::from(resume)
        .spawn()
        .context("Cannot start ai.")?;
    let input = child.stdin.take().context("The process has no input.")?;
    // Until it is sent something it does nothing, and ends when its input closes. So an error here
    // leaves nothing behind.
    let process = child.id().and_then(Process::of);
    let process = process.context("ai thread resume ended as it started.")?;
    let guard = guard(of, &place, process).context("Cannot start ai thread guard.")?;
    let (to, lines) = mpsc::unbounded_channel();
    let (deaf, is_deaf) = oneshot::channel();
    tokio::spawn(write(input, lines, deaf));
    let known = std::mem::take(&mut place.known);
    shared.change(|s| s.runs(process.id, wire, to, known));
    Ok(Started {
        place,
        child,
        process,
        guard,
        errors,
        is_deaf,
    })
}

/// A run of `ai` in the project's directory, with no variable that a harness sets for what it runs
/// inside a session: this program may have been started there, and the new session is not a part of
/// that one.
fn ai(of: &Of, place: &Place) -> Command {
    let mut ai = (of.ai)();
    ai.current_dir(&place.dir);
    let var: Env = &|name| env::var(name).ok();
    for harness in Harness::ALL {
        let adapter = harness.adapter();
        ai.env_remove(adapter.session_var());
        if let Some(wire) = adapter.wire().filter(|_| adapter.present(var)) {
            remove(&mut ai, |name| wire.sets(name));
        }
    }
    ai
}

/// Leaves out of `command`'s environment each variable that `is` holds of: of those it would inherit,
/// and of those that were set for it.
fn remove(command: &mut Command, is: impl Fn(&str) -> bool) {
    let set = command.get_envs().map(|(name, _)| name.to_os_string());
    let names: Vec<_> = env::vars_os().map(|(name, _)| name).chain(set).collect();
    for name in names {
        if name.to_str().is_some_and(&is) {
            command.env_remove(name);
        }
    }
}

/// Starts `ai thread guard` beside `process`. It waits for its input to close, which is when this
/// program is gone, or has seen the process end and lets go of it.
fn guard(of: &Of, place: &Place, process: Process) -> Result<Child> {
    let mut guard = ai(of, place);
    let ms = |d: Duration| d.as_millis().to_string();
    guard
        .args(["thread", "guard"])
        .args([process.id.to_string(), process.started.to_string()])
        .args([ms(of.limits.turn), ms(of.limits.stay)])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    in_own_session(&mut guard);
    Ok(tokio::process::Command::from(guard).spawn()?)
}

/// Has `command` run in a session of its own, away from this program's terminal: no signal of the
/// terminal reaches it, such as Ctrl-C, and nothing it runs can wait for an answer there.
fn in_own_session(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe, and the closure touches no other state.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
}

/// Writes each of `lines` to `input`, and closes it once there are no more. Told to `deaf` if the
/// process has closed it.
async fn write(
    mut input: ChildStdin,
    mut lines: mpsc::UnboundedReceiver<String>,
    deaf: oneshot::Sender<()>,
) {
    while let Some(mut line) = lines.recv().await {
        line.push('\n');
        if input.write_all(line.as_bytes()).await.is_err() {
            let _ = deaf.send(());
            return;
        }
    }
}

/// Takes in what the process says until it has ended, ends it if it stays too long, and tells of the
/// end.
async fn converse(shared: &Arc<Shared>, of: &Of, started: Started, syncs: &mut JoinSet<()>) {
    let Started {
        place,
        mut child,
        process,
        mut guard,
        errors,
        mut is_deaf,
    } = started;
    let store = Store {
        shared: shared.clone(),
        of: of.clone(),
        place,
        turn: Arc::default(),
    };
    let output = child.stdout.take().expect("its output is a pipe");
    let mut lines = BufReader::new(output).split(b'\n');
    let started = Instant::now();
    // From where on the errors are the harness's, and not `ai`'s as it started it.
    let mut listening_at = 0;
    let mut session = None;
    let mut exit: Option<io::Result<ExitStatus>> = None;
    let (mut is_silent, mut can_be_deaf) = (false, true);
    // When to stop waiting for the rest, once a part of the process has ended.
    let mut rest: Option<Instant> = None;
    let mut not_ready = None;
    // Why it was sent a signal to end, and when it is killed if it has not.
    let mut forced: Option<(Why, Instant)> = None;
    loop {
        let (idle, is_starting, overstays) = {
            let s = shared.inner();
            let idle = s.idle_since().map(|i| i + of.limits.idle);
            (idle, s.is_starting(), s.overstays(&of.limits))
        };
        let late = (is_starting && not_ready.is_none()).then_some(started + START);
        let force = match &forced {
            Some((_, kill)) => Some(*kill),
            None => overstays.as_ref().map(|(when, _)| *when),
        };
        tokio::select! {
            // The lines come first, so that a process that has ended is heard out.
            biased;
            line = lines.next_segment(), if !is_silent => match line {
                Ok(Some(line)) => {
                    let line = String::from_utf8_lossy(&line);
                    let heard = shared.change(|s| s.hear(&line));
                    for turn in heard.to_store {
                        syncs.spawn(store.clone().sync(turn));
                    }
                    if is_starting && !shared.inner().is_starting() {
                        // What `ai` or the harness warned of as it started.
                        let warned = said(&errors, 0);
                        if !warned.is_empty() {
                            shared.change(|s| s.trouble(warned));
                        }
                        listening_at = errors.metadata().map_or(0, |m| m.len());
                    }
                    if let Some(why) = heard.not_ready {
                        not_ready = Some(why);
                        shared.change(|s| s.close(Why::NotStarted));
                    }
                    let now = shared.inner().session().map(String::from);
                    if let Some(now) = now.filter(|now| session.as_ref() != Some(now)) {
                        store.hold(&now, process).await;
                        session = Some(now);
                    }
                }
                Ok(None) | Err(_) => {
                    is_silent = true;
                    rest.get_or_insert(Instant::now() + REST);
                }
            },
            status = child.wait(), if exit.is_none() => {
                exit = Some(status);
                rest = Some(Instant::now() + REST);
            }
            is_told = &mut is_deaf, if can_be_deaf => {
                can_be_deaf = false;
                // Not told, the input was closed by this side.
                if is_told.is_ok() {
                    rest.get_or_insert(Instant::now() + REST);
                }
            }
            () = at(rest) => match exit {
                Some(_) => break,
                None => {
                    rest = None;
                    shared.change(|s| s.close(Why::PipeClosed));
                }
            },
            () = at(idle) => shared.change(|s| s.close_idle(of.limits.idle)),
            () = at(late) => {
                not_ready = Some(format!(
                    "The session did not say within {} seconds that it listens.",
                    START.as_secs()
                ));
                shared.change(|s| s.close(Why::NotStarted));
            }
            () = at(force), if exit.is_none() => {
                let kill = Instant::now() + of.limits.stay;
                forced = match (forced.take(), overstays) {
                    (None, Some((_, why))) => {
                        process.signal(libc::SIGTERM);
                        Some((why, kill))
                    }
                    (Some((why, _)), _) => {
                        process.signal(libc::SIGKILL);
                        Some((why, kill))
                    }
                    (None, None) => None,
                };
            }
        }
        if is_silent && exit.is_some() {
            break;
        }
    }
    let said = said(&errors, listening_at);
    let how = match exit {
        Some(Ok(status)) => status.to_string(),
        Some(Err(e)) => e.to_string(),
        None => "it is not known how".into(),
    };
    let is_starting = shared.inner().is_starting();
    let said = match not_ready {
        Some(why) if said.is_empty() => why,
        Some(why) => format!("{why} {said}"),
        None if is_starting && said.is_empty() => format!("ai thread resume ended: {how}."),
        None => said,
    };
    let forced = forced.map(|(why, _)| why);
    let cut = shared.change(|s| s.over(Why::Died(how), forced, said));
    if let Some(turn) = cut {
        syncs.spawn(store.sync(turn));
    }
    // Its input is closed with it, and it sees that the process is gone.
    let _ = guard.wait().await;
}

/// Waits until `when`, for ever when there is none.
async fn at(when: Option<Instant>) {
    match when {
        Some(when) => sleep_until(when).await,
        None => std::future::pending().await,
    }
}

/// The last lines of `errors` from `start` on.
fn said(errors: &File, start: u64) -> String {
    let end = errors.metadata().map_or(0, |m| m.len());
    let start = start.max(end.saturating_sub(SAID));
    let mut bytes = vec![0; end.saturating_sub(start) as usize];
    match errors.read_exact_at(&mut bytes, start) {
        Ok(()) => String::from_utf8_lossy(&bytes).trim().to_string(),
        Err(e) => format!("Its errors cannot be read: {e}"),
    }
}

/// A sync that has not ended in time, and is left to end.
#[derive(Debug)]
struct Late;

impl fmt::Display for Late {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "ai thread sync has not ended after {} seconds.",
            SYNC.as_secs()
        )
    }
}

impl std::error::Error for Late {}

/// What brings a conversation's turns into its thread.
#[derive(Clone)]
struct Store {
    shared: Arc<Shared>,
    of: Of,
    place: Place,
    /// Held by the sync that runs: one at a time, in the order of the turns.
    turn: Arc<Mutex<()>>,
}

impl Store {
    /// Has `process` hold `session`, the one that the conversation is in now.
    async fn hold(&self, session: &str, process: Process) {
        let (of, harness, session) = (self.of.clone(), self.place.harness, session.to_string());
        let held =
            spawn_blocking(move || place::hold(&of.homes, &of.project, harness, &session, process));
        if let Err(e) = held.await.map_err(Into::into).and_then(|held| held) {
            self.shared.change(|s| s.trouble(error::line(&e)));
        }
    }

    /// Copies `turn`, which has ended, into the thread, and tells whether it is there.
    async fn sync(self, turn: ToStore) {
        let _turn = self.turn.lock().await;
        let stored = match &turn.session {
            Some(session) => self.sync_until_there(session, &turn).await,
            None => Err("The harness did not say which session this is.".into()),
        };
        self.shared.change(|s| s.stored(turn.turn, stored));
    }

    /// Syncs until the thread has the last of `turn`, for as many times as there are [`WAITS`]. A turn
    /// with nothing in it is looked for by no entry, and synced twice.
    async fn sync_until_there(&self, session: &str, turn: &ToStore) -> Result<(), String> {
        let mut why = "The session's file does not have the last of it.".to_string();
        for (k, wait) in WAITS.into_iter().enumerate() {
            sleep(wait).await;
            match self.sync_once(session, turn.last.as_deref()).await {
                Ok(true) if turn.is_mid_text => {
                    return Err("The text that was being written when it ended is lost.".into());
                }
                Ok(true) if turn.last.is_some() || k > 0 => return Ok(()),
                Ok(_) => {}
                // Another beside one that has not ended would only wait for it.
                Err(e) if e.is::<Late>() => return Err(e.to_string()),
                Err(e) => why = error::line(&e),
            }
        }
        Err(why)
    }

    /// Runs `ai thread sync`; whether the thread has the entry `last` then, if there is one.
    async fn sync_once(&self, session: &str, last: Option<&str>) -> Result<bool> {
        let harness = self.place.harness;
        let mut sync = ai(&self.of, &self.place);
        sync.args(["thread", "sync", "--harness", harness.name()])
            .args(["--session", session])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let sync = tokio::process::Command::from(sync)
            .spawn()
            .context("Cannot start ai.")?
            .wait_with_output();
        let done = timeout(SYNC, sync).await.map_err(|_| Late)??;
        if !done.status.success() {
            bail!(
                "ai thread sync failed: {}",
                String::from_utf8_lossy(&done.stderr).trim()
            );
        }
        let Some(last) = last.map(String::from) else {
            return Ok(true);
        };
        let (of, session) = (self.of.clone(), session.to_string());
        spawn_blocking(move || {
            place::has(&of.homes, &of.project, &of.thread, harness, &session, &last)
        })
        .await?
    }
}
