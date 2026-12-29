//! The server's process: one for each data folder, from its start to a clean stop.

use std::{
    env, fs, io, mem::MaybeUninit, os::unix::net::UnixListener as StdListener, path::Path,
    pin::pin, ptr, sync::Arc, time::Duration,
};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use tokio::{
    net::UnixListener,
    runtime::Builder,
    signal::unix::{Signal, SignalKind, signal},
    sync::{Notify, oneshot},
    time::sleep,
};

use crate::{
    api::Status,
    lock,
    routes::{self, Shared},
    socket,
};

/// How long a server that stops goes on for the requests in flight. It is to outlast a write to the
/// store, and to keep neither a logout nor a newer server waiting on a client that says nothing.
pub const FINISHING: Duration = Duration::from_secs(10);

/// How long the work of requests that were cut off may still run where nothing can interrupt it, such as
/// a write to the store. The process ends then, and the store keeps the whole of a write or none of it.
const CUT_OFF: Duration = Duration::from_secs(1);

/// Runs the server for `data_folder`, making the folder if it is missing, until one of the [`StopSignals`]
/// or a client asks it to stop. It then takes no new connection, and returns once the requests in flight
/// are answered. One that is not within [`FINISHING`] is cut off, and so is each at a second signal but SIGHUP;
/// either is an error.
///
/// It listens on the socket that a service manager passed to it, else on one of its own.
///
/// `version` is that of `ai`. `ready` runs once the server takes connections.
///
/// The process must have no handler of its own for the two signals: it would run as well.
pub fn run(data_folder: &Path, version: &str, ready: impl FnOnce() -> Result<()>) -> Result<()> {
    fs::create_dir_all(data_folder)
        .with_context(|| format!("Cannot make {}", data_folder.display()))?;
    let _lock = lock::take(data_folder)?;
    let passed = socket::passed(&socket::path(data_folder))?;
    let status = Status {
        version: version.to_owned(),
        program: env::current_exe().context("Cannot find this program")?,
        data_folder: data_folder.to_path_buf(),
        process_id: std::process::id(),
        started: Timestamp::now(),
    };
    let shared = Shared {
        status,
        stop: Notify::new(),
    };
    let runtime = Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Cannot start the server's runtime")?;
    let ended = runtime.block_on(serve(data_folder, passed, shared, ready));
    runtime.shutdown_timeout(CUT_OFF);
    ended
}

async fn serve(
    data_folder: &Path,
    passed: Option<StdListener>,
    shared: Shared,
    ready: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let shared = Arc::new(shared);
    let mut signals = StopSignals::new().context("Cannot handle signals")?;
    let listener = match passed {
        Some(listener) => UnixListener::from_std(listener)?,
        None => socket::listen(&socket::path(data_folder))?,
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let mut serving = pin!(
        axum::serve(listener, routes::router(shared.clone()))
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .into_future()
    );
    ready()?;
    tokio::select! {
        ended = &mut serving => return ended.context("The server failed"),
        () = signals.next() => {}
        () = shared.stop.notified() => {}
    }
    // Only what others are told depends on it, not the stop.
    if let Err(e) = lock::note_stopping(data_folder) {
        eprintln!("Cannot note in the lock that the server stops: {e}");
    }
    drop(stop);
    tokio::select! {
        ended = &mut serving => ended.context("The server failed"),
        () = signals.hurry() => bail!("Stopped by a second signal, before every request was answered."),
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
