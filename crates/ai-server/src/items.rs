//! Items in a form to read: what each says, as its harness's reader tells it. This is made for each answer,
//! from the item's line in the archive and the first line of its file, and kept nowhere.

use std::collections::{HashMap, hash_map};

use ai_core::thread::Address;
use anyhow::{Context, Result};
use jiff::Timestamp;

use crate::{
    api::{
        Content, ItemId, Items, LONGEST_ITEMS, LONGEST_READ, Passage, Portion, Said, Says,
        SessionFile, ThreadId, ToldItem,
    },
    archive::{self, Archive},
    ingest::{Entry, Setup},
    store::{HeldItem, ItemReader, Store},
};

/// Tells one item after another. Those of a turn are close together in one file, so it keeps what it read
/// last.
pub struct Teller<'a> {
    setup: &'a Setup,
    items: ItemReader<'a>,
    archive: archive::Reader<'a>,
    /// Of each version of a file.
    first_lines: HashMap<(SessionFile, u64), Result<Vec<u8>, String>>,
    /// The entry that was read last, or why it cannot be.
    last: Option<(Passage, Result<Entry, String>)>,
}

impl<'a> Teller<'a> {
    pub fn new(setup: &'a Setup, store: &'a Store, archive: &'a Archive) -> Result<Teller<'a>> {
        Ok(Teller {
            setup,
            items: store.item_reader()?,
            archive: archive.reader(store),
            first_lines: HashMap::new(),
            last: None,
        })
    }

    /// `None` if there is no such item. One whose line cannot be read is told as unknown, with the reason.
    pub fn tell(&mut self, id: ItemId) -> Result<Option<ToldItem>> {
        let Some(held) = self.items.read(id)? else {
            return Ok(None);
        };
        let (time, says, notes) = match &held.item.content {
            Content::Text(_) => unknown("It is not in the archive."),
            Content::Archived(said) => self.said(&held, said)?,
        };
        Ok(Some(ToldItem {
            id,
            harness: held.harness,
            time,
            says,
            notes,
            content: held.item.content,
        }))
    }

    /// The time of what is `said`, what it says and what is noted of it.
    fn said(&mut self, held: &HeldItem, said: &Said) -> Result<Told> {
        if self
            .last
            .as_ref()
            .is_none_or(|(line, _)| *line != said.line)
        {
            let entry = self.entry(held, &said.line)?;
            self.last = Some((said.line.clone(), entry));
        }
        let (_, entry) = self.last.as_ref().expect("it was read");
        Ok(match entry {
            Ok(entry) => {
                let mut notes = entry.notes.clone();
                let part = entry.parts.iter().find(|part| part.mark == said.part);
                let says = match part {
                    Some(part) => part.says.clone(),
                    None => {
                        let gone =
                            "The reader of its harness does not find it in its line any more.";
                        notes.push(gone.to_owned());
                        Says::Unknown
                    }
                };
                (entry.time, says, notes)
            }
            Err(why) => unknown(why),
        })
    }

    /// The entry of a line of the file of a session; or why it cannot be read.
    fn entry(&mut self, held: &HeldItem, line: &Passage) -> Result<Result<Entry, String>> {
        let readers = match self.setup {
            Setup::Reads(readers) => readers,
            Setup::Refuses(why) => return Ok(Err(why.clone())),
        };
        let mut bytes = match self.archive.read(&line.span)? {
            Ok(bytes) if line.is(&bytes) => bytes,
            Ok(_) => return Ok(Err("The archive has another line in its place.".to_owned())),
            Err(why) => return Ok(Err(why)),
        };
        bytes.push(b'\n');
        let version = (line.span.file.clone(), line.span.version);
        let first = match self.first_lines.entry(version) {
            hash_map::Entry::Occupied(its) => its.into_mut(),
            hash_map::Entry::Vacant(its) => {
                let (file, version) = its.key();
                let first = self.archive.first_line(file, *version)?;
                its.insert(first)
            }
        };
        let first = match first {
            Ok(first) => first,
            Err(why) => return Ok(Err(why.clone())),
        };
        let from = line.span.from;
        Ok(
            match readers.read(&held.harness, &held.key, first, &bytes, from) {
                Ok(mut entries) if entries.len() == 1 => Ok(entries.remove(0)),
                Ok(_) => {
                    Err("The reader of its harness does not take its line for one.".to_owned())
                }
                Err(why) => Err(format!("{why:#}")),
            },
        )
    }
}

/// An item's time, what it says and its notes.
type Told = (Option<Timestamp>, Says, Vec<String>);

fn unknown(why: impl Into<String>) -> Told {
    (None, Says::Unknown, vec![why.into()])
}

/// The items at an address of a thread that `portion` asks for; or what is not there.
pub fn at(
    teller: &mut Teller,
    store: &Store,
    (thread, address): (ThreadId, Address),
    portion: Portion,
) -> Result<Result<Items, String>> {
    let Some(mut ids) = store.items_at(thread, address)? else {
        return Ok(Err(format!(
            "Nothing of the thread {thread} has the address {address}."
        )));
    };
    if let Some(from) = portion.from {
        let Some(first) = ids.iter().position(|id| *id == from) else {
            return Ok(Err(format!("The item {from} is not at {address}.")));
        };
        ids.drain(..first);
    }
    let mut left = portion.most.unwrap_or(LONGEST_ITEMS).min(LONGEST_ITEMS);
    let mut items = Vec::new();
    for id in ids {
        let read_before = teller.archive.bytes_read();
        let item = teller
            .tell(id)?
            .with_context(|| format!("The item {id} is gone"))?;
        let length = serde_json::to_string(&item)?.len();
        let read = teller.archive.bytes_read();
        // An item of the line that is held takes no reading, and in the next answer it would.
        let is_over = length > left || (read > read_before && read > LONGEST_READ);
        if is_over && !items.is_empty() {
            return Ok(Ok(Items {
                items,
                rest: Some(id),
            }));
        }
        left = left.saturating_sub(length);
        items.push(item);
    }
    Ok(Ok(Items { items, rest: None }))
}
