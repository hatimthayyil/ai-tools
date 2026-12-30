//! The user's memory: from the files of format 4 in `~/ai/memory` to the store.

use std::{collections::BTreeMap, fs, path::PathBuf, time::Duration};

use ai_server::{
    api::{self, NewNote, NewSummary, NoteId, SummaryId, TreeChange, TreeId, Trees, Writer},
    client::{Client, Error},
};
use ai_tools::{
    file::{self, AtPath, pretty},
    memory::{
        Field, Kind, Memory, Message, Meta, Node, Place,
        old::{self, Site, Snapshot, State, WRITE_LOCK, view_text, zoom},
        ts_of,
    },
    settings_file::Homes,
    snapshots,
    summariser::{NODE, Who},
    text::{flat, plural},
    tree::{Coord, LEVELS},
};
use anyhow::{Context, Result, bail, ensure};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};

/// How long to wait for an answer.
pub const LIMIT: Duration = Duration::from_secs(5 * 60);

type Tree = BTreeMap<Coord, Node>;

/// The memory in the files. While this is held, no ai adds to them.
pub struct Files {
    files: old::Files,
    notes: Vec<Message>,
    /// Those that are not dropped, by number.
    trees: BTreeMap<u64, Tree>,
    state: State,
    _writes: file::Lock,
    _summaries: file::Lock,
}

/// What a conversion did.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    notes: u64,
    /// How many summaries each tree has, by number.
    trees: Vec<(u64, u64)>,
    current: u64,
    /// How many notes and summaries were not in the store before.
    added: (u64, u64),
    /// How many notes the store has after these.
    later: u64,
    /// Whether an earlier conversion was finished. The trees are then the store's own to change.
    was_finished: bool,
    /// How many lines were opened from both and compared.
    opened: u64,
    /// How many summaries are still to be written.
    missing: u64,
}

impl Files {
    /// The memory in the files of `homes`; `None` if there are none, or no notes in them.
    pub fn open(homes: &Homes) -> Result<Option<Files>> {
        let Some(store) = old::Files::open(&Site(homes.clone()))? else {
            return Ok(None);
        };
        fs::create_dir_all(store.dir()).at(store.dir())?;
        let writes = file::lock(&store.dir().join(WRITE_LOCK))?;
        let summaries = store.try_lock()?.context(
            "A summariser of an earlier ai is writing to the memory. Run this again once it has ended.",
        )?;
        let snap = store.snapshot()?;
        let notes = snap.messages().to_vec();
        if let Some(at) = notes.iter().position(|note| note.kind != Kind::Note) {
            bail!(
                "Message {at} is no note but of the kind '{}', which the store has no place for.",
                notes[at].kind.name()
            );
        }
        let state = snap.state();
        let mut trees = BTreeMap::new();
        for number in 1..=state.last {
            if number == state.current || snap.has_tree(number)? {
                trees.insert(number, tree(&store.snapshot()?.tree(number)?)?);
            }
        }
        let files = Files {
            notes,
            trees,
            state,
            _writes: writes,
            _summaries: summaries,
            files: store,
        };
        Ok((!files.notes.is_empty()).then_some(files))
    }

    pub fn folder(&self) -> PathBuf {
        self.files.site().root()
    }

    /// What to do where the store has notes that are not from the files.
    fn not_empty(&self) -> Result<String> {
        let homes = &self.files.site().0;
        let export = snapshots::load(homes)?.folder;
        Ok(format!(
            "The store has notes that are not from {}, and they have the numbers of those. Nothing was added. \
             A store gives up no note, so begin another one:\n\
             1. Print its notes, to write them again later: ai memory grep ^ prints each, and ai memory zoom \
             NUMBER one that ends in ….\n\
             2. Stop the server: ai server stop.\n\
             3. Move {} and {} out of the way. All else that the store holds goes with them.\n\
             4. Run ai convert, before any note is written.\n\
             5. Write the notes of step 1 again.",
            pretty(&self.folder()),
            pretty(&homes.machine.join("store.db")),
            pretty(&export)
        ))
    }

    fn note_id(&self, number: usize) -> NoteId {
        let Message {
            ts, origin, text, ..
        } = &self.notes[number];
        NoteId::of(&format!("note {number}\n{ts} {origin}\n{text}"))
    }

    pub fn tree_id(&self, number: u64) -> TreeId {
        TreeId::of(&format!("tree {number}\n{}", self.note_id(0)))
    }

    pub fn new_note(&self, number: usize) -> Result<NewNote> {
        let note = &self.notes[number];
        let place = &note.place;
        Ok(NewNote {
            id: self.note_id(number),
            text: note.text.clone(),
            writer: writer(&note.who),
            place: api::Place {
                repo: place.repo.clone(),
                project: place.project.clone(),
                head: place.head.clone(),
                branch: place.branch.clone(),
            },
            time: Some(time_of(&note.ts)?),
            origin: Some(note.origin.clone()),
        })
    }

    /// What the store has of its own for a line of a tree: a note, or two texts that fit on one line.
    fn joined(&self, tree: &Tree, c: Coord) -> Option<String> {
        let text = match c.l {
            0 => flat(&self.notes[c.i as usize].text),
            _ => {
                let [first, second] = c.children().map(|half| tree.get(&half));
                format!("{} {}", first?.text, second?.text)
            }
        };
        (text.chars().count() <= NODE).then_some(text)
    }

    /// The nodes of a tree that the store is to have a summary for: those that a model wrote, and any other
    /// whose text the store would not have without. Those of the fewest notes come first.
    fn summaries<'a>(&'a self, tree: &'a Tree) -> impl Iterator<Item = (Coord, &'a Node)> {
        let nodes = tree.iter().map(|(c, node)| (*c, node));
        nodes.filter(|(c, node)| {
            node.who != Who::default() || self.joined(tree, *c).as_ref() != Some(&node.text)
        })
    }

    pub fn new_summaries(&self, number: u64) -> Result<Vec<NewSummary>> {
        let summary = |(c, node): (Coord, &Node)| {
            let [first, last] = [c.id(), c.end() - 1].map(|number| self.note_id(number as usize));
            let Node {
                ts, origin, text, ..
            } = node;
            let name =
                format!("summary {c} of tree {number}\n{ts} {origin}\n{first} {last}\n{text}");
            Ok(NewSummary {
                id: SummaryId::of(&name),
                run: c.into(),
                text: text.clone(),
                writer: writer(&node.who),
                time: time_of(ts)?,
                origin: Some(origin.clone()),
                is_stale: node.stale,
            })
        };
        self.summaries(&self.trees[&number]).map(summary).collect()
    }
}

/// The nodes of the tree that `snap` reads.
fn tree(snap: &Snapshot) -> Result<Tree> {
    let mut nodes = BTreeMap::new();
    for level in 0..LEVELS {
        for (at, node) in (0..).zip(snap.level(level)?) {
            nodes.extend(node.map(|node| (Coord::new(level, at), node)));
        }
    }
    Ok(nodes)
}

fn writer(who: &Who) -> Writer {
    Writer {
        agent: who.agent.clone(),
        model: who.model.clone(),
        session: who.session.clone(),
    }
}

/// The time that a stamp of the files tells.
fn time_of(ts: &str) -> Result<Timestamp> {
    let time = DateTime::strptime("%Y%m%dT%H%M%SZ", ts);
    let time = time.with_context(|| format!("'{ts}' is not a time"))?;
    Ok(time.to_zoned(TimeZone::UTC)?.timestamp())
}

/// How many notes the store of `client` has, if all of them can be from the files, or came after those. An
/// error says what to do.
pub fn notes_there(files: &Files, client: &Client) -> Result<usize> {
    let there = client.notes(LIMIT)?;
    let mut pairs = there.iter().zip(&files.notes);
    match pairs.position(|(note, old)| message(note) != *old) {
        None => Ok(there.len()),
        Some(0) => bail!(files.not_empty()?),
        Some(shared) => bail!(
            "The store has the first {} of {}, and then notes of its own. The {} that the files have from \
             number {shared} on cannot get their numbers there. Nothing was added. To keep them, move the \
             lines from number {shared} on out of notes.jsonl there, run this again, and then write each again \
             with `ai memory note`.",
            plural(shared as u64, "note"),
            pretty(&files.folder()),
            plural((files.notes.len() - shared) as u64, "note"),
        ),
    }
}

/// Adds what the store of `client` lacks of the files, and proves that all of it is there and the same.
/// `was_finished` says that an earlier conversion was: no tree is then made, used or dropped, as the user
/// may have done so since.
///
/// While it runs the server must write no summary: it would have a model write what the files have.
pub fn convert(files: &Files, client: &Client, was_finished: bool) -> Result<Outcome> {
    let there = notes_there(files, client)?;
    let count = |(number, tree): (&u64, &Tree)| (*number, files.summaries(tree).count() as u64);
    let mut outcome = Outcome {
        notes: files.notes.len() as u64,
        trees: files.trees.iter().map(count).collect(),
        current: files.state.current,
        added: (
            add_notes(files, client, there)?,
            add_trees(files, client, was_finished)?,
        ),
        later: there.saturating_sub(files.notes.len()) as u64,
        was_finished,
        opened: 0,
        missing: 0,
    };
    let proof = match was_finished {
        true => prove_notes(files, client).map(|()| 0),
        false => prove(files, client),
    };
    outcome.opened = proof.context(
        "The store does not hold the memory as the files do. The files are unchanged; keep them",
    )?;
    let levels = client.summarising(None, LIMIT)?.levels;
    outcome.missing = levels.iter().map(|level| level.lines - level.written).sum();
    Ok(outcome)
}

/// Adds the notes from number `from` on, in one request: another's note cannot come between them, and one that
/// comes before them has the server refuse them all.
pub fn add_notes(files: &Files, client: &Client, from: usize) -> Result<u64> {
    let numbers = from..files.notes.len();
    if numbers.is_empty() {
        return Ok(0);
    }
    let notes = numbers.clone().map(|number| files.new_note(number));
    match client.add_notes_from(from as u64, notes.collect::<Result<_>>()?, LIMIT) {
        Err(Error::Refused { message, .. }) if from == 0 => {
            bail!("{message} {}", files.not_empty()?)
        }
        added => added?,
    }
    Ok(numbers.len() as u64)
}

/// Adds the summaries that the trees of the store lack. Unless the conversion `was_finished` before, it also
/// makes the trees that the store lacks, and makes current the one that is in the files.
fn add_trees(files: &Files, client: &Client, was_finished: bool) -> Result<u64> {
    let State {
        current, building, ..
    } = files.state;
    let change = |change| client.change_tree(change, LIMIT);
    let mut added = 0;
    for number in 1..=files.state.last {
        let mut trees = client.trees(LIMIT)?;
        if number > trees.made && !was_finished {
            trees = change(TreeChange::New(files.tree_id(number)))?;
        }
        let there = trees.trees.iter().find(|tree| tree.number == number);
        let is_from_files =
            |tree: &&api::Tree| number == 1 || tree.id == Some(files.tree_id(number));
        if was_finished {
            // The user may have dropped this one since, or made another in the store or with the old ai.
            if there.filter(is_from_files).is_some() && files.trees.contains_key(&number) {
                let new = lacking(client, number, files.new_summaries(number)?)?;
                added += client.add_summaries(number, new, LIMIT)? as u64;
            }
            continue;
        }
        ensure!(
            there.as_ref().is_none_or(is_from_files),
            "The store has a tree {number} that is not from the files."
        );
        if files.trees.contains_key(&number) {
            added += client.add_summaries(number, files.new_summaries(number)?, LIMIT)? as u64;
        }

        // The next tree can only be made while none is being built.
        if trees.building == Some(number) && building != Some(number) {
            change(match files.trees.contains_key(&number) {
                true => TreeChange::Use(number),
                false => TreeChange::Drop(number),
            })?;
        }
    }
    if was_finished {
        return Ok(added);
    }
    let trees = client.trees(LIMIT)?;
    if trees.current != current {
        change(TreeChange::Use(current))?;
    }
    if !files.trees.contains_key(&1) && trees.trees.iter().any(|tree| tree.number == 1) {
        change(TreeChange::Drop(1))?;
    }
    Ok(added)
}

/// Those of `summaries` whose line in tree `number` of the store has no summary. One that the server wrote stays:
/// those over it are made from it, and would have to be written again.
fn lacking(client: &Client, number: u64, summaries: Vec<NewSummary>) -> Result<Vec<NewSummary>> {
    let runs = summaries.iter().map(|summary| summary.run).collect();
    let lines = client.lines(Some(number), runs, LIMIT)?;
    let is_lacking = |line: &Option<api::Line>| line.as_ref().is_some_and(|l| l.summary.is_none());
    let pairs = summaries.into_iter().zip(lines);
    let lacking = pairs.filter(|(_, line)| is_lacking(line));
    Ok(lacking.map(|(summary, _)| summary).collect())
}

/// Compares the notes of the store with those of the files. It can have more after them.
fn prove_notes(files: &Files, client: &Client) -> Result<()> {
    let notes = client.notes(LIMIT)?;
    ensure!(
        notes.len() >= files.notes.len(),
        "It has {}, and not {}.",
        plural(notes.len() as u64, "note"),
        files.notes.len()
    );
    for (number, (note, old)) in (0..).zip(notes.iter().zip(&files.notes)) {
        ensure!(
            note.number == number && message(note) == *old,
            "Note {number} differs."
        );
    }
    Ok(())
}

/// Compares the store with the files, and tells how many lines were opened. An error says what differs
/// first.
fn prove(files: &Files, client: &Client) -> Result<u64> {
    prove_notes(files, client)?;
    let trees = client.trees(LIMIT)?;
    ensure!(
        are_same(&trees, files),
        "Its trees differ: {trees:?}, and not {:?}, those of {:?}.",
        files.state,
        files.trees.keys().collect::<Vec<_>>()
    );
    for ((&number, tree), its) in files.trees.iter().zip(&trees.trees) {
        let runs = tree.keys().map(|&c| c.into()).collect();
        let lines = client.lines(Some(number), runs, LIMIT)?;
        for ((c, old), line) in tree.iter().zip(lines) {
            let line = line.with_context(|| format!("Tree {number} has no line {c}."))?;
            ensure!(
                line.text.as_ref() == Some(&old.text),
                "The text of {c} in tree {number} differs."
            );
        }
        let written = files.summaries(tree);
        let written: Vec<(Coord, &Node)> = written.collect();
        let runs = written.iter().map(|(c, _)| (*c).into()).collect();
        let lines = client.lines(Some(number), runs, LIMIT)?;
        for ((c, old), line) in written.iter().zip(lines) {
            let its = line.and_then(|line| line.summary);
            let is_same = its.is_some_and(|its| {
                let origin = its.origin.as_ref() == Some(&old.origin);
                origin && its.writer == writer(&old.who) && ts_of(its.time) == old.ts
            });
            ensure!(
                is_same,
                "Summary {c} of tree {number} is of another writer or time."
            );
        }
        let is_stale = |(_, node): &(Coord, &Node)| node.stale;
        let stale = files.summaries(tree).filter(is_stale).count() as u64;
        ensure!(
            its.stale == stale,
            "In tree {number}, {} out of date, and not {stale}.",
            plural(its.stale, "summary")
        );
    }
    // Later notes change what a view shows.
    if client.memory(None, LIMIT)?.notes > files.notes.len() as u64 {
        return Ok(0);
    }
    let snap = files.files.snapshot()?;
    let memory = Memory::of(client);
    let detailed = Meta {
        time: true,
        fields: vec![
            Field::Origin,
            Field::Repo,
            Field::Project,
            Field::Branch,
            Field::Agent,
            Field::Model,
            Field::Session,
        ],
    };
    for (lines, meta) in [(96, &Meta::default()), (10, &detailed), (500, &detailed)] {
        ensure!(
            memory.view_text(lines, None, meta)? == view_text(&snap, lines, meta)?,
            "The view of {lines} lines differs."
        );
    }
    let mut opened = 0;
    for c in spread(files.notes.len() as u64) {
        let old = zoom(&snap, c.id(), c.n(), &detailed)?;
        let mut new = Vec::new();
        let new = memory
            .zoom(
                &mut new,
                &c.to_string(),
                None,
                &detailed,
                true,
                &PathBuf::new(),
            )
            .map(|_| new);
        // The files have no summary there, and neither has the store.
        let is_same = match (&old, &new) {
            (Some(old), Ok(new)) => {
                let old = old.strip_suffix('\n').unwrap_or(old);
                format!("{old}\n").as_bytes() == new
            }
            (old, new) => old.is_none() && new.is_err(),
        };
        ensure!(is_same, "Line {c} opens into other lines.");
        opened += 1;
    }
    Ok(opened)
}

/// Whether the store has the trees of the files, and the same of them current and being built.
fn are_same(trees: &Trees, files: &Files) -> bool {
    let State {
        current,
        building,
        last,
    } = files.state;
    let numbers = trees.trees.iter().map(|tree| tree.number);
    (trees.current, trees.building, trees.made) == (current, building, last)
        && numbers.eq(files.trees.keys().copied())
}

/// Lines of every level over `notes` notes, about 20 of each and the first and last among them.
fn spread(notes: u64) -> impl Iterator<Item = Coord> {
    let levels = (0..LEVELS).take_while(move |level| 1 << level <= notes);
    levels.flat_map(move |level| {
        let count = notes >> level;
        let step = (count / 20).max(1);
        let last = !(count - 1).is_multiple_of(step);
        let places = (0..count).step_by(step as usize);
        places
            .chain(last.then_some(count - 1))
            .map(move |at| Coord::new(level, at))
    })
}

/// A note of the store as the files have it.
fn message(note: &api::Note) -> Message {
    let (place, writer) = (note.place.clone(), note.writer.clone());
    Message {
        ts: ts_of(note.time),
        kind: Kind::Note,
        origin: note.origin.clone().unwrap_or_default(),
        place: Place {
            repo: place.repo,
            project: place.project,
            head: place.head,
            branch: place.branch,
        },
        who: Who {
            agent: writer.agent,
            model: writer.model,
            session: writer.session,
        },
        text: note.text.clone(),
    }
}

impl Outcome {
    /// What it did, for the user, or what it would do, if it was `rehearsed` only.
    pub fn told(&self, rehearsed: bool) -> String {
        let notes = plural(self.notes, "note");
        let later = match self.later {
            0 => String::new(),
            later => format!(" It has {} after them.", plural(later, "note")),
        };
        if self.was_finished {
            let what = match self.added {
                (0, 0) => "Nothing was added.".to_owned(),
                (notes, summaries) => format!(
                    "Added {} and {} that the files had not then.",
                    plural(notes, "note"),
                    plural(summaries, "summary")
                ),
            };
            return format!(
                "already converted: the store has the {notes} of the files, and the summaries of the trees \
                 that it still has.{later} {what} No tree was changed."
            );
        }
        let trees = self.trees.iter().map(|(number, summaries)| {
            let current = match *number == self.current {
                true => ", current",
                false => "",
            };
            format!("tree {number}: {}{current}", plural(*summaries, "summary"))
        });
        let trees: Vec<_> = trees.collect();
        let verb = match rehearsed {
            true => "would convert",
            false => "converted",
        };
        let mut text = format!(
            "{verb} {notes} and {} ({}).",
            plural(trees.len() as u64, "tree"),
            trees.join("; ")
        );
        text += &match self.added {
            _ if rehearsed => String::new(),
            (0, 0) => " All of it was in the store before.".to_owned(),
            (notes, summaries) => format!(
                " {} and {} were not in the store before.",
                plural(notes, "note"),
                plural(summaries, "summary")
            ),
        };
        text += &later;
        text += "\n  Compared with the files: every note and summary";
        text += &match self.later {
            0 => format!(", 3 views, and {} opened", plural(self.opened, "line")),
            _ => ", but no view, as the later notes change it".to_owned(),
        };
        text += ". All are the same.";
        if self.missing > 0 {
            text += &format!(
                "\n  {} still to be written: the next note has the server write them, or `ai memory build`.",
                plural(self.missing, "summary")
            );
        }
        text
    }
}
