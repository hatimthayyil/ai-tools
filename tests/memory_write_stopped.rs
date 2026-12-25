//! What a write to the memory leaves when it is stopped: by a disk that is full, here a limit on
//! the size of the files `ai` writes, or by a kill.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use ai_tools::{
    file,
    memory::{Site, Store},
    repo,
    settings_file::Homes,
    tree::Coord,
};
use common::{code, ok, stderr, stdout, text};
use tempfile::TempDir;

mod common;

/// A memory that `ai init` made, in a home of its own, whose notes start no summariser.
struct Memory {
    _tmp: TempDir,
    root: PathBuf,
}

/// Before the folder goes, what `ai` started in the background ends.
impl Drop for Memory {
    fn drop(&mut self) {
        common::ended(&self.root);
    }
}

impl Memory {
    fn new() -> Memory {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let m = Memory { _tmp: tmp, root };
        fs::create_dir(m.root.join("home")).unwrap();
        ok(&m.ai(&["init"]).output().unwrap());
        m.settings("[memory]\nsummarise-in-background = false\n");
        common::committed(&m.repo());
        m
    }

    /// A memory holding `n` notes, [`words`] of 0 to `n`, all committed.
    fn holding(n: usize) -> Memory {
        let m = Memory::new();
        for i in 0..n {
            assert_eq!(m.note(&words(i)), format!("Saved as {i}.\n"));
        }
        common::committed(&m.repo());
        m
    }

    /// Writes the user's `ai.toml`.
    fn settings(&self, toml: &str) {
        let p = self.homes().machine.join("ai.toml");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, toml).unwrap();
    }

    fn homes(&self) -> Homes {
        Homes::at(&self.root.join("home"))
    }

    fn repo(&self) -> PathBuf {
        self.homes().repo
    }

    fn ai(&self, args: &[&str]) -> Command {
        let mut c = common::ai(&self.root);
        c.args(args);
        c
    }

    /// What `ai memory note` of `text` says, which must succeed and warn of nothing.
    fn note(&self, text: &str) -> String {
        let o = self.ai(&["memory", "note", text]).output().unwrap();
        assert_eq!(stderr(&o), "");
        ok(&o)
    }

    /// `ai memory import` of `lines`, a file of dated notes.
    fn import(&self, lines: &str) -> Command {
        let p = self.root.join("import.txt");
        fs::write(&p, lines).unwrap();
        self.ai(&["memory", "import", p.to_str().unwrap()])
    }

    /// A file of the memory's record.
    fn file(&self, name: &str) -> PathBuf {
        Site(self.homes()).root().join(name)
    }

    fn len(&self, name: &str) -> u64 {
        fs::metadata(self.file(name)).unwrap().len()
    }

    /// Every file of the record, with what it holds.
    fn record(&self) -> BTreeMap<PathBuf, String> {
        files(&Site(self.homes()).root())
    }

    /// The view, which must be readable, without its opening.
    fn view(&self) -> String {
        let o = self.ai(&["memory", "view", "--whole"]).output().unwrap();
        assert_eq!(stderr(&o), "");
        let head = include_str!("../src/memory/prompts/view.txt").replace("{memo}", "ai memory");
        ok(&o).strip_prefix(&head).unwrap().to_string()
    }

    /// The text of every note.
    fn notes(&self) -> Vec<String> {
        let s = Store::open(&Site(self.homes())).unwrap();
        let snap = s.snapshot().unwrap();
        let mut notes = Vec::new();
        snap.scan(snap.log_len().unwrap(), |_, m| {
            notes.push(m.text);
            Ok(())
        })
        .unwrap();
        notes
    }

    /// The text of every line of the summary tree that is written, by its place.
    fn tree(&self) -> BTreeMap<Coord, String> {
        let s = Store::open(&Site(self.homes())).unwrap();
        let snap = s.snapshot().unwrap();
        (0..8)
            .flat_map(|l| {
                let level = snap.level(l).unwrap().into_iter().enumerate();
                level.map(move |(i, n)| (Coord::new(l, i as u64), n))
            })
            .filter_map(|(c, n)| Some((c, n?.text)))
            .collect()
    }

    /// Whether the tree's file holds each line of the tree once.
    fn tree_written_once(&self) -> bool {
        let file = fs::read_to_string(self.file("trees/1.jsonl")).unwrap();
        file.lines().count() == self.tree().len()
    }

    fn git(&self, args: &[&str]) -> String {
        let mut c = common::isolated("git", &self.root);
        ok(&c.current_dir(self.repo()).args(args).output().unwrap())
    }

    /// The notes of the last commit, one line each.
    fn committed_notes(&self) -> String {
        self.git(&["show", "HEAD:memory/notes.jsonl"])
    }
}

/// Every file under `dir`, with what it holds.
fn files(dir: &Path) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        match p.is_dir() {
            true => found.extend(files(&p)),
            false => {
                let held = fs::read_to_string(&p).unwrap();
                found.insert(p, held);
            }
        }
    }
    found
}

/// The text of note `i`, as long for every `i` under 100.
fn words(i: usize) -> String {
    format!("note {i:02} in words")
}

/// A file of `n` notes to import, all of one day long after any test runs.
fn dated(n: usize) -> String {
    (0..n)
        .map(|i| format!("2099-01-01 {}\n", words(i)))
        .collect()
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never came");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_note_that_a_full_disk_cuts_short_is_an_error_and_leaves_the_memory_as_it_was() {
    let m = Memory::holding(2);
    let (view, saved) = (m.view(), m.notes());
    for fit in [0, 20] {
        let limit = m.len("notes.jsonl") + fit;
        let o = common::refused_writing_past(&mut m.ai(&["memory", "note", "lost"]), limit);
        assert_eq!((code(&o), stdout(&o).as_str()), (1, ""), "{}", text(&o));
        assert!(
            stderr(&o).contains("~/ai/memory/notes.jsonl: File too large."),
            "{}",
            stderr(&o)
        );
        assert_eq!(m.len("notes.jsonl"), limit, "what fitted is there");
        assert_eq!((m.view(), m.notes()), (view.clone(), saved.clone()));
    }
    assert_eq!(m.note("next"), "Saved as 2.\n");
    assert_eq!(m.notes(), [saved, vec!["next".into()]].concat());
    common::committed(&m.repo());
    assert_eq!(m.committed_notes().lines().count(), 3);
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_refused_import_leaves_the_memory_as_it_was() {
    let m = Memory::holding(2);
    let before = m.record();
    for (lines, why) in [
        (
            "2019-01-01 before the notes held\n",
            "the log is in time order",
        ),
        (
            "2099-01-01 good\n2098-01-01 back\n",
            "line 2: date 2098-01-01 precedes",
        ),
        (
            "2099-01-01 good\n2099-02-30 no such day\n",
            "line 2: 2099-02-30 is not a real date",
        ),
        (
            "2099-01-01 good\nno date\n",
            "line 2: expected 'YYYY-MM-DD <text>'",
        ),
        ("2099-01-01 good\n2099-01-01 \n", "line 2: no text"),
        ("\n", "has no notes"),
    ] {
        let o = m.import(lines).output().unwrap();
        assert_eq!((code(&o), stdout(&o).as_str()), (1, ""), "{}", text(&o));
        assert!(stderr(&o).contains(why), "{}", stderr(&o));
        assert_eq!(m.record(), before, "after {lines:?}");
    }
    common::ended(&m.root);
    assert_eq!(m.git(&["status", "--porcelain"]), "");
}

/// Of note 5's two lines in the tree, its own and its pair's with note 4, a full disk keeps
/// neither, or the first.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_note_saved_without_its_place_in_the_tree_says_so_and_the_next_note_fills_the_gap() {
    let whole = Memory::holding(7);
    for fit in [0, 150] {
        let m = Memory::holding(5);
        let limit = m.len("trees/1.jsonl") + fit;
        assert!(limit > m.len("notes.jsonl") + 200, "the note itself fits");
        let o = common::refused_writing_past(&mut m.ai(&["memory", "note", &words(5)]), limit);
        assert_eq!(
            (code(&o), stdout(&o).as_str()),
            (0, "Saved as 5.\n"),
            "{}",
            text(&o)
        );
        let warned = "What was noted is saved, but its place in the summary tree is not: \
                      ~/ai/memory/trees/1.jsonl: File too large. The next note writes it.\n";
        assert!(stderr(&o).starts_with(warned), "{}", stderr(&o));
        assert!(!m.tree().contains_key(&Coord::new(1, 2)));
        assert_eq!(m.tree().contains_key(&Coord::leaf(5)), fit > 0);
        assert_eq!(m.notes().last(), Some(&words(5)));
        // The commit it asked for ran under the same limit.
        common::ended(&m.root);

        assert_eq!(m.note(&words(6)), "Saved as 6.\n");
        assert_eq!(m.tree(), whole.tree());
        assert!(m.tree_written_once());
        assert_eq!(m.view(), whole.view());
        common::committed(&m.repo());
        assert_eq!(m.git(&["status", "--porcelain"]), "");
    }
}

/// The gaps are note 1 with the two lines over it, and note 5 alone, whose pair's line is there.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn the_next_note_fills_every_gap_in_the_tree_and_writes_nothing_twice() {
    let m = Memory::holding(7);
    let tree = m.file("trees/1.jsonl");
    let gaps = [(0, 1), (1, 0), (2, 0), (0, 5)].map(|(l, i)| format!(r#""l":{l},"i":{i},"#));
    let kept: String = fs::read_to_string(&tree)
        .unwrap()
        .split_inclusive('\n')
        .filter(|line| !gaps.iter().any(|gap| line.contains(gap)))
        .collect();
    fs::write(&tree, kept).unwrap();
    assert_eq!(m.tree().len(), 11 - gaps.len());

    assert_eq!(m.note(&words(7)), "Saved as 7.\n");
    assert_eq!(m.tree(), Memory::holding(8).tree());
    assert!(m.tree_written_once());
}

/// Without the note's own text in the tree, a build would have the model write a line for it.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_build_fills_the_gap_a_stopped_note_left_with_the_notes_own_text_and_no_model() {
    let m = Memory::holding(5);
    let limit = m.len("trees/1.jsonl");
    common::refused_writing_past(&mut m.ai(&["memory", "note", &words(5)]), limit);
    common::ended(&m.root);
    assert!(!m.tree().contains_key(&Coord::leaf(5)));

    // The `claude` on this test's PATH fails.
    let o = m.ai(&["memory", "build"]).output().unwrap();
    assert_eq!(ok(&o), "Nothing to build.\n");
    assert_eq!(m.tree(), Memory::holding(6).tree());
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_note_is_saved_though_its_summariser_cannot_start() {
    let m = Memory::new();
    m.settings("");
    fs::create_dir(m.homes().machine.join("memory/summarise.log")).unwrap();
    let long = "word ".repeat(60);
    assert_eq!(m.note(&long), "Saved as 0.\n");
    // The two are too long to join without a summariser.
    let o = m.ai(&["memory", "note", &long]).output().unwrap();
    assert_eq!(
        (code(&o), stdout(&o).as_str()),
        (0, "Saved as 1.\n"),
        "{}",
        text(&o)
    );
    assert_eq!(
        stderr(&o),
        "No summariser started, so summaries stay out of date until this is fixed: \
         ~/.ai/memory/summarise.log: Is a directory.\n"
    );
    assert_eq!(m.notes().len(), 2);
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn an_import_that_a_full_disk_stops_adds_nothing_and_can_be_run_again() {
    let m = Memory::holding(1);
    let before = m.record();
    let limit = m.len("notes.jsonl") * 10;
    let o = common::refused_writing_past(&mut m.import(&dated(20)), limit);
    assert_eq!((code(&o), stdout(&o).as_str()), (1, ""), "{}", text(&o));
    assert!(stderr(&o).contains("File too large."), "{}", stderr(&o));
    imported_again(&m, &before);
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn an_import_killed_while_it_writes_the_notes_adds_nothing_and_can_be_run_again() {
    let m = Memory::holding(1);
    let before = m.record();
    let limit = m.len("notes.jsonl") * 10;
    let o = common::killed_writing_past(&mut m.import(&dated(20)), limit);
    assert_eq!(text(&o), "");
    // The kill came while it wrote the new notes file: that file is left, cut short.
    let left: Vec<u64> = fs::read_dir(m.repo().join(".git"))
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_name().to_str().unwrap().starts_with(".tmp"))
        .map(|e| e.metadata().unwrap().len())
        .collect();
    assert_eq!(left, [limit]);
    imported_again(&m, &before);
}

/// `m`, whose import of 20 notes was stopped, holds what it did `before`, and the same import
/// then adds all 20.
fn imported_again(m: &Memory, before: &BTreeMap<PathBuf, String>) {
    assert_eq!(m.record(), *before);
    assert_eq!(
        ok(&m.import(&dated(20)).output().unwrap()),
        "Imported 20 notes, 1 to 20.\n"
    );
    let added: Vec<String> = (0..20).map(words).collect();
    assert_eq!(m.notes(), [vec![words(0)], added].concat());
    common::committed(&m.repo());
    assert_eq!(m.committed_notes().lines().count(), 21);
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_note_killed_before_its_place_in_the_tree_is_whole_and_the_next_note_commits_it() {
    let m = Memory::holding(5);
    let limit = m.len("trees/1.jsonl");
    assert!(limit > m.len("notes.jsonl") + 200, "the note itself fits");
    let o = common::killed_writing_past(&mut m.ai(&["memory", "note", &words(5)]), limit);
    assert_eq!(text(&o), "");
    assert_eq!(m.notes().last(), Some(&words(5)));
    let found = m.ai(&["memory", "grep", &words(5)]).output().unwrap();
    assert!(ok(&found).contains(&format!("5|{}", words(5))));
    m.view();
    assert_eq!(m.committed_notes().lines().count(), 5);

    assert_eq!(m.note(&words(6)), "Saved as 6.\n");
    common::committed(&m.repo());
    assert_eq!(m.committed_notes().lines().count(), 7);
    assert_eq!(m.git(&["status", "--porcelain"]), "");
    let whole = Memory::holding(7);
    assert_eq!(m.view(), whole.view());
}

/// A file where the queue's folder would be keeps the commit from being asked for, which leaves
/// what a kill just before that does.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_note_whose_commit_was_never_asked_for_is_committed_with_the_next() {
    let m = Memory::holding(1);
    let queue = m.repo().join(".git/ai-queue");
    common::ended(&m.root);
    fs::remove_dir(&queue).unwrap();
    fs::write(&queue, "").unwrap();
    let o = m.ai(&["memory", "note", &words(1)]).output().unwrap();
    assert_eq!(ok(&o), "Saved as 1.\n");
    assert!(
        stderr(&o).starts_with("Cannot commit ~/ai/memory: "),
        "{}",
        stderr(&o)
    );
    fs::remove_file(&queue).unwrap();
    assert_eq!(m.committed_notes().lines().count(), 1);
    assert_eq!(m.notes(), [words(0), words(1)]);

    assert_eq!(m.note(&words(2)), "Saved as 2.\n");
    common::committed(&m.repo());
    assert_eq!(m.committed_notes().lines().count(), 3);
    assert_eq!(m.git(&["status", "--porcelain"]), "");
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "finds ai's background runs in /proc"
)]
fn a_note_whose_commit_was_killed_before_git_ran_is_committed_with_the_next() {
    let m = Memory::holding(1);
    common::ended(&m.root);
    // While another holds the committer's lock, the note starts no committer.
    let committer = file::lock(&m.repo().join(".git/ai-committer.lock")).unwrap();
    assert_eq!(m.note(&words(1)), "Saved as 1.\n");
    // The committer gets no further than the lock held here.
    let held = repo::lock(&m.repo()).unwrap();
    drop(committer);
    let mut commit = m.ai(&["commit"]).stdout(Stdio::null()).spawn().unwrap();
    until("the committer", || repo::committing(&m.repo()).unwrap());
    commit.kill().unwrap();
    commit.wait().unwrap();
    drop(held);
    assert_eq!(m.committed_notes().lines().count(), 1);
    assert_eq!(m.notes(), [words(0), words(1)]);

    assert_eq!(m.note(&words(2)), "Saved as 2.\n");
    common::committed(&m.repo());
    assert_eq!(m.committed_notes().lines().count(), 3);
    assert_eq!(m.git(&["status", "--porcelain"]), "");
}
