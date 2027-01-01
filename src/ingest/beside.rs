//! The files that Claude Code keeps beside a session's file, in the folder that has the session's name, such
//! as the tool results that were too long for a line, and its notes of each subagent. All of them go to the
//! archive as they are, whatever their names, and nothing is read of them. Only the subagents' own files do
//! not: those are read, as sessions.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsStr,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ai_server::{
    api::{HarnessOperation, NewSession, Operation, SessionFile, SessionId, Version},
    client::{Archived, Client, Compared, Error},
    session_of,
};
use anyhow::{Context, Result, anyhow, bail};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{LIMIT, SUBAGENTS, ToRead, Whose, cannot_read, is_of_subagent};
use crate::{
    file::{self, AtPath, pretty},
    harness::Harness,
    settings_file::Homes,
    text::plural,
};

/// The folder of the tool results, in a session's.
const RESULTS: &str = "tool-results";

/// The folder of what was [`Seen`], in the data folder.
const SEEN: &str = "ingest";

/// How long a file must have been left alone for its [`State`] to tell of the next change. One that
/// changes twice within a tick of the file system's clock has the same state after both.
const SETTLED: Duration = Duration::from_secs(2);

/// What became of the files beside the sessions of a call.
#[derive(Default)]
pub struct Done {
    /// How many there are, other than those that the archive does not have for a reason in `problems`.
    pub files: usize,
    /// How many of them the archive had not, or not as they are now.
    pub archived: usize,
    pub problems: Vec<anyhow::Error>,
}

/// Where a file is beside a session.
struct Place {
    /// The key of the session.
    session: String,
    /// Its path within the session's folder.
    beside: String,
}

/// Archives the files beside the sessions of the files that were `read` for the session of this key, whose
/// own file is at this path, and tells how many more are beside those of the files that are `left`. To see
/// that one did not change, its state is compared with that of the last time; if all is to be `compared`,
/// its bytes are.
pub(super) fn archive(
    client: &Client,
    homes: &Homes,
    (key, path): (&str, &Path),
    read: &[ToRead],
    left: &[ToRead],
    compared: Compared,
) -> Done {
    let found = Found::of(key, path, read);
    let mut done = Done {
        problems: found.problems,
        ..Done::default()
    };
    let left = Found::of(key, path, left).files.into_keys();
    let left = left.filter(|path| !found.files.contains_key(path)).count();
    if left > 0 {
        done.problems.push(anyhow!(
            "Not archived: {} beside sessions that were not read.",
            plural(left as u64, "file")
        ));
    }
    if found.files.is_empty() {
        return done;
    }
    let id = session_of(Harness::Claude.name(), key);
    let note = homes.machine.join(SEEN).join(format!("{id}.json"));
    let before = Seen::read(&note);
    let mut seen = Seen::default();
    let mut sessions = HashMap::new();
    let mut files = found.files.into_iter();
    while let Some((path, place)) = files.next() {
        let known = before.0.get(&path).filter(|_| compared == Compared::End);
        match one(client, &mut sessions, &path, place, known) {
            // It is gone since it was found.
            Ok(None) => {}
            Ok(Some(its)) => {
                done.files += 1;
                done.archived += usize::from(its.is_new);
                if let Some(damage) = its.damage {
                    done.problems.push(anyhow!(
                        "{} was archived again, as what the archive had of it is damaged: {damage}",
                        pretty(&path)
                    ));
                }
                if let Some(known) = its.known {
                    seen.0.insert(path, known);
                }
            }
            Err(why @ Error::FileUnreadable { .. }) => done.problems.push(why.into()),
            Err(why @ Error::Refused { .. }) => {
                let cannot = format!("{} was not archived", pretty(&path));
                done.problems.push(anyhow::Error::from(why).context(cannot));
            }
            // The server answers no more.
            Err(why) => {
                let left = plural(files.len() as u64, "file");
                let stopped = format!("Archiving stopped at {}, with {left} left", pretty(&path));
                done.problems
                    .push(anyhow::Error::from(why).context(stopped));
                break;
            }
        }
    }
    if seen != before
        && let Err(why) = seen.write(&note)
    {
        done.problems.push(why);
    }
    done
}

/// A file that is in the archive.
struct InArchive {
    /// Whether it was not before, or not as it is now.
    is_new: bool,
    damage: Option<String>,
    /// Absent if it changed just now.
    known: Option<Known>,
}

/// The newest version of each file beside a session, and whether it is damaged.
type Files = HashMap<String, (Version, bool)>;

/// The session of each key that was come to, and its files.
type Sessions = HashMap<String, (SessionId, Files)>;

/// Archives the file at `path`, unless it is as it was when it was `known` and the archive has that whole.
/// `None` if it is gone.
fn one(
    client: &Client,
    sessions: &mut Sessions,
    path: &Path,
    place: Place,
    known: Option<&Known>,
) -> Result<Option<InArchive>, Error> {
    if !sessions.contains_key(&place.session) {
        let its = session(client, &place.session)?;
        sessions.insert(place.session.clone(), its);
    }
    let (session, files) = &sessions[&place.session];
    let newest = files.get(&place.beside);
    let unreadable = |cause| Error::FileUnreadable {
        file: path.to_owned(),
        cause,
    };
    let is_gone = |cause: &io::Error| cause.kind() == io::ErrorKind::NotFound;
    // Before its bytes are read, so that a change as they are read makes another state.
    let about = match fs::metadata(path) {
        Err(cause) if is_gone(&cause) => return Ok(None),
        about => about.map_err(unreadable)?,
    };
    let state = State::of(&about);
    let is_settled = state.is_settled();
    if let Some(known) = known.filter(|known| known.state == state)
        && newest.is_some_and(|(its, is_damaged)| {
            its.is_complete && !is_damaged && its.sha256 == known.sha256
        })
    {
        return Ok(Some(InArchive {
            is_new: false,
            damage: None,
            known: Some(known.clone()),
        }));
    }
    let file = SessionFile {
        session: *session,
        beside: Some(place.beside),
    };
    // All of it, as one that is rewritten may end as it did before.
    let Archived { version, damage } = match client.archive(&file, path, Compared::Whole, LIMIT) {
        Err(Error::FileUnreadable { cause, .. }) if is_gone(&cause) => return Ok(None),
        archived => archived?,
    };
    Ok(Some(InArchive {
        is_new: newest.map(|(its, _)| its) != Some(&version),
        damage,
        known: is_settled.then_some(Known {
            state,
            sha256: version.sha256,
        }),
    }))
}

/// The session `key`, and the newest version of each file that the archive has beside it. The store may not
/// have it: where its own file is gone, or has no whole line yet. It is begun then.
fn session(client: &Client, key: &str) -> Result<(SessionId, Files), Error> {
    let harness = Harness::Claude.name();
    let id = session_of(harness, key);
    let files = match client.archived(id, LIMIT) {
        Err(Error::Refused { status, .. }) if status == StatusCode::NOT_FOUND => {
            let begin = HarnessOperation::BeginSession(NewSession {
                id,
                harness: harness.to_owned(),
                key: key.to_owned(),
            });
            let begun = client.operate(vec![Operation::Harness(begin)], LIMIT);
            // This is refused if another client began it meanwhile.
            client
                .archived(id, LIMIT)
                .or_else(|why| begun.and(Err(why)))?
        }
        files => files?,
    };
    let newest = files.into_iter().filter_map(|mut its| {
        let newest = (its.versions.pop()?, its.damage.is_some());
        Some((its.file.beside?, newest))
    });
    Ok((id, newest.collect()))
}

/// The files beside sessions, by where they really are.
#[derive(Default)]
struct Found {
    files: BTreeMap<PathBuf, Place>,
    problems: Vec<anyhow::Error>,
    come_to: HashSet<PathBuf>,
}

/// The folder in which Claude Code keeps the session that the call is for, and the others of its project.
struct Project<'a> {
    path: PathBuf,
    /// The name of that session's folder, and the key that it was named by.
    own: (&'a OsStr, &'a str),
}

impl Found {
    /// The files beside the session `key`, whose own file is at `path`, and beside the sessions of the other
    /// files that were `read` for it. Those may be anywhere, as links led to them, but what is beside them
    /// is taken only from the project of the session `key`.
    fn of(key: &str, path: &Path, read: &[ToRead]) -> Found {
        let mut found = Found::default();
        let folder = match path.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder,
            // That of a path which is a name alone.
            _ => Path::new("."),
        };
        let project = match fs::canonicalize(folder).with_context(|| cannot_read(folder)) {
            Ok(folder) => Project {
                path: folder,
                own: (path.file_stem().unwrap_or_default(), key),
            },
            Err(why) => {
                found.problems.push(why);
                return found;
            }
        };
        for file in read {
            let folder = match file.of {
                Whose::Session | Whose::Earlier => Some(file.path.with_extension("")),
                Whose::Subagent => file.path.ancestors().nth(2).map(Path::to_owned),
            };
            // One that is elsewhere is told only if it has something that is then left out.
            if let Some(folder) = folder.filter(|folder| !has_nothing_beside(folder)) {
                found.take(&folder, &project);
            }
        }
        found
    }

    /// Takes the file at `path`, or those in the folder there, with the ones nested in it. A link is
    /// followed to another session of the `project`, whose file it is then. One that leads nowhere is passed
    /// over, and so is a subagent's own file.
    fn take(&mut self, path: &Path, project: &Project) {
        if let Err(why) = self.try_to_take(path, project) {
            self.problems.push(why);
        }
    }

    fn try_to_take(&mut self, path: &Path, project: &Project) -> Result<()> {
        // Where it leads to says nothing of whether it is read.
        if project.is_read(path) {
            return Ok(());
        }
        let real = match fs::canonicalize(path) {
            Err(e) if is_nothing_there(&e) => return Ok(()),
            real => real.with_context(|| cannot_read(path))?,
        };
        if project.is_read(&real) || !self.come_to.insert(real.clone()) {
            return Ok(());
        }
        let cannot = || format!("{} was not archived", pretty(path));
        let place = project.place(&real).with_context(cannot)?;
        let about = fs::metadata(&real).with_context(|| cannot_read(path))?;
        if about.is_dir() {
            for path in names(&real)? {
                self.take(&path, project);
            }
            return Ok(());
        }
        if !about.is_file() {
            return Err(anyhow!("It is no file.")).with_context(cannot);
        }
        self.files.insert(real, place);
        Ok(())
    }
}

impl Project<'_> {
    /// Where what is at `path`, which has no link in it, is beside a session, if it is in the folder of one
    /// or is that itself.
    fn place(&self, path: &Path) -> Result<Place> {
        let inside = path.strip_prefix(&self.path).unwrap_or(Path::new(""));
        let mut parts = inside.components();
        let folder = parts.next().map_or(OsStr::new(""), |its| its.as_os_str());
        let beside = parts.as_path();
        if !self.is_of_session(folder) {
            bail!("It really is in no folder of a session of the project.");
        }
        let text = |its: &OsStr| its.to_str().map(str::to_owned);
        Ok(Place {
            session: match self.own {
                (own, key) if own == folder => key.to_owned(),
                _ => text(folder).context("The name of its session is not text.")?,
            },
            beside: text(beside.as_os_str()).context("Its name is not text.")?,
        })
    }

    /// Whether the folder `name` is that of a session: the harness keeps others beside them, such as its
    /// memory. The session's own file may be gone.
    fn is_of_session(&self, name: &OsStr) -> bool {
        let folder = self.path.join(name);
        let mut file = folder.clone().into_os_string();
        file.push(".jsonl");
        !name.is_empty()
            && folder.is_dir()
            && (name == self.own.0
                || Path::new(&file).is_file()
                || [RESULTS, SUBAGENTS]
                    .iter()
                    .any(|its| folder.join(its).is_dir()))
    }

    /// Whether `path` is that of a subagent's own file, which is read as a session.
    fn is_read(&self, path: &Path) -> bool {
        let inside = path.strip_prefix(&self.path);
        is_of_subagent(path) && inside.is_ok_and(|inside| inside.components().count() == 3)
    }
}

/// Whether a session's `folder` has no file but those of subagents, or is no folder.
fn has_nothing_beside(folder: &Path) -> bool {
    let all = |folder: &Path, are: &dyn Fn(&Path) -> bool| {
        let names = fs::read_dir(folder).and_then(|names| names.collect::<io::Result<Vec<_>>>());
        names.is_ok_and(|names| names.iter().all(|name| are(&name.path())))
    };
    let subagents = folder.join(SUBAGENTS);
    match fs::metadata(folder) {
        Ok(about) if !about.is_dir() => true,
        _ => all(folder, &|path| path == subagents) && all(&subagents, &is_of_subagent),
    }
}

fn is_nothing_there(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// The paths of what is in `folder`; none if it is not there.
fn names(folder: &Path) -> Result<Vec<PathBuf>> {
    let names = match fs::read_dir(folder) {
        Err(e) if is_nothing_there(&e) => return Ok(Vec::new()),
        names => names.and_then(|names| names.map(|name| Ok(name?.path())).collect()),
    };
    names.with_context(|| cannot_read(folder))
}

/// The files that a call found beside sessions, as the archive had them after it. It saves the next one
/// from reading them again, and nothing is lost with it.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Seen(BTreeMap<PathBuf, Known>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Known {
    state: State,
    /// Of its bytes in that state.
    sha256: String,
}

/// What of a file is another once it has changed. The time of the change is the kernel's own, which no
/// program sets, unlike that of the last writing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct State {
    inode: u64,
    length: u64,
    changed: (i64, i64),
}

impl State {
    fn of(about: &fs::Metadata) -> State {
        State {
            inode: about.ino(),
            length: about.len(),
            changed: (about.ctime(), about.ctime_nsec()),
        }
    }

    /// Whether it has been so for [`SETTLED`]. It is not if the clock was set back since.
    fn is_settled(&self) -> bool {
        let (seconds, nanoseconds) = self.changed;
        let changed = u64::try_from(seconds)
            .map(|seconds| UNIX_EPOCH + Duration::new(seconds, nanoseconds as u32));
        changed.is_ok_and(|changed| {
            SystemTime::now()
                .duration_since(changed)
                .is_ok_and(|since| since >= SETTLED)
        })
    }
}

impl Seen {
    /// What is in `note`; nothing if that is not there or cannot be read.
    fn read(note: &Path) -> Seen {
        let text = fs::read(note).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    fn write(&self, note: &Path) -> Result<()> {
        let folder = note.parent().expect("it is in a folder");
        fs::create_dir_all(folder).at(folder)?;
        file::replace(note, &serde_json::to_vec(self)?)
    }
}
