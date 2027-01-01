//! Codex: the variables it sets in the commands its sessions run, its home folder, where in it
//! it keeps a session's transcript, one rollout file per session under `sessions/YYYY/MM/DD/`,
//! how to read one, every record of it ([`entries`]) and what a thread takes of it ([`read`]),
//! which of its sessions run on this machine, and the rules by which Codex runs commands of ai
//! outside its sandbox ([`rules`]). ai can neither start nor resume a Codex session.

mod entries;
mod read;
pub(crate) mod rules;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

use crate::{
    harness::{Adapter, Env, Framed, Launcher, Naming, Onward, hook::Hook, last_model, wire::Wire},
    thread::model::{Entry, Item, Reading, Transcript},
};

/// OpenAI's Codex CLI, `codex`.
pub(super) struct Codex;

/// The variables Codex sets in the commands its sessions run.
const MARKERS: [&str; 3] = [
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
];

/// The variable Codex sets to the id of the session a command runs in. Hook commands do not
/// get it.
const SESSION: &str = "CODEX_THREAD_ID";

/// The folder of a Codex home that holds a lock file for each session a Codex process has
/// open for writing, `<session>.lock`, and [`COORDINATION`].
const LOCKS: &str = "thread-writer-locks";

/// The lock file, in [`LOCKS`], that a Codex process holds while it opens and locks a
/// session's lock file.
const COORDINATION: &str = ".coordination.lock";

/// How long ai waits for [`COORDINATION`] before it says it cannot tell which sessions run.
/// Codex holds the lock only while it takes a session's.
const COORDINATION_LIMIT: Duration = Duration::from_secs(2);

impl Adapter for Codex {
    /// Codex sets one of [`MARKERS`] in the commands its sessions run; one set to nothing says
    /// nothing.
    fn present(&self, var: Env) -> bool {
        MARKERS
            .iter()
            .any(|k| var(k).is_some_and(|v| !v.is_empty()))
    }

    /// `CODEX_THREAD_ID`, unless it is set to nothing.
    fn session(&self, var: Env) -> Option<String> {
        var(SESSION).filter(|v| !v.is_empty())
    }

    fn session_var(&self) -> &'static str {
        SESSION
    }

    /// The rollout file of `session` under the home folder `var` names ([`home`]), as [`rollout`]
    /// finds it. Codex files a session by the day it began, not by the folder it runs in, so
    /// `cwd` tells nothing.
    fn transcript(&self, var: Env, session: &str, _cwd: &Path) -> Option<PathBuf> {
        rollout(var, session)
    }

    /// None: a Codex session named by hand attaches while its rollout file is not found, and
    /// holds nothing until a sync finds it.
    fn unfound(&self, _var: Env, _session: &str, _cwd: &Path) -> Option<String> {
        None
    }

    /// The model of the last turn in the rollout file at `path`.
    fn model(&self, path: &Path) -> Option<String> {
        last_model(path, r#""type":"turn_context""#, "/payload/model")
    }

    /// The home folder that keeps the rollout file `transcript`, which Codex writes at
    /// `<home>/sessions/YYYY/MM/DD/<name>` and archives to `<home>/archived_sessions/<name>`;
    /// `None` for a path of another shape, or a file not named as a rollout file is.
    fn config_of(&self, transcript: &Path) -> Option<PathBuf> {
        config_of(transcript)
    }

    /// The session's rollout file at `path`, its one file: a Codex session has no file beside
    /// it, and its subagents are sessions of their own. The file is read only if Codex 0.177.0
    /// or later started it as the session's own: a subagent's file, a fork's, and the file a
    /// session goes on in once it is taken back to an earlier message are refused. So is the
    /// file such a session began in ([`taken_back`]), whichever of its files `path` names.
    fn read(&self, session: &str, path: &Path) -> Result<Transcript> {
        taken_back(session, path)?;
        read::read(session, path)
    }

    /// Refused as [`Codex::read`] refuses.
    fn items(&self, session: &str, path: &Path) -> Result<Vec<Item>> {
        taken_back(session, path)?;
        read::items(session, path)
    }

    /// Of the file of any Codex, and of a subagent, a fork or a session taken back too: nothing that
    /// [`Codex::read`] refuses is refused here.
    fn entries(&self, path: &Path, from: u64) -> Result<Reading> {
        entries::entries(path, from)
    }

    fn entries_of(&self, first: &[u8], bytes: &[u8], from: u64) -> Vec<Entry> {
        entries::parse(first, bytes, from)
    }

    /// Not checked: the check of a thread, in [`read`], refuses files of older versions too, which
    /// [`Adapter::entries`] reads.
    fn check(&self, _session: &str, _path: &Path, _first: &[u8]) -> Result<()> {
        Ok(())
    }

    /// No file: Codex only appends to a rollout file. A compaction appends a record and takes
    /// none away, and a session taken back to an earlier message goes on in a new file and
    /// leaves this one as it was; Codex itself points into a rollout file by byte offset. The
    /// one file it replaces, when asked to migrate, is of the legacy history mode, which ai
    /// does not read.
    fn rewrites(&self, _path: &Path) -> bool {
        false
    }

    /// None: no record of a rollout file says so.
    fn went_on_in(&self, _path: &Path) -> Vec<Onward> {
        Vec::new()
    }

    /// None: ai starts no Codex session, so it gives none a name to keep.
    fn naming(&self) -> Option<&dyn Naming> {
        None
    }

    /// The sessions a Codex process has open for writing on this machine, working or idle,
    /// by session id: those whose lock is held ([`held`]) under the home folder ai's own
    /// environment names, read through `var` ([`home`]), and under each of `configs`, the home
    /// folders other sessions were started under. None has a name here: Codex keeps the names
    /// its sessions are given in its own index, which ai does not read.
    fn running(&self, var: Env, configs: &[PathBuf]) -> Result<BTreeMap<String, Option<String>>> {
        let own = home(var);
        let homes: BTreeSet<&PathBuf> = own.iter().chain(configs).collect();
        let mut all = BTreeMap::new();
        for home in homes {
            let sessions = held(home, COORDINATION_LIMIT)?;
            all.extend(sessions.into_iter().map(|session| (session, None)));
        }
        Ok(all)
    }

    /// The folder of the last turn the rollout file records, else the one the session began
    /// in.
    fn ran_in(&self, path: &Path) -> Result<Option<PathBuf>> {
        read::ran_in(path)
    }

    /// The `cwd` of the first `session_meta` record that names one. A later turn may have run in another
    /// folder.
    fn began_in(&self, lines: &[u8]) -> Option<PathBuf> {
        lines.split(|&b| b == b'\n').find_map(|line| {
            let record: serde_json::Value = serde_json::from_slice(line).ok()?;
            let cwd = record["payload"]["cwd"]
                .as_str()
                .filter(|d| !d.is_empty())?;
            (record["type"] == "session_meta").then(|| cwd.into())
        })
    }

    /// None: ai knows no way to start or resume a Codex session yet.
    fn launcher(&self) -> Option<&dyn Launcher> {
        None
    }

    /// None: ai does not converse with a Codex session yet.
    fn wire(&self) -> Option<Box<dyn Wire>> {
        None
    }

    /// None: ai does not read Codex's hook input yet.
    fn hook(&self) -> Option<&dyn Hook> {
        None
    }

    /// Whole: ai knows of nothing that Codex puts around one.
    fn open(&self, message: &str) -> Framed {
        Framed::bare(message)
    }
}

/// Codex's home folder, read through `var`: `$CODEX_HOME`, else `~/.codex`.
fn home(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    var("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var("HOME")?).join(".codex")))
}

/// The sessions a Codex process has open for writing under the home folder `home`: those
/// whose lock file in [`LOCKS`] is locked. A lock file that is there says nothing, as Codex
/// can leave one behind when it ends. None while the home has no lock folder; an error if
/// Codex's coordination lock stays held for `limit`.
///
/// It asks as Codex itself asks whether a session is idle: it takes the coordination lock
/// exclusively, tries each session's lock without waiting, lets a lock it got go at once, and
/// then lets go of the coordination lock. A Codex that opens a session holds the coordination
/// lock while it opens and locks the session's file, so while ai holds it no Codex is between
/// the two: a Codex that comes then waits for ai, where one that met ai's try on a session's
/// lock without it would refuse to open the session. The locks are `flock` locks, as Codex's
/// are. ai makes and removes no file.
fn held(home: &Path, limit: Duration) -> Result<BTreeSet<String>> {
    let dir = home.join(LOCKS);
    let Some(coordination) = coordinate(&dir, limit)? else {
        return Ok(BTreeSet::new());
    };
    let cannot = |path: &Path| format!("cannot tell whether {} is locked", path.display());
    let mut held = BTreeSet::new();
    for entry in fs::read_dir(&dir).with_context(|| cannot(&dir))? {
        let path = entry.with_context(|| cannot(&dir))?.path();
        let name = path.file_name().and_then(|n| n.to_str());
        let Some(session) = name
            .and_then(|n| n.strip_suffix(".lock"))
            .filter(|s| is_uuid(s))
        else {
            continue;
        };
        let lock = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| cannot(&path)),
        };
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                held.insert(session.to_string());
            }
            Err(TryLockError::Error(e)) => return Err(e).with_context(|| cannot(&path)),
        }
    }
    drop(coordination);
    Ok(held)
}

/// Codex's coordination lock in its lock folder `dir`, held exclusively until the file is
/// dropped: asked for every 50 ms, an error once `limit` has passed. `None` while there is no
/// such file, as in a home where no Codex has opened a session. Its errors, like those of
/// [`held`], are worded to follow "Cannot tell whether … are running:", as those of Claude
/// Code's `running` are.
fn coordinate(dir: &Path, limit: Duration) -> Result<Option<File>> {
    let path = dir.join(COORDINATION);
    let file = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot open {}", path.display())),
    };
    let deadline = Instant::now() + limit;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50).min(limit));
            }
            Err(TryLockError::WouldBlock) => bail!(
                "another process has held Codex's lock {} for {limit:?}",
                path.display()
            ),
            Err(TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("cannot lock {}", path.display()));
            }
        }
    }
}

/// Whether `s` is a UUID as Codex writes a session's id: lowercase hexadecimal digits in groups
/// of 8, 4, 4, 4 and 12, a hyphen between them.
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// What a rollout file's name says: `rollout-<stamp>-<session>.jsonl`, or
/// `rollout-<stamp>-<session>_<rollout>.jsonl` for the file a session goes on in once it is
/// taken back to an earlier message.
struct Name<'a> {
    /// When the file was made, `YYYY-MM-DDTHH-MM-SS` in local time.
    stamp: &'a str,
    /// The session's id.
    session: &'a str,
    /// Whether the name holds a rollout id: the file goes on from another of the session's.
    goes_on: bool,
}

impl<'a> Name<'a> {
    /// `name` read as a rollout file's name; `None` unless it is exactly one: the stamp of 19
    /// characters, the session's id a UUID, and the rollout's id, when there is one, a UUID.
    fn parse(name: &'a str) -> Option<Name<'a>> {
        let rest = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
        let (stamp, rest) = rest.split_at_checked(19)?;
        let stamped = stamp.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 | 13 | 16 => b == b'-',
            10 => b == b'T',
            _ => b.is_ascii_digit(),
        });
        let (session, rollout) = rest.strip_prefix('-')?.split_at_checked(36)?;
        let whole = rollout.is_empty() || rollout.strip_prefix('_').is_some_and(is_uuid);
        (stamped && is_uuid(session) && whole).then_some(Name {
            stamp,
            session,
            goes_on: !rollout.is_empty(),
        })
    }
}

/// A rollout file of a session: what its name says, and where it is.
struct Rollout {
    /// When the file was made, as its name says.
    stamp: String,
    /// Whether it goes on from another file of the session.
    goes_on: bool,
    name: String,
    path: PathBuf,
}

/// The rollout files of `session` under the Codex home `home`, in `sessions/YYYY/MM/DD/` and
/// in `archived_sessions/`: each file whose name ([`Name`]) holds `session` as its whole
/// session id, so an id that is part of another's, or another file's rollout id, finds nothing.
fn rollouts(home: &Path, session: &str) -> Vec<Rollout> {
    let mut files = below(&home.join("sessions"), 3);
    files.extend(below(&home.join("archived_sessions"), 0));
    files
        .into_iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_string();
            let parsed = Name::parse(&name)?;
            let (stamp, goes_on) = (parsed.stamp.to_string(), parsed.goes_on);
            (parsed.session == session && path.is_file()).then_some(Rollout {
                stamp,
                goes_on,
                name,
                path,
            })
        })
        .collect()
}

/// An error if `session`, whose rollout file is at `path`, was taken back to an earlier
/// message: it then goes on in a new file under the same Codex home, named with a rollout id
/// and in the folder of the day it was made, and the file it began in keeps the turns taken
/// back and gets no more. Read on from that file, the session would show those turns as said,
/// and stop growing. The home is the one `path` sits in ([`config_of`]); a path in no Codex
/// home tells of no other file, so only the file there is judged, by its first record.
fn taken_back(session: &str, path: &Path) -> Result<()> {
    let Some(home) = config_of(path) else {
        return Ok(());
    };
    let on = rollouts(&home, session)
        .into_iter()
        .filter(|r| r.goes_on && r.path != path)
        .max_by(|a, b| (&a.stamp, &a.name).cmp(&(&b.stamp, &b.name)));
    match on {
        Some(on) => bail!(
            "Cannot read codex session {session}: it was taken back to an earlier message and \
             goes on in {}, and ai does not read such a session yet: {}.",
            on.path.display(),
            path.display()
        ),
        None => Ok(()),
    }
}

/// The rollout file of `session` under the home folder `var` names ([`rollouts`]). Of several,
/// a file the session goes on in comes before the one it began in, whatever their stamps say:
/// a stamp is the local time, which can run backwards. So a session taken back to an earlier
/// message is found by a file the reader refuses, never by the one it left. Among files of one
/// kind, the one made last, by its stamp and then its name. `None` unless `session` is a UUID
/// as Codex writes one.
fn rollout(var: impl Fn(&str) -> Option<String>, session: &str) -> Option<PathBuf> {
    if !is_uuid(session) {
        return None;
    }
    rollouts(&home(var)?, session)
        .into_iter()
        .max_by(|a, b| (a.goes_on, &a.stamp, &a.name).cmp(&(b.goes_on, &b.stamp, &b.name)))
        .map(|r| r.path)
}

/// The paths `depth` folders below `dir`; none while `dir` is no folder.
fn below(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let paths = rd.flatten().map(|e| e.path());
    if depth == 0 {
        return paths.collect();
    }
    paths
        .filter(|p| p.is_dir())
        .flat_map(|p| below(&p, depth - 1))
        .collect()
}

/// The home folder that keeps the rollout file at `transcript`, as [`Codex::config_of`] gives
/// it.
fn config_of(transcript: &Path) -> Option<PathBuf> {
    Name::parse(transcript.file_name()?.to_str()?)?;
    let dir = transcript.parent()?;
    if dir.file_name()? == "archived_sessions" {
        return dir.parent().map(Path::to_path_buf);
    }
    let mut sessions = dir;
    for width in [2, 2, 4] {
        let part = sessions.file_name()?.to_str()?;
        if part.len() != width || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        sessions = sessions.parent()?;
    }
    (sessions.file_name()? == "sessions")
        .then(|| sessions.parent().map(Path::to_path_buf))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "0a1b2c3d-1111-4222-8333-a8b04c6a3013";
    const OTHER: &str = "0a1b2c3d-5555-4666-8777-0123456789ab";
    const ROLLOUT: &str = "9f8e7d6c-9999-4aaa-8bbb-cccccccccccc";

    /// A Codex home in a temporary folder, with an empty file at each of `files`, and how to
    /// find a session's rollout file in it.
    fn home_with(files: &[&str]) -> (tempfile::TempDir, impl Fn(&str) -> Option<PathBuf> + use<>) {
        let home = tempfile::TempDir::new().unwrap();
        for f in files {
            let path = home.path().join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let dir = home.path().to_str().unwrap().to_string();
        let find =
            move |session: &str| rollout(|k| (k == "CODEX_HOME").then(|| dir.clone()), session);
        (home, find)
    }

    #[test]
    fn a_rollout_file_is_found_by_its_whole_session_id() {
        let own = format!("sessions/2026/12/12/rollout-2026-12-12T10-00-00-{SESSION}.jsonl");
        let other =
            format!("sessions/2026/12/11/rollout-2026-12-11T09-00-00-{OTHER}_{ROLLOUT}.jsonl");
        let (home, find) = home_with(&[&own, &other]);
        assert_eq!(find(SESSION), Some(home.path().join(&own)));
        assert_eq!(find(OTHER), Some(home.path().join(&other)));
        assert_eq!(find("a8b04c6a3013"), None, "the last group of an id");
        assert_eq!(find(&SESSION[1..]), None, "35 characters");
        assert_eq!(find(ROLLOUT), None, "another file's rollout id");
        assert_eq!(find(&SESSION.to_uppercase()), None);
        assert_eq!(find(""), None);
        assert_eq!(find("0a1b2c3d-9999-4222-8333-a8b04c6a3013"), None);
    }

    #[test]
    fn a_file_not_named_as_a_rollout_file_is_not_found() {
        let day = "sessions/2026/12/12";
        let (_home, find) = home_with(&[
            &format!("{day}/rollout-2026-12-12T10-00-00-{SESSION}.jsonl.zst"),
            &format!("{day}/rollout-2026-12-12T10-00-{SESSION}.jsonl"),
            &format!(
                "{day}/rollout-2026-12-12T10-00-00-{SESSION}_{}.jsonl",
                &ROLLOUT[1..]
            ),
            &format!("{day}/rollout-2026-12-12T10-00-00-{SESSION}-{ROLLOUT}.jsonl"),
            &format!("{day}/extra-rollout-2026-12-12T10-00-00-{SESSION}.jsonl"),
            &format!("sessions/2026/12/rollout-2026-12-12T10-00-00-{SESSION}.jsonl"),
        ]);
        assert_eq!(find(SESSION), None);
    }

    #[test]
    fn the_file_a_session_goes_on_in_is_found_before_the_one_it_began_in() {
        let began = format!("sessions/2026/12/11/rollout-2026-12-11T23-59-59-{SESSION}.jsonl");
        let on =
            format!("sessions/2026/12/12/rollout-2026-12-12T00-00-01-{SESSION}_{ROLLOUT}.jsonl");
        let (home, find) = home_with(&[&began, &on]);
        assert_eq!(find(SESSION), Some(home.path().join(&on)));

        let day = "sessions/2026/12/12";
        let began = format!("{day}/rollout-2026-12-12T02-30-00-{SESSION}.jsonl");
        let same = format!("{day}/rollout-2026-12-12T02-30-00-{SESSION}_{ROLLOUT}.jsonl");
        let (home, find) = home_with(&[&began, &same]);
        assert_eq!(
            find(SESSION),
            Some(home.path().join(&same)),
            "two files with the same stamp"
        );
        let before = format!("{day}/rollout-2026-12-12T02-10-00-{SESSION}_{ROLLOUT}.jsonl");
        let (home, find) = home_with(&[&began, &before]);
        assert_eq!(
            find(SESSION),
            Some(home.path().join(&before)),
            "made after the clock was set back"
        );
        let later = format!("{day}/rollout-2026-12-12T02-20-00-{SESSION}_{OTHER}.jsonl");
        let (home, find) = home_with(&[&began, &before, &later]);
        assert_eq!(
            find(SESSION),
            Some(home.path().join(&later)),
            "of the files it goes on in, the one made last"
        );
    }

    /// The id of the session that the files of `tests/fixtures/codex` are of.
    const FIXTURE: &str = "0199c0de-0001-7000-8000-00000000c0de";

    #[test]
    fn a_session_taken_back_to_an_earlier_message_is_refused_from_the_file_it_began_in() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex");
        let text = fs::read(fixture.join("plain.jsonl")).unwrap();
        let began = format!("sessions/2026/12/12/rollout-2026-12-12T10-00-00-{FIXTURE}.jsonl");
        let other =
            format!("sessions/2026/12/12/rollout-2026-12-12T11-00-00-{OTHER}_{ROLLOUT}.jsonl");
        let (home, _) = home_with(&[&began, &other]);
        let path = home.path().join(&began);
        fs::write(&path, &text).unwrap();
        assert_eq!(Codex.read(FIXTURE, &path).unwrap().items.len(), 2);
        assert_eq!(
            Codex.items(FIXTURE, &path).unwrap().len(),
            2,
            "another session's file that goes on says nothing of this one"
        );

        for on in [
            format!("sessions/2026/12/12/rollout-2026-12-12T10-30-00-{FIXTURE}_{ROLLOUT}.jsonl"),
            format!("sessions/2027/01/02/rollout-2027-01-02T08-00-00-{FIXTURE}_{ROLLOUT}.jsonl"),
            format!("archived_sessions/rollout-2026-12-12T10-30-00-{FIXTURE}_{ROLLOUT}.jsonl"),
        ] {
            let on = home.path().join(on);
            fs::create_dir_all(on.parent().unwrap()).unwrap();
            fs::write(&on, "").unwrap();
            let why = format!(
                "Cannot read codex session {FIXTURE}: it was taken back to an earlier message \
                 and goes on in {}, and ai does not read such a session yet: {}.",
                on.display(),
                path.display()
            );
            assert_eq!(Codex.read(FIXTURE, &path).unwrap_err().to_string(), why);
            assert_eq!(Codex.items(FIXTURE, &path).unwrap_err().to_string(), why);
            fs::remove_file(&on).unwrap();
        }
        assert_eq!(Codex.read(FIXTURE, &path).unwrap().items.len(), 2);

        let stray = home
            .path()
            .join(format!("rollout-2026-12-12T10-00-00-{FIXTURE}.jsonl"));
        let beside = home.path().join(format!(
            "rollout-2026-12-12T10-30-00-{FIXTURE}_{ROLLOUT}.jsonl"
        ));
        fs::write(&stray, &text).unwrap();
        fs::write(&beside, "").unwrap();
        assert_eq!(
            Codex.read(FIXTURE, &stray).unwrap().items.len(),
            2,
            "a path in no Codex home tells of no other file"
        );
    }

    #[test]
    fn an_archived_rollout_file_is_found() {
        let archived = format!("archived_sessions/rollout-2026-12-12T10-00-00-{SESSION}.jsonl");
        let (home, find) = home_with(&[&archived]);
        assert_eq!(find(SESSION), Some(home.path().join(&archived)));
    }

    /// The lock folder of a Codex home in a temporary folder, with its coordination lock file
    /// and an empty lock file for each of `sessions`.
    fn locks(sessions: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::TempDir::new().unwrap();
        let dir = home.path().join(LOCKS);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(COORDINATION), "").unwrap();
        for session in sessions {
            fs::write(dir.join(format!("{session}.lock")), "").unwrap();
        }
        (home, dir)
    }

    /// The file at `path`, locked as a Codex that has a session open for writing locks it.
    fn locked(path: &Path) -> File {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        file.try_lock().unwrap();
        file
    }

    #[test]
    fn a_session_runs_while_its_lock_is_held() {
        let limit = Duration::from_secs(5);
        let (home, dir) = locks(&[SESSION, OTHER]);
        fs::write(dir.join("notes.lock"), "").unwrap();
        assert_eq!(held(home.path(), limit).unwrap(), BTreeSet::new());
        let open = locked(&dir.join(format!("{SESSION}.lock")));
        let stray = locked(&dir.join("notes.lock"));
        assert_eq!(
            held(home.path(), limit).unwrap(),
            BTreeSet::from([SESSION.to_string()]),
            "a lock file nobody holds says nothing, nor does one that is no session's"
        );
        assert_eq!(
            held(home.path(), limit).unwrap().len(),
            1,
            "asking let go of every lock it took"
        );
        drop((open, stray));
        assert_eq!(held(home.path(), limit).unwrap(), BTreeSet::new());
        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut all = vec![
            COORDINATION.to_string(),
            format!("{SESSION}.lock"),
            format!("{OTHER}.lock"),
            "notes.lock".to_string(),
        ];
        all.sort();
        assert_eq!(left, all, "no file is removed");
    }

    #[test]
    fn the_sessions_that_run_are_those_of_the_home_the_environment_names_and_of_each_given() {
        let (own, own_locks) = locks(&[SESSION]);
        let (other, other_locks) = locks(&[OTHER]);
        let _open = [
            locked(&own_locks.join(format!("{SESSION}.lock"))),
            locked(&other_locks.join(format!("{OTHER}.lock"))),
        ];
        let named = own.path().to_str().unwrap().to_string();
        let var = move |k: &str| (k == "CODEX_HOME").then(|| named.clone());
        let running = |var: Env, configs: &[&Path]| {
            let configs: Vec<PathBuf> = configs.iter().map(|c| c.to_path_buf()).collect();
            let sessions = Codex.running(var, &configs).unwrap();
            assert!(sessions.values().all(Option::is_none), "none has a name");
            sessions.into_keys().collect::<Vec<String>>()
        };
        assert_eq!(running(&var, &[]), [SESSION]);
        assert_eq!(
            running(&var, &[other.path(), own.path()]),
            [SESSION, OTHER],
            "a home named twice is asked as one"
        );
        assert_eq!(running(&|_| None, &[other.path()]), [OTHER]);
        assert_eq!(running(&|_| None, &[]), [] as [&str; 0]);
    }

    #[test]
    fn a_home_without_codexs_locks_runs_no_session() {
        let home = tempfile::TempDir::new().unwrap();
        let limit = Duration::from_secs(5);
        assert_eq!(held(home.path(), limit).unwrap(), BTreeSet::new());
        assert_eq!(
            held(&home.path().join("gone"), limit).unwrap(),
            BTreeSet::new()
        );
        let dir = home.path().join(LOCKS);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{SESSION}.lock")), "").unwrap();
        let _open = locked(&dir.join(format!("{SESSION}.lock")));
        assert_eq!(
            held(home.path(), limit).unwrap(),
            BTreeSet::new(),
            "without the coordination lock no Codex has opened a session here"
        );
        assert!(!dir.join(COORDINATION).exists(), "ai makes no file");
    }

    #[test]
    fn asking_which_sessions_run_holds_codexs_coordination_lock() {
        let (home, dir) = locks(&[SESSION]);
        let path = dir.join(COORDINATION);
        let codex = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();

        let asking = coordinate(&dir, Duration::from_secs(5)).unwrap().unwrap();
        assert!(
            matches!(codex.try_lock_shared(), Err(TryLockError::WouldBlock)),
            "a Codex that opens a session waits while ai asks"
        );
        drop(asking);
        codex.try_lock_shared().unwrap();
        codex.unlock().unwrap();

        codex.try_lock().unwrap();
        let began = Instant::now();
        let e = held(home.path(), Duration::from_millis(120)).unwrap_err();
        assert_eq!(
            e.to_string(),
            format!(
                "another process has held Codex's lock {} for 120ms",
                path.display()
            )
        );
        let waited = began.elapsed();
        assert!(
            waited >= Duration::from_millis(120) && waited < Duration::from_secs(60),
            "it gave up before its limit, or long after: {waited:?}"
        );
        codex.unlock().unwrap();
        assert_eq!(
            held(home.path(), Duration::from_secs(5)).unwrap(),
            BTreeSet::new()
        );
    }

    #[test]
    fn the_home_folder_is_told_from_where_a_rollout_file_sits() {
        let name = format!("rollout-2026-12-12T10-00-00-{SESSION}.jsonl");
        let of = |p: String| Codex.config_of(Path::new(&p));
        let home = Some(PathBuf::from("/h/.codex"));
        assert_eq!(of(format!("/h/.codex/sessions/2026/12/12/{name}")), home);
        assert_eq!(of(format!("/h/.codex/archived_sessions/{name}")), home);
        assert_eq!(of(format!("/out/{name}")), None, "a stray path");
        assert_eq!(of(format!("/h/.codex/sessions/2026/12/{name}")), None);
        assert_eq!(of(format!("/h/.codex/sessions/2026/dec/12/{name}")), None);
        assert_eq!(of("/h/.codex/sessions/2026/12/12/p-1.jsonl".into()), None);
    }
}
