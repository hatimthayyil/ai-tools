//! The archive: what harnesses wrote for their sessions, byte for byte, outside the database. All that
//! uses it does so by [`Archive`]: it adds bytes and reads a range of them back. What is there the store
//! tells, whose log has a record of each block.
//!
//! A block is what was added at once, or a piece of it, compressed. It is on the disk before its record is
//! made, so that every block in the log is there, and it is never rewritten. A block that has no record
//! is not part of the archive: whoever sent it had no answer, and sends it again.
//!
//! Where the blocks are, `folder` alone knows. Another home for them, such as an S3 store, is a module
//! like it and a kind of [`Location`].

mod check;
mod folder;

use std::{
    collections::HashMap,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use anyhow::{Context as _, Result, ensure};
use flate2::bufread::GzDecoder;
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

pub use self::check::Checks;
use self::folder::Folder;
use crate::{
    api::{
        ArchivedFile, ArchivedSession, Newest, Passage, SessionFile, SessionId, Span, Version, hex,
    },
    store::{Store, block::Block, export::gzip},
};

/// How many bytes a block holds at most. Reading any of them decompresses the block from its start, and
/// longer ones hardly compress better.
const LONGEST: usize = 1 << 20;

/// Where the archive of `data_folder` is.
pub fn path(data_folder: &Path) -> PathBuf {
    data_folder.join("archive")
}

/// Where a block is. Only the archive looks into it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Location {
    /// In the folder of the archive.
    Folder(folder::Location),
}

/// How a block is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Form {
    /// Compressed by gzip, and not encrypted.
    Gzip,
}

/// Why bytes were not added.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("There is no session {0}.")]
    NoSession(SessionId),
    /// Something else was added since the sender asked, or it did not ask.
    #[error("These bytes are not the next: the archive has {}.", told(.0.as_ref()))]
    NotNext(Option<Version>),
    /// What was archived of the version is not all there any more. The harness's file may have it still, so
    /// all of that is to be sent as a new version.
    #[error("The version that these bytes go on from is damaged: {0}")]
    Damaged(String),
}

fn told(newest: Option<&Version>) -> String {
    match newest {
        Some(version) => format!("{} bytes of version {}", version.length, version.number),
        None => "nothing of the file".to_owned(),
    }
}

pub struct Archive {
    folder: Folder,
    /// Held by the one that adds. For each file that was added to since the server started, how far it is
    /// hashed, so that the next addition does not have to read all of it again.
    hashed: Mutex<HashMap<SessionFile, Hashed>>,
    /// The versions that were found damaged, by their numbers, and how.
    damaged: Mutex<HashMap<(SessionFile, u64), String>>,
    /// Where the checks note the last that found nothing wrong.
    note: PathBuf,
}

struct Hashed {
    version: u64,
    length: u64,
    context: Context,
}

impl Archive {
    /// The archive of `data_folder`. Its folder is made when something is first added.
    pub fn of(data_folder: &Path) -> Archive {
        Archive {
            folder: Folder::at(path(data_folder)),
            hashed: Mutex::default(),
            damaged: Mutex::default(),
            note: check::note(data_folder),
        }
    }

    /// The newest version of `file`, if any of it is archived.
    pub fn newest(&self, store: &Store, file: &SessionFile) -> Result<Option<Newest>> {
        Ok(store.last_block(file)?.map(|last| {
            let version = last.version_to_here();
            Newest {
                damage: self.damage(file, version.number),
                version,
                last: last.passage,
            }
        }))
    }

    /// The files of a session; `None` if there is no such session.
    pub fn files(&self, store: &Store, session: SessionId) -> Result<Option<Vec<ArchivedFile>>> {
        let mut files = store.archived(session)?;
        self.tell_damage(files.iter_mut().flatten());
        Ok(files)
    }

    /// Every session that has files here.
    pub fn sessions(&self, store: &Store) -> Result<Vec<ArchivedSession>> {
        let mut sessions = store.archived_sessions()?;
        self.tell_damage(sessions.iter_mut().flat_map(|its| &mut its.files));
        Ok(sessions)
    }

    fn tell_damage<'a>(&self, files: impl Iterator<Item = &'a mut ArchivedFile>) {
        for its in files {
            let newest = its.versions.last();
            its.damage = newest.and_then(|newest| self.damage(&its.file, newest.number));
        }
    }

    /// Adds `bytes` to a version of `file`, all or none, and tells the version as it is then. `at` is its
    /// number and the place in it: the end of the newest version, or 0 in the one after it. `completes`
    /// says that the file has no more.
    pub fn add(
        &self,
        store: &Store,
        file: &SessionFile,
        at: (u64, u64),
        bytes: &[u8],
        completes: bool,
    ) -> Result<Result<Version, Refused>> {
        // Sessions are never removed, so it holds for what follows.
        if !store.has_session(file.session)? {
            return Ok(Err(Refused::NoSession(file.session)));
        }
        self.put(store, file, at, bytes, completes, |blocks| {
            store.add_blocks(blocks)
        })
    }

    /// [`Self::add`], where `record` records the blocks, which are on the disk then. It may make the
    /// session too. It is not asked to where there is nothing to add.
    pub fn put(
        &self,
        store: &Store,
        file: &SessionFile,
        at: (u64, u64),
        bytes: &[u8],
        completes: bool,
        record: impl FnOnce(Vec<Block>) -> Result<()>,
    ) -> Result<Result<Version, Refused>> {
        let (version, from) = at;
        // Asked first: a block that is written and then gets no record takes up room for nothing.
        store.takes_records()?;
        // A version that has no bytes has a block all the same, which says that it is there.
        let pieces: Vec<&[u8]> = match bytes {
            [] => vec![bytes],
            _ => bytes.chunks(LONGEST).collect(),
        };
        let compressed = pieces.iter().map(|piece| gzip::member(piece));
        let compressed: Vec<Vec<u8>> = compressed.collect::<std::io::Result<_>>()?;

        let mut hashed = self.hashed.lock().unwrap_or_else(PoisonError::into_inner);
        let last = store.last_block(file)?;
        let newest = last.as_ref().map(Block::version_to_here);
        let goes_on = matches!(&newest, Some(its) if (its.number, its.length) == at);
        let begins = at == (newest.as_ref().map_or(0, |its| its.number + 1), 0);
        let damaged = |damage: String| {
            self.note_damage(file, version, Some(damage.clone()));
            Ok(Err(Refused::Damaged(damage)))
        };
        let (mut context, end) = match newest.zip(last) {
            Some((newest, last)) if goes_on => {
                if bytes.is_empty() && (newest.is_complete || !completes) {
                    return Ok(Ok(newest));
                }
                if let Some(damage) = self.damage(file, version) {
                    return Ok(Err(Refused::Damaged(damage)));
                }
                let Location::Folder(last) = last.location;
                let end = match self.folder.behind(&last) {
                    Err(e) if is_damage(&e) => return damaged(lost(&last, &e)),
                    end => end.with_context(|| format!("Cannot add behind {last}"))?,
                };
                let context = match hashed.remove(file) {
                    Some(its) if (its.version, its.length) == at => its.context,
                    _ => match self.hash(store, file, &newest)? {
                        Ok(context) => context,
                        Err(damage) => return damaged(damage),
                    },
                };
                (context, end)
            }
            _ if begins => (Context::new(&SHA256), None),
            newest => return Ok(Err(Refused::NotNext(newest.map(|(newest, _)| newest)))),
        };
        let end = match end {
            Some(end) => end,
            None => self.folder.new_file(file, version)?,
        };
        let locations = self.folder.append(end, &compressed)?;
        let mut length = from;
        let mut blocks = Vec::new();
        for (piece, location) in pieces.into_iter().zip(locations) {
            context.update(piece);
            blocks.push(Block {
                passage: Passage::new(file.clone(), version, length, piece),
                version_sha256: hex(&context.clone().finish()),
                completes: false,
                is_read: false,
                has_copies: false,
                form: Form::Gzip,
                location: Location::Folder(location),
            });
            length += piece.len() as u64;
        }
        let last = blocks.last_mut().expect("there is a block at least");
        last.completes = completes;
        let made = last.version_to_here();
        // Where this fails, the blocks stay: it may be that their records are there all the same.
        record(blocks)?;
        let its = Hashed {
            version,
            length,
            context,
        };
        hashed.insert(file.clone(), its);
        Ok(Ok(made))
    }

    /// The bytes of `span`; `None` if the archive does not have all of them.
    pub fn read(&self, store: &Store, span: &Span) -> Result<Option<Vec<u8>>> {
        let Some(blocks) = store.blocks(span)? else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        for block in blocks {
            let text = self.text(&block)?.map_err(anyhow::Error::msg)?;
            let begin = block.passage.span.from;
            let first = span.from.saturating_sub(begin) as usize;
            let end = (span.from + span.length - begin).min(text.len() as u64) as usize;
            bytes.extend_from_slice(&text[first..end]);
        }
        Ok(Some(bytes))
    }

    pub fn reader<'a>(&'a self, store: &'a Store) -> Reader<'a> {
        Reader {
            archive: self,
            store,
            blocks: None,
            last: None,
            lost: HashMap::new(),
            bytes_read: 0,
        }
    }

    fn damage(&self, file: &SessionFile, version: u64) -> Option<String> {
        let damaged = self.damaged.lock().unwrap_or_else(PoisonError::into_inner);
        damaged.get(&(file.clone(), version)).cloned()
    }

    /// Notes how a version is damaged, or that it is not.
    fn note_damage(&self, file: &SessionFile, version: u64, damage: Option<String>) {
        let mut damaged = self.damaged.lock().unwrap_or_else(PoisonError::into_inner);
        let version = (file.clone(), version);
        match damage {
            Some(damage) => damaged.insert(version, damage),
            None => damaged.remove(&version),
        };
    }

    /// Hashes `version`, all of what the archive has of it; or how that is damaged.
    fn hash(
        &self,
        store: &Store,
        file: &SessionFile,
        version: &Version,
    ) -> Result<Result<Context, String>> {
        let span = Span {
            file: file.clone(),
            version: version.number,
            from: 0,
            length: version.length,
        };
        let mut context = Context::new(&SHA256);
        for block in store.blocks(&span)?.context("The store lost blocks")? {
            match self.text(&block)? {
                Ok(text) => context.update(&text),
                Err(damage) => return Ok(Err(damage)),
            }
        }
        ensure!(
            hex(&context.clone().finish()) == version.sha256,
            "The records of version {} of a file of {} do not agree.",
            version.number,
            file.session
        );
        Ok(Ok(context))
    }

    /// The bytes that a block holds; or how it is damaged.
    fn text(&self, block: &Block) -> Result<Result<Vec<u8>, String>> {
        let Block {
            passage,
            form: Form::Gzip,
            location: Location::Folder(location),
            ..
        } = block;
        let compressed = match self.folder.read(location) {
            Err(e) if is_damage(&e) => return Ok(Err(lost(location, &e))),
            compressed => compressed.with_context(|| format!("Cannot read {location}"))?,
        };
        let mut text = Vec::new();
        // One byte more tells of a block that is too long.
        let mut from = GzDecoder::new(&*compressed).take(passage.span.length + 1);
        Ok(match from.read_to_end(&mut text) {
            Ok(_) if passage.is(&text) => Ok(text),
            _ => Err(format!(
                "The archive has {location} otherwise than it was added."
            )),
        })
    }
}

/// Reads one range after another. It keeps the block that it read last, which the next range is likely in.
pub struct Reader<'a> {
    archive: &'a Archive,
    store: &'a Store,
    /// From the first block that is looked for.
    blocks: Option<crate::store::block::BlockReader<'a>>,
    /// Where the block begins and ends in its file, and its bytes.
    last: Option<(Span, Vec<u8>)>,
    /// The blocks that cannot be read, and why, so that none is read again.
    lost: HashMap<Span, String>,
    /// How many bytes the blocks have that were read.
    bytes_read: u64,
}

impl Reader<'_> {
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// The bytes of `span`; or why the archive does not have them.
    pub fn read(&mut self, span: &Span) -> Result<Result<Vec<u8>, String>> {
        let mut bytes = Vec::new();
        Ok(self.read_into(&mut bytes, span)?.map(|()| bytes))
    }

    /// Adds the bytes of `span` to `bytes`. Where a block cannot be read, those before it are added all the
    /// same.
    pub fn read_into(&mut self, bytes: &mut Vec<u8>, span: &Span) -> Result<Result<(), String>> {
        let Some(end) = span.from.checked_add(span.length) else {
            return Ok(Err(missing(span)));
        };
        let mut at = span.from;
        while at < end {
            match self.behind(&span.file, span.version, at)? {
                Ok(text) => {
                    let text = &text[..text.len().min((end - at) as usize)];
                    bytes.extend_from_slice(text);
                    at += text.len() as u64;
                }
                Err(why) => return Ok(Err(why)),
            }
        }
        Ok(Ok(()))
    }

    /// The first line of a version of a file, with its newline; or why the archive does not have it.
    pub fn first_line(
        &mut self,
        file: &SessionFile,
        version: u64,
    ) -> Result<Result<Vec<u8>, String>> {
        let mut line = Vec::new();
        loop {
            match self.behind(file, version, line.len() as u64)? {
                Ok(text) => match text.iter().position(|byte| *byte == b'\n') {
                    Some(end) => {
                        line.extend_from_slice(&text[..=end]);
                        return Ok(Ok(line));
                    }
                    None => line.extend_from_slice(text),
                },
                Err(why) => return Ok(Err(why)),
            }
        }
    }

    /// The bytes from the byte `at` of a version of `file` to the end of the block that has it, at least one;
    /// or why the archive does not have that.
    fn behind(
        &mut self,
        file: &SessionFile,
        version: u64,
        at: u64,
    ) -> Result<Result<&[u8], String>> {
        let has = |its: &Span| {
            (&its.file, its.version) == (file, version)
                && (its.from..its.from + its.length).contains(&at)
        };
        if !self.last.as_ref().is_some_and(|(its, _)| has(its)) {
            let byte = Span {
                file: file.clone(),
                version,
                from: at,
                length: 1,
            };
            let blocks = match &mut self.blocks {
                Some(blocks) => blocks,
                none => none.insert(self.store.block_reader()?),
            };
            let block = blocks.blocks(&byte)?.and_then(|mut its| its.pop());
            let Some(block) = block else {
                return Ok(Err(missing(&byte)));
            };
            if let Some(damage) = self.lost.get(&block.passage.span) {
                return Ok(Err(damage.clone()));
            }
            self.bytes_read += block.passage.span.length;
            match self.archive.text(&block)? {
                Ok(text) => self.last = Some((block.passage.span, text)),
                Err(damage) => {
                    self.lost.insert(block.passage.span, damage.clone());
                    return Ok(Err(damage));
                }
            }
        }
        let (its, text) = self.last.as_ref().expect("it was read");
        Ok(Ok(&text[(at - its.from) as usize..]))
    }
}

fn missing(span: &Span) -> String {
    format!(
        "The archive does not have {} bytes at {} of version {} of a file of {}.",
        span.length, span.from, span.version, span.file.session
    )
}

/// Whether `e` says that what is read is not there or cannot be read any more, and not that something else
/// was in the way.
fn is_damage(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
    ) || e.raw_os_error() == Some(libc::EIO)
}

fn lost(location: &folder::Location, e: &io::Error) -> String {
    format!("The archive lost {location}: {e}.")
}

#[cfg(test)]
mod tests;
