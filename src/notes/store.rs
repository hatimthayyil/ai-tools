//! The notes on disk: the tree of topics with their notes and summaries, in the git repository
//! `~/.ai/notes`.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::{
    file::{self, AtPath, pretty},
    git::hash,
    notes::{
        leaf::{Front, Leaf, is_id, new_id, parse_name},
        topic::{Topic, is_slug},
    },
    repo,
    settings_file::Homes,
    text::flat,
};

/// The author of the notes' commits.
pub const ME: &str = "ai notes";
/// The file name of a topic's [`Summary`].
pub const SUMMARY: &str = "_summary.md";
/// The notes' folder in `~/.ai`.
const DIR: &str = "notes";
const GIT: &str = ".git";
const LOCK: &str = "ai-notes.lock";
const SUMMARISE_LOCK: &str = "ai-notes-summarise.lock";

/// A topic's `_summary.md`: what is below it (`scope`), its key claims (`gist`), and the hash of
/// the input it was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub hash: String,
    pub scope: String,
    pub gist: String,
}

impl Summary {
    /// The summary in `text`, the contents of a `_summary.md`.
    pub fn parse(text: &str) -> Result<Summary> {
        let (front, body) = Front::parse(text)?;
        let hash = front.get("hash").context("no hash")?.to_string();
        let (scope, gist) = body.split_once('\n').unwrap_or((body, ""));
        Ok(Summary {
            hash,
            scope: scope.trim().into(),
            gist: gist.trim().into(),
        })
    }

    /// The contents of the summary's `_summary.md`.
    pub fn render(&self) -> String {
        let mut f = Front::default();
        f.set("hash", self.hash.clone());
        format!("{}{}\n\n{}\n", f.render(), self.scope, self.gist)
    }
}

/// A topic as read from disk: its summary, its notes and its subtopics, in name order.
#[derive(Debug, Default)]
pub struct Node {
    pub topic: Topic,
    pub summary: Option<Summary>,
    pub leaves: Vec<Leaf>,
    pub kids: Vec<Node>,
}

impl Node {
    /// The node of topic `t` in this subtree.
    pub fn find(&self, t: &Topic) -> Option<&Node> {
        if self.topic == *t {
            return Some(self);
        }
        let k = self.kids.iter().find(|k| t.within(&k.topic))?;
        k.find(t)
    }

    /// Every node, parents before children.
    pub fn walk<'a>(&'a self, each: &mut impl FnMut(&'a Node)) {
        each(self);
        for k in &self.kids {
            k.walk(each);
        }
    }

    /// The note with id `id` in this subtree.
    pub fn leaf(&self, id: &str) -> Option<&Leaf> {
        let mut found = None;
        self.walk(&mut |n| found = found.or_else(|| n.leaves.iter().find(|l| l.id == id)));
        found
    }

    /// The note with id `id` in this subtree; an error when `id` is not an id or names no note.
    pub fn note(&self, id: &str) -> Result<&Leaf> {
        if !is_id(id) {
            bail!("'{id}' is not a note id. Copy one as printed, like 20261013T221500.");
        }
        match self.leaf(id) {
            Some(l) => Ok(l),
            None => bail!("No note {id}."),
        }
    }

    /// What its summary is made from: its subtopics' summaries and its valid notes. `None` when
    /// it has neither.
    pub fn input(&self) -> Option<String> {
        let mut lines = Vec::new();
        for k in &self.kids {
            if let Some(s) = &k.summary {
                lines.push(format!(
                    "- subtopic {}: {} | {}",
                    k.topic.name(),
                    s.scope,
                    flat(&s.gist)
                ));
            }
        }
        for l in self.leaves.iter().filter(|l| l.is_valid()) {
            let c = l.confidence().unwrap_or("unrated");
            lines.push(format!("- note [{c}] {}: {}", l.title, flat(&l.body)));
        }
        if lines.is_empty() {
            return None;
        }
        Some(format!(
            "Topic: {}\n{}",
            self.topic.name(),
            lines.join("\n")
        ))
    }

    /// The ids of every note in this subtree.
    pub fn ids(&self) -> HashSet<String> {
        let mut ids = HashSet::new();
        self.walk(&mut |n| ids.extend(n.leaves.iter().map(|l| l.id.clone())));
        ids
    }

    /// Valid notes in this subtree.
    pub fn count(&self) -> usize {
        let mut n = 0;
        self.walk(&mut |k| n += k.leaves.iter().filter(|l| l.is_valid()).count());
        n
    }
}

/// The notes: a git repository of Markdown files, one commit per change.
pub struct Store {
    homes: Homes,
    dir: PathBuf,
}

impl Store {
    /// The notes of `homes`, in `~/.ai/notes`.
    pub fn of(homes: &Homes) -> Store {
        Store {
            homes: homes.clone(),
            dir: homes.machine.join(DIR),
        }
    }

    /// The homes the notes are in.
    pub fn homes(&self) -> &Homes {
        &self.homes
    }

    /// The notes' folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The notes' git directory.
    pub fn git_dir(&self) -> PathBuf {
        self.dir.join(GIT)
    }

    /// The notes' git repository exists.
    pub fn exists(&self) -> bool {
        self.git_dir().is_dir()
    }

    /// The path of `rel`, relative to the notes' folder.
    pub fn path(&self, rel: &Path) -> PathBuf {
        self.dir.join(rel)
    }

    /// The tree as on disk now; empty before the first note.
    pub fn load(&self) -> Result<Node> {
        if !self.dir.is_dir() {
            return Ok(Node::default());
        }
        self.load_dir(Topic::default())
    }

    fn load_dir(&self, topic: Topic) -> Result<Node> {
        let dir = self.path(&topic.rel());
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .at(&dir)?
            .collect::<Result<_, _>>()
            .at(&dir)?;
        entries.sort_by_key(|e| e.file_name());
        let mut node = Node {
            topic: topic.clone(),
            ..Node::default()
        };
        for e in entries {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            let kind = e.file_type().at(&e.path())?;
            if kind.is_dir() && is_slug(&name) {
                node.kids.push(self.load_dir(topic.child(&name))?);
            } else if kind.is_file() && name == SUMMARY && !topic.is_root() {
                let text = fs::read_to_string(e.path()).at(&e.path())?;
                let s = Summary::parse(&text).with_context(|| pretty(&e.path()))?;
                node.summary = Some(s);
            } else if kind.is_file() && parse_name(&name).is_some() {
                let text = fs::read_to_string(e.path()).at(&e.path())?;
                let leaf = Leaf::parse(&topic, &name, &text).with_context(|| pretty(&e.path()))?;
                node.leaves.push(leaf);
            }
        }
        Ok(node)
    }

    /// Holds the write lock while `change` edits the files of the tree it is given, then commits
    /// every file as one commit `msg`. The first change creates the repository.
    fn mutate<R>(&self, msg: &str, change: impl FnOnce(&Node) -> Result<R>) -> Result<R> {
        self.create()?;
        let _lock = file::lock(&self.git_dir().join(LOCK))?;
        let r = change(&self.load()?)?;
        repo::commit(&self.dir, ME, msg)?;
        Ok(r)
    }

    /// The summariser lock, unless another summariser holds it.
    pub(super) fn summarise_lock(&self) -> Result<Option<file::Lock>> {
        file::try_lock(&self.git_dir().join(SUMMARISE_LOCK))
    }

    fn create(&self) -> Result<()> {
        if self.exists() {
            return Ok(());
        }
        self.create_missing()
    }

    /// Creates the repository, which [`Store::exists`] has just found missing, unless the notes'
    /// folder holds files. Another process may have made it since, and its `.git` is then among
    /// those files: the repository is looked for again, after the folder is read, since a
    /// repository once made stays.
    fn create_missing(&self) -> Result<()> {
        if fs::read_dir(&self.dir).is_ok_and(|mut d| d.next().is_some()) && !self.exists() {
            bail!(
                "{} holds files but no notes. Move the files elsewhere: ai keeps the notes there.",
                pretty(&self.dir)
            );
        }
        repo::create(&self.dir)
    }

    /// Writes `text` to the file at `rel`, relative to the notes' folder, making its folder if
    /// needed, in one step as [`file::replace`] does. The temporary file is made in the git
    /// directory, so one a crash leaves is never committed.
    fn write(&self, rel: &Path, text: &str) -> Result<()> {
        let p = self.path(rel);
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).at(d)?;
        }
        file::replace_via(&self.git_dir(), &p, text.as_bytes())
    }

    /// Writes `l` under the name its title gives it, removing its old file if that differs.
    fn put_leaf(&self, l: &Leaf) -> Result<()> {
        let rel = l.topic.rel().join(l.file_name());
        self.write(&rel, &l.render())?;
        if !l.name.is_empty() && rel != l.rel() && self.path(&l.rel()).exists() {
            self.remove(&l.rel())?;
        }
        Ok(())
    }

    /// Removes the file at `rel`, relative to the notes' folder.
    fn remove(&self, rel: &Path) -> Result<()> {
        let p = self.path(rel);
        fs::remove_file(&p).at(&p)
    }

    /// Moves the file at `from` to `to`, both relative to the notes' folder, making the folder of
    /// `to` if needed.
    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        let (a, b) = (self.path(from), self.path(to));
        if let Some(d) = b.parent() {
            fs::create_dir_all(d).at(d)?;
        }
        fs::rename(&a, &b).at(&a)
    }

    /// Removes `t` and each topic above it that holds nothing but its summary.
    fn prune(&self, t: &Topic) -> Result<()> {
        let mut t = t.clone();
        while !t.is_root() {
            let dir = self.path(&t.rel());
            let rest = fs::read_dir(&dir)
                .at(&dir)?
                .filter_map(Result::ok)
                .any(|e| e.file_name() != SUMMARY);
            if rest {
                break;
            }
            fs::remove_dir_all(&dir).at(&dir)?;
            t = t.parent().expect("not the root");
        }
        Ok(())
    }
}

/// Files a new note in a topic, its id minted from the ids the notes hold.
#[derive(Clone, Debug)]
pub struct Add {
    pub topic: Topic,
    pub front: Front,
    pub title: String,
    pub body: String,
    /// The ids of the notes it links to, each of which must exist.
    pub links: Vec<String>,
}

impl Add {
    /// Writes it to the notes `s` and commits it; returns the new note's id.
    pub fn apply(self, s: &Store) -> Result<String> {
        s.mutate(&format!("add {}", self.topic), |root| {
            for l in &self.links {
                root.note(l)?;
            }
            let mut links = self.links;
            links.dedup();
            let mut front = self.front;
            if !links.is_empty() {
                front.set_list("links", &links);
            }
            let leaf = Leaf::new(
                new_id(&root.ids()),
                self.topic,
                front,
                &self.title,
                &self.body,
            );
            s.put_leaf(&leaf)?;
            Ok(leaf.id)
        })
    }
}

/// Moves a note, or a topic with everything below it, into another topic, then removes the
/// topics it leaves empty.
#[derive(Clone, Debug)]
pub struct Move {
    /// A note's id or a topic.
    pub from: String,
    pub to: Topic,
}

impl Move {
    /// Makes the move in the notes `s` and commits it.
    pub fn apply(self, s: &Store) -> Result<()> {
        let (from, dest) = (&self.from, &self.to);
        s.mutate(&format!("mv {from} {dest}"), |root| {
            if is_id(from) {
                let l = root.note(from)?;
                if l.topic == *dest {
                    bail!("{from} is in {dest} already.");
                }
                s.rename(&l.rel(), &dest.rel().join(l.file_name()))?;
                return s.prune(&l.topic);
            }
            let t = Topic::parse(from)?;
            if root.find(&t).is_none() {
                bail!("No topic {t}. Run: {ME}");
            }
            if dest.within(&t) {
                bail!("Cannot move {t} into itself.");
            }
            if s.path(&dest.rel()).exists() {
                bail!(
                    "{dest} exists. Move {t} to a new topic, like {dest}.{}",
                    t.name()
                );
            }
            s.rename(&t.rel(), &dest.rel())?;
            s.prune(&t.parent().expect("not the root"))
        })
    }
}

/// Adds a link from one note to another.
#[derive(Clone, Debug)]
pub struct Link {
    pub from: String,
    pub to: String,
}

impl Link {
    /// Writes it to the notes `s` and commits it; returns whether the link is new.
    pub fn apply(self, s: &Store) -> Result<bool> {
        let (from, to) = (&self.from, &self.to);
        s.mutate(&format!("link {from} {to}"), |root| {
            let mut l = root.note(from)?.clone();
            root.note(to)?;
            if from == to {
                bail!("A note cannot link to itself.");
            }
            let mut links = l.front.list("links");
            if links.iter().any(|k| k == to) {
                return Ok(false);
            }
            links.push(to.clone());
            l.front.set_list("links", &links);
            s.put_leaf(&l)?;
            Ok(true)
        })
    }
}

/// Writes a topic's summary, or removes it, unless the topic's input has changed since the
/// summary was made.
#[derive(Clone, Debug)]
pub struct PutSummary {
    pub topic: Topic,
    /// The input the summary was made from, as [`Node::input`] gave it.
    pub input: Option<String>,
    /// The scope and gist made from `input`; `None` removes the summary.
    pub made: Option<(String, String)>,
}

impl PutSummary {
    /// Writes it to the notes `s` and commits it; returns whether the topic's input was
    /// unchanged, so the summary was written or removed.
    pub fn apply(self, s: &Store) -> Result<bool> {
        let t = &self.topic;
        s.mutate(&format!("summary {t}"), |root| {
            let Some(n) = root.find(t) else {
                return Ok(false);
            };
            let now = n.input();
            if now != self.input {
                return Ok(false);
            }
            let rel = t.rel().join(SUMMARY);
            match (now, self.made) {
                (Some(i), Some((scope, gist))) => {
                    let sum = Summary {
                        hash: hash(&i)?,
                        scope,
                        gist,
                    };
                    s.write(&rel, &sum.render())?;
                }
                _ => s.remove(&rel)?,
            }
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_round_trip() {
        let s = Summary {
            hash: "ab12".into(),
            scope: "Syntax: how words combine.".into(),
            gist: "Merge is binary.\nMove is internal merge.".into(),
        };
        let text = s.render();
        assert_eq!(
            text,
            "---\nhash: ab12\n---\nSyntax: how words combine.\n\nMerge is binary.\nMove is internal merge.\n"
        );
        assert_eq!(Summary::parse(&text).unwrap(), s);
        assert!(Summary::parse("scope\n\ngist").is_err());
    }

    /// Another process makes the repository after this one finds it missing and before this one
    /// looks for files in the folder: that `.git` is not someone's files.
    #[test]
    fn a_repository_made_since_the_check_is_not_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let s = Store::of(&Homes::at(tmp.path()));
        repo::create(s.dir()).unwrap();
        s.create_missing().unwrap();
    }
}
