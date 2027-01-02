//! Ingest: what `ai` asks of the server so that the store has what a session's files say, and what it
//! hands the server to read them with. The crate `ai-server` does the rest.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use ai_server::{
    api::{self, HarnessFile, Ingested},
    client::{Client, Compared, Error},
    ingest::{Entry, EntryId, Ingests, Of, OwnFile, Part, Readers, SessionRead, Setup},
};
use anyhow::{Context, Result, anyhow};
use axum::http::StatusCode;

use crate::{
    error,
    file::pretty,
    harness::{Env, Harness},
    settings_file::{HOME_VAR, Homes, same},
    text::plural,
    thread::model::{self, Belongs, Kind, Marker, Says, What},
};

mod beside;

/// How long the server may take for one piece of a file.
const LIMIT: Duration = Duration::from_secs(10 * 60);

/// What the server for `homes` reads sessions with. For the user's own home it reads none and takes no
/// operation, but only for one that `AI_HOME` names, as long as the form of those records may change.
pub fn setup(homes: &Homes) -> Setup {
    let is_own = std::env::var_os(HOME_VAR).is_none()
        || same(&homes.machine, &Homes::at(&homes.home).machine)
        // While it is not made yet.
        || homes.machine.parent().is_some_and(|dir| same(dir, &homes.home));
    match is_own {
        true => Setup::Refuses(
            "Sessions, threads and projects are not recorded in the store of your own home yet. The form of \
             their records may still change, and a store that holds them in an older form would not open, \
             with your memory in it. Set AI_HOME to another folder, and run `ai server run` with it."
                .to_owned(),
        ),
        false => Setup::Reads(Box::new(Adapters)),
    }
}

/// The readers of the harnesses' adapters.
struct Adapters;

impl Readers for Adapters {
    fn rewrites(&self, harness: &str, file: &Path) -> Result<bool> {
        Ok(harness.parse::<Harness>()?.adapter().rewrites(file))
    }

    fn check(&self, harness: &str, key: &str, file: &Path, first: &[u8]) -> Result<()> {
        let harness: Harness = harness.parse()?;
        harness.adapter().check(key, file, first)
    }

    fn read(
        &self,
        harness: &str,
        key: &str,
        first: &[u8],
        bytes: &[u8],
        from: u64,
    ) -> Result<Vec<Entry>> {
        let harness: Harness = harness.parse()?;
        let entries = harness.adapter().entries_of(first, bytes, from);
        Ok(entries
            .into_iter()
            .map(|e| entry(harness, key, e))
            .collect())
    }

    fn began_in(&self, harness: &str, lines: &[u8]) -> Option<PathBuf> {
        harness.parse::<Harness>().ok()?.adapter().began_in(lines)
    }

    fn read_session(
        &self,
        into: &dyn Ingests,
        harness: &str,
        key: &str,
        directory: &Path,
    ) -> Result<Option<SessionRead>> {
        let var = |name: &str| std::env::var(name).ok();
        read_session(&var, into, harness.parse()?, key, directory)
    }
}

/// [`Readers::read_session`], where `var` tells which folder the harness keeps its sessions in.
fn read_session(
    var: Env,
    into: &dyn Ingests,
    harness: Harness,
    key: &str,
    directory: &Path,
) -> Result<Option<SessionRead>> {
    let Some(path) = harness.adapter().transcript(var, key, directory) else {
        return Ok(None);
    };
    let (done, ..) = read_files(into, harness, key, &path, Compared::End)?;
    Ok(Some(SessionRead {
        problems: done.problems(),
        own: done.own.map(|ingested| OwnFile {
            ingested,
            unfinished: done.unfinished,
        }),
    }))
}

/// The server that a client asks.
struct Asked<'a>(&'a Client);

impl Ingests for Asked<'_> {
    fn ingest(
        &self,
        file: &HarnessFile,
        end: Option<u64>,
        compared: Compared,
    ) -> Result<Ingested, Error> {
        self.0.ingest(file, end, compared, LIMIT)
    }
}

/// What the server asks of an entry of the file of `harness`'s session `key`.
fn entry(harness: Harness, key: &str, entry: model::Entry) -> Entry {
    // Of a failed run. Pi's file tells the end of no turn, so there it is not known to go on.
    let goes_on = matches!(harness, Harness::Claude) && !entry.ends_turn();
    Entry {
        offset: entry.offset,
        id: entry.id.map(|id| match harness {
            // A UUID, which a copy keeps.
            Harness::Claude => EntryId::Anywhere(id),
            // A number that each session counts from 0, and one of 8 hex digits. Both tell of a copy.
            Harness::Codex | Harness::Pi => EntryId::InSession(id),
        }),
        of: match entry.belongs {
            Belongs::Main => Of::Session,
            Belongs::Copy(_) => Of::Another,
            Belongs::Subagent(agent) => match harness {
                Harness::Claude if !is_file_of(key, agent.as_deref()) => Of::Subagent,
                // The file of a Codex subagent has no other's entries but copies.
                Harness::Claude | Harness::Codex | Harness::Pi => Of::Session,
            },
        },
        time: entry.ts,
        parts: match entry.says {
            Says::Nothing => Vec::new(),
            Says::Unknown => vec![Part {
                mark: None,
                opens: false,
                says: api::Says::Unknown,
            }],
            Says::Parts(parts) => parts
                .into_iter()
                .map(|part| Part {
                    mark: part.mark,
                    opens: matches!(&part.what, What::Read { kind, .. } if kind.opens()),
                    says: match part.what {
                        What::Read { kind, .. } => told(harness, kind, goes_on),
                        What::Unknown => api::Says::Unknown,
                    },
                })
                .collect(),
        },
        notes: entry.unknown,
    }
}

/// What a part of an entry says, as the server tells it. If that is that the run failed, `goes_on` is whether
/// the turn does.
fn told(harness: Harness, kind: Kind, goes_on: bool) -> api::Says {
    match kind {
        Kind::User(text) => api::Says::User { text },
        Kind::Work { from, text } => {
            let opened = harness.adapter().open(&from, &text);
            api::Says::Agent {
                from,
                text: opened.body,
                notice: opened.notice,
            }
        }
        Kind::Text(text) => api::Says::Assistant { text },
        Kind::ToolCall { id, name, input } => api::Says::ToolCall {
            call: id,
            name,
            input,
        },
        Kind::ToolResult {
            id,
            output,
            is_error,
        } => api::Says::ToolResult {
            call: id,
            output,
            // Codex's reader has no failure for any, as the file does not say.
            has_failed: match harness {
                Harness::Claude | Harness::Pi => Some(is_error),
                Harness::Codex => None,
            },
        },
        Kind::Marker(marker) => api::Says::Marker(match marker {
            Marker::Compaction => api::Marker::Compaction,
            Marker::Summary => api::Marker::Summary,
            Marker::Interrupt => api::Marker::Interrupt,
            Marker::Failed(error) => api::Marker::Failed { error, goes_on },
        }),
    }
}

/// The folder of a Claude Code session's subagents, in the folder that has the session's name.
const SUBAGENTS: &str = "subagents";

/// Whether `key` is that of a file of `agent`, or of any subagent if the entry names none.
fn is_file_of(key: &str, agent: Option<&str>) -> bool {
    let name = key.split_once(&format!("/{SUBAGENTS}/agent-"));
    name.is_some_and(|(_, name)| agent.is_none_or(|agent| name == agent))
}

/// The file of a subagent, links followed.
struct OfSubagent {
    /// The path from the folder of the project, without its extension. An agent's id alone would not do, as
    /// one that runs on through a `/clear` has a file in the folder of each session.
    key: String,
    /// The key of the session whose folder it is in, and where that session's own file is.
    session: String,
    session_file: PathBuf,
}

impl OfSubagent {
    fn of(path: &Path) -> Option<OfSubagent> {
        let folder = path.parent()?;
        let session = folder.parent()?;
        let session_file = session.with_extension("jsonl");
        let session = session.file_name()?.to_str()?;
        let name = path.file_stem()?.to_str()?;
        (folder.file_name()? == SUBAGENTS).then(|| OfSubagent {
            key: format!("{session}/{SUBAGENTS}/{name}"),
            session: session.to_owned(),
            session_file,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The session, and its own file.
    Session,
    /// Another session, which the session goes on from.
    Earlier,
    Subagent,
}

/// A file that is read in a call.
struct ToRead {
    of: Whose,
    key: String,
    path: PathBuf,
    made: SystemTime,
    /// How far it is read.
    length: u64,
}

impl ToRead {
    fn new(of: Whose, key: String, path: &Path) -> Result<ToRead> {
        let about = fs::metadata(path).with_context(|| cannot_read(path))?;
        Ok(ToRead {
            of,
            key,
            path: path.to_owned(),
            made: about.created().or_else(|_| about.modified())?,
            length: 0,
        })
    }
}

fn cannot_read(path: &Path) -> String {
    format!("Cannot read {}", pretty(path))
}

/// Whether `path` is named as the file of a subagent is.
fn is_of_subagent(path: &Path) -> bool {
    path.parent().and_then(Path::file_name) == Some(SUBAGENTS.as_ref())
        && path.extension() == Some("jsonl".as_ref())
        && (path.file_name().and_then(|name| name.to_str()))
            .is_some_and(|name| name.starts_with("agent-"))
}

/// The files of subagents that go with the session file at `path`, as Claude Code keeps them: no other
/// harness has files there. A link leads to the file of another session's subagent, which goes on in this
/// one. One that leads nowhere is passed over.
fn subagent_files_of(path: &Path) -> Result<Vec<PathBuf>> {
    let folder = path.with_extension("").join(SUBAGENTS);
    let cannot = || cannot_read(&folder);
    let names = match fs::read_dir(&folder) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        names => names.with_context(cannot)?,
    };
    let mut files = Vec::new();
    for name in names {
        let path = name.with_context(cannot)?.path();
        if !is_of_subagent(&path) {
            continue;
        }
        match fs::canonicalize(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            path => files.push(path.with_context(cannot)?),
        }
    }
    Ok(files)
}

/// The files to read for the session `key`, whose own file is at `path`, in order, and why others that go
/// with it are never read.
///
/// A file can begin with a copy of entries from one made before it, and an entry is recorded where the
/// store first meets it. So each file is read after those that it may have copies from: first the sessions
/// that this one goes on from, whose subagents' files it has links to, then its own, then its subagents',
/// each kind in the order they were made. And each is read to where it ended before any of those ended, so
/// that it has no copy of what they are not read to.
fn files_of(key: &str, path: &Path) -> Result<(Vec<ToRead>, Vec<anyhow::Error>)> {
    let mut earlier = BTreeMap::new();
    let mut subagents = Vec::new();
    let mut problems = Vec::new();
    for file in subagent_files_of(path)? {
        let Some(its) = OfSubagent::of(&file) else {
            problems.push(anyhow!("{} is no subagent's file.", pretty(&file)));
            continue;
        };
        // Where the own file of that session is gone, the copies are all there is of it.
        let is_linked = !same(&its.session_file, path)
            && its
                .session_file
                .try_exists()
                .with_context(|| cannot_read(&its.session_file))?;
        if is_linked && !earlier.contains_key(&its.session) {
            let key = its.session.clone();
            let session = ToRead::new(Whose::Earlier, key.clone(), &its.session_file)?;
            earlier.insert(key, session);
        }
        subagents.push(ToRead::new(Whose::Subagent, its.key, &file)?);
    }
    let mut earlier: Vec<ToRead> = earlier.into_values().collect();
    for files in [&mut earlier, &mut subagents] {
        files.sort_by(|a, b| (a.made, &a.key).cmp(&(b.made, &b.key)));
    }
    let own = ToRead::new(Whose::Session, key.to_owned(), path)?;
    let mut files: Vec<ToRead> = earlier.into_iter().chain([own]).chain(subagents).collect();
    for file in files.iter_mut().rev() {
        let about = fs::metadata(&file.path).with_context(|| cannot_read(&file.path))?;
        file.length = about.len();
    }
    Ok((files, problems))
}

/// What a call read.
#[derive(Default)]
pub struct Done {
    /// From the session's own file, if that was come to.
    pub own: Option<Ingested>,
    /// How many bytes that file had behind its last whole line.
    pub unfinished: u64,
    /// From how many files of the sessions that it goes on from, and from them all.
    pub earlier: (usize, Ingested),
    /// From how many files of its subagents, and from them all.
    pub subagents: (usize, Ingested),
    /// Why files were refused, which asking again does not change. Those after them were read.
    pub refused: Vec<anyhow::Error>,
    /// Where a file could not be read for now, and nothing after it was read.
    pub stopped: Option<Stopped>,
    /// The files beside the sessions, which are archived and not read.
    pub beside: beside::Done,
}

pub struct Stopped {
    pub why: anyhow::Error,
    /// How many files were to be read after that one.
    pub left: usize,
}

impl Done {
    /// Why files were not read, each in a line.
    pub fn problems(&self) -> Vec<String> {
        let refused = self.refused.iter().map(error::line);
        let stopped = self.stopped.iter().map(|Stopped { why, left }| {
            format!(
                "Reading stopped, with {} left after this one: {}",
                plural(*left as u64, "file"),
                error::line(why)
            )
        });
        let beside = self.beside.problems.iter().map(error::line);
        refused.chain(stopped).chain(beside).collect()
    }
}

/// Has the server of `client`, which is that for `homes`, read what the file of `harness`'s session `key` at
/// `path`, those of its subagents and those of the sessions that it goes on from gained since they were last
/// read. Then it archives the files that Claude Code keeps beside them, so that it has each that a line which
/// was read names.
pub fn ingest(
    client: &Client,
    homes: &Homes,
    harness: Harness,
    key: &str,
    path: &Path,
    compared: Compared,
) -> Result<Done> {
    let (mut done, files, come_to) = read_files(&Asked(client), harness, key, path, compared)?;
    if harness == Harness::Claude {
        let (read, left) = files.split_at(come_to);
        done.beside = beside::archive(client, homes, (key, path), read, left, compared);
    }
    Ok(done)
}

/// Has `into` read the files that go with the session, and gives them in their order, with how many of them,
/// from the first, have sessions whose files beside are to be archived. Of a server that reads no sessions
/// that is none.
fn read_files(
    into: &dyn Ingests,
    harness: Harness,
    key: &str,
    path: &Path,
    compared: Compared,
) -> Result<(Done, Vec<ToRead>, usize)> {
    let (files, refused) = files_of(key, path)?;
    let mut done = Done {
        refused,
        ..Done::default()
    };
    // Whether the server reads sessions, which it says at the first file. Nothing else is sent before.
    let mut reads = false;
    // How many of the files have sessions whose files beside are archived.
    let mut come_to = files.len();
    for (at, file) in files.iter().enumerate() {
        let Some(path) = file.path.to_str() else {
            let path = pretty(&file.path);
            done.refused
                .push(anyhow!("{path} was not read: its name is not text."));
            continue;
        };
        let of = HarnessFile {
            harness: harness.name().to_owned(),
            key: file.key.clone(),
            path: path.to_owned(),
        };
        let its = into.ingest(&of, Some(file.length), compared);
        reads = match &its {
            // The server had answered before the file was opened.
            Ok(_) | Err(Error::FileUnreadable { .. }) => true,
            Err(Error::Refused { status, .. }) if *status == StatusCode::FORBIDDEN => false,
            // It fails only at what it does once it has seen that it reads them.
            Err(Error::Refused { status, .. }) if status.is_server_error() => true,
            Err(why) => reads || why.is_of_the_file(),
        };
        let its = match its {
            Ok(its) => its,
            // To wait for it would never end, so what comes after it is read, copies of it too: they are
            // the only record of what was not read of it.
            Err(why) if why.is_of_the_file() => {
                done.refused.push(why.into());
                continue;
            }
            Err(why) => {
                let left = files.len() - at - 1;
                // One that cannot be opened says nothing of the server, which the others are sent to.
                if !matches!(why, Error::FileUnreadable { .. }) {
                    come_to = at + 1;
                }
                let why = why.into();
                done.stopped = Some(Stopped { why, left });
                break;
            }
        };
        let of_all = match file.of {
            Whose::Session => {
                done.unfinished = file.length.saturating_sub(its.to);
                done.own = Some(its);
                continue;
            }
            Whose::Earlier => &mut done.earlier,
            Whose::Subagent => &mut done.subagents,
        };
        *of_all = (of_all.0 + 1, of_all.1.and(its));
    }
    Ok((done, files, if reads { come_to } else { 0 }))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use serde_json::json;

    use super::*;

    /// Notes each file that it is given, and reads it up to its last whole line.
    #[derive(Default)]
    struct Noting(RefCell<Vec<(String, PathBuf)>>);

    impl Ingests for Noting {
        fn ingest(
            &self,
            file: &HarnessFile,
            _: Option<u64>,
            _: Compared,
        ) -> Result<Ingested, Error> {
            let text = fs::read_to_string(&file.path).unwrap();
            let path = PathBuf::from(&file.path);
            self.0.borrow_mut().push((file.key.clone(), path));
            Ok(Ingested {
                to: text.rfind('\n').map_or(0, |at| at as u64 + 1),
                ..Ingested::default()
            })
        }
    }

    /// Claude Code lets the tool run that the model called before the error. Pi tells the end of no turn.
    #[test]
    fn a_turn_goes_on_after_a_failed_run_only_where_the_reader_finds_no_end_of_it() {
        let claude = |stop: &str| {
            json!({"type": "assistant", "uuid": "e1", "timestamp": "2026-12-01T10:00:00Z",
                "isApiErrorMessage": true, "message": {"model": "<synthetic>", "stop_reason": stop,
                "content": [{"type": "text", "text": "Overloaded."}]}})
        };
        let pi = json!({"type": "message", "id": "0a1b2c3d", "parentId": null,
            "timestamp": "2026-12-01T10:00:00Z", "message": {"role": "assistant", "content": [],
            "stopReason": "error", "errorMessage": "Overloaded."}});
        for (harness, line, expected) in [
            ("claude", claude("tool_use"), true),
            ("claude", claude("stop_sequence"), false),
            ("pi", pi, false),
        ] {
            let line = format!("{line}\n");
            let entries = Adapters.read(harness, "s-1", b"", line.as_bytes(), 0);
            let says: Vec<_> = (entries.unwrap().into_iter())
                .flat_map(|entry| entry.parts)
                .map(|part| serde_json::to_value(part.says).unwrap())
                .collect();
            let failed = json!({"kind": "marker", "marker": "failed", "error": "Overloaded.",
                "goes_on": expected});
            assert_eq!(says, [failed], "{line}");
        }
    }

    #[test]
    fn a_session_is_found_by_its_harness_its_id_and_its_directory() {
        let home = tempfile::TempDir::new().unwrap();
        let (claude, codex) = (home.path().join("claude"), home.path().join("codex"));
        let var = |name: &str| match name {
            "CLAUDE_CONFIG_DIR" => Some(claude.to_str()?.to_owned()),
            "CODEX_HOME" => Some(codex.to_str()?.to_owned()),
            _ => None,
        };
        let id = "01a2d2ff-e149-7f22-8cce-1bcff4595bd6";
        let write = |path: PathBuf| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "{}\n{\"un").unwrap();
            path
        };
        let in_one = write(claude.join(format!("projects/-work-one/{id}.jsonl")));
        let in_two = write(claude.join(format!("projects/-work-two/{id}.jsonl")));
        let of_codex = format!("sessions/2026/12/01/rollout-2026-12-01T00-00-00-{id}.jsonl");
        let of_codex = write(codex.join(of_codex));
        for (harness, directory, file) in [
            (Harness::Claude, "/work/one", &in_one),
            (Harness::Claude, "/work/two", &in_two),
            (Harness::Codex, "/work/one", &of_codex),
        ] {
            let into = Noting::default();
            let read = read_session(&var, &into, harness, id, Path::new(directory));
            let SessionRead { own, problems } = read.unwrap().unwrap();
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(own.unwrap().unfinished, 4);
            assert_eq!(into.0.into_inner(), [(id.to_owned(), file.clone())]);
        }
        let other = "01a2d2ff-e149-7f22-8cce-1bcff4595bd7";
        let read = read_session(
            &var,
            &Noting::default(),
            Harness::Claude,
            other,
            Path::new("/work/one"),
        );
        assert_eq!(read.unwrap(), None);
    }
}
