//! What a write to the memory leaves when it is stopped: by a disk that is full, here a limit on
//! the size of the files `ai` writes, or by a kill.

use std::{fs, path::PathBuf, process::Command};

use ai_tools::{
    memory::{Site, Store},
    settings_file::Homes,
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

    /// A file of the memory's record.
    fn file(&self, name: &str) -> PathBuf {
        Site(self.homes()).root().join(name)
    }

    fn len(&self, name: &str) -> u64 {
        fs::metadata(self.file(name)).unwrap().len()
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

    fn git(&self, args: &[&str]) -> String {
        let mut c = common::isolated("git", &self.root);
        ok(&c.current_dir(self.repo()).args(args).output().unwrap())
    }

    /// The notes of the last commit, one line each.
    fn committed_notes(&self) -> String {
        self.git(&["show", "HEAD:memory/notes.jsonl"])
    }
}

/// The text of note `i`, as long for every `i` under 100.
fn words(i: usize) -> String {
    format!("note {i:02} in words")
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
