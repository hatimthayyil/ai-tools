//! The blocks of the archive, as the store's records list them.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::{Change, RECORD, Store, model::At, reader, record::Record};
use crate::{
    api::{ArchivedFile, ArchivedSession, Passage, SessionFile, SessionId, Span, Version},
    archive::{Form, Location},
};

/// A record of bytes that the archive has. They are the next of a version of a file, or the first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub passage: Passage,
    /// Of the version up to the end of this block, in lowercase hex.
    pub version_sha256: String,
    /// Whether the version ends here as far as its sender knew. If not, more was to follow.
    pub completes: bool,
    /// Whether what its lines say was recorded with it, in the same change, as ingest does. So a version
    /// whose blocks all are has been read up to its end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_read: bool,
    /// Whether ingest passed over entries of the bytes it was read with, as they are copies from another
    /// session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_copies: bool,
    pub form: Form,
    pub location: Location,
}

impl Block {
    /// The version as it was when this block was its last.
    pub fn version_to_here(&self) -> Version {
        let span = &self.passage.span;
        Version {
            number: span.version,
            length: span.from + span.length,
            sha256: self.version_sha256.clone(),
            is_complete: self.completes,
        }
    }
}

/// What the blocks add up to: the versions of each file of each session.
#[derive(Debug, Default, PartialEq)]
pub struct Archived {
    sessions: HashMap<SessionId, BTreeMap<Option<String>, Vec<Listed>>>,
}

/// A version, with its blocks.
#[derive(Debug, PartialEq)]
struct Listed {
    version: Version,
    /// Whether all of them were read.
    is_read: bool,
    /// Whether copies were passed over in any of them.
    has_copies: bool,
    /// Where in the version each begins, and its record.
    blocks: Vec<(u64, At)>,
}

impl Archived {
    /// Takes in a block, which the record at `at` lists.
    pub fn take_in(&mut self, block: &Block, at: At) -> Result<(), String> {
        let span = &block.passage.span;
        let files = self.sessions.entry(span.file.session).or_default();
        let versions = files.entry(span.file.beside.clone()).or_default();
        let is_new = span.version == versions.len() as u64 && span.from == 0;
        let version = block.version_to_here();
        match versions.last_mut() {
            _ if is_new => versions.push(Listed {
                version,
                is_read: block.is_read,
                has_copies: block.has_copies,
                blocks: vec![(0, at)],
            }),
            Some(last)
                if (last.version.number, last.version.length) == (span.version, span.from) =>
            {
                last.version = version;
                last.is_read &= block.is_read;
                last.has_copies |= block.has_copies;
                last.blocks.push((span.from, at));
            }
            _ => return Err("the block is not the next of its file".to_owned()),
        }
        Ok(())
    }

    fn files(&self, session: SessionId) -> Vec<ArchivedFile> {
        let files = self.sessions.get(&session).into_iter().flatten();
        let file = |(beside, versions): (&Option<String>, &Vec<Listed>)| ArchivedFile {
            file: SessionFile {
                session,
                beside: beside.clone(),
            },
            versions: versions.iter().map(|its| its.version.clone()).collect(),
            damage: None,
        };
        files.map(file).collect()
    }

    fn versions(&self, file: &SessionFile) -> &[Listed] {
        let files = self.sessions.get(&file.session);
        files
            .and_then(|files| files.get(&file.beside))
            .map_or(&[], Vec::as_slice)
    }

    /// How far ingest has read `file`, whose first version is the only one that it reads. `None` if the
    /// archive has more of it, which was added in another way.
    fn read_to(&self, file: &SessionFile) -> Option<u64> {
        match self.versions(file) {
            [] => Some(0),
            [only] if only.is_read => Some(only.version.length),
            _ => None,
        }
    }

    /// Whether ingest passed over copies from another session in `file`.
    pub fn has_copies(&self, file: &SessionFile) -> bool {
        self.versions(file).iter().any(|its| its.has_copies)
    }

    /// The records of the blocks that hold `span`; `None` if they do not hold all of it.
    fn holding(&self, span: &Span) -> Option<Vec<At>> {
        let version = usize::try_from(span.version).ok()?;
        let Listed {
            version, blocks, ..
        } = self.versions(&span.file).get(version)?;
        let end = span.from.checked_add(span.length)?;
        if end > version.length {
            return None;
        }
        // The first block begins at 0.
        let first = blocks.partition_point(|(begin, _)| *begin <= span.from) - 1;
        let holding = blocks[first..].iter().take_while(|(begin, _)| *begin < end);
        Some(holding.map(|(_, at)| *at).collect())
    }
}

impl Change<'_> {
    pub fn add_block(&mut self, block: Block) -> Result<()> {
        let at = self.next()?;
        let taken = self.model.archive(&block, at);
        taken.map_err(anyhow::Error::msg)?;
        self.writer.add(&Record::Block(block))
    }
}

impl Store {
    /// [`Archived::read_to`].
    pub fn read_to(&self, file: &SessionFile) -> Result<Option<u64>> {
        self.read(|model| Ok(model.archived.read_to(file)))
    }

    pub fn has_session(&self, id: SessionId) -> Result<bool> {
        self.read(|model| Ok(model.record_of(id).is_some()))
    }

    /// Records blocks that the archive has on the disk, in one change.
    pub fn add_blocks(&self, blocks: Vec<Block>) -> Result<()> {
        self.change(|change| {
            blocks
                .into_iter()
                .try_for_each(|block| change.add_block(block))
        })
    }

    /// The archived files of a session; `None` if there is no such session. Of damage the archive tells.
    pub fn archived(&self, id: SessionId) -> Result<Option<Vec<ArchivedFile>>> {
        self.read(|model| {
            if model.record_of(id).is_none() {
                return Ok(None);
            }
            Ok(Some(model.archived.files(id)))
        })
    }

    /// Every session that has archived files. Of damage the archive tells.
    pub fn archived_sessions(&self) -> Result<Vec<ArchivedSession>> {
        self.read(|model| {
            let sessions = model.archived.sessions.keys().map(|id| {
                let (harness, key) = model.harness_of(*id).context("A session is missing")?;
                Ok(ArchivedSession {
                    harness: harness.to_owned(),
                    key: key.to_owned(),
                    files: model.archived.files(*id),
                })
            });
            sessions.collect()
        })
    }

    pub fn block_reader(&self) -> Result<BlockReader<'_>> {
        let db = reader(&self.path)?;
        Ok(BlockReader { store: self, db })
    }

    /// The last block of the newest version of a file.
    pub fn last_block(&self, file: &SessionFile) -> Result<Option<Block>> {
        let blocks = self.block_reader()?.listed(|archived| {
            let blocks = &archived.versions(file).last()?.blocks;
            Some(blocks.last().map(|(_, at)| *at).into_iter().collect())
        })?;
        Ok(blocks.and_then(|mut blocks| blocks.pop()))
    }

    /// [`BlockReader::blocks`], for who asks once.
    pub fn blocks(&self, span: &Span) -> Result<Option<Vec<Block>>> {
        self.block_reader()?.blocks(span)
    }
}

/// Finds the blocks of one range after another, over one connection: to open one takes longer than to find a
/// block.
pub struct BlockReader<'a> {
    store: &'a Store,
    db: Connection,
}

impl BlockReader<'_> {
    /// The blocks that hold `span`, in order; `None` if they do not hold all of it.
    pub fn blocks(&self, span: &Span) -> Result<Option<Vec<Block>>> {
        self.listed(|archived| archived.holding(span))
    }

    /// The blocks of the records that `choose` names.
    fn listed(
        &self,
        choose: impl FnOnce(&Archived) -> Option<Vec<At>>,
    ) -> Result<Option<Vec<Block>>> {
        let records: Option<Vec<(String, u64)>> = self.store.read(|model| {
            let records = choose(&model.archived);
            let name = |at| {
                let (device, sequence_number) = model.name_of(at);
                (device.to_owned(), sequence_number)
            };
            Ok(records.map(|records| records.into_iter().map(name).collect()))
        })?;
        let Some(records) = records else {
            return Ok(None);
        };
        let mut select = self.db.prepare(RECORD)?;
        let mut blocks = Vec::new();
        for (device, sequence_number) in records {
            let (kind, body): (String, String) =
                select.query_row((&device, sequence_number), |row| row.try_into())?;
            let cannot = || format!("Record {sequence_number} of {device} cannot be read");
            match Record::<String>::read(&kind, &body).with_context(cannot)? {
                Record::Block(block) => blocks.push(block),
                _ => bail!("Record {sequence_number} of {device} lists no block."),
            }
        }
        Ok(Some(blocks))
    }
}
