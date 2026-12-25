//! `ai backup`: every harness's transcripts backed up with restic, which `ai` runs as a program.
//!
//! A run backs up each harness's folders ([`harness::HARNESSES`], under each harness's default
//! folder) and the folders `[backup] extra-folders` names, each where it really sits, into the
//! local repository as one snapshot of this machine ([`host`]). A harness's database, and each
//! database of a folder of them, goes in as a copy made first ([`db`]), never as the file its
//! harness is writing. With `[backup.remote]`, the run then copies every snapshot the remote
//! repository lacks into it. Nothing is ever forgotten or pruned.
//!
//! What a reader took of a harness's file is read back from the file while it still holds it,
//! else from the repositories ([`read`]); `ai thread backup` tells where the bytes every thread
//! read are.
//!
//! One run goes at a time, under `~/.ai/backup.lock`; a second waits for the first. Each run
//! leaves what it did in `~/.ai/backup.json`, and its start in `~/.ai/backup-started` until then, so
//! `ai backup status` tells of a run that failed or was stopped and had no terminal to say so on:
//! one `ai backup watch` made, or one a session's end started. A check holds the same lock, and
//! `~/.ai/backup-check.lock` too, by which `status` tells it from a run. One `ai backup watch` goes
//! at a time, holding `~/.ai/backup-watch.lock` while it lasts; `status` tells by that lock whether
//! one is running.

pub mod config;
pub mod db;
pub mod harness;
pub mod read;
pub mod restic;

use std::{
    collections::BTreeSet,
    convert::Infallible,
    ffi::CStr,
    fs,
    io::{self, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{self, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

pub use self::config::Config;
use self::{
    config::Remote,
    harness::{HARNESSES, Kind},
    restic::{Password, Repo},
};
use crate::{
    command::{self, LIMIT},
    error,
    file::{self, AtPath, human, pretty},
    settings_file::Homes,
};

/// The lock a run holds, and a check, in `~/.ai`.
const LOCK: &str = "backup.lock";
/// The lock a check holds beside [`LOCK`], in `~/.ai`.
const CHECK_LOCK: &str = "backup-check.lock";
/// The lock `ai backup watch` holds while it lasts, in `~/.ai`.
const WATCH_LOCK: &str = "backup-watch.lock";
/// The local repository's password, in `~/.ai`, while no `password-command` names another.
const KEY: &str = "backup.key";
/// The folder of the databases' copies, in `~/.ai`.
const STAGING: &str = "backup-staging";
/// What the last run did, in `~/.ai`.
const STATE: &str = "backup.json";
/// When the run began that has not ended yet, in `~/.ai`; left there by one that was stopped. It is
/// no part of [`STATE`]: an earlier `ai` refuses a state with a field it does not know, and then
/// backs up nothing.
const STARTED: &str = "backup-started";

#[derive(Args)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "back up what every harness wrote since the last run, once.")]
    Run,
    #[command(about = "run again and again, [backup] every apart; its service runs this.")]
    Watch,
    #[command(about = "what is backed up, where to, and how the last run went.")]
    Status,
    #[command(
        about = "have restic check the local repository, and the remote one if set.",
        after_help = "It waits for a run in progress to end, and a run waits for it. It locks the repository against no other restic: one you run by hand, or another machine writing to the remote, may make it report an error where there is none. So may the restic of a run whose ai alone was killed: it goes on without ai's lock. Check again once they have ended."
    )]
    Check {
        #[arg(long, help = "read and verify every byte the repositories hold")]
        read_data: bool,
    },
}

impl Cli {
    pub fn exec(self) -> Result<ExitCode> {
        let homes = Homes::user()?;
        let mut out = io::stdout().lock();
        match self.command {
            Command::Run => run(&homes, &mut out).map(|()| ExitCode::SUCCESS),
            Command::Watch => watch(&homes, &mut out, &mut io::stderr()).map(|n| match n {}),
            Command::Status => status(&homes, &mut out),
            Command::Check { read_data } => check(&homes, &mut out, read_data),
        }
    }
}

/// What the last run did: `~/.ai/backup.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct State {
    /// When the last run ended.
    pub ran: Option<Timestamp>,
    /// When the last run that met no problem ended.
    pub ok: Option<Timestamp>,
    /// The last run's problem.
    pub error: Option<String>,
    /// The newest snapshot a run made in the local repository.
    pub snapshot: Option<String>,
    /// The last copy to a remote repository that went through.
    pub copied: Option<Copied>,
}

/// A copy to a remote repository that went through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Copied {
    /// The repository, as [`restic::shown`] prints it.
    pub remote: String,
    /// The local repository's newest snapshot then.
    pub snapshot: Option<String>,
}

impl State {
    /// The state `file` holds; the default without the file.
    pub fn load(file: &Path) -> Result<State> {
        let text = match fs::read(file) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
            Err(e) => return Err(e).at(file),
        };
        serde_json::from_slice(&text).map_err(|e| {
            anyhow!(
                "{} is no record of a run ({e}). Delete it: the next run writes it again.",
                pretty(file)
            )
        })
    }

    fn save(&self, file: &Path) -> Result<()> {
        let mut json = serde_json::to_vec_pretty(self)?;
        json.push(b'\n');
        file::replace(file, &json)
    }
}

/// A place to back up: what stands there, or a database or a folder of them to copy first.
struct Place {
    /// Where its harness or the settings name it.
    path: PathBuf,
    kind: Kind,
    /// Whether `[backup] extra-folders` names it.
    named: bool,
}

/// Everything to back up: each harness's places under its default folder, in [`HARNESSES`]
/// order, then the folders the settings name. No environment variable counts, so the service
/// and a command run from any shell back up the same folders.
fn places(homes: &Homes, cfg: &Config) -> Vec<Place> {
    let harnesses = HARNESSES.iter().flat_map(|h| {
        h.places.iter().map(|&(kind, rel)| Place {
            path: homes.home.join(h.default).join(rel),
            kind,
            named: false,
        })
    });
    let named = cfg.extra_folders.iter().map(|f| Place {
        path: f.clone(),
        kind: Kind::Plain,
        named: true,
    });
    harnesses.chain(named).collect()
}

/// Where `p` really sits, its links resolved; `None` if it does not exist.
fn real(p: &Path) -> Result<Option<PathBuf>> {
    match fs::canonicalize(p) {
        Ok(r) => Ok(Some(r)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).at(p),
    }
}

/// This machine's name, which its snapshots carry and a record of what was read of a file
/// here names.
pub fn host() -> Result<String> {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most the length given into the buffer, which it borrows
    // for the call alone.
    let r = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) };
    if r != 0 {
        return Err(io::Error::last_os_error()).context("Cannot read this machine's name.");
    }
    let name = CStr::from_bytes_until_nul(&buf)
        .ok()
        .and_then(|c| c.to_str().ok())
        .filter(|n| !n.is_empty())
        .context("This machine's name is not text.")?;
    Ok(name.to_owned())
}

/// The password the command of the setting `key` prints: what it printed, without the blanks
/// around it, as restic reads one.
fn password(key: &str, command: &str) -> Result<Password> {
    let printed = command::printed(key, command, LIMIT)?;
    match printed.trim() {
        "" => bail!("`{key} = {command:?}` printed no password."),
        p => Ok(Password::Given(p.to_owned())),
    }
}

/// The local repository of `cfg`, and what opens it; runs its `password-command`.
fn local(homes: &Homes, cfg: &Config) -> Result<Repo> {
    let password = match &cfg.password_command {
        Some(c) => password("[backup] password-command", c)?,
        None => Password::File(homes.machine.join(KEY)),
    };
    Ok(Repo::local(&cfg.repository, password))
}

/// Whether the local repository of `cfg` has been made. One on a disk that is not mounted looks as
/// if it had not; one that can't be looked at is an error.
fn made(cfg: &Config) -> Result<bool> {
    let config = cfg.repository.join("config");
    match fs::metadata(&config) {
        Ok(m) => Ok(m.is_file()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).at(&config),
    }
}

/// The remote repository `r`, and what opens it; runs its `password-command` and `env-command`.
fn remote(r: &Remote) -> Result<Repo> {
    Ok(Repo {
        address: r.repository.clone().into(),
        password: password("[backup.remote] password-command", &r.password_command)?,
        env: match &r.env_command {
            Some(c) => variables(c)?,
            None => Vec::new(),
        },
    })
}

/// The variables `command` prints ([`command::printed`]): a `NAME=value` on each line, the value
/// as it stands but for one pair of quotes around it; blank lines and lines that start with `#`
/// are skipped. Its errors name the command, never what it printed: those are secrets.
fn variables(command: &str) -> Result<Vec<(String, String)>> {
    const KEY: &str = "[backup.remote] env-command";
    let says = || format!("`{KEY} = {command:?}`");
    let text = command::printed(KEY, command, LIMIT)?;
    let mut vars = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let pair = line.split_once('=').filter(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        let Some((name, value)) = pair else {
            bail!(
                "{} printed, on line {}, something that is no NAME=value.",
                says(),
                n + 1
            );
        };
        let quoted = ['"', '\'']
            .into_iter()
            .find_map(|q| value.strip_prefix(q).and_then(|v| v.strip_suffix(q)));
        vars.push((name.to_owned(), quoted.unwrap_or(value).to_owned()));
    }
    Ok(vars)
}

/// Makes the local repository if there is none, and with no `password-command`, its key file
/// first: 32 random bytes in hex, readable by the user alone, put there whole. An empty file, which
/// an earlier `ai` left when it was stopped before filling it, is no key. Whether it made the
/// repository.
///
/// It makes no key where one may only be out of reach, as on a disk that is not mounted: through a
/// link that leads nowhere, or when `state` tells of an earlier backup.
fn ensure(
    homes: &Homes,
    cfg: &Config,
    repo: &Repo,
    state: &State,
    out: &mut dyn Write,
) -> Result<bool> {
    let key = homes.machine.join(KEY);
    let keyless = match (&cfg.password_command, fs::metadata(&key)) {
        (Some(_), _) => None,
        (None, Ok(m)) => (m.len() == 0).then_some("empty"),
        (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => Some("gone"),
        (None, Err(e)) => return Err(e).at(&key),
    };
    if made(cfg)? {
        if let Some(how) = keyless {
            bail!(
                "{} is {how}, and it holds the password of the repository {}. Put it back, or \
                 name the command that prints the password in [backup] password-command.",
                pretty(&key),
                pretty(&cfg.repository)
            );
        }
        return Ok(false);
    }
    if let Some(how) = keyless {
        make_key(homes, cfg, state, &key, how)?;
    }
    restic::init(repo, None)?;
    writeln!(out, "Made the repository {}.", pretty(&cfg.repository))?;
    Ok(true)
}

/// Makes the key file `key`, which is `how`, "empty" or "gone", as [`ensure`] tells.
fn make_key(homes: &Homes, cfg: &Config, state: &State, key: &Path, how: &str) -> Result<()> {
    if state.snapshot.is_some() || state.ok.is_some() {
        let file = homes.machine.join(STATE);
        bail!(
            "{} tells of a backup, but {} is {how} and there is no repository at {}. If they are \
             on a disk that is not mounted, mount it. To start over with a new key, delete {}.",
            pretty(&file),
            pretty(key),
            pretty(&cfg.repository),
            pretty(&file)
        );
    }
    match fs::symlink_metadata(key) {
        Ok(m) if m.is_symlink() => bail!(
            "{} is a link to a file that is {how}, so no key is made. If the file is on a disk \
             that is not mounted, mount it; else remove the link.",
            pretty(key)
        ),
        // Its permissions are not the key's, whatever they are.
        Ok(_) => fs::remove_file(key).at(key)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).at(key),
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).context("Cannot make the repository's key.")?;
    let text = format!("{}\n", file::hex(&bytes));
    if !file::create_via(&homes.machine, key, text.as_bytes())? {
        bail!("Another program made {} meanwhile.", pretty(key));
    }
    Ok(())
}

/// The real paths a run backs up, the databases among the places copied first into the staging
/// folder, which is one of the paths. A named folder that is missing, a folder of databases that
/// can't be listed and a database that can't be copied go to `problems`, and the rest goes on.
fn gather(homes: &Homes, cfg: &Config, problems: &mut Vec<String>) -> Result<Vec<PathBuf>> {
    let staging = homes.machine.join(STAGING);
    let repository = real(&cfg.repository)?.unwrap_or_else(|| cfg.repository.clone());
    let mut paths = BTreeSet::new();
    for place in places(homes, cfg) {
        let Some(at) = real(&place.path)? else {
            if place.named {
                problems.push(format!(
                    "[backup] extra-folders names {}, which does not exist.",
                    pretty(&place.path)
                ));
            }
            continue;
        };
        if at.starts_with(&repository) || repository.starts_with(&at) {
            bail!(
                "{} holds or sits in the repository {}, so it can't be backed up into it. Set \
                 [backup] repository to a folder apart from it.",
                pretty(&place.path),
                pretty(&cfg.repository)
            );
        }
        let dbs = match place.kind {
            Kind::Plain => {
                paths.insert(at);
                continue;
            }
            Kind::Db => vec![at],
            Kind::Dbs => db::in_dir(&at).unwrap_or_else(|e| {
                problems.push(error::line(&e));
                Vec::new()
            }),
        };
        for db in dbs {
            if let Err(e) = db::stage(&staging, &db) {
                problems.push(error::line(&e));
            }
        }
    }
    paths.extend(real(&staging)?);
    Ok(paths.into_iter().collect())
}

/// Backs up once, waiting for a run in progress to end first, and leaves its start, then what
/// it did, for `status`. An error if anything went wrong, after doing all that could be done.
pub fn run(homes: &Homes, out: &mut dyn Write) -> Result<()> {
    fs::create_dir_all(&homes.machine).at(&homes.machine)?;
    let lock = homes.machine.join(LOCK);
    let _lock = match file::try_lock(&lock)? {
        Some(l) => l,
        None => {
            writeln!(out, "Waiting for another backup run to end.")?;
            file::lock(&lock)?
        }
    };
    let file = homes.machine.join(STATE);
    let mut state = State::load(&file)?;
    let started = homes.machine.join(STARTED);
    let cut = started.try_exists().at(&started)?;
    // A disk too full for this may still have room where the repository is. If the run is then
    // stopped, or can't save its end either, `status` still shows the run before it.
    if let Err(e) = file::replace(&started, format!("{}\n", Timestamp::now()).as_bytes()) {
        writeln!(out, "{}", error::line(&e))?;
    }
    if cut {
        // The run that was stopped may have made a snapshot the remote lacks.
        state.copied = None;
    }
    let result = attempt(homes, &mut state, cut, out);
    let now = Timestamp::now();
    state.ran = Some(now);
    match &result {
        Ok(()) => {
            state.ok = Some(now);
            state.error = None;
        }
        Err(e) => state.error = Some(error::line(e)),
    }
    match (result, state.save(&file)) {
        (result, Ok(())) => {
            // Left there, it is older than the end just saved.
            let _ = fs::remove_file(&started);
            result
        }
        (Ok(()), Err(e)) => Err(e),
        (Err(r), Err(e)) => bail!("{}\n{}", error::line(&r), error::line(&e)),
    }
}

/// Backs up as [`run`] does; `cut` tells that the run before was stopped.
fn attempt(homes: &Homes, state: &mut State, cut: bool, out: &mut dyn Write) -> Result<()> {
    let cfg = Config::load(homes)?;
    let host = host()?;
    let local = local(homes, &cfg)?;
    let new = ensure(homes, &cfg, &local, state, out)?;
    let mut problems = Vec::new();
    if !new && (cut || state.snapshot.is_none()) {
        // The newest may be one no run lived to record.
        match restic::snapshots(&local, &host) {
            Ok(mut all) => state.snapshot = all.pop().map(|(_, id)| id),
            Err(e) => problems.push(error::line(&e)),
        }
    }
    let paths = gather(homes, &cfg, &mut problems)?;
    if paths.is_empty() {
        writeln!(out, "Nothing to back up: no harness folder exists.")?;
    } else {
        // A snapshot holds its folders' parents too, whose times change with anything written
        // beside them, so restic's own --skip-if-unchanged would skip next to nothing.
        let would = restic::backup(&local, &host, &paths, true)?;
        if would.changed == 0 {
            writeln!(out, "Nothing changed since the last snapshot.")?;
            problems.extend(would.unread);
        } else {
            let did = restic::backup(&local, &host, &paths, false)?;
            let id = did.snapshot.context("restic backup named no snapshot.")?;
            writeln!(
                out,
                "Snapshot {}: {} new or changed, {} added to {}.",
                short(&id),
                match did.changed {
                    1 => "1 file".to_owned(),
                    n => format!("{n} files"),
                },
                human(did.added),
                pretty(&cfg.repository)
            )?;
            state.snapshot = Some(id);
            problems.extend(did.unread);
        }
    }
    if let Some(r) = &cfg.remote {
        let now = Copied {
            remote: restic::shown(r.repository.as_ref()),
            snapshot: state.snapshot.clone(),
        };
        if state.copied.as_ref() != Some(&now) {
            match copy(r, &local, &now.remote, out) {
                Ok(()) => state.copied = Some(now),
                Err(e) => problems.push(error::line(&e)),
            }
        }
    }
    match problems.is_empty() {
        true => Ok(()),
        false => bail!("{}", problems.join("\n")),
    }
}

/// Copies every snapshot of `local` that the remote repository `r`, shown as `name`, lacks into
/// it, making it first if there is none.
fn copy(r: &Remote, local: &Repo, name: &str, out: &mut dyn Write) -> Result<()> {
    let to = remote(r)?;
    if !restic::exists(&to)? {
        restic::init(&to, Some(local))?;
        writeln!(out, "Made the remote repository {name}.")?;
    }
    restic::copy(&to, local)?;
    writeln!(out, "Copied every snapshot to {name}.")?;
    Ok(())
}

/// A snapshot's id as restic shortens it.
fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// Runs again and again, `[backup] every` apart, read anew before each run. A run that fails is
/// told on `err` and the next still comes; broken settings end the watch.
pub fn watch(homes: &Homes, out: &mut dyn Write, err: &mut dyn Write) -> Result<Infallible> {
    fs::create_dir_all(&homes.machine).at(&homes.machine)?;
    let lock = homes.machine.join(WATCH_LOCK);
    // `status` takes a free lock for an instant to test it; waiting a moment keeps that from
    // turning a watch away.
    let Some(_watching) = file::lock_before(&lock, Instant::now() + Duration::from_secs(1))? else {
        bail!(
            "Another `ai backup watch` is running: it holds {}.",
            pretty(&lock)
        );
    };
    loop {
        let every = Config::load(homes)?.every;
        if let Err(e) = run(homes, out) {
            writeln!(err, "{}", error::line(&e))?;
        }
        thread::sleep(every);
    }
}

/// Starts a run of its own, in the background, if `[backup] on-session-end` asks for one and the
/// local repository has been made: backups begin with the first `ai backup run`, not with a
/// session. The run is not waited for; `ai backup status` tells how it went.
pub fn at_session_end(homes: &Homes) -> Result<()> {
    let cfg = Config::load(homes)?;
    if !cfg.on_session_end || !made(&cfg)? {
        return Ok(());
    }
    let ai = std::env::current_exe().context("Cannot find this ai to start a backup run.")?;
    homes
        .name_to(&mut process::Command::new(ai))
        .args(["backup", "run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("Cannot start a backup run.")?;
    Ok(())
}

/// The start of a run that has not ended by itself, from the file `p`; `None` without one.
fn start(p: &Path) -> Result<Option<Timestamp>> {
    match fs::read_to_string(p) {
        Ok(t) => t
            .trim()
            .parse()
            .map(Some)
            .map_err(|e| anyhow!("{} is no start of a run ({e}). Delete it.", pretty(p))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).at(p),
    }
}

/// What the last run left, whether one is in progress, and the start of one that was stopped, or
/// could not save what it did: a start later than the last end, with no run in progress.
fn last(homes: &Homes) -> Result<(State, bool, Option<Timestamp>)> {
    let read = || -> Result<_> {
        let state = State::load(&homes.machine.join(STATE))?;
        let started = start(&homes.machine.join(STARTED))?.filter(|s| Some(*s) > state.ran);
        Ok((state, started))
    };
    loop {
        let (state, started) = read()?;
        let running = file::held(&homes.machine.join(LOCK))? && !checking(homes)?;
        if running {
            return Ok((state, true, None));
        }
        // A run saves what it did before it gives up the lock: one that ended since the state was
        // read has changed it.
        if started.is_none() || read()? == (state.clone(), started) {
            return Ok((state, false, started));
        }
    }
}

/// Whether a check is in progress.
fn checking(homes: &Homes) -> Result<bool> {
    file::held(&homes.machine.join(CHECK_LOCK))
}

/// Prints what is backed up, where to, and how the last run went; fails if it went wrong.
pub fn status(homes: &Homes, out: &mut dyn Write) -> Result<ExitCode> {
    let cfg = Config::load(homes)?;
    let (state, running, stopped) = last(homes)?;
    let staging = homes.machine.join(STAGING);
    writeln!(
        out,
        "Repository: {}{}",
        pretty(&cfg.repository),
        match made(&cfg) {
            Ok(true) => String::new(),
            Ok(false) => " (not made yet: `ai backup run` makes it)".to_owned(),
            Err(e) => format!(" ({})", error::line(&e)),
        }
    )?;
    match &cfg.remote {
        Some(r) => writeln!(out, "Remote: {}", restic::shown(r.repository.as_ref()))?,
        None => writeln!(out, "Remote: none")?,
    }
    let every = SignedDuration::try_from(cfg.every).context("[backup] every is out of range.")?;
    let watching = file::held(&homes.machine.join(WATCH_LOCK))?;
    writeln!(out, "Runs: {}", runs(every, watching, cfg.on_session_end))?;
    writeln!(out, "Backs up:")?;
    for place in places(homes, &cfg) {
        let note = match (real(&place.path)?, place.kind) {
            (None, _) => " (missing)".to_owned(),
            (Some(at), Kind::Db) => {
                format!(" (as its copy {})", pretty(&db::staged(&staging, &at)))
            }
            (Some(at), Kind::Dbs) => format!(
                " (its databases, as copies in {})",
                pretty(&db::staged(&staging, &at))
            ),
            (Some(at), Kind::Plain) if at != place.path => format!(" (at {})", pretty(&at)),
            (Some(_), Kind::Plain) => String::new(),
        };
        writeln!(out, "  {}{note}", pretty(&place.path))?;
    }
    if running {
        writeln!(out, "A run is in progress.")?;
    } else if checking(homes)? {
        writeln!(out, "A check is in progress.")?;
    }
    let when = match (stopped, state.ran) {
        (Some(started), _) => format!("started {started:.0}"),
        (None, Some(ran)) => format!("{ran:.0}"),
        (None, None) => {
            writeln!(out, "No run yet.")?;
            return Ok(ExitCode::SUCCESS);
        }
    };
    let snapshot = match &state.snapshot {
        Some(id) => format!("newest snapshot {}", short(id)),
        None => "no snapshot yet".to_owned(),
    };
    let copied = match (&cfg.remote, &state.copied) {
        (Some(r), Some(c))
            if c.remote == restic::shown(r.repository.as_ref()) && c.snapshot == state.snapshot =>
        {
            ", copied to the remote"
        }
        (Some(_), _) => ", not yet copied to the remote",
        (None, _) => "",
    };
    writeln!(out, "Last run: {when}, {snapshot}{copied}.")?;
    let (how, why) = match (stopped, &state.error) {
        (Some(_), _) => (
            "did not finish",
            "The last run was stopped before its end, or could not save how it went: `ai backup \
             run` backs up what it left.",
        ),
        (None, Some(e)) => ("failed", e.as_str()),
        (None, None) => return Ok(ExitCode::SUCCESS),
    };
    match state.ok {
        Some(ok) => writeln!(out, "It {how}; the last run without a problem: {ok:.0}.")?,
        None => writeln!(out, "It {how}; no run has gone without a problem yet.")?,
    }
    bail!("{why}")
}

/// When runs come, as `status` tells it: `every` apart under a watch while one is `watching`,
/// and at each session's end with `on_session_end`.
fn runs(every: SignedDuration, watching: bool, on_session_end: bool) -> String {
    let watch = "`ai backup watch`";
    match (watching, on_session_end) {
        (true, true) => {
            format!("every {every:#} under {watch} (running), and at each session's end")
        }
        (true, false) => format!("every {every:#} under {watch} (running)"),
        (false, ends) => format!(
            "{}; {watch} (every {every:#}) isn't running: start it, or enable \
             services.ai-tools.backup in Home Manager",
            match ends {
                true => "at each session's end and on `ai backup run`",
                false => "on `ai backup run` alone",
            }
        ),
    }
}

/// Has restic check the local repository, then the remote one if set, waiting for a run in
/// progress to end first. Fails if either check does.
pub fn check(homes: &Homes, out: &mut dyn Write, read_data: bool) -> Result<ExitCode> {
    let cfg = Config::load(homes)?;
    if !made(&cfg)? {
        bail!(
            "No repository at {} to check: `ai backup run` makes it.",
            pretty(&cfg.repository)
        );
    }
    let _lock = file::lock(&homes.machine.join(LOCK))?;
    let _check = file::lock(&homes.machine.join(CHECK_LOCK))?;
    let mut repos = vec![(pretty(&cfg.repository), local(homes, &cfg)?)];
    if let Some(r) = &cfg.remote {
        repos.push((restic::shown(r.repository.as_ref()), remote(r)?));
    }
    let mut ok = true;
    for (name, repo) in &repos {
        writeln!(out, "Checking {name}.")?;
        out.flush()?;
        ok &= restic::check(repo, read_data)?.success();
    }
    Ok(match ok {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_env_command_prints_variables_and_its_errors_keep_them_secret() {
        let vars = variables(
            "printf '%s\\n' '# keys' '' 'A_1=one' ' B=\"two words\"' \"C='three'\" 'D=a=b' 'E=' 'F=\"'",
        )
        .unwrap();
        let want = [
            ("A_1", "one"),
            ("B", "two words"),
            ("C", "three"),
            ("D", "a=b"),
            ("E", ""),
            ("F", "\""),
        ];
        assert_eq!(
            vars,
            want.map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec()
        );

        let e = variables("echo A=1; echo \"$((40 + 2)) apples\"")
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("printed, on line 2, something that is no NAME=value"),
            "{e}"
        );
        assert!(!e.contains("42 apples"), "{e}");
        let e = variables("echo A=1; exit 7").unwrap_err().to_string();
        assert!(e.contains("failed: exit status: 7"), "{e}");
    }

    #[test]
    fn runs_names_the_watch_as_running_only_while_it_is() {
        let every = SignedDuration::from_mins(5);
        assert_eq!(
            runs(every, true, true),
            "every 5m under `ai backup watch` (running), and at each session's end"
        );
        assert_eq!(
            runs(every, true, false),
            "every 5m under `ai backup watch` (running)"
        );
        let off = "`ai backup watch` (every 5m) isn't running: start it, or enable \
                   services.ai-tools.backup in Home Manager";
        assert_eq!(
            runs(every, false, true),
            format!("at each session's end and on `ai backup run`; {off}")
        );
        assert_eq!(
            runs(every, false, false),
            format!("on `ai backup run` alone; {off}")
        );
    }

    #[test]
    fn a_state_file_that_is_no_state_is_an_error_naming_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join(STATE);
        assert_eq!(State::load(&file).unwrap(), State::default());
        let state = State {
            ran: Some(Timestamp::from_second(1_800_000_000).unwrap()),
            snapshot: Some("abc".into()),
            copied: Some(Copied {
                remote: "s3:x".into(),
                snapshot: None,
            }),
            ..State::default()
        };
        state.save(&file).unwrap();
        assert_eq!(State::load(&file).unwrap(), state);
        fs::write(&file, "{").unwrap();
        let e = State::load(&file).unwrap_err().to_string();
        assert!(e.contains(STATE) && e.contains("Delete it"), "{e}");
    }
}
