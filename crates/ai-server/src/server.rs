//! The server's process: one for each data folder, from its start to a clean stop.

use std::{
    env, fs, io,
    mem::MaybeUninit,
    os::unix::net::UnixListener as StdListener,
    path::{Path, PathBuf},
    pin::pin,
    process, ptr,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use tokio::{
    net::UnixListener,
    runtime::{Builder, Runtime},
    signal::unix::{Signal, SignalKind, signal},
    sync::{Notify, oneshot, watch},
    task::JoinHandle,
    time::sleep,
};

use crate::{
    Snapshots,
    api::Identity,
    conversations::{self, Conversations, Ground},
    ingest, lock,
    routes::{self, Connection, Shared},
    socket,
    store::{self, Store, place},
    summaries::{Setup, Summaries},
};

/// How long a server that stops goes on for the requests in flight. It is to outlast a write to the
/// store, and to keep neither a logout nor a newer server waiting on a client that says nothing.
pub const FINISHING: Duration = Duration::from_secs(10);

/// How long the work of requests that were cut off may still run where nothing can interrupt it, such as
/// a write to the store. The process ends then, and the store keeps the whole of a write or none of it.
const CUT_OFF: Duration = Duration::from_secs(1);

/// What a server is handed of the harnesses, which it knows only by their names.
pub struct Harnesses {
    /// Those that it converses with.
    pub conversations: conversations::Harnesses,
    /// What it reads their sessions with, or why it reads none.
    pub ingest: ingest::Setup,
}

impl Harnesses {
    /// That of a server that holds no conversation and reads no session.
    pub fn none() -> Harnesses {
        Harnesses {
            conversations: conversations::Harnesses::none(),
            ingest: ingest::Setup::none(),
        }
    }
}

/// Runs the server for `data_folder` as this process's own work: as [`start`] does, but until one of the
/// [`StopSignals`] too, and on the socket that a service manager passed to the process, if one did. It
/// returns once the server has ended. A second one but SIGHUP cuts off the requests in flight, which is an
/// error.
///
/// `ready` runs once the server takes connections.
///
/// The process must have no handler of its own for those signals: it would run as well. This changes the
/// environment, so no other thread may run yet.
pub fn run(
    data_folder: &Path,
    version: &str,
    snapshots: Snapshots,
    summaries: Setup,
    harnesses: Harnesses,
    ready: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let passed = socket::passed(&socket::path(data_folder))?;
    let server = start_on(
        passed,
        data_folder,
        version,
        snapshots,
        summaries,
        harnesses,
    )?;
    let signals = {
        let _entered = server.runtime().enter();
        StopSignals::new().context("Cannot handle signals")?
    };
    ready()?;
    server.stop_on(signals)
}

/// Starts the server for `data_folder` in this process, making the folder if it is missing. It listens
/// once this returns, and goes on until the [`Server`] is stopped or a client asks it to stop. It then
/// takes no new connection and answers the requests in flight; one that is not answered within
/// [`FINISHING`] is cut off, which is an error.
///
/// `version` is that of `ai`. `snapshots` says where the store is written out as text, and how often.
/// `summaries` says what writes the summaries of the memory, and when. This server holds no conversations
/// and reads no sessions; one of [`start_with`] does.
///
/// A process may run servers for several data folders. Neither this nor what the [`Server`] does may be
/// called inside a tokio runtime.
pub fn start(
    data_folder: &Path,
    version: &str,
    snapshots: Snapshots,
    summaries: Setup,
) -> Result<Server> {
    let none = Harnesses::none();
    start_on(None, data_folder, version, snapshots, summaries, none)
}

/// [`start`], for a server that converses with `harnesses` and reads their sessions. Before it has stopped,
/// it ends each that runs.
pub fn start_with(
    data_folder: &Path,
    version: &str,
    snapshots: Snapshots,
    summaries: Setup,
    harnesses: Harnesses,
) -> Result<Server> {
    start_on(None, data_folder, version, snapshots, summaries, harnesses)
}

/// Starts a server on the socket `passed` to this process, else on one of its own.
fn start_on(
    passed: Option<StdListener>,
    data_folder: &Path,
    version: &str,
    snapshots: Snapshots,
    summaries: Setup,
    harnesses: Harnesses,
) -> Result<Server> {
    fs::create_dir_all(data_folder)
        .with_context(|| format!("Cannot make {}", data_folder.display()))?;
    let store = Store::open(data_folder, &place::of(data_folder)?, &snapshots.folder)?;
    let store = store::Shared::new(store, snapshots)
        .context("Cannot start the thread that takes snapshots")?;
    let ingest = Arc::new(harnesses.ingest);
    let ground = Ground {
        setup: ingest.clone(),
        store: store.store(),
        archive: store.archive(),
    };
    let shared = Shared {
        identity: Identity {
            version: version.to_owned(),
            program: env::current_exe().context("Cannot find this program")?,
            process_id: process::id(),
        },
        data_folder: data_folder.to_path_buf(),
        started: Timestamp::now(),
        summaries: Summaries::start(summaries, store.store(), data_folder)
            .context("Cannot start the thread that has summaries written")?,
        store,
        conversations: Conversations::new(harnesses.conversations, ground, version),
        ingest,
        stop: Arc::new(Notify::new()),
        stopping: watch::Sender::new(false),
    };
    let runtime = Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Cannot start the server's runtime")?;
    let listener = {
        let _entered = runtime.enter();
        match passed {
            Some(listener) => UnixListener::from_std(listener)?,
            None => socket::listen(&socket::path(data_folder))?,
        }
    };
    let stop = shared.stop.clone();
    let serving = runtime.spawn(serve(listener, Arc::new(shared)));
    Ok(Server {
        running: Some((runtime, serving)),
        stop,
        data_folder: data_folder.to_path_buf(),
    })
}

/// A server that runs in this process. Dropped, it stops as by [`Server::stop`].
pub struct Server {
    /// `None` once its end has been waited for.
    running: Option<(Runtime, JoinHandle<Result<()>>)>,
    /// Tells it to stop.
    stop: Arc<Notify>,
    data_folder: PathBuf,
}

impl Server {
    /// Has it stop, and returns once it has ended. It has let go of its data folder then, so another may
    /// start for it. It is an error if work that was cut off still has the folder, and none that a client
    /// had it stop before.
    pub fn stop(mut self) -> Result<()> {
        self.end()
    }

    fn end(&mut self) -> Result<()> {
        let Some((runtime, serving)) = self.running.take() else {
            return Ok(());
        };
        self.stop.notify_one();
        let ended = runtime.block_on(serving);
        runtime.shutdown_timeout(CUT_OFF);
        ended.context("The server failed")??;
        // A write whose client gave up can go on after the last request was answered.
        let holder = lock::holder(&self.data_folder)?;
        if holder.is_some_and(|holder| holder.process_id == process::id()) {
            bail!(
                "The server stopped, but a write that it cut off still has {}.",
                self.data_folder.display()
            );
        }
        Ok(())
    }

    /// Waits until it has ended, and has it stop at the first of `signals`.
    fn stop_on(mut self, mut signals: StopSignals) -> Result<()> {
        let (runtime, mut serving) = self.running.take().expect("it was not waited for");
        let ended = runtime.block_on(async {
            tokio::select! {
                ended = &mut serving => return ended.context("The server failed")?,
                () = signals.next() => self.stop.notify_one(),
            }
            tokio::select! {
                ended = &mut serving => ended.context("The server failed")?,
                () = signals.hurry() => {
                    bail!("Stopped by a second signal, before every request was answered.")
                }
            }
        });
        runtime.shutdown_timeout(CUT_OFF);
        ended
    }

    fn runtime(&self) -> &Runtime {
        &self.running.as_ref().expect("it was not waited for").0
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Err(e) = self.end() {
            eprintln!("{e:#}");
        }
    }
}

/// Serves until told to stop, then until the requests in flight are answered and the conversations have
/// ended, or had their time to: a request for the events of one is answered only then. One that waits for a
/// change is answered at once. The store has the lock of the data folder, so a write that is cut off here
/// keeps the next server out until it is done.
async fn serve(listener: UnixListener, shared: Arc<Shared>) -> Result<()> {
    let (stop, stopped) = oneshot::channel::<()>();
    let mut serving = pin!(
        axum::serve(
            listener,
            routes::router(shared.clone()).into_make_service_with_connect_info::<Connection>()
        )
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .into_future()
    );
    tokio::select! {
        ended = &mut serving => return ended.context("The server failed"),
        () = shared.stop.notified() => {}
    }
    // Only what others are told depends on it, not the stop.
    if let Err(e) = lock::note_stopping(&shared.data_folder) {
        eprintln!("Cannot note in the lock that the server stops: {e}");
    }
    drop(stop);
    shared.stopping.send_replace(true);
    let finished = async { tokio::join!(&mut serving, shared.conversations.end()).0 };
    tokio::select! {
        ended = finished => ended.context("The server failed"),
        () = sleep(FINISHING) => bail!(
            "Stopped {} s after it was asked to, before every request was answered.",
            FINISHING.as_secs()
        ),
    }
}

/// The signals that stop the server: SIGTERM, SIGINT, and SIGHUP, which a closed terminal sends. A SIGHUP
/// that is ignored when the server starts stays so, as `nohup` asks. Closing a terminal can send several.
struct StopSignals {
    terminate: Signal,
    interrupt: Signal,
    hangup: Option<Signal>,
}

impl StopSignals {
    fn new() -> io::Result<StopSignals> {
        Ok(StopSignals {
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
            hangup: match is_ignored(libc::SIGHUP)? {
                true => None,
                false => Some(signal(SignalKind::hangup())?),
            },
        })
    }

    /// The first signal, which starts the stop.
    async fn next(&mut self) {
        tokio::select! {
            _ = self.terminate.recv() => {}
            _ = self.interrupt.recv() => {}
            Some(_) = async { self.hangup.as_mut()?.recv().await } => {}
        }
    }

    /// A signal after the first, which cuts off the requests in flight: any but SIGHUP.
    async fn hurry(&mut self) {
        tokio::select! {
            _ = self.terminate.recv() => {}
            _ = self.interrupt.recv() => {}
        }
    }
}

/// Whether this process ignores `signal`.
fn is_ignored(signal: libc::c_int) -> io::Result<bool> {
    let mut current = MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: a null new action only reads the current one into `current`.
    if unsafe { libc::sigaction(signal, ptr::null(), current.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: sigaction succeeded, so it filled `current`.
    Ok(unsafe { current.assume_init() }.sa_sigaction == libc::SIG_IGN)
}
