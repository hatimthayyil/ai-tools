//! `ai server`, and how a command of `ai` gets to the server that is to own the store. The crate
//! `ai-server` holds the server itself.

mod cli;
mod client;

use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use ai_server::{
    client::{Client, Error},
    server::{self, FINISHING, Harnesses, Server},
    service::{SERVICE, Service},
    summaries::Setup,
};
use anyhow::{Context, Result, anyhow, bail};

pub use self::{
    cli::Cli,
    client::{client, client_as_found, client_of},
};
use crate::{
    file::{self, AtPath, pretty},
    harness::codex::rules,
    ingest, memory,
    pid::Process,
    settings_file::{HOME_VAR, Homes},
    snapshots,
};

/// The version of this `ai`.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long `ai server` waits for a server to say what it is.
const ANSWER: Duration = Duration::from_secs(5);

/// How long it waits for one to stop: a while longer than a server may take.
const STOP: Duration = FINISHING.saturating_add(Duration::from_secs(5));

/// The lock that a command holds in `~/.ai` while it installs or uninstalls the service.
const INSTALLING: &str = "server-install.lock";

/// The file in `~/.ai` that says that the user uninstalled the service, so that no command but
/// `ai server install` installs it again.
const UNINSTALLED: &str = "server-uninstalled";

/// An `ai`, as it looks for a server or installs one: this one, but for tests.
pub struct Program {
    pub version: String,
    /// Its file.
    pub path: PathBuf,
    /// The `PATH` that it runs with.
    pub search_path: OsString,
}

impl Program {
    fn this() -> Result<Program> {
        Ok(Program {
            version: VERSION.to_owned(),
            path: env::current_exe().context("Cannot find this program.")?,
            search_path: env::var_os("PATH").unwrap_or_default(),
        })
    }

    /// The program that a service is to run to run this `ai`: the one on `PATH`, where that is this
    /// program, as it goes on to name the later versions that are installed there; else this program.
    fn to_run(&self) -> PathBuf {
        let beside = self.path.with_file_name("ai");
        on_path(&self.search_path)
            .find(|ai| is_same_program(ai, &self.path))
            .unwrap_or(match beside.is_file() {
                true => beside,
                false => self.path.clone(),
            })
    }
}

/// Every `ai` on `path`, first to last.
fn on_path(path: &OsStr) -> impl Iterator<Item = PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join("ai"))
        .filter(|ai| ai.is_absolute() && ai.is_file())
}

/// The paths on `PATH` by which this `ai` is installed, first to last.
pub(crate) fn installed() -> Result<Vec<PathBuf>> {
    Ok(client::installed(&Program::this()?).collect())
}

/// Whether the programs `a` and `b` are one `ai`: in one folder, links followed. The Nix package wraps
/// the program in a script beside it, so the files can differ.
fn is_same_program(a: &Path, b: &Path) -> bool {
    let folder = |p: &Path| Some(fs::canonicalize(p).ok()?.parent()?.to_path_buf());
    folder(a).is_some_and(|a| folder(b) == Some(a))
}

/// Whether the program at `path` is this `ai`.
pub(crate) fn is_this(path: &Path) -> bool {
    env::current_exe().is_ok_and(|this| is_same_program(path, &this))
}

/// Starts the server for `homes` in this process, as [`server::start`] says.
pub fn start(homes: &Homes) -> Result<Server> {
    start_with(homes, memory::setup(homes))
}

/// [`start`], with `summaries` in place of the summariser that the user's settings name.
pub fn start_with(homes: &Homes, summaries: Setup) -> Result<Server> {
    let snapshots = snapshots::load(homes)?;
    let harnesses = Harnesses {
        ingest: ingest::setup(homes),
        ..Harnesses::none()
    };
    server::start_with(&homes.machine, VERSION, snapshots, summaries, harnesses)
}

/// The client of the server for `homes`. The data folder is `~/.ai`, not `~/ai`, which git carries
/// to other machines.
fn connect(homes: &Homes) -> Result<Client> {
    Client::new(&homes.machine).context("Cannot start a client of the server")
}

/// The client of the server that runs for `homes`; an error where none does. Unlike [`client()`], it
/// starts none and installs no service, for a command that runs by itself.
pub fn client_of_running(homes: &Homes) -> Result<Client> {
    let client = connect(homes)?;
    // Looked up first, because a request would start a server where a service manager listens.
    match client.holder()? {
        Some(_) => Ok(client),
        None => Err(told(Error::NoServer(homes.machine.clone()), None)),
    }
}

/// The service of the server for `homes`; `None` where `AI_HOME` says where they are, as the service
/// looks in the user's home alone.
fn service(homes: &Homes) -> Option<Service> {
    if env::var_os(HOME_VAR).is_some() || homes.machine != Homes::at(&homes.home).machine {
        return None;
    }
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| homes.home.join(".config"));
    Some(Service::new("systemctl", &homes.home, &config))
}

/// A server that [`stop`] ended.
struct Stopped {
    process_id: u32,
    /// Whether it did not answer, and so was sent SIGTERM.
    by_signal: bool,
}

/// Stops the server that `client` asks and waits until it has ended; `None` with no server. One that
/// has the data folder but does not answer, as one whose socket another program took, gets SIGTERM.
/// It is an error where that one is in another PID namespace, as its process id means another here.
fn stop(client: &Client) -> Result<Option<Stopped>> {
    // Looked up first, because a request would start a server where a service manager listens.
    let Some(holder) = client.holder()? else {
        return Ok(None);
    };
    let process_id = holder.process_id;
    let mut by_signal = false;
    if !holder.is_stopping {
        match client.identity(ANSWER) {
            Ok(server) => client.stop(server.process_id, STOP)?,
            Err(Error::NotListening { .. } | Error::TimedOut(_) | Error::Unanswered(_)) => {
                if !holder.is_in_our_namespace {
                    bail!(
                        "The server, process {process_id} of another container or sandbox, does not \
                         answer. Stop it there: `ai server stop`."
                    );
                }
                // A second signal would cut off the requests of one that has begun to stop meanwhile.
                if client.holder()? == Some(holder)
                    && let Some(process) = Process::of(process_id)
                {
                    process.signal(libc::SIGTERM);
                    by_signal = true;
                }
            }
            Err(Error::NoServer(_) | Error::Stopping { .. }) => {}
            Err(e) => return Err(told(e, None)),
        }
    }
    client.wait_until_stopped(process_id, STOP)?;
    Ok(Some(Stopped {
        process_id,
        by_signal,
    }))
}

/// Installs `service` to run `program` and starts it, in place of the server that `client` asks. The
/// caller holds [`installing`].
fn install(homes: &Homes, client: &Client, service: &Service, program: &Path) -> Result<()> {
    service.install(program)?;
    stop(client)?;
    service.start()?;
    let uninstalled = homes.machine.join(UNINSTALLED);
    match fs::remove_file(&uninstalled) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e).at(&uninstalled),
        _ => Ok(()),
    }
}

/// Uninstalls `service` until the user installs it again; `false` where it was not installed.
pub fn uninstall(homes: &Homes, service: &Service) -> Result<bool> {
    let _lock = installing(homes)?;
    let is_supported = service.is_supported()?;
    // First, so that a failure after it does not lose what the user chose.
    file::replace(&homes.machine.join(UNINSTALLED), b"")?;
    Ok(is_supported && service.uninstall()?)
}

/// The lock on installing and uninstalling the service, so that commands do it one after another.
fn installing(homes: &Homes) -> Result<file::Lock> {
    fs::create_dir_all(&homes.machine).at(&homes.machine)?;
    file::lock(&homes.machine.join(INSTALLING))
}

/// `e` as `ai` tells it, for the server that `service` runs if it is installed.
pub(crate) fn told(e: Error, service: Option<&Service>) -> anyhow::Error {
    let nothing_answered = matches!(
        e,
        Error::NoServer(_) | Error::TimedOut(_) | Error::Unanswered(_)
    );
    if nothing_answered && service.is_some_and(failed) {
        return anyhow!(
            "The server cannot start: its service, {SERVICE}, failed. `journalctl --user --unit \
             {SERVICE}` shows why."
        );
    }
    match e {
        Error::NoServer(folder) => anyhow!(
            "No server runs for {}. `ai server run` starts one.",
            pretty(&folder)
        ),
        Error::Unreachable { socket, cause } => {
            rules::refusal("the connection to ai's server at", &socket, &cause)
                .unwrap_or_else(|| Error::Unreachable { socket, cause }.into())
        }
        e => e.into(),
    }
}

/// Whether `service` failed to start a server; `false` too where its manager cannot tell, as this only
/// adds to an error.
fn failed(service: &Service) -> bool {
    service.is_supported().unwrap_or(false) && service.has_failed().unwrap_or(false)
}
