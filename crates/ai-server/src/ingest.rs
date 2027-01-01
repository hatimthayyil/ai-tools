//! Ingest: a session of a harness is read into the store as the harness writes it. What its file gained
//! is archived byte for byte, and what it says is recorded as the harness's operations on the session, in
//! one change, so how far a file was read is how much of it the archive has. It changes no thread.
//!
//! The bytes are read by the harness's own reader, which `ai` hands the server as its [`Readers`]. The
//! readers also find the files of a session, where the server reads one by itself.

mod file;

pub(crate) use self::file::read_on;

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Result, ensure};
use jiff::Timestamp;

use crate::{
    api::{HarnessFile, Ingested, NewBytes, Newest, Passage, Says, SessionFile, SessionId, Span},
    archive::{self, Archive},
    client::{self, Compared},
    store::{
        Store,
        ingest::{Line, session_of},
    },
};

/// The readers of the harnesses' session files.
pub trait Readers: Send + Sync + 'static {
    /// Whether the harness rewrites `file` in place, so that it cannot be read on. An error if it has no
    /// reader.
    fn rewrites(&self, harness: &str, file: &Path) -> Result<bool>;

    /// An error, which says why, if `file`, whose first line is `first`, is not that of the session `key`, or
    /// if the harness is still to rewrite it, as far as its reader can tell.
    fn check(&self, harness: &str, key: &str, file: &Path, first: &[u8]) -> Result<()>;

    /// The entry of each of the whole lines `bytes` of the file of the session `key`, in order. The first
    /// starts at byte `from` of the file, and `first` is the file's first line.
    fn read(
        &self,
        harness: &str,
        key: &str,
        first: &[u8],
        bytes: &[u8],
        from: u64,
    ) -> Result<Vec<Entry>>;

    /// The folder that a session began in, as `lines`, the first whole lines of its file, tell it. `None` if
    /// they tell none, or the harness has no reader.
    fn began_in(&self, harness: &str, lines: &[u8]) -> Option<PathBuf>;

    /// Has `into` read what the files of the session `key` gained since they were last read: its own, and
    /// those that the harness's files themselves link to it, each after those that the links show it may have
    /// copies from. A copy from a file that nothing links to is not noticed. The session worked in
    /// `directory`. `None` if it has no file.
    fn read_session(
        &self,
        into: &dyn Ingests,
        harness: &str,
        key: &str,
        directory: &Path,
    ) -> Result<Option<SessionRead>>;
}

/// Reads the files of sessions into the store: a client of the server, or the server itself.
pub trait Ingests {
    /// Reads what `file` gained since it was last read, as [`Client::ingest`](client::Client::ingest) does.
    fn ingest(
        &self,
        file: &HarnessFile,
        end: Option<u64>,
        compared: Compared,
    ) -> Result<Ingested, client::Error>;
}

/// What came of reading the files of a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionRead {
    /// What came of its own file. `None` if that was not read up to its last whole line.
    pub own: Option<OwnFile>,
    /// Why files were not read, its own or others, each in a line for the user.
    pub problems: Vec<String>,
}

/// A session's own file, up to where it ended when its reading began.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnFile {
    pub ingested: Ingested,
    /// How many bytes it had behind its last whole line: a line that is not finished, which is not read.
    pub unfinished: u64,
}

/// How many bytes of a session's file are read for the folder that it began in: most tell it in the first
/// few lines, and where those do not, more are read, once. A line with a picture can come before.
const BEGINNINGS: [u64; 2] = [64 << 10, 4 << 20];

/// One line of a session's file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The byte its line starts at.
    pub offset: u64,
    /// The harness's own id of it, if it has one.
    pub id: Option<EntryId>,
    pub of: Of,
    /// Its time, if the line tells one.
    pub time: Option<Timestamp>,
    /// In order; none if it says nothing of a conversation. An entry that its reader cannot tell has one.
    pub parts: Vec<Part>,
    /// What its reader does not know of it. Ingest records nothing of this.
    pub notes: Vec<String>,
}

/// The harness's own id of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryId {
    /// No other entry of any session of the harness has it, but the copies of this one.
    Anywhere(String),
    /// An entry of another session may have it too.
    InSession(String),
}

/// What an entry is of, as its harness tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    /// The session whose file it is in.
    Session,
    /// A subagent, and the file is not the subagent's own.
    Subagent,
    /// Another session, which it was copied from.
    Another,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// What tells it from the other parts of its entry.
    pub mark: Option<String>,
    /// Whether it opens a turn: a message from the user or from another agent.
    pub opens: bool,
    /// Ingest records nothing of it.
    pub says: Says,
}

/// What ingest is given where the server starts.
pub enum Setup {
    Reads(Box<dyn Readers>),
    /// This server has no reader, so it reads no session. Whoever has operations to do may ask it to do them.
    NoReader,
    /// The store takes nothing of sessions, threads and projects, whether it is read or asked for as an
    /// operation, and why.
    Refuses(String),
}

impl Setup {
    /// For a server that is not asked to.
    pub fn none() -> Setup {
        Setup::NoReader
    }

    /// The readers; or why no session is read.
    pub fn readers(&self) -> Result<&dyn Readers, &str> {
        match self {
            Setup::Reads(readers) => Ok(&**readers),
            Setup::NoReader => Err("This server has no reader of sessions."),
            Setup::Refuses(why) => Err(why),
        }
    }
}

/// Why nothing was read. Nothing was recorded either.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("{0}")]
    Here(String),
    /// The sender is to ask how far the file was read, and to send what comes after that.
    #[error("The file was read up to byte {0}, and these bytes start at another.")]
    NotNext(u64),
    #[error("{0} cannot be read as it grows: its harness rewrites it in place.")]
    Rewritten(String),
    #[error("{0}")]
    NotOfSession(String),
    #[error(
        "The archive has bytes of {0} that were added without being read, so nothing can be read behind them."
    )]
    Unread(String),
    #[error("What was read of {path} before is damaged in the archive: {damage}")]
    Damaged { path: String, damage: String },
}

/// The server's own store, which it reads sessions into by itself.
pub(crate) struct Here<'a> {
    pub setup: &'a Setup,
    pub store: &'a Store,
    pub archive: &'a Archive,
    /// Once it is set, no further piece of a file is read.
    pub gives_up: &'a AtomicBool,
}

/// How many bytes of a file the server reads at once by itself, and the rest of the line that they end in.
/// Nobody else writes to the store meanwhile, and a read can be given up only after it.
const PIECE: u64 = 4 << 20;

impl Here<'_> {
    fn goes_on(&self) -> Result<(), client::Error> {
        match self.gives_up.load(Ordering::Relaxed) {
            true => Err(client::Error::GivenUp),
            false => Ok(()),
        }
    }
}

impl Ingests for Here<'_> {
    fn ingest(
        &self,
        file: &HarnessFile,
        end: Option<u64>,
        compared: Compared,
    ) -> Result<Ingested, client::Error> {
        let Here {
            setup,
            store,
            archive,
            ..
        } = self;
        let newest = || {
            self.goes_on()?;
            let read = read_of(setup, store, archive, file);
            Ok(read.map_err(client::Error::Failed)??)
        };
        read_on(file, end, compared, PIECE, newest, |new, bytes| {
            self.goes_on()?;
            let ingested = ingest(setup, store, archive, &new, &bytes);
            match ingested.map_err(client::Error::Failed)? {
                Err(Refused::NotNext(_)) => Ok(None),
                ingested => Ok(Some(ingested?)),
            }
        })
    }
}

/// Reads `new`, the bytes that the file of a session gained, and records them and what they say, all or
/// nothing. Bytes that were read before are never read again, so whoever had no answer may ask again. That
/// the file still holds what was read before is for the caller to see.
pub fn ingest(
    setup: &Setup,
    store: &Store,
    archive: &Archive,
    new: &NewBytes,
    bytes: &[u8],
) -> Result<Result<Ingested, Refused>> {
    let NewBytes {
        harness, key, path, ..
    } = new;
    let of = HarnessFile {
        harness: harness.clone(),
        key: key.clone(),
        path: path.clone(),
    };
    let (readers, read) = match may_read(setup, store, &of)? {
        Ok(its) => its,
        Err(refused) => return Ok(Err(refused)),
    };
    let file = SessionFile::of(session_of(harness, key));
    if new.from != read {
        return Ok(Err(Refused::NotNext(read)));
    }
    let bytes = whole_lines(bytes);
    if bytes.is_empty() {
        return Ok(Ok(Ingested {
            to: read,
            ..Ingested::default()
        }));
    }

    let first = match read {
        0 => bytes
            .split_inclusive(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default()
            .to_vec(),
        _ => archive
            .reader(store)
            .first_line(&file, 0)?
            .map_err(anyhow::Error::msg)?,
    };
    if let Err(why) = readers.check(harness, key, Path::new(path), &first) {
        return Ok(Err(Refused::NotOfSession(format!("{why:#}"))));
    }
    let entries = readers.read(harness, key, &first, bytes, read)?;
    let lines = lines(bytes, read, entries)?
        .into_iter()
        .map(|(text, entry)| Line {
            at: Passage::new(file.clone(), 0, entry.offset, text),
            entry,
        })
        .collect();
    let mut recorded = Ingested::default();
    let added = archive.put(store, &file, (0, read), bytes, new.completes, |blocks| {
        recorded = store.record_lines(harness, key, blocks, lines)?;
        Ok(())
    })?;
    Ok(match added {
        Ok(version) => Ok(Ingested {
            to: version.length,
            ..recorded
        }),
        Err(archive::Refused::Damaged(damage)) => Err(Refused::Damaged {
            path: path.clone(),
            damage,
        }),
        // Another read it on meanwhile.
        Err(archive::Refused::NotNext(newest)) => {
            Err(Refused::NotNext(newest.map_or(0, |its| its.length)))
        }
        Err(refused @ archive::Refused::NoSession(_)) => return Err(refused.into()),
    })
}

/// What was read of a file, if it may be read at all.
pub fn read_of(
    setup: &Setup,
    store: &Store,
    archive: &Archive,
    file: &HarnessFile,
) -> Result<Result<Option<Newest>, Refused>> {
    if let Err(refused) = may_read(setup, store, file)? {
        return Ok(Err(refused));
    }
    let file = SessionFile::of(session_of(&file.harness, &file.key));
    archive.newest(store, &file).map(Ok)
}

/// The folder that the session `id` of `harness` began in, told from what was read of its file. `None` if its
/// first lines tell none, or if the session was never read. Whatever keeps the lines from being read is no
/// error, as a thread is told without the folder; those before it are used.
pub fn began_in(
    setup: &Setup,
    store: &Store,
    archive: &Archive,
    harness: &str,
    id: SessionId,
) -> Option<PathBuf> {
    let readers = setup.readers().ok()?;
    let file = SessionFile::of(id);
    let read = store.read_to(&file).ok()??;
    let mut archived = archive.reader(store);
    let mut bytes = Vec::new();
    for most in BEGINNINGS {
        let from = bytes.len() as u64;
        let length = read.min(most) - from;
        if length == 0 {
            break;
        }
        let span = Span {
            file: file.clone(),
            version: 0,
            from,
            length,
        };
        let is_whole = matches!(archived.read_into(&mut bytes, &span), Ok(Ok(())));
        let folder = readers.began_in(harness, whole_lines(&bytes));
        if folder.is_some() {
            return folder;
        }
        if !is_whole {
            break;
        }
    }
    None
}

/// `bytes` up to the end of the last line that is whole.
fn whole_lines(bytes: &[u8]) -> &[u8] {
    let last = bytes.iter().rposition(|byte| *byte == b'\n');
    &bytes[..last.map_or(0, |at| at + 1)]
}

/// The readers, and how far the file was read.
fn may_read<'a>(
    setup: &'a Setup,
    store: &Store,
    file: &HarnessFile,
) -> Result<Result<(&'a dyn Readers, u64), Refused>> {
    let readers = match setup.readers() {
        Ok(readers) => readers,
        Err(why) => return Ok(Err(Refused::Here(why.to_owned()))),
    };
    if readers.rewrites(&file.harness, Path::new(&file.path))? {
        return Ok(Err(Refused::Rewritten(file.path.clone())));
    }
    let of = SessionFile::of(session_of(&file.harness, &file.key));
    Ok(match store.read_to(&of)? {
        Some(read) => Ok((readers, read)),
        None => Err(Refused::Unread(file.path.clone())),
    })
}

/// Each of the whole lines `bytes`, without its newline, with its entry. An error if the reader left one
/// out, or made one up.
fn lines(bytes: &[u8], from: u64, entries: Vec<Entry>) -> Result<Vec<(&[u8], Entry)>> {
    let mut at = from;
    let lines: Vec<(u64, &[u8])> = bytes
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| {
            let start = at;
            at += line.len() as u64;
            (start, &line[..line.len() - 1])
        })
        .collect();
    let is_each = lines.len() == entries.len()
        && lines
            .iter()
            .zip(&entries)
            .all(|((at, _), entry)| *at == entry.offset);
    ensure!(
        is_each,
        "The reader of the session did not hand over each line."
    );
    Ok(lines
        .into_iter()
        .map(|(_, line)| line)
        .zip(entries)
        .collect())
}
