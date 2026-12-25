//! `ai app`: what it reads of the store, and what it leaves alone.

use std::{
    fs,
    path::{Path, PathBuf},
};

use ai_tools::{
    app::{self, Index},
    project::Project,
    settings_file::Homes,
    thread::Store,
};
use tempfile::TempDir;

use common::{attach, create};

mod common;

/// The name of a project's folder that means something to HTML.
const MARKUP: &str = "<b title=\"x\">&amp;'";
/// The name of a project's folder in Arabic.
const ARABIC: &str = "مشروع";

/// A user's home with projects in it, each with a checkout beside the home. Its threads are read
/// from the transcripts of `tests/fixtures/claude`.
struct Sandbox(TempDir);

impl Sandbox {
    fn new() -> Sandbox {
        Sandbox(TempDir::new().unwrap())
    }

    /// Four projects: `quiet`, whose one thread is empty; `kiln`, with the newest thread but one,
    /// an older one and an empty one; [`MARKUP`], with the oldest; and [`ARABIC`], with the newest.
    fn full() -> Sandbox {
        let s = Sandbox::new();
        s.project("quiet", &[("main", None)]);
        s.project(
            "kiln",
            &[
                ("aside", None),
                ("glaze", Some(("plain", "08"))),
                ("main", Some(("rewind", "15"))),
                ("main.pair", Some(("tools", "12"))),
            ],
        );
        s.project("markup", &[("main", Some(("plain", "07")))]);
        s.project("arabic", &[("main", Some(("plain", "16")))]);
        // As ai's own commands would not name them, but a rename by hand can.
        s.rename("markup", MARKUP);
        s.rename("arabic", ARABIC);
        s
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn homes(&self) -> Homes {
        Homes::at(&self.root().join("home"))
    }

    /// The folder of `~/ai/projects` named `name`.
    fn folder(&self, name: &str) -> PathBuf {
        self.homes().repo.join("projects").join(name)
    }

    fn rename(&self, old: &str, new: &str) {
        fs::rename(self.folder(old), self.folder(new)).unwrap();
    }

    /// Makes project `name` with `threads`, each empty or holding a session read from the fixture
    /// given, as if it had run in the hour given.
    fn project(&self, name: &str, threads: &[(&str, Option<(&str, &str)>)]) {
        let checkout = self.root().join(name);
        fs::create_dir(&checkout).unwrap();
        Project::init_in(&checkout, &self.homes()).unwrap();
        let store = self.store(name);
        for (thread, session) in threads {
            create(thread).apply(&store).unwrap();
            if let Some((fixture, hour)) = session {
                let from = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("tests/fixtures/claude/{fixture}.jsonl"));
                let text = fs::read_to_string(from).unwrap();
                let at = text.find("\"2026-10-14T").unwrap();
                let text = text.replace(&text[at..at + 14], &format!("\"2026-10-14T{hour}"));
                let session = format!("s-{name}-{thread}");
                let transcript = self.root().join(format!("{session}.jsonl"));
                fs::write(&transcript, text).unwrap();
                attach(thread, "claude", &session, Some(&transcript))
                    .apply(&store)
                    .unwrap();
            }
        }
    }

    /// The threads of the project whose checkout is `checkout`, as `ai thread list` opens them.
    fn store(&self, checkout: &str) -> Store {
        Store::open_in(&self.homes(), &self.root().join(checkout)).unwrap()
    }

    fn index(&self) -> Index {
        Index::read(&self.homes()).unwrap()
    }

    fn refusal(&self) -> String {
        ai_tools::error::line(&Index::read(&self.homes()).unwrap_err())
    }
}

fn folders(index: &Index) -> Vec<&str> {
    index.projects.iter().map(|p| p.folder.as_str()).collect()
}

fn project<'i>(index: &'i Index, folder: &str) -> &'i app::Project {
    let mut all = index.projects.iter();
    all.find(|p| p.folder == folder).expect("the project is in")
}

#[test]
fn the_index_holds_what_the_library_lists_of_every_project() {
    let s = Sandbox::full();
    let index = s.index();
    assert_eq!(folders(&index), [ARABIC, "kiln", MARKUP, "quiet"]);
    for (checkout, folder) in [
        ("quiet", "quiet"),
        ("kiln", "kiln"),
        ("markup", MARKUP),
        ("arabic", ARABIC),
    ] {
        let p = project(&index, folder);
        let id = Project::require(&s.homes(), &s.root().join(checkout))
            .unwrap()
            .id;
        assert_eq!((p.id.as_ref(), &p.error), (Some(&id), &None));
        let listed: Vec<app::Thread> = s
            .store(checkout)
            .list()
            .unwrap()
            .into_iter()
            .map(|t| app::Thread {
                name: t.name,
                turns: Some(t.turns),
                last_active: t.newest.map(|h| h.ts),
                error: None,
            })
            .collect();
        assert_eq!(p.threads, listed);
    }
    let kiln: Vec<(&str, Option<usize>)> = project(&index, "kiln")
        .threads
        .iter()
        .map(|t| (t.name.as_str(), t.turns))
        .collect();
    let want = [
        // Of its three turns, one is on a branch the user rewound.
        ("main", Some(2)),
        ("main.pair", Some(1)),
        ("glaze", Some(2)),
        ("aside", Some(0)),
    ];
    assert_eq!(kiln, want);
    assert_eq!((index.threads(), index.errors()), (7, 0));
}

#[test]
fn a_thread_that_cannot_be_read_is_listed_with_its_error_among_the_others() {
    let s = Sandbox::full();
    let whole = s.index();
    let threads = s.folder("kiln/threads");
    fs::write(threads.join("glaze/items.jsonl"), "{\"seq\": \"<i>\"}\n").unwrap();
    fs::write(threads.join("main/sources.jsonl"), "{}\n").unwrap();
    let index = s.index();

    let kiln = project(&index, "kiln");
    let names: Vec<&str> = kiln.threads.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["main", "main.pair", "aside", "glaze"]);
    let glaze = &kiln.threads[3];
    assert_eq!((glaze.turns, glaze.last_active), (None, None));
    let e = glaze.error.as_deref().unwrap();
    assert!(e.starts_with("Thread glaze: item 0 is corrupt"), "{e}");

    // What it read of its sessions' files is lost to it, and the rest of it is not.
    let main = &kiln.threads[0];
    let was = &project(&whole, "kiln").threads[0];
    assert_eq!((main.turns, main.last_active), (was.turns, was.last_active));
    assert!(main.error.is_some());

    assert_eq!(kiln.threads[1], project(&whole, "kiln").threads[1]);
    for other in [ARABIC, MARKUP, "quiet"] {
        assert_eq!(project(&index, other), project(&whole, other));
    }
    assert_eq!((index.threads(), index.errors()), (7, 2));
}

#[test]
fn a_project_that_cannot_be_read_is_listed_with_its_error_among_the_others() {
    let s = Sandbox::full();
    let whole = s.index();
    fs::write(s.folder("kiln").join("format"), "8\n").unwrap();
    fs::remove_file(s.folder("quiet").join("id")).unwrap();
    // Neither is a project's: one holds nothing of a project, and the other is no folder.
    fs::create_dir(s.folder("empty")).unwrap();
    fs::write(s.folder("notes.txt"), "").unwrap();
    let index = s.index();

    assert_eq!(folders(&index), [ARABIC, MARKUP, "kiln", "quiet"]);
    let kiln = project(&index, "kiln");
    assert_eq!(kiln.id, project(&whole, "kiln").id);
    assert_eq!(kiln.threads, []);
    assert_eq!(
        kiln.error.as_deref(),
        Some("This thread store is format 8; this ai reads up to 7. Upgrade ai.")
    );
    let quiet = project(&index, "quiet");
    assert_eq!((&quiet.id, quiet.threads.len()), (&None, 0));
    let e = quiet.error.as_deref().unwrap();
    assert!(e.contains("holds threads, but no id"), "{e}");
    for other in [ARABIC, MARKUP] {
        assert_eq!(project(&index, other), project(&whole, other));
    }
}

#[test]
fn two_folders_with_one_id_are_listed_and_each_names_the_other() {
    let s = Sandbox::full();
    fs::copy(s.folder("kiln/id"), s.folder("quiet/id")).unwrap();
    let index = s.index();
    for (one, other) in [("kiln", "quiet"), ("quiet", "kiln")] {
        let p = project(&index, one);
        assert!(!p.threads.is_empty());
        let e = p.error.as_deref().unwrap();
        assert!(
            e.starts_with(&format!("Its id is also the id of {other}.")),
            "{e}"
        );
    }
    assert_eq!(index.errors(), 2);
}

#[test]
fn an_index_with_nothing_to_show_is_an_error() {
    let s = Sandbox::new();
    let e = s.refusal();
    assert!(e.contains("so there are no threads to show"), "{e}");

    s.project("kiln", &[("main", None)]);
    s.project("quiet", &[("main", None)]);
    for p in ["kiln", "quiet"] {
        fs::write(s.folder(p).join("format"), "8\n").unwrap();
    }
    let e = s.refusal();
    assert!(e.starts_with("None of the projects in "), "{e}");
    let first = "The first is kiln: This thread store is format 8; this ai reads up to 7. \
                 Upgrade ai.";
    assert!(e.ends_with(first), "{e}");
}
