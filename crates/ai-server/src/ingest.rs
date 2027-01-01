//! Ingest: a session of a harness is read into the store as the harness writes it. What its file gained
//! is archived byte for byte, and what it says is recorded as the harness's operations on the session, in
//! one change, so how far a file was read is how much of it the archive has. It changes no thread.
//!
//! The bytes are read by the harness's own reader, which `ai` hands the server as its [`Readers`].

use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::{
    api::{HarnessFile, Ingested, NewBytes, Newest, Passage, SessionFile, Span},
    archive::{self, Archive},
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
}

/// One line of a session's file, as far as ingest asks what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The byte its line starts at.
    pub offset: u64,
    /// The harness's own id of it, if it has one.
    pub id: Option<EntryId>,
    pub of: Of,
    /// In order; none if it says nothing of a conversation. An entry that its reader cannot tell has one.
    pub parts: Vec<Part>,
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
}

/// What ingest is given where the server starts.
pub enum Setup {
    Reads(Box<dyn Readers>),
    /// This server reads no session, and why.
    Refuses(String),
}

impl Setup {
    /// For a server that is not asked to.
    pub fn none() -> Setup {
        Setup::Refuses("This server has no reader of sessions.".to_owned())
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
    let bytes = &bytes[..bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1)];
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
        _ => first_line(store, archive, &file, read)?,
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

/// The readers, and how far the file was read.
fn may_read<'a>(
    setup: &'a Setup,
    store: &Store,
    file: &HarnessFile,
) -> Result<Result<(&'a dyn Readers, u64), Refused>> {
    let readers = match setup {
        Setup::Reads(readers) => &**readers,
        Setup::Refuses(why) => return Ok(Err(Refused::Here(why.clone()))),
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

/// The first line of a file that was read up to `read`, from the archive.
fn first_line(store: &Store, archive: &Archive, file: &SessionFile, read: u64) -> Result<Vec<u8>> {
    let mut length = 1 << 16;
    loop {
        let span = Span {
            file: file.clone(),
            version: 0,
            from: 0,
            length: read.min(length),
        };
        let mut bytes = archive
            .read(store, &span)?
            .context("The archive lost the file's start")?;
        if let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
            bytes.truncate(end + 1);
            return Ok(bytes);
        }
        ensure!(length < read, "The archive has no whole line of the file");
        length *= 16;
    }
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
