//! Moving the user's memory out of [`REF`] of `~/ai`, commits of format 3 as ai 0.19 wrote
//! them, into the files of its record in `~/ai/memory`, written by the store's own
//! [`Store::import`]. The ref is only read: it and its commits stay as they are. This machine's
//! files stay in `~/.ai/memory`. A record that holds notes is taken as converted, and the ref is
//! left unread.
//!
//! The ref is read only once a summariser of ai 0.19 still writing to it has finished, holding
//! that summariser's lock, if this machine has one, so that none starts. The memory is first
//! imported into a temporary directory and read back there through the store's reader. Only a
//! memory that reads back as the ref holds it is imported into `~/ai/memory`, read back again,
//! and committed to `~/ai` once.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use ai_tools::{
    file::{self, pretty},
    git,
    memory::{Import, Kind, Message, Node, REF, Site, State, Store, valid_ts},
    repo,
    settings_file::Homes,
    text::plural,
    tree::{Coord, LEVELS},
};
use anyhow::{Context, Result, anyhow, bail};
use gix::ObjectId;

use super::Options;

/// The one format of [`REF`] this converts.
const FORMAT: u32 = 3;

/// The nodes in one segment of a level.
const SEG: u64 = 256;

/// The columns a segment's nodes are read from.
const COLUMNS: [&str; 7] = ["ts", "origin", "agent", "model", "session", "stale", "text"];

/// What to do about a memory this cannot convert.
const STOP: &str = "Install ai 0.19.0 and run its ai convert, then its ai memory view, first.";

/// The lock ai 0.19's summariser holds, among this machine's files of the memory, while it
/// writes summaries to [`REF`].
const SUMMARISER: &str = "compact.lock";

/// What converting the memory found to do, or did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `~/ai` holds no [`REF`].
    Nothing,
    /// The record at `to` holds notes, so the memory is converted already.
    Done { to: PathBuf },
    /// Converted, or with `dry_run` would be.
    Converted(Report),
}

/// What a conversion made of the memory.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    /// `~/ai`, which holds the ref.
    pub repo: PathBuf,
    /// The memory's record.
    pub to: PathBuf,
    pub dry_run: bool,
    pub notes: u64,
    /// The summaries of each tree, by its number.
    pub trees: BTreeMap<u64, u64>,
    pub unread: Unread,
}

/// What the ref holds that no ai reads, so that the record does not keep it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Unread {
    /// Each header key of the notes, with how many notes hold it.
    pub headers: BTreeMap<String, u64>,
    /// Each column of the summaries, with how many summaries hold it.
    pub columns: BTreeMap<String, u64>,
    /// The entries at the top of the ref's tree.
    pub entries: Vec<String>,
}

/// Converts the memory [`REF`] holds in `homes`' repository into its record there.
pub fn convert(homes: &Homes, opts: Options) -> Result<Outcome> {
    let site = Site(homes.clone());
    if older(&site.dir())? {
        bail!(
            "{} is still a git repository holding a memory, as ai kept it before 0.19. {STOP} \
             Nothing was changed.",
            pretty(&site.dir())
        );
    }
    if !repo::exists(&homes.repo) {
        return Ok(Outcome::Nothing);
    }
    let git =
        gix::open(&homes.repo).with_context(|| format!("Cannot open {}.", pretty(&homes.repo)))?;
    if git::tip(&git, REF)?.is_none() {
        return Ok(Outcome::Nothing);
    }
    if site.holds_notes()? {
        return Ok(Outcome::Done { to: site.root() });
    }
    let _summariser = summariser(&site)?;
    let Some(tip) = git::tip(&git, REF)? else {
        return Ok(Outcome::Nothing);
    };
    let held = Held::at(&git, tip)?;
    let v = held.format()?;
    if v != FORMAT {
        bail!(
            "The memory in {REF} of {} is format {v}, and ai convert reads only format {FORMAT}. \
             {STOP} Nothing was changed.",
            pretty(&homes.repo)
        );
    }
    let unconverted = || format!("Cannot convert the memory in {REF}; nothing was converted.");
    let (memory, unread) = held.read().with_context(unconverted)?;
    let rehearsal = tempfile::Builder::new()
        .prefix("ai-convert-")
        .tempdir()
        .context("Cannot make a temporary directory.")?;
    Store::import(&Site(Homes::at(rehearsal.path())), &memory)
        .and_then(|s| check(&s, &memory))
        .with_context(unconverted)?;
    let report = Report {
        repo: homes.repo.clone(),
        to: site.root(),
        dry_run: opts.dry_run,
        notes: memory.notes.len() as u64,
        trees: memory
            .trees
            .iter()
            .map(|(&n, nodes)| (n, nodes.len() as u64))
            .collect(),
        unread,
    };
    if opts.dry_run {
        return Ok(Outcome::Converted(report));
    }
    let store = Store::import(&site, &memory)?;
    check(&store, &memory).with_context(|| {
        format!(
            "{} does not read back as {REF} holds the memory",
            pretty(&site.root())
        )
    })?;
    let rel = site
        .root()
        .strip_prefix(&homes.repo)
        .expect("the user's record is in the user's repository")
        .to_path_buf();
    repo::commit_paths(
        &homes.repo,
        &[&rel],
        "ai",
        &format!("ai convert: the memory from {REF}"),
    )
    .with_context(|| {
        format!(
            "Converted the memory to {}, but cannot commit it",
            pretty(&site.root())
        )
    })?;
    Ok(Outcome::Converted(report))
}

/// Whether `dir` is a bare git repository holding [`REF`]: where ai kept the memory before 0.19.
fn older(dir: &Path) -> Result<bool> {
    match gix::open(dir).ok().filter(|r| r.is_bare()) {
        Some(r) => Ok(git::tip(&r, REF)?.is_some()),
        None => Ok(false),
    }
}

/// The lock of ai 0.19's summariser on the memory at `site`, taken once a summariser holding it
/// has finished; `None` with no lock file, which no summariser has made. It makes no file.
fn summariser(site: &Site) -> Result<Option<file::Lock>> {
    let lock = site.dir().join(SUMMARISER);
    if file::held(&lock)? {
        eprintln!("memory: waiting for the running summariser to finish, to convert the memory.");
    }
    file::lock_existing(&lock)
}

/// Reads the memory `store` holds back, an error naming the first part of it that is not as in
/// `want`.
fn check(store: &Store, want: &Import) -> Result<()> {
    let got = read_back(store)?;
    if got.state != want.state {
        bail!("its state reads back otherwise");
    }
    if got.notes.len() != want.notes.len() {
        bail!(
            "{} read back, {} expected",
            plural(got.notes.len() as u64, "note"),
            want.notes.len()
        );
    }
    if let Some(i) = (0..got.notes.len()).find(|&i| got.notes[i] != want.notes[i]) {
        bail!("note {i} reads back otherwise");
    }
    let numbers = |m: &Import| m.trees.keys().copied().collect::<Vec<_>>();
    if numbers(&got) != numbers(want) {
        bail!(
            "trees {:?} read back, {:?} expected",
            numbers(&got),
            numbers(want)
        );
    }
    for (n, nodes) in &want.trees {
        let back = &got.trees[n];
        let places: BTreeSet<&Coord> = nodes.keys().chain(back.keys()).collect();
        if let Some(c) = places.into_iter().find(|&c| nodes.get(c) != back.get(c)) {
            bail!("summary {c} of tree {n} reads back otherwise");
        }
    }
    Ok(())
}

/// The whole memory `store` holds, as its reader reads it.
fn read_back(store: &Store) -> Result<Import> {
    let snap = store.snapshot()?;
    let mut notes = Vec::new();
    snap.scan(snap.log_len()?, |_, m| {
        notes.push(m);
        Ok(())
    })?;
    let state = snap.state();
    let mut trees = BTreeMap::new();
    for n in 1..=state.last {
        if !snap.has_tree(n)? {
            continue;
        }
        let tree = store.snapshot()?.tree(n)?;
        let mut nodes = BTreeMap::new();
        for l in 0..LEVELS {
            for (i, node) in tree.level(l)?.into_iter().enumerate() {
                if let Some(node) = node {
                    nodes.insert(Coord::new(l, i as u64), node);
                }
            }
        }
        trees.insert(n, nodes);
    }
    Ok(Import {
        notes,
        trees,
        state,
    })
}

/// The memory [`REF`] holds as of one commit, read as ai 0.19 read it: `format`; `state`;
/// `log/<hi>/<lo>`, note `hi·256 + lo` in hex; and `trees/<n>/<level>/<hi>/<lo>`, segment
/// `hi·256 + lo` of a level of tree `n`, its nodes one per line.
struct Held<'r> {
    repo: &'r gix::Repository,
    root: ObjectId,
}

impl<'r> Held<'r> {
    fn at(repo: &'r gix::Repository, tip: ObjectId) -> Result<Held<'r>> {
        let root = repo.find_commit(tip)?.tree_id()?.detach();
        Ok(Held { repo, root })
    }

    fn entry(&self, path: &str) -> Result<Option<ObjectId>> {
        let root = self.repo.find_tree(self.root)?;
        Ok(root.lookup_entry_by_path(path)?.map(|e| e.object_id()))
    }

    fn blob(&self, id: ObjectId) -> Result<Vec<u8>> {
        Ok(self.repo.find_blob(id)?.take_data())
    }

    /// The blob at `path`, empty if absent.
    fn read_at(&self, path: &str) -> Result<Vec<u8>> {
        match self.entry(path)? {
            Some(id) => self.blob(id),
            None => Ok(Vec::new()),
        }
    }

    /// The entries of the tree `tree`, by name, in order.
    fn named(&self, tree: ObjectId) -> Result<Vec<(String, ObjectId)>> {
        let t = self.repo.find_tree(tree)?;
        Ok(t.decode()?
            .entries
            .iter()
            .map(|e| (e.filename.to_string(), e.oid.to_owned()))
            .collect())
    }

    /// The entries of the tree `tree`, by the numbers their names give in `radix`.
    fn numbered(&self, tree: ObjectId, radix: u32) -> Result<BTreeMap<u64, ObjectId>> {
        self.named(tree)?
            .into_iter()
            .map(|(name, id)| {
                let n = u64::from_str_radix(&name, radix)
                    .with_context(|| format!("An entry of {REF} is misnamed: {name}."))?;
                Ok((n, id))
            })
            .collect()
    }

    /// Every blob under the fanned-out tree `tree`, by its number.
    fn fanned(&self, tree: ObjectId) -> Result<BTreeMap<u64, ObjectId>> {
        let mut out = BTreeMap::new();
        for (hi, sub) in self.numbered(tree, 16)? {
            for (lo, id) in self.numbered(sub, 16)? {
                out.insert(hi << 8 | lo, id);
            }
        }
        Ok(out)
    }

    /// The format its `format` blob names; none is format 1.
    fn format(&self) -> Result<u32> {
        let b = self.read_at("format")?;
        if b.is_empty() {
            return Ok(1);
        }
        match std::str::from_utf8(&b)
            .ok()
            .and_then(|s| s.trim_end().parse().ok())
        {
            Some(v) if v > 0 => Ok(v),
            _ => bail!("The format blob of {REF} is corrupt."),
        }
    }

    /// The whole memory, and what of it no ai reads.
    fn read(&self) -> Result<(Import, Unread)> {
        let mut unread = Unread::default();
        for (name, _) in self.named(self.root)? {
            if !["format", "log", "state", "trees"].contains(&name.as_str()) {
                unread.entries.push(name);
            }
        }
        let state = state(&self.read_at("state")?)?;
        let mut notes = Vec::new();
        if let Some(log) = self.entry("log")? {
            for (i, id) in self.fanned(log)? {
                if i != notes.len() as u64 {
                    bail!("Note {} is missing from {REF}.", notes.len());
                }
                notes.push(note(i, &self.blob(id)?, &mut unread.headers)?);
            }
        }
        let mut trees = BTreeMap::new();
        if let Some(top) = self.entry("trees")? {
            for (n, tree) in self.numbered(top, 10)? {
                trees.insert(n, self.tree(n, tree, &mut unread.columns)?);
            }
        }
        let memory = Import {
            notes,
            trees,
            state,
        };
        Ok((memory, unread))
    }

    /// The nodes of tree `n`, held in `tree`, by place; each column no ai reads counted in
    /// `unread` once per node holding it.
    fn tree(
        &self,
        n: u64,
        tree: ObjectId,
        unread: &mut BTreeMap<String, u64>,
    ) -> Result<BTreeMap<Coord, Node>> {
        let mut nodes = BTreeMap::new();
        for (l, level) in self.numbered(tree, 10)? {
            let l = u32::try_from(l).with_context(|| format!("Tree {n} of {REF} is misnamed."))?;
            for (s, id) in self.fanned(level)? {
                let b = self.blob(id)?;
                let (cols, lines) = segment(&b).with_context(|| {
                    format!("Segment {s} of level {l} of tree {n} in {REF} is corrupt.")
                })?;
                for (k, line) in lines.into_iter().enumerate() {
                    let Some(node) = node(line, &cols) else {
                        continue;
                    };
                    for c in cols.iter().filter(|c| !COLUMNS.contains(&c.as_str())) {
                        *unread.entry(c.clone()).or_default() += 1;
                    }
                    nodes.insert(Coord::new(l, s * SEG + k as u64), node);
                }
            }
        }
        Ok(nodes)
    }
}

/// The state `b` names, as `key value` lines; none is the first tree's, current.
fn state(b: &[u8]) -> Result<State> {
    let corrupt = || anyhow!("The state of {REF} is corrupt.");
    let s = std::str::from_utf8(b).map_err(|_| corrupt())?;
    let mut st = State::default();
    for line in s.lines() {
        let (k, v) = line.split_once(' ').ok_or_else(corrupt)?;
        let v: u64 = v.parse().map_err(|_| corrupt())?;
        match k {
            "current" => st.current = v,
            "building" => st.building = Some(v),
            "last" => st.last = v,
            _ => return Err(corrupt()),
        }
    }
    Ok(st)
}

/// Note `i` as its blob `b` holds it: `key value` header lines, a blank line, then its text
/// verbatim. It needs `ts`, `kind` and `origin`; a field absent is empty, and a key no ai reads
/// is counted in `unread`.
fn note(i: u64, b: &[u8], unread: &mut BTreeMap<String, u64>) -> Result<Message> {
    let corrupt = || anyhow!("Note {i} of {REF} is corrupt.");
    let s = std::str::from_utf8(b).map_err(|_| corrupt())?;
    let (head, text) = match s.strip_prefix('\n') {
        Some(text) => ("", text),
        None => s.split_once("\n\n").ok_or_else(corrupt)?,
    };
    let mut m = Message::new(Kind::Note, text);
    let mut kind = None;
    let mut others = BTreeSet::new();
    for line in head.split('\n').filter(|_| !head.is_empty()) {
        let (k, v) = line.split_once(' ').ok_or_else(corrupt)?;
        let (p, w) = (&mut m.place, &mut m.who);
        let slot = match k {
            "kind" => {
                let new = [Kind::User, Kind::Ai, Kind::Tool, Kind::Note]
                    .into_iter()
                    .find(|kind| kind.name() == v)
                    .ok_or_else(corrupt)?;
                if kind.replace(new).is_some() {
                    return Err(corrupt());
                }
                continue;
            }
            "ts" => &mut m.ts,
            "origin" => &mut m.origin,
            "repo" => &mut p.repo,
            "project" => &mut p.project,
            "head" => &mut p.head,
            "branch" => &mut p.branch,
            "agent" => &mut w.agent,
            "model" => &mut w.model,
            "session" => &mut w.session,
            _ => {
                others.insert(k);
                continue;
            }
        };
        if !slot.is_empty() {
            return Err(corrupt());
        }
        *slot = v.into();
    }
    m.kind = kind.ok_or_else(corrupt)?;
    if !valid_ts(&m.ts) || m.origin.is_empty() {
        return Err(corrupt());
    }
    for k in others {
        *unread.entry(k.into()).or_default() += 1;
    }
    Ok(m)
}

/// The columns and lines of the segment `b`: a column row ending in `text` and holding `ts`,
/// then one node per line, empty where not built. None is an empty one under [`COLUMNS`].
fn segment(b: &[u8]) -> Result<(Vec<String>, Vec<&str>)> {
    if b.is_empty() {
        return Ok((COLUMNS.map(String::from).to_vec(), Vec::new()));
    }
    let s = std::str::from_utf8(b).context("It is not UTF-8.")?;
    let mut lines = s.strip_suffix('\n').unwrap_or(s).split('\n');
    let cols: Vec<String> = lines
        .next()
        .unwrap_or("")
        .split(' ')
        .map(String::from)
        .collect();
    if cols.last().is_none_or(|c| c != "text") || !cols.iter().any(|c| c == "ts") {
        bail!("Its columns are {cols:?}.");
    }
    Ok((cols, lines.collect()))
}

/// The node on `line` under the column row `cols`, each value up to a space and the last the
/// rest of the line; `None` if it is not built.
fn node(line: &str, cols: &[String]) -> Option<Node> {
    let mut n = Node::default();
    let mut vs = line.splitn(cols.len(), ' ');
    for c in cols {
        let v = vs.next()?;
        let w = &mut n.who;
        let slot = match c.as_str() {
            "stale" => {
                n.stale = v == "1";
                continue;
            }
            "ts" => &mut n.ts,
            "origin" => &mut n.origin,
            "agent" => &mut w.agent,
            "model" => &mut w.model,
            "session" => &mut w.session,
            "text" => &mut n.text,
            _ => continue,
        };
        *slot = v.into();
    }
    valid_ts(&n.ts).then_some(n)
}

/// The lines `ai convert` prints of the memory; none when there was nothing to convert.
pub fn describe(outcome: &Outcome) -> Vec<String> {
    let r = match outcome {
        Outcome::Nothing => return Vec::new(),
        Outcome::Done { to } => {
            return vec![format!(
                "memory: already converted to {}, which holds notes.",
                pretty(to)
            )];
        }
        Outcome::Converted(r) => r,
    };
    let trees: Vec<String> = r
        .trees
        .iter()
        .map(|(n, s)| format!("tree {n}: {}", plural(*s, "summary")))
        .collect();
    let trees = match trees.is_empty() {
        true => String::new(),
        false => format!(" ({})", trees.join(", ")),
    };
    let mut out = vec![format!(
        "memory: {} {} and {}{trees} from {REF} of {} to {}.",
        match r.dry_run {
            true => "would convert",
            false => "converted",
        },
        plural(r.notes, "note"),
        plural(r.trees.len() as u64, "tree"),
        pretty(&r.repo),
        pretty(&r.to),
    )];
    let u = &r.unread;
    let left: Vec<String> = u
        .headers
        .iter()
        .map(|(k, n)| format!("the header {k} of {}", plural(*n, "note")))
        .chain(
            u.columns
                .iter()
                .map(|(c, n)| format!("the column {c} of {}", plural(*n, "summary"))),
        )
        .chain(u.entries.iter().map(|e| format!("the entry {e}")))
        .collect();
    if !left.is_empty() {
        out.push(format!(
            "  {} out, as no ai reads them: {}.",
            match r.dry_run {
                true => "Would leave",
                false => "Left",
            },
            left.join(", ")
        ));
    }
    if !r.dry_run {
        out.push(format!(
            "  {REF} is unchanged, and no longer read: its commits keep the memory's history."
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::{fs, thread, time::Duration};

    use ai_tools::{error, file::sha256, memory::Kind};
    use gix::objs::tree::EntryKind;
    use tempfile::TempDir;

    use super::*;

    /// A format-3 memory, written by the format-3 store that `memory-v3.sh` builds: 160 notes,
    /// tree 1 saved, tree 2 current and tree 3 being built, with one stale mark, on 0+128.
    const V3: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/memory-v3.bundle"
    );

    /// `git` on the git directory `git_dir`; what it printed.
    fn git(git_dir: &Path, args: &[&str]) -> String {
        let out = repo::git(git_dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgSign=false", "-c", "maintenance.auto=false"])
            .args(["-c", "gc.auto=0"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .trim_end()
            .to_string()
    }

    /// Fetches the fixture's ref into the git directory `git_dir`; its commit.
    fn fetch(git_dir: &Path) -> String {
        git(git_dir, &["fetch", "-q", V3, &format!("{REF}:{REF}")]);
        git(git_dir, &["rev-parse", REF])
    }

    /// Every file under `dir` with the SHA-256 of its bytes, by its path.
    fn files(dir: &Path) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            match p.is_dir() {
                true => out.extend(files(&p)),
                false => out.push((p.clone(), sha256(&fs::read(&p).unwrap()))),
            }
        }
        out.sort();
        out
    }

    /// A home directory of its own.
    struct Home {
        dir: TempDir,
        homes: Homes,
    }

    impl Home {
        fn new() -> Home {
            let dir = TempDir::new().unwrap();
            let homes = Homes::at(dir.path());
            Home { dir, homes }
        }

        fn site(&self) -> Site {
            Site(self.homes.clone())
        }

        fn git_dir(&self) -> PathBuf {
            repo::git_dir(&self.homes.repo)
        }

        /// Makes `~/ai` a repository holding the fixture's ref; its commit.
        fn with_ref(&self) -> String {
            repo::create(&self.homes.repo).unwrap();
            fetch(&self.git_dir())
        }

        /// Commits `bytes` at `path` of the ref's tree onto its tip, as ai 0.19 wrote to it.
        fn put(&self, path: &str, bytes: &[u8]) {
            let repo = gix::open(&self.homes.repo).unwrap();
            let tip = git::tip(&repo, REF).unwrap().unwrap();
            let blob = repo.write_blob(bytes).unwrap().detach();
            let base = repo.find_commit(tip).unwrap().tree_id().unwrap().detach();
            let mut ed = repo.edit_tree(base).unwrap();
            ed.upsert(path, EntryKind::Blob, blob).unwrap();
            let tree = ed.write().unwrap().detach().to_string();
            let tip = tip.to_string();
            let next = git(
                &self.git_dir(),
                &["commit-tree", &tree, "-p", &tip, "-m", path],
            );
            git(&self.git_dir(), &["update-ref", REF, &next]);
        }

        fn convert(&self) -> Result<Outcome> {
            convert(&self.homes, Options { dry_run: false })
        }

        fn dry_run(&self) -> Result<Outcome> {
            convert(&self.homes, Options { dry_run: true })
        }

        /// Every file of the home directory.
        fn files(&self) -> Vec<(PathBuf, String)> {
            files(self.dir.path())
        }

        /// The memory the fixture's ref holds, as this reads it.
        fn held(&self) -> (Import, Unread) {
            let repo = gix::open(&self.homes.repo).unwrap();
            let tip = git::tip(&repo, REF).unwrap().unwrap();
            Held::at(&repo, tip).unwrap().read().unwrap()
        }
    }

    fn said(r: Result<Outcome>) -> String {
        error::line(&r.unwrap_err())
    }

    fn fixture_report(h: &Home, dry_run: bool) -> Outcome {
        Outcome::Converted(Report {
            repo: h.homes.repo.clone(),
            to: h.site().root(),
            dry_run,
            notes: 160,
            trees: BTreeMap::from([(1, 255), (2, 318), (3, 318)]),
            unread: Unread::default(),
        })
    }

    #[test]
    fn the_ref_becomes_the_records_files_committed_once_and_stays_as_it_was() {
        let h = Home::new();
        let tip = h.with_ref();
        let (want, _) = h.held();
        assert_eq!(want.notes.len(), 160);
        assert_eq!(
            want.state,
            State {
                current: 2,
                building: Some(3),
                last: 3
            }
        );
        let stale = |tree: u64| want.trees[&tree][&Coord::new(7, 0)].stale;
        assert_eq!((stale(2), stale(3)), (false, true));

        assert_eq!(h.convert().unwrap(), fixture_report(&h, false));
        assert_eq!(git(&h.git_dir(), &["rev-parse", REF]), tip);
        let store = Store::open(&h.site()).unwrap();
        assert_eq!(read_back(&store).unwrap(), want);
        let root = h.site().root();
        assert_eq!(fs::read_to_string(root.join("format")).unwrap(), "4\n");
        let notes = fs::read_to_string(root.join("notes.jsonl")).unwrap();
        for (i, line) in notes.lines().enumerate() {
            assert!(line.starts_with(&format!("{{\"n\":{i},")), "{line}");
        }
        assert_eq!(
            git(&h.git_dir(), &["log", "--format=%s", "--name-only", "HEAD"]),
            "ai convert: the memory from refs/ai/memory\n\nmemory/format\nmemory/notes.jsonl\n\
             memory/state\nmemory/trees/1.jsonl\nmemory/trees/2.jsonl\nmemory/trees/3.jsonl"
        );
        let dir = h.site().dir();
        assert!(!dir.join(".git").exists() && dir.join("origin").is_file());

        let before = h.files();
        let done = Outcome::Done { to: root };
        assert_eq!(h.dry_run().unwrap(), done);
        assert_eq!(h.convert().unwrap(), done);
        assert_eq!(h.files(), before);
        assert_eq!(git(&h.git_dir(), &["rev-parse", REF]), tip);
    }

    #[test]
    fn the_ref_is_read_once_a_running_summariser_has_finished() {
        let h = Home::new();
        h.with_ref();
        let dir = h.site().dir();
        fs::create_dir_all(&dir).unwrap();
        let summariser = file::lock(&dir.join(SUMMARISER)).unwrap();
        let homes = h.homes.clone();
        let converting = thread::spawn(move || convert(&homes, Options { dry_run: false }));
        thread::sleep(Duration::from_millis(100));
        assert!(!converting.is_finished());
        assert!(!h.site().root().exists());

        let built = State {
            current: 3,
            building: None,
            last: 3,
        };
        h.put("state", b"current 3\nlast 3\n");
        drop(summariser);
        assert_eq!(
            converting.join().unwrap().unwrap(),
            fixture_report(&h, false)
        );
        let (want, _) = h.held();
        assert_eq!(want.state, built);
        assert_eq!(read_back(&Store::open(&h.site()).unwrap()).unwrap(), want);
    }

    #[test]
    fn a_dry_run_reads_and_checks_the_memory_and_changes_nothing() {
        let h = Home::new();
        h.with_ref();
        let before = h.files();
        assert_eq!(h.dry_run().unwrap(), fixture_report(&h, true));
        assert_eq!(h.files(), before);
        assert!(!h.site().root().exists() && !h.site().dir().exists());
    }

    #[test]
    fn a_record_holding_notes_is_taken_as_converted_and_left_as_it_is() {
        let h = Home::new();
        let made = Message {
            ts: "20261129T120000Z".into(),
            origin: "NEW".into(),
            ..Message::new(Kind::Note, "made here")
        };
        let memory = Import {
            notes: vec![made],
            ..Import::default()
        };
        Store::import(&h.site(), &memory).unwrap();
        fetch(&h.git_dir());
        let before = h.files();
        let done = Outcome::Done {
            to: h.site().root(),
        };
        assert_eq!(h.dry_run().unwrap(), done);
        assert_eq!(h.convert().unwrap(), done);
        assert_eq!(h.files(), before);
    }

    #[test]
    fn a_record_holding_no_notes_takes_the_memory() {
        let h = Home::new();
        Store::import(&h.site(), &Import::default()).unwrap();
        fetch(&h.git_dir());
        assert_eq!(h.convert().unwrap(), fixture_report(&h, false));
        let (want, _) = h.held();
        assert_eq!(read_back(&Store::open(&h.site()).unwrap()).unwrap(), want);
    }

    #[test]
    fn a_ref_of_another_format_is_refused_naming_the_way_to_format_3() {
        let h = Home::new();
        h.with_ref();
        h.put("format", b"2\n");
        let before = h.files();
        let refused = format!(
            "The memory in refs/ai/memory of {} is format 2, and ai convert reads only format 3. \
             Install ai 0.19.0 and run its ai convert, then its ai memory view, first. Nothing \
             was changed.",
            pretty(&h.homes.repo)
        );
        assert_eq!(said(h.dry_run()), refused);
        assert_eq!(said(h.convert()), refused);
        assert_eq!(h.files(), before);
    }

    #[test]
    fn a_memory_where_ai_kept_it_before_0_19_is_refused_naming_the_way_to_format_3() {
        let h = Home::new();
        let old = h.site().dir();
        fs::create_dir_all(&old).unwrap();
        gix::init_bare(&old).unwrap();
        fetch(&old);
        let before = h.files();
        let refused = format!(
            "{} is still a git repository holding a memory, as ai kept it before 0.19. Install \
             ai 0.19.0 and run its ai convert, then its ai memory view, first. Nothing was \
             changed.",
            pretty(&old)
        );
        assert_eq!(said(h.dry_run()), refused);
        assert_eq!(said(h.convert()), refused);
        assert_eq!(h.files(), before);
        h.with_ref();
        let before = h.files();
        assert_eq!(said(h.convert()), refused);
        assert_eq!(h.files(), before);
    }

    #[test]
    fn a_home_without_the_ref_has_nothing_to_convert() {
        let h = Home::new();
        assert_eq!(h.convert().unwrap(), Outcome::Nothing);
        repo::create(&h.homes.repo).unwrap();
        fs::create_dir_all(h.site().dir()).unwrap();
        gix::init_bare(h.site().dir()).unwrap();
        let before = h.files();
        assert_eq!(h.dry_run().unwrap(), Outcome::Nothing);
        assert_eq!(h.convert().unwrap(), Outcome::Nothing);
        assert_eq!(h.files(), before);
    }

    #[test]
    fn an_import_cut_short_is_made_again_whole() {
        let h = Home::new();
        h.with_ref();
        h.convert().unwrap();
        let root = h.site().root();
        fs::remove_file(root.join("format")).unwrap();
        let tree = root.join("trees/2.jsonl");
        let half = fs::read(&tree).unwrap().len() / 2;
        fs::write(&tree, &fs::read(&tree).unwrap()[..half]).unwrap();
        fs::write(root.join("trees/4.jsonl"), "").unwrap();
        fs::write(root.join("state"), "{\"current\":1,\"last\":1}\n").unwrap();
        let refused = Store::open(&h.site()).err().unwrap().to_string();
        assert!(
            refused.ends_with("To move it there, run: ai convert"),
            "{refused}"
        );

        assert_eq!(h.convert().unwrap(), fixture_report(&h, false));
        let (want, _) = h.held();
        assert_eq!(read_back(&Store::open(&h.site()).unwrap()).unwrap(), want);
        assert_eq!(
            fs::read_to_string(root.join("trees/4.jsonl")).unwrap(),
            "{\"op\":\"drop\"}\n"
        );
    }

    #[test]
    fn a_note_is_read_as_ai_0_19_read_it_and_a_key_no_ai_reads_is_counted() {
        let mut unread = BTreeMap::new();
        let b = b"ts 20261003T142233Z\nkind ai\norigin O\nroot abc\nroot def\nrepo acme/w\n\n\
                  text\n\nverbatim\n";
        let m = note(7, b, &mut unread).unwrap();
        assert_eq!(
            (
                m.kind,
                m.origin.as_str(),
                m.place.repo.as_str(),
                m.text.as_str()
            ),
            (Kind::Ai, "O", "acme/w", "text\n\nverbatim\n")
        );
        assert_eq!(unread, BTreeMap::from([("root".to_string(), 1)]));
        for bad in [
            &b"ts 20261003T142233Z\norigin O\n\nx"[..],
            b"ts 20261003T142233Z\nkind note\n\nx",
            b"ts 2026\nkind note\norigin O\n\nx",
            b"ts 20261003T142233Z\nkind chat\norigin O\n\nx",
            b"ts 20261003T142233Z\nkind note\nkind note\norigin O\n\nx",
            b"ts 20261003T142233Z\nkind note\norigin O\norigin P\n\nx",
            b"ts 20261003T142233Z\nkind note\norigin O\nrepo\n\nx",
            b"ts 20261003T142233Z\nkind note\norigin O\nx",
            b"\nx",
            &[0xff, b'\n', b'\n'],
        ] {
            let e = note(3, bad, &mut unread).unwrap_err().to_string();
            assert_eq!(
                e,
                "Note 3 of refs/ai/memory is corrupt.",
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn a_segment_holds_one_node_a_line_under_its_columns() {
        let b = b"ts origin agent later model session stale text\n\
                  20261003T142233Z O claude-code x haiku s 1 a b  c\n\
                  \n\
                  20261003T142234Z P      \n";
        let (cols, lines) = segment(b).unwrap();
        assert_eq!(lines.len(), 3);
        let n = node(lines[0], &cols).unwrap();
        assert_eq!(
            (
                n.who.agent.as_str(),
                n.who.model.as_str(),
                n.stale,
                n.text.as_str()
            ),
            ("claude-code", "haiku", true, "a b  c")
        );
        assert_eq!(node(lines[1], &cols), None);
        let free = node(lines[2], &cols).unwrap();
        assert_eq!(
            (free.origin.as_str(), free.stale, free.text.as_str()),
            ("P", false, "")
        );
        assert_eq!(
            segment(b"").unwrap(),
            (COLUMNS.map(String::from).to_vec(), vec![])
        );
        for bad in [&b"ts origin\nx\n"[..], b"origin text\n", &[0xff]] {
            assert!(segment(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn each_outcome_is_told_in_its_own_words() {
        let r = |dry_run| {
            Outcome::Converted(Report {
                repo: "/h/ai".into(),
                to: "/h/ai/memory".into(),
                dry_run,
                notes: 2444,
                trees: BTreeMap::from([(1, 1923), (2, 1)]),
                unread: Unread {
                    headers: BTreeMap::from([("root".into(), 264)]),
                    columns: BTreeMap::from([("later".into(), 1)]),
                    entries: vec!["tree".into()],
                },
            })
        };
        assert_eq!(describe(&Outcome::Nothing), [] as [&str; 0]);
        assert_eq!(
            describe(&Outcome::Done {
                to: "/h/ai/memory".into()
            }),
            ["memory: already converted to /h/ai/memory, which holds notes."]
        );
        let unread = "the header root of 264 notes, the column later of 1 summary, the entry tree.";
        assert_eq!(
            describe(&r(true)),
            [
                "memory: would convert 2444 notes and 2 trees (tree 1: 1923 summaries, tree 2: 1 \
                 summary) from refs/ai/memory of /h/ai to /h/ai/memory."
                    .to_string(),
                format!("  Would leave out, as no ai reads them: {unread}"),
            ]
        );
        assert_eq!(
            describe(&r(false)),
            [
                "memory: converted 2444 notes and 2 trees (tree 1: 1923 summaries, tree 2: 1 \
                 summary) from refs/ai/memory of /h/ai to /h/ai/memory."
                    .to_string(),
                format!("  Left out, as no ai reads them: {unread}"),
                "  refs/ai/memory is unchanged, and no longer read: its commits keep the \
                 memory's history."
                    .to_string(),
            ]
        );
        let empty = Outcome::Converted(Report {
            repo: "/h/ai".into(),
            to: "/h/ai/memory".into(),
            dry_run: true,
            notes: 0,
            trees: BTreeMap::new(),
            unread: Unread::default(),
        });
        assert_eq!(
            describe(&empty),
            [
                "memory: would convert 0 notes and 0 trees from refs/ai/memory of /h/ai to \
              /h/ai/memory."
            ]
        );
    }
}
