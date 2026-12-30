//! The memory as ai 0.21 kept it, in files, which `ai convert` takes to the server's store. This only reads
//! them, and prints a view and a line of them as that ai did, for the conversion to compare.
//!
//! The files are in `~/ai/memory`: `format`; `notes.jsonl`, one line per note; one file per tree in `trees/`,
//! `<n>.jsonl`, each line a change to one of its nodes; and `state`, naming the current tree, the one being
//! built and the highest number given to one. A write put notes before the summaries over them, and a read
//! takes the summaries before the notes, so every summary read has its notes.

use std::{
    cell::RefCell,
    collections::{BTreeMap, btree_map::Entry},
    fmt, fs,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    rc::Rc,
};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

use super::{
    cli::{AWAKE, HEADER, ME, NO_NOTES},
    cover::cover,
    meta::{Line, Meta, dated},
    record::{Kind, Message, Node, Place, valid_ts},
    served::PLACEHOLDER,
};
use crate::{
    file::{self, AtPath, pretty},
    git, jsonl, repo,
    settings_file::Homes,
    summariser::Who,
    tree::{Coord, LEVELS},
};

/// The ref of the user's repository that held a memory as commits before ai 0.20.
const REF: &str = "refs/ai/memory";
/// The format of the files that this reads.
const FORMAT: u32 = 4;
/// What the format file's errors call the files.
const WHAT: &str = "memory";
/// The folder of the files, in `~/ai`.
const RECORD: &str = "memory";
const NOTES: &str = "notes.jsonl";
/// The compactor's lock file.
const LOCK: &str = "compact.lock";
/// The lock file that every write to the files held.
pub const WRITE_LOCK: &str = "write.lock";
/// What zoom shows for a line of tool calls only, which the view leaves out.
const HIDDEN: &str = "(tool calls: zoom it)";

/// The trees of the memory, by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct State {
    /// The tree the memory is read from.
    pub current: u64,
    /// The tree a rebuild is writing into, if one is.
    #[serde(default)]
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
    fn valid(&self) -> bool {
        let within = |n: u64| (1..=self.last).contains(&n);
        within(self.current) && self.building.is_none_or(within)
    }
}

/// Where the files are, in the homes it holds: `~/ai/memory`, and this machine's in `~/.ai/memory`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site(pub Homes);

impl Site {
    /// The folder of the files: the format, notes, trees and state.
    pub fn root(&self) -> PathBuf {
        self.0.repo.join(RECORD)
    }

    /// Whether the files are here, in the format that this reads. Another format is an error.
    fn is_there(&self) -> Result<bool> {
        let root = self.root();
        if file::format(&root, WHAT)?.is_some() {
            file::check_format(&root, FORMAT, WHAT)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Fails if the memory is still in [`REF`], and not in files. The ref stays when a memory is taken from
    /// it, so it says nothing of a memory that the store has.
    pub fn check_ref(&self) -> Result<()> {
        if self.is_there()? {
            return Ok(());
        }
        let Site(homes) = self;
        if repo::exists(&homes.repo) {
            let repo = gix::open(&homes.repo)
                .with_context(|| format!("Cannot open {}.", pretty(&homes.repo)))?;
            if git::tip(&repo, REF)?.is_some() {
                bail!(
                    "Your memory is still in {REF} of {}, where an earlier ai kept it. To take it to {}, run \
                     the `ai convert` of ai 0.21, and then this ai's.",
                    pretty(&homes.repo),
                    pretty(&self.root())
                );
            }
        }
        Ok(())
    }

    /// The last note in the files, and its number; `None` with no files, or no note. It reads the end of the
    /// file alone, as every command asks for it.
    pub fn last_note(&self) -> Result<Option<(u64, Message)>> {
        const TAIL: u64 = 1 << 20;
        if !self.is_there()? {
            return Ok(None);
        }
        let path = self.root().join(NOTES);
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).at(&path),
        };
        let from = file.metadata().at(&path)?.len().saturating_sub(TAIL);
        file.seek(SeekFrom::Start(from)).at(&path)?;
        let mut end = Vec::new();
        file.read_to_end(&mut end).at(&path)?;
        end.truncate(jsonl::complete(&end));
        let Some(line) = jsonl::lines(&end).last() else {
            return Ok(None);
        };
        let line: NoteLine = jsonl::decode(line)
            .with_context(|| format!("The last note in {} is corrupt", pretty(&path)))?;
        Ok(Some((line.n, line.message())))
    }
}

/// The site as the user names it: the folder of the files.
impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        pretty(&self.root()).fmt(f)
    }
}

/// The files, opened to be read.
pub struct Files {
    site: Site,
    root: PathBuf,
    dir: PathBuf,
}

impl Files {
    /// The memory at `site`; `None` where there is none. One still in [`REF`] is an error.
    pub fn open(site: &Site) -> Result<Option<Files>> {
        site.check_ref()?;
        Ok(site.is_there()?.then(|| Files {
            site: site.clone(),
            root: site.root(),
            dir: super::dir(&site.0),
        }))
    }

    /// The compactor's lock on this memory; `None` while another process holds it.
    pub fn try_lock(&self) -> Result<Option<file::Lock>> {
        file::try_lock(&self.dir.join(LOCK))
    }

    /// Where this memory is kept.
    pub fn site(&self) -> &Site {
        &self.site
    }

    /// The directory of this machine's files of the memory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The memory as it is now, reading its current tree: the state, then the trees it names, then the
    /// notes.
    pub fn snapshot(&self) -> Result<Snapshot<'_>> {
        let state = self.read_state()?;
        let mut raw = BTreeMap::new();
        for n in [state.building.unwrap_or(state.current), state.current] {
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
            files: self,
            tree: state.current,
            state,
            notes,
            trees: RefCell::new(trees),
        })
    }

    fn read_state(&self) -> Result<State> {
        let p = self.root.join("state");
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

    fn tree_path(&self, n: u64) -> PathBuf {
        self.root.join("trees").join(format!("{n}.jsonl"))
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
}

/// One line of `notes.jsonl`: a message, numbered by its place in the file. Empty fields are left out.
#[derive(Deserialize)]
struct NoteLine {
    n: u64,
    ts: String,
    kind: Kind,
    origin: String,
    #[serde(default)]
    repo: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    head: String,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    agent: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    session: String,
    text: String,
}

impl NoteLine {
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

/// One line of a tree's file. A node is as the last line naming it leaves it.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum TreeLine {
    /// Node `(l, i)`, in place of any before it.
    Put {
        l: u32,
        i: u64,
        ts: String,
        origin: String,
        #[serde(default)]
        agent: String,
        #[serde(default)]
        model: String,
        #[serde(default)]
        session: String,
        #[serde(default)]
        stale: bool,
        text: String,
    },
    /// Node `(l, i)` stale, its text kept.
    Stale { l: u32, i: u64 },
    /// The tree dropped: the last line of its file.
    Drop,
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
}

/// The memory as read at one moment, reading the tree `tree` of it: every read through it sees
/// the same state.
pub struct Snapshot<'s> {
    files: &'s Files,
    state: State,
    tree: u64,
    notes: Vec<Message>,
    /// The trees read so far, by number.
    trees: RefCell<BTreeMap<u64, Rc<Tree>>>,
}

impl Snapshot<'_> {
    /// This snapshot, reading tree `n`, which must exist.
    pub fn tree(mut self, n: u64) -> Result<Self> {
        if n == 0 || n > self.state.last || (n != self.state.current && !self.has_tree(n)?) {
            bail!("No tree {n}.");
        }
        self.tree = n;
        Ok(self)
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
        let raw = self.files.read_tree(n)?;
        let tree = Rc::new(Tree::fold(n, raw, self.log_len())?);
        self.trees.borrow_mut().insert(n, tree.clone());
        Ok(tree)
    }

    /// How many messages the log holds.
    pub fn log_len(&self) -> u64 {
        self.notes.len() as u64
    }

    /// Every message, by number.
    pub fn messages(&self) -> &[Message] {
        &self.notes
    }

    /// Node `c` of the tree this snapshot reads, if built.
    fn node(&self, c: Coord) -> Result<Option<Node>> {
        Ok(self.load_tree(self.tree)?.get(c).cloned())
    }

    /// Every node of level `l` in the tree this snapshot reads, by index; `None` where not built.
    pub fn level(&self, l: u32) -> Result<Vec<Option<Node>>> {
        let tree = self.load_tree(self.tree)?;
        Ok(tree.levels.get(l as usize).cloned().unwrap_or_default())
    }

    /// `c` as a line that says `text`, with the head that `meta` gives it.
    fn line(&self, meta: &Meta, c: Coord, text: &str) -> Line {
        let of = &self.notes[c.id() as usize..c.end() as usize];
        meta.line(c, of, text)
    }
}

/// What `ai memory view` of ai 0.21 printed of `snap`, in `n` lines.
pub fn view_text(snap: &Snapshot, n: u64, meta: &Meta) -> Result<String> {
    let t = snap.log_len();
    if t == 0 {
        return Ok(NO_NOTES.replace("{memo}", ME) + AWAKE);
    }
    let mut lines = Vec::new();
    for c in cover(t, n) {
        view_lines(snap, c, meta, &mut lines)?;
    }
    let mut text = HEADER.replace("{memo}", ME) + "\n";
    text.extend(dated(&lines).into_iter().map(|l| l + "\n"));
    text += AWAKE;
    Ok(text)
}

/// Line `c`, or its halves' lines while its summary is not built; tool calls have none.
fn view_lines(snap: &Snapshot, c: Coord, meta: &Meta, out: &mut Vec<Line>) -> Result<()> {
    let text = match snap.node(c)? {
        Some(n) if n.text.is_empty() => return Ok(()),
        Some(n) => n.text,
        None if c.l == 0 => PLACEHOLDER.into(),
        None => {
            for k in c.children() {
                view_lines(snap, k, meta, out)?;
            }
            return Ok(());
        }
    };
    out.push(snap.line(meta, c, &text));
    Ok(())
}

/// What `ai memory zoom id+n` of ai 0.21 printed of `s`: the four lines of `n/4` under it, its messages'
/// lines for `n` of 2 or 4, or for `n = 1` the message whole; each with the head `meta` gives it, under
/// their date headers. `None` when `id+n` is not a built line.
pub fn zoom(s: &Snapshot, id: u64, n: u64, meta: &Meta) -> Result<Option<String>> {
    let Some(c) = Coord::at(id, n, s.log_len()) else {
        return Ok(None);
    };
    if c.l == 0 {
        let line = s.line(meta, c, &s.notes[id as usize].label());
        return Ok(Some(dated(&[line]).join("\n")));
    }
    if s.node(c)?.is_none() {
        return Ok(None);
    }
    let l = c.l.saturating_sub(2);
    let mut lines = Vec::new();
    for k in (c.id() >> l..c.end() >> l).map(|i| Coord::new(l, i)) {
        let Some(node) = s.node(k)? else {
            return Ok(None);
        };
        let text = if node.text.is_empty() {
            HIDDEN
        } else {
            &node.text
        };
        lines.push(s.line(meta, k, text));
    }
    Ok(Some(dated(&lines).join("\n")))
}
