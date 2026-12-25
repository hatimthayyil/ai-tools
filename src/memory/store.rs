//! Where a memory is kept, and its reads and writes. The memory's record is files: `format`;
//! `notes.jsonl`, one line per note; one file per tree in `trees/`, `<n>.jsonl`, each line a
//! change to one of its nodes; and `state`, naming the current tree, the one being built and
//! the highest number given to one. Every file but `state` only grows: a write appends to it, or,
//! for several notes at once, puts the longer file in its place; `state` is replaced whole. Writes
//! hold one lock and write notes before the summaries over them; reads take no lock and read
//! summaries before notes, so every summary read has its notes. Each kind of write is an operation:
//! a value holding what the write needs, which its `apply` writes.

use std::{
    cell::RefCell,
    collections::{BTreeMap, btree_map::Entry},
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{
    error,
    file::{self, AtPath, pretty},
    git, jsonl,
    memory::{
        meta::stamp,
        record::{Kind, Message, Node, Place, field, free, joined, now, valid_ts},
    },
    repo,
    settings_file::Homes,
    summariser::Who,
    tell::tell,
    text::flat,
    tree::{Coord, LEVELS},
};

/// The memory's command, as messages to the user name it.
pub const ME: &str = "ai memory";
/// The ref of the user's repository holding a memory as commits, of format 3 or older, which
/// this ai does not read: `ai convert` makes the record from it.
pub const REF: &str = "refs/ai/memory";
/// The format of the record this ai reads and writes.
const FORMAT: u32 = 4;
/// What the format file's errors call the record.
const WHAT: &str = "memory";
/// In `~/ai`: the folder of the user's memory's record.
const RECORD: &str = "memory";
/// In `~/.ai`: the directory of this machine's files of the user's memory.
const DIR: &str = "memory";
const ORIGIN: &str = "origin";
/// The compactor's lock file.
const LOCK: &str = "compact.lock";
/// The lock file every write to the record holds.
const WRITE_LOCK: &str = "write.lock";
/// In the record: every note, one line each, numbered by its place.
pub const NOTES: &str = "notes.jsonl";
/// In the record: the folder of the trees, each in `<n>.jsonl`.
pub const TREES: &str = "trees";
/// In the record: which tree is current, which is being built, and the highest number given to one.
pub const STATE: &str = "state";

/// Nodes a mutation wrote, with their stored text.
pub type Built = Vec<(Coord, String)>;

/// The trees of this memory, by number. Trees are copies of one another until a rebuild writes
/// a summary into one; then the others stay as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The tree the memory is read from.
    pub current: u64,
    /// The tree a rebuild is writing into, if one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub building: Option<u64>,
    /// The highest number ever given to a tree; numbers are not reused.
    pub last: u64,
}

impl Default for State {
    fn default() -> State {
        State {
            current: 1,
            building: None,
            last: 1,
        }
    }
}

impl State {
    /// The tree writes go to: the one being built, else the current one.
    pub fn working(&self) -> u64 {
        self.building.unwrap_or(self.current)
    }

    fn valid(&self) -> bool {
        let within = |n: u64| (1..=self.last).contains(&n);
        within(self.current) && self.building.is_none_or(within)
    }
}

/// Where the user's memory is kept, in the homes it holds: its record in `~/ai/memory`, which
/// the user's git repository `~/ai` keeps the history of, and this machine's files in
/// `~/.ai/memory`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site(pub Homes);

impl Site {
    /// The user's memory, in the user's [`Homes`].
    pub fn user() -> Result<Site> {
        Ok(Site(Homes::user()?))
    }

    /// The folder of the memory's record: its format, notes, trees and state.
    pub fn root(&self) -> PathBuf {
        self.0.repo.join(RECORD)
    }

    /// The directory of this machine's files of the memory: its origin, locks, logs, recorded
    /// calls and usage. None of them is in git.
    pub fn dir(&self) -> PathBuf {
        self.0.machine.join(DIR)
    }

    /// Where a write makes a file before renaming it into the record: on the record's file
    /// system, outside what any commit holds.
    fn scratch(&self) -> PathBuf {
        repo::git_dir(&self.0.repo)
    }

    /// Makes `c`, a run of this program, find this memory.
    pub fn name_to<'c>(&self, c: &'c mut Command) -> &'c mut Command {
        self.0.name_to(c)
    }

    /// Whether a record is here: its folder holds a format file.
    pub fn holds_record(&self) -> Result<bool> {
        Ok(file::format(&self.root(), WHAT)?.is_some())
    }

    /// Whether the record here holds a note; an error for a record of another format. A folder
    /// without a format file holds no record.
    pub fn holds_notes(&self) -> Result<bool> {
        let root = self.root();
        file::check_format(&root, FORMAT, WHAT)?;
        Ok(file::format(&root, WHAT)?.is_some() && !jsonl::read(&root.join(NOTES))?.is_empty())
    }

    /// Refuses the user's memory while it has no record and the user's repository holds
    /// [`REF`]: an empty memory started beside the ref would hide every note in it.
    fn refuse_unconverted(&self) -> Result<()> {
        let Site(homes) = self;
        let repo = gix::open(&homes.repo)
            .with_context(|| format!("Cannot open {}.", pretty(&homes.repo)))?;
        if git::tip(&repo, REF)?.is_some() {
            bail!(
                "Your memory is still in {REF} of {}, where an earlier ai kept it; this ai keeps \
                 it in {}. To move it there, run: ai convert",
                pretty(&homes.repo),
                pretty(&self.root())
            );
        }
        Ok(())
    }
}

/// The site as the user names it: the folder of the memory's record.
impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        pretty(&self.root()).fmt(f)
    }
}

/// An open memory: where it is kept, and this machine's origin, stamped on what it writes.
/// Reads go through its snapshots; writes are the operations applied to it.
pub struct Store {
    site: Site,
    root: PathBuf,
    dir: PathBuf,
    origin: String,
}

/// The origin in `p`, `None` without the file.
fn read_origin(p: &Path) -> Result<Option<String>> {
    let o = match fs::read_to_string(p) {
        Ok(o) => o,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).at(p),
    };
    match o.trim() {
        o if !o.is_empty() && !o.contains(char::is_whitespace) => Ok(Some(o.into())),
        _ => bail!("{} is not an origin: one word.", pretty(p)),
    }
}

/// `len` Crockford base-32 digits of `bits`.
fn crockford(bits: u32, len: usize) -> String {
    const ABC: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    (0..len)
        .map(|i| ABC[(bits >> (5 * i) & 31) as usize] as char)
        .collect()
}

impl Store {
    /// Opens an existing memory; only [`Init`] makes one.
    pub fn open(site: &Site) -> Result<Store> {
        match Store::find(site)? {
            Some(s) => Ok(s),
            None => bail!("No memory at {site}.\nTo create one, run: ai init"),
        }
    }

    /// The memory at `site`, set up by [`Init`]: its record, and the directory of this
    /// machine's files. A record alone is no memory, so no command but `init` starts a memory,
    /// or takes up one from another machine. The memory needs the user's repository, and
    /// without a record is refused while that repository holds [`REF`].
    fn find(site: &Site) -> Result<Option<Store>> {
        if !repo::exists(&site.0.repo) {
            return Ok(None);
        }
        let (root, dir) = (site.root(), site.dir());
        if file::format(&root, WHAT)?.is_none() {
            site.refuse_unconverted()?;
            return Ok(None);
        }
        if !dir.is_dir() {
            return Ok(None);
        }
        file::check_format(&root, FORMAT, WHAT)?;
        let mut s = Store {
            site: site.clone(),
            root,
            dir,
            origin: String::new(),
        };
        s.origin = s.load_origin()?;
        Ok(Some(s))
    }

    /// The compactor's lock on this memory; `None` while another process holds it.
    pub fn try_lock(&self) -> Result<Option<file::Lock>> {
        file::try_lock(&self.dir.join(LOCK))
    }

    /// The origin in this store's `origin` file, one of this machine's, made by the first open.
    fn load_origin(&self) -> Result<String> {
        let p = self.dir.join(ORIGIN);
        if let Some(o) = read_origin(&p)? {
            return Ok(o);
        }
        let mut f = NamedTempFile::new_in(&self.dir).at(&self.dir)?;
        writeln!(f, "{}", crockford(getrandom::u32()?, 6)).at(f.path())?;
        match f.persist_noclobber(&p) {
            Ok(_) => {}
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.error).at(&p),
        }
        read_origin(&p)?.with_context(|| format!("{} vanished.", pretty(&p)))
    }

    /// Where this memory is kept.
    pub fn site(&self) -> &Site {
        &self.site
    }

    /// The directory of this machine's files of the memory; see [`Site::dir`].
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// This store's id, stamped on every message and node it writes.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The memory as it is now, reading its current tree.
    pub fn snapshot(&self) -> Result<Snapshot<'_>> {
        let s = self.load()?;
        let current = s.state.current;
        Ok(s.reading(current))
    }

    /// The memory as it is now, reading and writing the tree being built if there is one, else
    /// the current tree.
    pub fn working(&self) -> Result<Snapshot<'_>> {
        self.load()
    }

    /// The memory as its files hold it, reading its working tree: the state, then the trees it
    /// names, then the notes.
    fn load(&self) -> Result<Snapshot<'_>> {
        let state = self.read_state()?;
        let mut raw = BTreeMap::new();
        for n in [state.working(), state.current] {
            if let Entry::Vacant(e) = raw.entry(n) {
                e.insert(self.read_tree(n)?);
            }
        }
        let notes = self.read_notes()?;
        let t = notes.len() as u64;
        let trees = raw
            .into_iter()
            .map(|(n, b)| Ok((n, Rc::new(Tree::fold(n, b, t)?))))
            .collect::<Result<_>>()?;
        Ok(Snapshot {
            store: self,
            tree: state.working(),
            state,
            notes,
            trees: RefCell::new(trees),
        })
    }

    fn read_state(&self) -> Result<State> {
        let p = self.root.join(STATE);
        let b = match fs::read(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
            Err(e) => return Err(e).at(&p),
        };
        serde_json::from_slice::<State>(&b)
            .ok()
            .filter(State::valid)
            .ok_or_else(|| anyhow!("The memory's state is corrupt."))
    }

    /// Every note, checked: each numbered by its place, stamped with a time and an origin.
    fn read_notes(&self) -> Result<Vec<Message>> {
        let b = jsonl::read(&self.root.join(NOTES))?;
        jsonl::lines(&b)
            .enumerate()
            .map(|(i, l)| {
                let corrupt = || format!("Message {i} of the memory is corrupt");
                let line: NoteLine = jsonl::decode(l).with_context(corrupt)?;
                if line.n != i as u64 {
                    bail!("{}: it is numbered {}.", corrupt(), line.n);
                }
                if !valid_ts(&line.ts) || line.origin.is_empty() {
                    bail!("{}: it needs a time and an origin.", corrupt());
                }
                Ok(line.message())
            })
            .collect()
    }

    /// The complete lines of tree `n`'s file; `None` without the file.
    fn read_tree(&self, n: u64) -> Result<Option<Vec<u8>>> {
        let p = self.tree_path(n);
        match fs::read(&p) {
            Ok(mut b) => {
                b.truncate(jsonl::complete(&b));
                Ok(Some(b))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).at(&p),
        }
    }

    fn tree_path(&self, n: u64) -> PathBuf {
        self.root.join(TREES).join(format!("{n}.jsonl"))
    }

    /// The numbers of the trees with a file, as [`Store::tree_path`] names it.
    fn tree_files(&self) -> Result<Vec<u64>> {
        let p = self.root.join(TREES);
        let mut out = Vec::new();
        for e in fs::read_dir(&p).at(&p)? {
            let name = e.at(&p)?.file_name();
            let n = name.to_str().and_then(|n| n.strip_suffix(".jsonl"));
            if let Some(n) = n.and_then(|n| n.parse().ok())
                && self.tree_path(n).file_name() == Some(name.as_os_str())
            {
                out.push(n);
            }
        }
        Ok(out)
    }

    /// Applies `change` to the memory as it is under the write lock, which no other writer holds
    /// meanwhile; returns its result and the memory after it. History is asked for once the
    /// lock is let go.
    fn mutate<R>(
        &self,
        msg: &str,
        change: impl FnOnce(&Snapshot) -> Result<(R, Changes)>,
    ) -> Result<(R, Snapshot<'_>)> {
        let held = file::lock(&self.dir.join(WRITE_LOCK))?;
        let base = self.load()?;
        let (r, ch) = change(&base)?;
        if ch.is_empty() {
            return Ok((r, base));
        }
        self.write(ch)?;
        let after = self.load()?;
        drop(held);
        self.commit_later(msg);
        Ok((r, after))
    }

    /// Writes `ch`, each part on disk before the next: notes, then the rest ([`Store::write_rest`]).
    /// Notes once written are permanent, so an error in the rest is then only told: a failure
    /// would have them noted again. The next notes, or a build, write what the trees lack
    /// ([`Edit::fill`]).
    fn write(&self, ch: Changes) -> Result<()> {
        self.write_notes(&ch.notes)?;
        match self.write_rest(&ch) {
            Err(e) if !ch.notes.is_empty() => {
                tell(format!(
                    "What was noted is saved, but its place in the summary tree is not: {} The \
                     next note writes it.",
                    error::line(&e)
                ));
                Ok(())
            }
            r => r,
        }
    }

    /// Adds `notes` to the record: stopped at any point, it leaves all of them there or none.
    /// One is appended, since a line cut short is not read. Several cut short would leave the first
    /// of them, so the file is written again with them at its end and put in the old one's place.
    fn write_notes(&self, notes: &[NoteLine]) -> Result<()> {
        let p = self.root.join(NOTES);
        if notes.len() < 2 {
            return jsonl::append(&p, notes);
        }
        let mut all = jsonl::read(&p)?;
        all.extend(jsonl::encode(notes)?);
        file::replace_via(&self.site.scratch(), &p, &all)
    }

    /// Writes the parts of `ch` but its notes: the trees' lines, then a new tree, then the state,
    /// then a tree's drop, once the state no longer names it.
    fn write_rest(&self, ch: &Changes) -> Result<()> {
        let scratch = self.site.scratch();
        if !ch.lines.is_empty() || ch.copy.is_some() {
            self.make_trees()?;
        }
        for (n, lines) in &ch.lines {
            jsonl::append(&self.tree_path(*n), lines)?;
        }
        if let Some((n, lines)) = &ch.copy {
            file::replace_via(&scratch, &self.tree_path(*n), &jsonl::encode(lines)?)?;
        }
        if let Some(st) = ch.state {
            file::replace_via(&scratch, &self.root.join(STATE), &state_bytes(&st)?)?;
        }
        if let Some(n) = ch.drop {
            jsonl::append(&self.tree_path(n), &[TreeLine::Drop])?;
        }
        Ok(())
    }

    /// Makes the folder of the trees, its name on disk, unless it is there.
    fn make_trees(&self) -> Result<()> {
        let p = self.root.join(TREES);
        match fs::create_dir(&p) {
            Ok(()) => file::sync_parent(&p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e).at(&p),
        }
    }

    /// Asks for the record to be committed to `~/ai` as `msg`, in the background. The record
    /// stands whatever happens to its commit, so a problem is only told.
    fn commit_later(&self, msg: &str) {
        let Site(homes) = &self.site;
        let cwd = std::env::current_dir().unwrap_or_else(|_| homes.home.clone());
        let msg = format!("memory: {msg}");
        if let Err(e) = repo::commit_later(homes, &cwd, Path::new(RECORD), &msg) {
            eprintln!("Cannot commit {}: {}", pretty(&self.root), error::line(&e));
        }
    }
}

/// Starts the memory at a site, or finds the one there. A new memory asks for its record to be
/// committed.
#[derive(Clone, Copy, Debug)]
pub struct Init;

impl Init {
    /// Opens the memory at `site`, setting it up if absent; returns whether it is new, with
    /// nothing in it from another machine.
    pub fn apply(self, site: &Site) -> Result<(Store, bool)> {
        if let Some(s) = Store::find(site)? {
            return Ok((s, false));
        }
        let unmade = file::format(&site.root(), WHAT)?.is_none();
        self.set_up(site, unmade)
    }

    /// Sets up the memory at `site`, where [`Store::find`] has just found none; `unmade` is
    /// whether its record had no format file then, when the record's folder must be empty.
    /// Another init may have made the format file since, and it is then among the folder's
    /// files: the format file is looked for again, after the folder is read. Found, the folder
    /// is that init's memory: a format file is written only into an empty folder or over a
    /// whole imported record, and never removed.
    fn set_up(self, site: &Site, unmade: bool) -> Result<(Store, bool)> {
        let root = site.root();
        if unmade
            && fs::read_dir(&root).is_ok_and(|mut d| d.next().is_some())
            && file::format(&root, WHAT)?.is_none()
        {
            bail!("{} is not a memory, and not empty.", pretty(&root));
        }
        self.start(site)
    }

    /// Makes the memory at `site`, whose record's folder [`Init::set_up`] found empty or a
    /// memory, unless it is there; returns it and whether it is new: whether this init made its
    /// format file, which of parallel inits one does.
    fn start(self, site: &Site) -> Result<(Store, bool)> {
        let root = site.root();
        repo::ensure(&site.0.repo)?;
        let new = file::ensure_format(&site.scratch(), &root, FORMAT)?;
        let dir = site.dir();
        fs::create_dir_all(&dir).at(&dir)?;
        let s = Store::open(site)?;
        if new {
            s.commit_later("init");
        }
        Ok((s, new))
    }
}

/// Appends messages to the log in order, with every free node they complete or that is missing
/// before them, in the tree being built and the current one. A message without an origin gets the store's, one without a ts
/// the time it lands, never before the last message's: the log is in time order. Every other
/// field is kept as given, its whitespace as `_` ([`field`]).
#[derive(Clone, Debug)]
pub struct Append {
    /// Names the write in the commit it asks for: `memory: <msg>`.
    pub msg: String,
    pub items: Vec<Message>,
}

impl Append {
    /// Writes it to the memory `s`; returns the first new id, the nodes written, and the memory
    /// after.
    pub fn apply(self, s: &Store) -> Result<(u64, Built, Snapshot<'_>)> {
        let ((first, built), snap) = s.mutate(&self.msg, |snap| {
            let mut ed = Edit::new(snap, snap.mirrors())?;
            let first = ed.t;
            ed.fill()?;
            for m in &self.items {
                ed.push(m)?;
            }
            let (built, ch) = ed.finish();
            Ok(((first, built), ch))
        })?;
        Ok((first, built, snap))
    }
}

/// Writes a node in the tree being built, unless it is fresh there, with every free node above
/// it that it completes.
#[derive(Clone, Debug)]
pub struct PutNode {
    pub node: Coord,
    pub who: Who,
    pub text: String,
}

impl PutNode {
    /// Writes it to the memory `s`; returns the nodes written and the memory after.
    pub fn apply(self, s: &Store) -> Result<(Built, Snapshot<'_>)> {
        let c = self.node;
        s.mutate(&format!("node {c}"), |snap| {
            let tree = snap.tree;
            let mut ed = Edit::new(snap, vec![tree])?;
            if c.end() > ed.t {
                bail!("Node {c} is beyond the log: it holds {} messages.", ed.t);
            }
            if !ed.fresh(tree, c) {
                ed.put(tree, c, &self.who, &self.text)?;
            }
            Ok(ed.finish())
        })
    }
}

/// Makes a copy of a tree as the next tree, which is then being built. The copy lacks the free
/// nodes the messages make until [`CompleteTree`] writes them, so a crash between the two leaves
/// a tree that the next [`CompleteTree`] completes.
#[derive(Clone, Copy, Debug)]
pub struct CopyTree {
    pub from: u64,
}

impl CopyTree {
    /// Writes it to the memory `s`; returns the number of the copy.
    pub fn apply(self, s: &Store) -> Result<u64> {
        let (n, _) = s.mutate("tree: copy", |snap| {
            if snap.state.building.is_some() {
                bail!("A tree is already being built.");
            }
            let n = snap.state.last + 1;
            let ch = Changes {
                copy: Some((n, snap.load_tree(self.from)?.lines())),
                state: Some(State {
                    building: Some(n),
                    last: n,
                    ..snap.state
                }),
                ..Changes::default()
            };
            Ok((n, ch))
        })?;
        Ok(n)
    }
}

/// Writes into the tree being built, and the current one, every free node that the messages make
/// and it lacks. No write when nothing is missing.
#[derive(Clone, Copy, Debug)]
pub struct CompleteTree;

impl CompleteTree {
    /// Writes it to the memory `s`.
    pub fn apply(self, s: &Store) -> Result<()> {
        s.mutate("tree: free nodes", |snap| {
            let mut ed = Edit::new(snap, snap.mirrors())?;
            ed.fill()?;
            Ok(((), ed.finish().1))
        })?;
        Ok(())
    }
}

/// Marks nodes stale in the tree being built, skipping those it lacks. A stale node keeps its
/// text until a build rewrites it.
#[derive(Clone, Debug)]
pub struct MarkStale {
    pub nodes: Vec<Coord>,
}

impl MarkStale {
    /// Writes it to the memory `s`; returns how many nodes it marked.
    pub fn apply(self, s: &Store) -> Result<u64> {
        let (n, _) = s.mutate("tree: stale", |snap| {
            if snap.state.building != Some(snap.tree) {
                bail!("No tree is being built.");
            }
            let mut ed = Edit::new(snap, vec![snap.tree])?;
            let mut n = 0;
            for &c in &self.nodes {
                if ed.mark(snap.tree, c)? {
                    n += 1;
                }
            }
            Ok((n, ed.finish().1))
        })?;
        Ok(n)
    }
}

/// Makes a tree the current tree, stale or not. A tree being built stays as it is, unless it is
/// this one: then it is current, and no longer being built.
#[derive(Clone, Copy, Debug)]
pub struct UseTree {
    pub tree: u64,
}

impl UseTree {
    /// Writes it to the memory `s`.
    pub fn apply(self, s: &Store) -> Result<()> {
        let to = self.tree;
        s.mutate("tree: use", |snap| {
            let st = State {
                current: to,
                building: snap.state.building.filter(|&b| b != to),
                ..snap.state
            };
            Ok(((), Changes::state(st)))
        })?;
        Ok(())
    }
}

/// Drops a tree, which is not the current one; dropping the tree being built cancels it.
#[derive(Clone, Copy, Debug)]
pub struct DropTree {
    pub tree: u64,
}

impl DropTree {
    /// Writes it to the memory `s`.
    pub fn apply(self, s: &Store) -> Result<()> {
        let n = self.tree;
        s.mutate("tree: drop", |snap| {
            let mut st = snap.state;
            if st.current == n {
                bail!("Tree {n} is current.");
            }
            if st.building == Some(n) {
                st.building = None;
            }
            let mut ch = Changes::state(st);
            if snap.has_tree(n)? {
                ch.drop = Some(n);
            }
            Ok(((), ch))
        })?;
        Ok(())
    }
}

/// A whole memory to write as the record at a site that holds no notes: its notes in order, its
/// trees by number, each its nodes by place, and its state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Import {
    pub notes: Vec<Message>,
    pub trees: BTreeMap<u64, BTreeMap<Coord, Node>>,
    pub state: State,
}

impl Import {
    /// Writes this memory as the record at `site` and opens the memory there, set up as
    /// [`Init`] sets one up. Every note keeps its number and fields, every node its fields; the
    /// record's trees and state are replaced, a tree this memory lacks dropped. Notes are written
    /// first and the format file last: until it is there, no memory is found at `site`, and an
    /// import cut short is made again whole. It asks for no commit. It borrows the memory, which
    /// its callers read back against the record.
    pub fn apply(&self, site: &Site) -> Result<Store> {
        let files = self.files()?;
        repo::ensure(&site.0.repo)?;
        let s = Store {
            site: site.clone(),
            root: site.root(),
            dir: site.dir(),
            origin: String::new(),
        };
        for d in [&s.root, &s.dir] {
            fs::create_dir_all(d).at(d)?;
        }
        let held = file::lock(&s.dir.join(WRITE_LOCK))?;
        if site.holds_notes()? {
            bail!("{} already holds notes.", pretty(&s.root));
        }
        let scratch = site.scratch();
        file::replace_via(&scratch, &s.root.join(NOTES), &files.notes)?;
        s.make_trees()?;
        for n in s.tree_files()? {
            if !files.trees.contains_key(&n) {
                jsonl::append(&s.tree_path(n), &[TreeLine::Drop])?;
            }
        }
        for (n, bytes) in &files.trees {
            file::replace_via(&scratch, &s.tree_path(*n), bytes)?;
        }
        file::replace_via(&scratch, &s.root.join(STATE), &files.state)?;
        file::ensure_format(&scratch, &s.root, FORMAT)?;
        drop(held);
        Store::open(site)
    }

    /// The files that hold this memory as it is; an error for any part of it they would change
    /// or leave unread.
    fn files(&self) -> Result<Files> {
        let mut notes = Vec::with_capacity(self.notes.len());
        for (i, m) in self.notes.iter().enumerate() {
            if !valid_ts(&m.ts) || m.origin.is_empty() {
                bail!("Note {i} needs a time and an origin.");
            }
            let line = NoteLine::new(i as u64, m);
            if line.clone().message() != *m {
                bail!("Note {i} has a field holding whitespace, which the memory keeps as _.");
            }
            notes.push(line);
        }
        let t = notes.len() as u64;
        let mut trees = BTreeMap::new();
        for (&n, nodes) in &self.trees {
            let mut tree = Tree::default();
            for (&c, node) in nodes {
                if !within(c, t) {
                    bail!(
                        "Tree {n} holds a node at level {}, index {}, beyond the {t} notes.",
                        c.l,
                        c.i
                    );
                }
                tree.set(c, node.clone());
            }
            trees.insert(n, jsonl::encode(&tree.lines())?);
        }
        if !self.state.valid() {
            bail!("The memory's state is corrupt.");
        }
        Ok(Files {
            notes: jsonl::encode(&notes)?,
            trees,
            state: state_bytes(&self.state)?,
        })
    }
}

/// The bytes of a record's files: `notes.jsonl`, each tree's file by its number, and `state`.
struct Files {
    notes: Vec<u8>,
    trees: BTreeMap<u64, Vec<u8>>,
    state: Vec<u8>,
}

/// `st` as the `state` file holds it.
fn state_bytes(st: &State) -> Result<Vec<u8>> {
    let mut b = serde_json::to_vec(st)?;
    b.push(b'\n');
    Ok(b)
}

/// One line of `notes.jsonl`: a message, numbered by its place in the file. Empty fields are
/// left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct NoteLine {
    n: u64,
    ts: String,
    kind: Kind,
    origin: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    repo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    project: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    head: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    branch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    agent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    session: String,
    text: String,
}

impl NoteLine {
    /// Message `m` as note `n`, its fields as the memory stores them ([`field`]).
    fn new(n: u64, m: &Message) -> NoteLine {
        let (p, w) = (&m.place, &m.who);
        NoteLine {
            n,
            ts: m.ts.clone(),
            kind: m.kind,
            origin: field(&m.origin),
            repo: field(&p.repo),
            project: field(&p.project),
            head: field(&p.head),
            branch: field(&p.branch),
            agent: field(&w.agent),
            model: field(&w.model),
            session: field(&w.session),
            text: m.text.clone(),
        }
    }

    fn message(self) -> Message {
        Message {
            ts: self.ts,
            kind: self.kind,
            origin: self.origin,
            place: Place {
                repo: self.repo,
                project: self.project,
                head: self.head,
                branch: self.branch,
            },
            who: Who {
                agent: self.agent,
                model: self.model,
                session: self.session,
            },
            text: self.text,
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One line of a tree's file. A node is as the last line naming it leaves it.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum TreeLine {
    /// Node `(l, i)`, in place of any before it.
    Put {
        l: u32,
        i: u64,
        ts: String,
        origin: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        agent: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        model: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        session: String,
        #[serde(default, skip_serializing_if = "is_false")]
        stale: bool,
        text: String,
    },
    /// Node `(l, i)` stale, its text kept.
    Stale { l: u32, i: u64 },
    /// The tree dropped: the last line of its file.
    Drop,
}

impl TreeLine {
    /// `node` as node `c`.
    fn put(c: Coord, node: &Node) -> TreeLine {
        TreeLine::Put {
            l: c.l,
            i: c.i,
            ts: node.ts.clone(),
            origin: node.origin.clone(),
            agent: node.who.agent.clone(),
            model: node.who.model.clone(),
            session: node.who.session.clone(),
            stale: node.stale,
            text: node.text.clone(),
        }
    }
}

/// Whether node `c` is within a memory of `t` messages.
fn within(c: Coord, t: u64) -> bool {
    c.l < LEVELS && c.i < t >> c.l
}

/// A tree as its file leaves it.
#[derive(Clone, Debug, Default)]
struct Tree {
    /// Its nodes by level, then index; `None` where not built.
    levels: Vec<Vec<Option<Node>>>,
    /// Whether it has a file, which does not drop it.
    stored: bool,
}

impl Tree {
    /// Tree `n` of a memory of `t` messages, from `lines`, its file's complete lines, `None`
    /// without the file. A node beyond the `t` messages is left out: it is over notes not read.
    fn fold(n: u64, lines: Option<Vec<u8>>, t: u64) -> Result<Tree> {
        let Some(b) = lines else {
            return Ok(Tree::default());
        };
        let mut tree = Tree {
            stored: true,
            ..Tree::default()
        };
        for (k, l) in jsonl::lines(&b).enumerate() {
            let line = jsonl::decode(l)
                .with_context(|| format!("Tree {n} of the memory is corrupt at line {}", k + 1))?;
            match line {
                TreeLine::Put {
                    l,
                    i,
                    ts,
                    origin,
                    agent,
                    model,
                    session,
                    stale,
                    text,
                } => {
                    let c = Coord::new(l, i);
                    if within(c, t) {
                        let who = Who {
                            agent,
                            model,
                            session,
                        };
                        tree.set(
                            c,
                            Node {
                                ts,
                                origin,
                                who,
                                stale,
                                text,
                            },
                        );
                    }
                }
                TreeLine::Stale { l, i } => {
                    if let Some(node) = tree.get_mut(Coord::new(l, i)) {
                        node.stale = true;
                    }
                }
                TreeLine::Drop => tree.stored = false,
            }
        }
        Ok(tree)
    }

    fn get(&self, c: Coord) -> Option<&Node> {
        self.levels.get(c.l as usize)?.get(c.i as usize)?.as_ref()
    }

    fn get_mut(&mut self, c: Coord) -> Option<&mut Node> {
        self.levels
            .get_mut(c.l as usize)?
            .get_mut(c.i as usize)?
            .as_mut()
    }

    fn set(&mut self, c: Coord, node: Node) {
        let (l, i) = (c.l as usize, c.i as usize);
        if self.levels.len() <= l {
            self.levels.resize(l + 1, Vec::new());
        }
        let level = &mut self.levels[l];
        if level.len() <= i {
            level.resize(i + 1, None);
        }
        level[i] = Some(node);
    }

    /// The lines of a file holding this tree's nodes, lowest level first.
    fn lines(&self) -> Vec<TreeLine> {
        let mut out = Vec::new();
        for (l, level) in self.levels.iter().enumerate() {
            for (i, node) in level.iter().enumerate() {
                if let Some(node) = node {
                    out.push(TreeLine::put(Coord::new(l as u32, i as u64), node));
                }
            }
        }
        out
    }
}

/// What one mutation writes; see [`Store::write`].
#[derive(Default)]
struct Changes {
    notes: Vec<NoteLine>,
    /// Lines to append, by tree.
    lines: BTreeMap<u64, Vec<TreeLine>>,
    /// A new tree: its number and every line of its file.
    copy: Option<(u64, Vec<TreeLine>)>,
    state: Option<State>,
    /// The tree to drop.
    drop: Option<u64>,
}

impl Changes {
    /// `st` as the only change.
    fn state(st: State) -> Changes {
        Changes {
            state: Some(st),
            ..Changes::default()
        }
    }

    fn is_empty(&self) -> bool {
        self.notes.is_empty()
            && self.lines.is_empty()
            && self.copy.is_none()
            && self.state.is_none()
            && self.drop.is_none()
    }
}

/// One mutation: new messages and nodes over a snapshot, free nodes completed as they become ready
/// in each tree it writes.
struct Edit<'a, 's> {
    snap: &'a Snapshot<'s>,
    /// The trees it writes, as it leaves them. The first in `order` is the one `built` reports.
    trees: BTreeMap<u64, Tree>,
    order: Vec<u64>,
    t: u64,
    ch: Changes,
    built: Built,
    last: Option<String>,
}

impl<'a, 's> Edit<'a, 's> {
    fn new(snap: &'a Snapshot<'s>, order: Vec<u64>) -> Result<Self> {
        let mut trees = BTreeMap::new();
        for &n in &order {
            trees.insert(n, Tree::clone(&*snap.load_tree(n)?));
        }
        Ok(Edit {
            snap,
            trees,
            order,
            t: snap.log_len()?,
            ch: Changes::default(),
            built: Vec::new(),
            last: None,
        })
    }

    fn node(&self, tree: u64, c: Coord) -> Option<&Node> {
        self.trees[&tree].get(c)
    }

    /// Whether `c` is built in `tree` and not stale.
    fn fresh(&self, tree: u64, c: Coord) -> bool {
        self.node(tree, c).is_some_and(|n| !n.stale)
    }

    /// Stores `node` as `c` in `tree`.
    fn write(&mut self, tree: u64, c: Coord, node: Node) {
        self.ch
            .lines
            .entry(tree)
            .or_default()
            .push(TreeLine::put(c, &node));
        self.trees
            .get_mut(&tree)
            .expect("a tree it writes")
            .set(c, node);
    }

    fn put(&mut self, tree: u64, c: Coord, who: &Who, text: &str) -> Result<()> {
        let node = Node {
            ts: now(),
            origin: self.snap.store.origin.clone(),
            who: Who {
                agent: field(&who.agent),
                model: field(&who.model),
                session: field(&who.session),
            },
            stale: false,
            text: flat(text),
        };
        if tree == self.order[0] {
            self.built.push((c, node.text.clone()));
        }
        self.write(tree, c, node);
        self.cascade(tree, c)
    }

    /// Marks node `c` stale in `tree` if it is built there; whether it is. A note kept as its own
    /// text has no summary to rebuild, so it is not marked.
    fn mark(&mut self, tree: u64, c: Coord) -> Result<bool> {
        if c.l == 0 && free(self.snap.message(c.i)?.line()).is_some() {
            return Ok(false);
        }
        let Some(node) = self.trees.get_mut(&tree).and_then(|t| t.get_mut(c)) else {
            return Ok(false);
        };
        node.stale = true;
        self.ch
            .lines
            .entry(tree)
            .or_default()
            .push(TreeLine::Stale { l: c.l, i: c.i });
        Ok(true)
    }

    /// Writes the parent of `c` in `tree` if it is missing and both its children are fresh there.
    fn cascade(&mut self, tree: u64, c: Coord) -> Result<()> {
        let p = c.parent();
        if p.end() > self.t || self.node(tree, p).is_some() {
            return Ok(());
        }
        let [a, b] = p.children();
        let (Some(a), Some(b)) = (self.fresh_text(tree, a), self.fresh_text(tree, b)) else {
            return Ok(());
        };
        if a.is_empty() || b.is_empty() {
            return self.put(tree, p, &Who::default(), &joined(&a, &b));
        }
        match free(joined(&a, &b)) {
            Some(text) => self.put(tree, p, &Who::default(), &text),
            None => Ok(()),
        }
    }

    fn fresh_text(&self, tree: u64, c: Coord) -> Option<String> {
        self.node(tree, c)
            .filter(|n| !n.stale)
            .map(|n| n.text.clone())
    }

    fn push(&mut self, m: &Message) -> Result<()> {
        if m.text.is_empty() {
            bail!("An empty message.");
        }
        let i = self.t;
        let mut m = m.clone();
        if m.origin.is_empty() {
            m.origin.clone_from(&self.snap.store.origin);
        }
        let last = match self.last.take() {
            Some(ts) => ts,
            None if i == 0 => String::new(),
            None => self.snap.message(i - 1)?.ts,
        };
        if m.ts.is_empty() {
            m.ts = now().max(last);
        } else if !valid_ts(&m.ts) {
            bail!("'{}' is not a time: write it as 20261008T091200Z.", m.ts);
        } else if m.ts < last {
            bail!(
                "A message of {} cannot follow one of {} (UTC): the log is in time order.",
                stamp(&m.ts),
                stamp(&last)
            );
        }
        self.last = Some(m.ts.clone());
        let stored = NoteLine::new(i, &m).message();
        self.ch.notes.push(NoteLine::new(i, &stored));
        self.t += 1;
        self.leaf(i, &stored)
    }

    /// Writes into each of its trees every free node that the messages before this edit make and
    /// it lacks: those that a write stopped between its notes and its trees left out, and those a
    /// copy or an old tree has not had.
    fn fill(&mut self) -> Result<()> {
        let end = self.t;
        for i in 0..end {
            if self.order.iter().any(|&n| !self.fresh(n, Coord::leaf(i))) {
                self.leaf(i, &self.snap.message(i)?)?;
            }
        }
        // A leaf may be there and the line it makes with its neighbour not.
        for tree in self.order.clone() {
            for l in 0..end.checked_ilog2().unwrap_or(0) {
                for i in 0..end >> (l + 1) {
                    self.cascade(tree, Coord::new(l, 2 * i))?;
                }
            }
        }
        Ok(())
    }

    /// Writes leaf `i`, of message `m`, into each tree that lacks it, if the message is free.
    fn leaf(&mut self, i: u64, m: &Message) -> Result<()> {
        let Some(text) = free(m.line()) else {
            return Ok(());
        };
        for tree in self.order.clone() {
            if !self.fresh(tree, Coord::leaf(i)) {
                self.put(tree, Coord::leaf(i), &Who::default(), &text)?;
            }
        }
        Ok(())
    }

    fn finish(self) -> (Built, Changes) {
        (self.built, self.ch)
    }
}

/// The memory as read at one moment, reading the tree `tree` of it: every read through it sees
/// the same state.
pub struct Snapshot<'s> {
    store: &'s Store,
    state: State,
    tree: u64,
    notes: Vec<Message>,
    /// The trees read so far, by number.
    trees: RefCell<BTreeMap<u64, Rc<Tree>>>,
}

impl<'s> Snapshot<'s> {
    /// This snapshot, reading tree `tree`.
    fn reading(mut self, tree: u64) -> Self {
        self.tree = tree;
        self
    }

    /// This snapshot, reading tree `n`, which must exist.
    pub fn tree(mut self, n: u64) -> Result<Self> {
        if n == 0 || n > self.state.last || (n != self.state.current && !self.has_tree(n)?) {
            bail!("No tree {n}.");
        }
        self.tree = n;
        Ok(self)
    }

    /// The tree this snapshot reads.
    pub fn number(&self) -> u64 {
        self.tree
    }

    /// Which tree is current, which is being built, and the last number given.
    pub fn state(&self) -> State {
        self.state
    }

    /// Whether tree `n` is stored, not dropped.
    pub fn has_tree(&self, n: u64) -> Result<bool> {
        Ok(self.load_tree(n)?.stored)
    }

    /// Tree `n`, read from its file the first time it is asked for.
    fn load_tree(&self, n: u64) -> Result<Rc<Tree>> {
        if let Some(t) = self.trees.borrow().get(&n) {
            return Ok(t.clone());
        }
        let tree = Rc::new(Tree::fold(
            n,
            self.store.read_tree(n)?,
            self.notes.len() as u64,
        )?);
        self.trees.borrow_mut().insert(n, tree.clone());
        Ok(tree)
    }

    /// The trees a write through this snapshot changes: the tree being built, and the current
    /// one.
    fn mirrors(&self) -> Vec<u64> {
        let mut trees = vec![self.tree];
        if self.state.current != self.tree {
            trees.push(self.state.current);
        }
        trees
    }

    /// How many messages the log holds.
    pub fn log_len(&self) -> Result<u64> {
        Ok(self.notes.len() as u64)
    }

    pub fn message(&self, i: u64) -> Result<Message> {
        self.notes
            .get(i as usize)
            .cloned()
            .with_context(|| format!("Message {i} is missing from the log."))
    }

    /// Streams messages `[0, end)` in order.
    pub fn scan(&self, end: u64, mut each: impl FnMut(u64, Message) -> Result<()>) -> Result<()> {
        for (i, m) in (0..end).zip(&self.notes) {
            each(i, m.clone())?;
        }
        Ok(())
    }

    /// Node `c` of the tree this snapshot reads, if built.
    pub fn node(&self, c: Coord) -> Result<Option<Node>> {
        Ok(self.load_tree(self.tree)?.get(c).cloned())
    }

    /// Every node of level `l` in the tree this snapshot reads, by index; `None` where not built.
    pub fn level(&self, l: u32) -> Result<Vec<Option<Node>>> {
        let tree = self.load_tree(self.tree)?;
        Ok(tree.levels.get(l as usize).cloned().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    /// What `site` sets in the environment of a command it is named to.
    fn named(site: &Site) -> Vec<(String, Option<String>)> {
        let mut c = Command::new("ai");
        site.name_to(&mut c);
        let text = |s: &OsStr| s.to_string_lossy().into_owned();
        let mut set: Vec<_> = c.get_envs().map(|(k, v)| (text(k), v.map(text))).collect();
        set.sort();
        set
    }

    #[test]
    fn a_command_named_a_memory_opens_the_same_one() {
        let set = |home: &str, moved: &str| {
            vec![
                ("AI_HOME".to_string(), Some(moved.to_string())),
                ("HOME".to_string(), Some(home.to_string())),
            ]
        };
        assert_eq!(named(&Site(Homes::at(Path::new("/h")))), set("/h", "/h"));
        let moved = Homes {
            home: "/h".into(),
            ..Homes::at(Path::new("/m"))
        };
        assert_eq!(named(&Site(moved)), set("/h", "/m"));
    }

    #[test]
    fn the_memory_keeps_its_record_in_the_repository_and_this_machines_files_in_the_machine_folder()
    {
        let site = Site(Homes::at(Path::new("/h")));
        assert_eq!(
            (site.root(), site.dir(), site.scratch()),
            (
                PathBuf::from("/h/ai/memory"),
                PathBuf::from("/h/.ai/memory"),
                PathBuf::from("/h/ai/.git")
            )
        );
    }

    fn old_node(text: &str, stale: bool) -> Node {
        Node {
            ts: "20261003T142233Z".into(),
            origin: "OLD".into(),
            who: Who {
                agent: "claude-code".into(),
                model: "haiku".into(),
                session: "s-1".into(),
            },
            stale,
            text: text.into(),
        }
    }

    /// Three notes from another store, with tree 1 holding two summaries, one stale, and tree 3,
    /// being built, none.
    fn imported() -> Import {
        let note = |i: u64| Message {
            ts: format!("2026100{}T000000Z", i + 1),
            origin: "OLD".into(),
            place: Place {
                repo: "acme/widget".into(),
                ..Place::default()
            },
            ..Message::new(Kind::Note, &format!("note {i}\nits second line"))
        };
        Import {
            notes: (0..3).map(note).collect(),
            trees: BTreeMap::from([
                (
                    1,
                    BTreeMap::from([
                        (Coord::leaf(0), old_node("note 0", false)),
                        (Coord::new(1, 0), old_node("notes 0 and 1", true)),
                    ]),
                ),
                (3, BTreeMap::new()),
            ]),
            state: State {
                current: 1,
                building: Some(3),
                last: 3,
            },
        }
    }

    #[test]
    fn an_import_writes_a_memory_whole_into_a_record_holding_no_notes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let site = Site(Homes::at(tmp.path()));
        let building = Import {
            trees: BTreeMap::from([(2, BTreeMap::new())]),
            state: State {
                current: 1,
                building: Some(2),
                last: 2,
            },
            ..Import::default()
        };
        let started = building.apply(&site).unwrap();
        assert!(started.snapshot().unwrap().has_tree(2).unwrap());
        let memory = imported();

        let s = memory.apply(&site).unwrap();
        let snap = s.snapshot().unwrap();
        assert_eq!(snap.state(), memory.state);
        let mut notes = Vec::new();
        snap.scan(3, |_, m| {
            notes.push(m);
            Ok(())
        })
        .unwrap();
        assert_eq!(notes, memory.notes);
        assert_eq!(snap.level(0).unwrap(), [Some(old_node("note 0", false))]);
        assert_eq!(
            snap.node(Coord::new(1, 0)).unwrap(),
            Some(old_node("notes 0 and 1", true))
        );
        assert!(snap.has_tree(3).unwrap(), "a tree without nodes is kept");
        assert!(
            !snap.has_tree(2).unwrap(),
            "a tree the import lacks is dropped"
        );
        let text = |p: &str| fs::read_to_string(site.root().join(p)).unwrap();
        assert_eq!(text("format"), "4\n");
        assert_eq!(text("state"), "{\"current\":1,\"building\":3,\"last\":3}\n");
        assert!(text("notes.jsonl").starts_with(
            r#"{"n":0,"ts":"20261001T000000Z","kind":"note","origin":"OLD","repo":"acme/widget","text":"note 0\nits second line"}"#
        ));
        assert_eq!(text("trees/3.jsonl"), "");

        let e = memory.apply(&site).err().unwrap();
        assert_eq!(
            e.to_string(),
            format!("{} already holds notes.", pretty(&site.root()))
        );
        assert!(site.holds_notes().unwrap());
    }

    #[test]
    fn an_import_refuses_what_the_record_cannot_hold_as_it_is_before_any_write() {
        let tmp = tempfile::TempDir::new().unwrap();
        let site = Site(Homes::at(tmp.path()));
        let refused = |change: fn(&mut Import)| {
            let mut memory = imported();
            change(&mut memory);
            memory.apply(&site).err().unwrap().to_string()
        };
        assert_eq!(
            refused(|m| m.notes[1].who.agent = "claude code".into()),
            "Note 1 has a field holding whitespace, which the memory keeps as _."
        );
        assert_eq!(
            refused(|m| m.notes[2].origin.clear()),
            "Note 2 needs a time and an origin."
        );
        assert_eq!(
            refused(|m| {
                m.trees
                    .get_mut(&1)
                    .unwrap()
                    .insert(Coord::new(1, 1), old_node("notes 2 and 3", false));
            }),
            "Tree 1 holds a node at level 1, index 1, beyond the 3 notes."
        );
        assert_eq!(
            refused(|m| m.state.current = 4),
            "The memory's state is corrupt."
        );
        assert_eq!(
            fs::read_dir(tmp.path()).unwrap().count(),
            0,
            "nothing is written"
        );
    }

    #[test]
    fn the_users_memory_without_a_record_is_refused_while_the_repository_holds_the_ref() {
        let tmp = tempfile::TempDir::new().unwrap();
        let homes = Homes::at(tmp.path());
        let site = Site(homes.clone());
        repo::create(&homes.repo).unwrap();
        let none = Store::open(&site).err().unwrap().to_string();
        assert!(none.starts_with("No memory at"), "{none}");

        let r = repo::git_dir(&homes.repo).join(REF);
        fs::create_dir_all(r.parent().unwrap()).unwrap();
        fs::write(&r, format!("{}\n", "1".repeat(40))).unwrap();
        let refused = format!(
            "Your memory is still in refs/ai/memory of {}, where an earlier ai kept it; this ai \
             keeps it in {}. To move it there, run: ai convert",
            pretty(&homes.repo),
            pretty(&site.root())
        );
        assert_eq!(Store::open(&site).err().unwrap().to_string(), refused);
        assert_eq!(Init.apply(&site).err().unwrap().to_string(), refused);
        assert!(!site.root().exists());

        Import::default().apply(&site).unwrap();
        assert_eq!(
            Store::open(&site)
                .unwrap()
                .snapshot()
                .unwrap()
                .log_len()
                .unwrap(),
            0
        );
    }

    /// Another init sets up the memory after this one finds its record without a format file and
    /// before this one lists the record's folder: that format file is not someone's files, and
    /// the memory is the other init's new one, not this one's. The other init's writes are made
    /// here as it makes them, since its commit would start this test's program.
    #[test]
    fn a_memory_set_up_since_the_check_is_found() {
        let tmp = tempfile::TempDir::new().unwrap();
        let site = Site(Homes::at(tmp.path()));
        repo::ensure(&site.0.repo).unwrap();
        file::ensure_format(&site.scratch(), &site.root(), FORMAT).unwrap();
        assert!(!Init.set_up(&site, true).unwrap().1);
    }

    /// Two inits find the record's folder empty, and the other one makes the format file first:
    /// the memory is its new one, so this one says it found it and asks for no commit. The other
    /// init's writes are made here, and the committer's lock is held, so that a commit asked for
    /// starts no committer, which would be this test's program.
    #[test]
    fn of_two_inits_past_the_check_the_one_that_makes_the_format_file_is_new() {
        let tmp = tempfile::TempDir::new().unwrap();
        let site = Site(Homes::at(tmp.path()));
        repo::ensure(&site.0.repo).unwrap();
        let git = repo::git_dir(&site.0.repo);
        let _committer = file::lock(&git.join("ai-committer.lock")).unwrap();
        file::ensure_format(&site.scratch(), &site.root(), FORMAT).unwrap();
        assert!(!Init.start(&site).unwrap().1);
        let asked = fs::read_dir(git.join("ai-queue")).map_or(0, |d| d.count());
        assert_eq!(asked, 0, "no commit is asked for");
    }

    #[test]
    fn a_record_folder_holding_files_without_a_format_file_is_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let site = Site(Homes::at(tmp.path()));
        fs::create_dir_all(site.root()).unwrap();
        fs::write(site.root().join("x"), "").unwrap();
        assert_eq!(
            Init.apply(&site).err().unwrap().to_string(),
            format!("{} is not a memory, and not empty.", pretty(&site.root()))
        );
        assert!(!site.root().join("format").exists());
    }

    #[test]
    fn a_note_is_one_line_holding_its_number_and_its_fields_but_the_empty_ones() {
        let m = Message {
            ts: "20261003T142233Z".into(),
            origin: "7KQ2ZD".into(),
            place: Place {
                repo: "acme/widget".into(),
                branch: "feature/a b".into(),
                ..Place::default()
            },
            who: Who {
                agent: "claude-code".into(),
                ..Who::default()
            },
            ..Message::new(Kind::Note, "line one\nline two")
        };
        let b = jsonl::encode(&[NoteLine::new(7, &m)]).unwrap();
        assert_eq!(
            String::from_utf8(b.clone()).unwrap(),
            r#"{"n":7,"ts":"20261003T142233Z","kind":"note","origin":"7KQ2ZD","repo":"acme/widget","branch":"feature/a_b","agent":"claude-code","text":"line one\nline two"}"#
                .to_owned()
                + "\n"
        );
        let back = jsonl::decode::<NoteLine>(jsonl::lines(&b).next().unwrap()).unwrap();
        assert_eq!(back.message().place.branch, "feature/a_b");
    }

    #[test]
    fn a_tree_is_what_its_last_lines_leave_of_each_node_within_the_notes_read() {
        let node = |text: &str| Node {
            ts: "20261003T142233Z".into(),
            origin: "O".into(),
            text: text.into(),
            ..Node::default()
        };
        let lines = [
            TreeLine::put(Coord::new(1, 0), &node("first")),
            TreeLine::put(Coord::new(1, 0), &node("rerolled")),
            TreeLine::Stale { l: 1, i: 0 },
            TreeLine::put(Coord::leaf(3), &node("three")),
            TreeLine::put(Coord::new(2, 0), &node("over notes not read")),
            TreeLine::Stale { l: 0, i: 9 },
        ];
        let b = jsonl::encode(&lines).unwrap();
        assert_eq!(
            String::from_utf8(b.clone())
                .unwrap()
                .lines()
                .take(3)
                .collect::<Vec<_>>(),
            [
                r#"{"op":"put","l":1,"i":0,"ts":"20261003T142233Z","origin":"O","text":"first"}"#,
                r#"{"op":"put","l":1,"i":0,"ts":"20261003T142233Z","origin":"O","text":"rerolled"}"#,
                r#"{"op":"stale","l":1,"i":0}"#,
            ]
        );
        let tree = Tree::fold(1, Some(b.clone()), 3).unwrap();
        assert!(tree.stored);
        let summary = tree.get(Coord::new(1, 0)).unwrap();
        assert_eq!((summary.text.as_str(), summary.stale), ("rerolled", true));
        assert!(tree.get(Coord::leaf(3)).is_none(), "note 3 is not read");
        assert!(tree.get(Coord::new(2, 0)).is_none());
        let tree = Tree::fold(1, Some(b), 4).unwrap();
        assert_eq!(
            tree.get(Coord::new(2, 0)).unwrap().text,
            "over notes not read"
        );
        let copy = jsonl::encode(&tree.lines()).unwrap();
        let again = Tree::fold(2, Some(copy), 4).unwrap();
        assert_eq!(again.lines(), tree.lines());

        let mut dropped = jsonl::encode(&lines[..1]).unwrap();
        dropped.extend(jsonl::encode(&[TreeLine::Drop]).unwrap());
        assert_eq!(
            String::from_utf8_lossy(&dropped).lines().last(),
            Some(r#"{"op":"drop"}"#)
        );
        assert!(!Tree::fold(1, Some(dropped), 2).unwrap().stored);
        assert!(!Tree::fold(1, None, 2).unwrap().stored);
        let e = Tree::fold(5, Some(b"{\"op\":\"grow\"}\n".to_vec()), 2).unwrap_err();
        assert_eq!(e.to_string(), "Tree 5 of the memory is corrupt at line 1");
    }
}
