use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use ai_tools::{
    backup::host,
    file::{human, pretty, sha256},
    harness::Harness,
    project::Project,
    settings_file::Homes,
    summariser::Who,
    thread::{
        Item, Key, Kind, Line, LineKind, Rollup, Snapshot, Store, Tree, read,
        write::{Commit, PutLines, Synced, When},
    },
};
use jiff::Timestamp;
use tempfile::TempDir;

use common::{attach, create, detach, sync};

mod common;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude")
        .join(name)
}

/// The lines of a fixture, each with its newline.
fn lines(name: &str) -> Vec<String> {
    fs::read_to_string(fixture(name))
        .unwrap()
        .split_inclusive('\n')
        .map(String::from)
        .collect()
}

/// `lines` with every entry id prefixed by `p`: fixtures share ids, Claude Code sessions never do.
fn relabel(lines: &[String], p: &str) -> Vec<String> {
    lines
        .iter()
        .map(|l| {
            let mut v: serde_json::Value = serde_json::from_str(l).unwrap();
            for k in ["uuid", "parentUuid", "logicalParentUuid"] {
                if let Some(id) = v[k].as_str() {
                    v[k] = format!("{p}{id}").into();
                }
            }
            format!("{v}\n")
        })
        .collect()
}

fn git(dir: &Path, args: &[&str]) -> String {
    git_in(dir, args, "")
}

/// `git args` in `dir` with `input` on stdin; its stdout.
fn git_in(dir: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A git repository in a temporary directory whose committed `ai.toml` makes it a project, with
/// thread dev, and transcripts beside it.
struct Repo {
    dir: TempDir,
}

impl Repo {
    fn new() -> Repo {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        gix::init(&repo).unwrap();
        Project::init_in(&repo, &homes_of(&repo)).unwrap();
        git(&repo, &["add", "ai.toml"]);
        git(&repo, &["commit", "-q", "-m", "root"]);
        let r = Repo { dir };
        create("dev").apply(&r.store()).unwrap();
        r
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn store(&self) -> Store {
        Store::find_in(&self.homes(), &self.path())
            .unwrap()
            .unwrap()
    }

    /// Writes the transcript of `session`.
    fn transcript(&self, session: &str, lines: &[String]) -> PathBuf {
        let p = self.dir.path().join(format!("{session}.jsonl"));
        fs::write(&p, lines.concat()).unwrap();
        p
    }

    /// The files of thread `name`, by path within it, its repository and locks left out; `None`
    /// before it exists.
    fn state(&self, name: &str) -> Option<BTreeMap<PathBuf, Vec<u8>>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.ends_with(".git") || p.extension().is_some_and(|x| x == "lock") {
                    continue;
                }
                match p.is_dir() {
                    true => walk(root, &p, out),
                    false => {
                        out.insert(p.strip_prefix(root).unwrap().into(), fs::read(&p).unwrap());
                    }
                }
            }
        }
        let dir = self.store_dir().join("threads").join(name);
        dir.is_dir().then(|| {
            let mut out = BTreeMap::new();
            walk(&dir, &dir, &mut out);
            out
        })
    }

    /// The thread store of the project, in its folder of the user's repository.
    fn store_dir(&self) -> PathBuf {
        self.homes().repo.join("projects/repo")
    }

    /// The user's homes, beside the project.
    fn homes(&self) -> Homes {
        homes_of(&self.path())
    }

    /// This machine's files for the project's threads: their locks and logs.
    fn local_dir(&self) -> PathBuf {
        let id = Project::find(&self.homes(), &self.path())
            .unwrap()
            .unwrap()
            .id;
        self.homes().machine.join("projects").join(id)
    }
}

/// The user's homes for the project at `repo`: beside it, never the real ones.
fn homes_of(repo: &Path) -> Homes {
    Homes::at(&repo.parent().unwrap().join("home"))
}

fn entries(items: &[Item]) -> Vec<String> {
    items.iter().map(|i| i.id.entry.clone()).collect()
}

/// Each item as `entry<-parent entry`.
fn links(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|i| {
            let p = i.parent.as_ref().map_or("", |p| p.entry.as_str());
            format!("{}<-{p}", i.id.entry)
        })
        .collect()
}

/// Session `session` of `harness` synced in the project at `dir`, its threads in `homes`;
/// [`Synced::NotAttached`] outside a project.
fn synced(
    homes: &Homes,
    dir: &Path,
    harness: &str,
    session: &str,
    transcript: Option<&Path>,
) -> anyhow::Result<Synced> {
    match Store::find_in(homes, dir)? {
        Some(store) => sync(harness, session, transcript).apply(&store),
        None => Ok(Synced::NotAttached),
    }
}

fn added(s: Synced) -> std::ops::Range<u64> {
    match s {
        Synced::Attached { added, .. } => added.items,
        Synced::NotAttached => panic!("not attached"),
    }
}

/// The file `p` as text.
fn text(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

/// The newest version of `file` that thread `thread` read: the length and SHA-256 its records
/// tell of.
fn source(r: &Repo, thread: &str, file: &Path) -> Option<(u64, String)> {
    let real = real(file);
    let snap = r.store().thread(thread).unwrap().snapshot().unwrap();
    snap.versions()
        .unwrap()
        .into_iter()
        .rfind(|v| v.read.path == real)
        .map(|v| (v.read.len, v.read.sha256))
}

/// `p` where it really sits: its folder's links resolved.
fn real(p: &Path) -> PathBuf {
    fs::canonicalize(p.parent().unwrap())
        .unwrap()
        .join(p.file_name().unwrap())
}

fn assert_source(r: &Repo, thread: &str, file: &Path, expected: &[u8]) {
    assert_eq!(
        source(r, thread, file),
        Some((expected.len() as u64, sha256(expected))),
        "the record of {}",
        file.display()
    );
}

#[test]
fn attach_ingests_a_session_and_sync_adds_only_new_entries() {
    let r = Repo::new();
    let all = lines("tools.jsonl");
    let path = r.transcript("s-1", &all[..8]);
    let store = r.store();
    let a = attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let first = a.added.items.clone();
    assert!(!first.is_empty() && first.start == 0);

    r.transcript("s-1", &all);
    let more = added(synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap());
    assert_eq!(more.start, first.end);
    let head = r.state("dev");
    let none = added(synced(&r.homes(), &r.path(), "claude", "s-1", Some(&path)).unwrap());
    assert!(none.is_empty());
    assert_eq!(r.state("dev"), head, "no commit when nothing is new");

    let want = Harness::Claude.adapter().items("s-1", &path).unwrap();
    let thread = store.thread("dev").unwrap();
    let s = thread.snapshot().unwrap();
    assert_eq!(s.len().unwrap(), more.end);
    assert_eq!(
        s.items().unwrap(),
        want,
        "items, sources, kinds and raw lines kept"
    );
    assert_eq!(s.item(3).unwrap(), want[3]);
    assert_eq!(s.tip("claude", "s-1").unwrap(), Some(more.end - 1));
    let tree = s.tree().unwrap();
    let parsed = Tree::new(want);
    assert_eq!(tree.tips(), parsed.tips());
    assert_eq!(tree.branch(tree.tips()[0]), parsed.branch(parsed.tips()[0]));

    let b = s.binding("claude", "s-1").unwrap().unwrap();
    assert_eq!((b.graft, b.transcript.as_deref()), (None, Some(&*path)));
    assert!(b.is_attached());
    assert_eq!(
        fs::read_to_string(r.store_dir().join("format")).unwrap(),
        "7\n"
    );
    let events = text(&r.store_dir().join("threads/dev/attachments.jsonl"));
    assert_eq!(events.lines().count(), 1, "one attachment: {events}");
    let rows = text(&r.store_dir().join("threads/dev/items.jsonl"));
    assert_eq!(rows.lines().count() as u64, more.end);
}

#[test]
fn an_unattached_session_is_not_attached() {
    let r = Repo::new();
    let outside = TempDir::new().unwrap();
    let s = synced(&r.homes(), outside.path(), "claude", "s-1", None).unwrap();
    assert_eq!(s, Synced::NotAttached, "outside a repository");
    assert_eq!(
        synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap(),
        Synced::NotAttached
    );
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    let store = r.store();
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    assert_eq!(
        synced(&r.homes(), &r.path(), "claude", "s-2", None).unwrap(),
        Synced::NotAttached
    );
    assert_eq!(detach("claude", "s-1").apply(&store).unwrap(), ["dev"]);
    assert_eq!(detach("claude", "s-1").apply(&store).unwrap(), [""; 0]);
    let head = r.state("dev");
    assert_eq!(
        synced(&r.homes(), &r.path(), "claude", "s-1", Some(&path)).unwrap(),
        Synced::NotAttached
    );
    assert_eq!(r.state("dev"), head);
    assert!(synced(&r.homes(), &r.path(), "claude", "../s-1", None).is_err());
}

#[test]
fn a_session_without_a_transcript_yet_is_bound_and_synced_later() {
    let r = Repo::new();
    let path = r.dir.path().join("s-1.jsonl");
    let a = attach("dev", "claude", "s-1", Some(&path))
        .apply(&r.store())
        .unwrap();
    assert!(a.added.is_empty());
    r.transcript("s-1", &lines("plain.jsonl"));
    assert_eq!(
        added(synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap()),
        0..4
    );
}

#[test]
fn a_second_session_grafts_onto_the_newest_item() {
    let r = Repo::new();
    let store = r.store();
    let p1 = r.transcript("s-1", &lines("plain.jsonl"));
    let p2 = r.transcript("s-2", &relabel(&lines("rewind.jsonl"), "b-"));
    attach("dev", "claude", "s-1", Some(&p1))
        .apply(&store)
        .unwrap();
    let a = attach("dev", "claude", "s-2", Some(&p2))
        .apply(&store)
        .unwrap();
    assert_eq!(a.added.items, 4..14);
    let t = store.thread("dev").unwrap();
    let s = t.snapshot().unwrap();
    let items = s.items().unwrap();
    assert_eq!(
        links(&items)[4],
        "b-u1<-a3",
        "the root hangs on s-1's newest item"
    );
    assert_eq!(items[4].id.session, "s-2");
    assert_eq!(items[3].id.session, "s-1");
    assert_eq!(s.binding("claude", "s-2").unwrap().unwrap().graft, Some(3));
    assert_eq!(s.tips().unwrap(), [9, 13]);
    assert_eq!(s.tip("claude", "s-1").unwrap(), Some(3));
    assert_eq!(s.tip("claude", "s-2").unwrap(), Some(13));
    let tree = s.tree().unwrap();
    assert_eq!(
        entries(&tree.path(13).into_iter().cloned().collect::<Vec<_>>()),
        [
            "u1", "a2", "u2", "a3", "b-u1", "b-a1", "b-u3", "b-a4", "b-r2", "b-a5"
        ]
    );
    let list = store.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "dev");
    assert_eq!(list[0].tips, [9, 13]);
    let newest = list[0].newest.as_ref().unwrap();
    assert_eq!(
        (newest.seq, newest.harness.as_str(), newest.session.as_str()),
        (13, "claude", "s-2")
    );
    assert_eq!(newest.ts, items[13].ts);
}

#[test]
fn a_fork_adds_only_its_new_entries() {
    let r = Repo::new();
    let store = r.store();
    let all = lines("rewind.jsonl");
    let p1 = r.transcript("s-1", &all[..6]);
    attach("dev", "claude", "s-1", Some(&p1))
        .apply(&store)
        .unwrap();
    let n = store
        .thread("dev")
        .unwrap()
        .snapshot()
        .unwrap()
        .len()
        .unwrap();
    let forked: Vec<String> = all
        .iter()
        .map(|l| l.replace("3c4d5e6f", "99999999"))
        .collect();
    let p2 = r.transcript("s-2", &forked);
    let a = attach("dev", "claude", "s-2", Some(&p2))
        .apply(&store)
        .unwrap();
    let t = store.thread("dev").unwrap();
    let s = t.snapshot().unwrap();
    let items = s.items().unwrap();
    let parsed = Harness::Claude.adapter().items("s-2", &p2).unwrap();
    assert_eq!(a.added.items, n..parsed.len() as u64);
    assert_eq!(
        entries(&items),
        entries(&parsed),
        "copied entries are not added again"
    );
    assert!(items[..n as usize].iter().all(|i| i.id.session == "s-1"));
    assert!(items[n as usize..].iter().all(|i| i.id.session == "s-2"));
    assert_eq!(
        links(&items),
        links(&parsed),
        "new entries hang on the copies"
    );
}

/// The files of `fixtures/claude/moved`, laid out in `r` as Claude Code does it: session s-1,
/// moved to the background as `s-2`, with a subagent of s-1's that ran on in s-2, whose folder
/// links to its files. The subagent's transcript holds its first `written` lines.
fn moved(r: &Repo, written: usize) -> (PathBuf, PathBuf) {
    let before = r.transcript("s-1", &lines("moved/before.jsonl"));
    let after = r.transcript("s-2", &lines("moved/after.jsonl"));
    let agents = |p: &Path| p.with_extension("").join("subagents");
    for p in [&before, &after] {
        fs::create_dir_all(agents(p)).unwrap();
    }
    let agent = lines("moved/agent.jsonl")[..written].concat();
    let meta = text(&fixture("moved/agent.meta.json"));
    for (name, held) in [
        ("agent-e5f6a7b8c9d0e1f2a.jsonl", agent),
        ("agent-e5f6a7b8c9d0e1f2a.meta.json", meta),
    ] {
        let file = agents(&before).join(name);
        fs::write(&file, held).unwrap();
        let link = agents(&after).join(name);
        if !link.is_symlink() {
            std::os::unix::fs::symlink(&file, &link).unwrap();
        }
    }
    (before, after)
}

#[test]
fn a_session_moved_to_the_background_goes_on_after_the_first_one_each_entry_once() {
    for first_is_synced in [true, false] {
        let r = Repo::new();
        let store = r.store();
        let (before, after) = moved(&r, 4);
        if first_is_synced {
            attach("dev", "claude", "s-1", Some(&before))
                .apply(&store)
                .unwrap();
        }
        attach("dev", "claude", "s-2", Some(&after))
            .apply(&store)
            .unwrap();
        // The subagent writes on, through the link, into the first session's folder.
        moved(&r, 5);
        sync("claude", "s-2", None).apply(&store).unwrap();
        let s = store.thread("dev").unwrap().snapshot().unwrap();
        assert_eq!(
            links(&s.items().unwrap()),
            ["u1<-", "a1<-u1", "r1<-a1", "a2<-r1", "u2<-a2", "a3<-u2"],
            "the copies are the entries they were copied from"
        );
        let agents = s.agents().unwrap();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].description, "Find the callers");
        assert_eq!(
            s.item(agents[0].call.unwrap()).unwrap().id.entry,
            "a1",
            "the subagent hangs on the call that started it"
        );
        let items = s.agent_items("claude", &agents[0].agent).unwrap();
        assert_eq!(
            links(&items),
            ["s1<-", "sa1<-s1", "sr1<-sa1", "sm1<-sr1", "sa2<-sr1"]
        );
        assert!(items.iter().all(|i| i.id.session == "s-1"));
        let state = r.state("dev");
        let again = sync("claude", "s-2", None).apply(&store).unwrap();
        assert!(matches!(again, Synced::Attached { added, .. } if added.is_empty()));
        assert_eq!(r.state("dev"), state, "a sync adds nothing");
    }
}

#[test]
fn a_subagents_file_a_folder_links_to_is_recorded_for_the_session_that_holds_it_alone() {
    let r = Repo::new();
    let store = r.store();
    let (before, after) = moved(&r, 4);
    for (session, path) in [("s-1", &before), ("s-2", &after)] {
        attach("dev", "claude", session, Some(path))
            .apply(&store)
            .unwrap();
    }
    moved(&r, 5);
    for session in ["s-2", "s-1", "s-2"] {
        assert!(unheld(sync("claude", session, None).apply(&store).unwrap()).is_empty());
    }
    let name = "subagents/agent-e5f6a7b8c9d0e1f2a.jsonl";
    let held = before.with_extension("").join(name);
    assert_source(&r, "dev", &held, &fs::read(&held).unwrap());
    let link = after.with_extension("").join(name);
    assert_eq!(source(&r, "dev", &link), None);
}

#[test]
fn a_link_to_a_subagents_file_that_is_gone_is_passed_over() {
    let r = Repo::new();
    let (before, after) = moved(&r, 5);
    fs::remove_dir_all(before.with_extension("")).unwrap();
    let add = attach("dev", "claude", "s-2", Some(&after));
    let added = add.clone().apply(&r.store()).unwrap().added;
    assert_eq!((added.items, added.agent_items), (0..6, 0));

    // As when the folder that holds every session was moved.
    let link = after.with_extension("").join("subagents/agent-b.jsonl");
    let old = "/gone/projects/-repo/s-1/subagents/agent-b.jsonl";
    std::os::unix::fs::symlink(old, &link).unwrap();
    assert!(add.clone().apply(&r.store()).unwrap().added.is_empty());
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("/gone/notes.jsonl", &link).unwrap();
    assert!(add.apply(&r.store()).is_err(), "a path of another kind");
}

#[test]
fn a_link_to_anything_but_another_sessions_subagents_file_is_refused() {
    let r = Repo::new();
    let store = r.store();
    let (before, after) = moved(&r, 5);
    let add = attach("dev", "claude", "s-2", Some(&after));
    let (first, second) = (before.with_extension(""), after.with_extension(""));
    let write = |p: PathBuf| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, lines("moved/agent.jsonl")[0].as_str()).unwrap();
        p
    };
    let elsewhere = write(r.dir.path().join("elsewhere/x/subagents/agent-b.jsonl"));
    let nested = write(first.join("deep/subagents/agent-b.jsonl"));
    let beside = write(first.join("agent-b.jsonl"));
    let folder = first.join("subagents/agent-c.jsonl");
    fs::create_dir(&folder).unwrap();
    let agent = write(first.join("subagents/agent-b.jsonl"));
    for (link, to, why) in [
        ("subagents/agent-b.jsonl", &elsewhere, "in another folder"),
        ("subagents/agent-b.jsonl", &nested, "deeper in a session's"),
        ("subagents/agent-b.jsonl", &beside, "not in subagents"),
        ("subagents/agent-c.jsonl", &folder, "a folder"),
        ("subagents/agent-c.jsonl", &agent, "another subagent's"),
        ("subagents/notes.jsonl", &agent, "from no subagent's name"),
        ("deep/subagents/agent-b.jsonl", &agent, "from deeper"),
        ("tool-results", &first, "from another place"),
    ] {
        let link = second.join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, &link).unwrap();
        let refused = add.clone().apply(&store).unwrap_err().to_string();
        assert_eq!(
            refused,
            format!(
                "A session's file must be a regular file, not a symbolic link: {}.",
                real(&link).display()
            ),
            "{why}"
        );
        fs::remove_file(&link).unwrap();
    }
    std::os::unix::fs::symlink(&agent, second.join("subagents/agent-b.jsonl")).unwrap();
    assert_eq!(add.apply(&store).unwrap().added.agent_items, 6);
}

#[test]
fn a_subagent_that_ran_on_through_a_move_and_a_clear_is_one_each_entry_once() {
    let r = Repo::new();
    let store = r.store();
    // Folders that link to the first session's file, some made before it and some after.
    let name = "subagents/agent-e5f6a7b8c9d0e1f2a.jsonl";
    let held = r.dir.path().join("s-1").join(name);
    let link = |s: &str| {
        let at = r.dir.path().join(s).join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&held, at).unwrap();
    };
    link("s-0");
    let (before, after) = moved(&r, 4);
    link("s-4");
    attach("dev", "claude", "s-1", Some(&before))
        .apply(&store)
        .unwrap();
    // The move went on in s-2, which a /clear ended: the subagent's next entries are s-3's.
    let cleared = r.transcript("s-3", &[]);
    let own = r.dir.path().join("s-3").join(name);
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, &lines("moved/agent.jsonl")[4]).unwrap();
    for (session, path) in [("s-3", &cleared), ("s-2", &after)] {
        attach("dev", "claude", session, Some(path))
            .apply(&store)
            .unwrap();
    }
    let s = store.thread("dev").unwrap().snapshot().unwrap();
    let items = s.agent_items("claude", "e5f6a7b8c9d0e1f2a").unwrap();
    assert_eq!(
        links(&items),
        ["s1<-", "sa1<-s1", "sr1<-sa1", "sm1<-sr1", "sa2<-sr1"]
    );

    let read = read("claude", "s-3", Some(&cleared)).unwrap();
    let from: Vec<&str> = read.agents[0]
        .items
        .iter()
        .map(|i| i.id.session.as_str())
        .collect();
    assert_eq!(
        from,
        ["s-1", "s-1", "s-1", "s-1", "s-3"],
        "a part is the session's whose folder holds it, not of one that links to it"
    );
}

#[test]
fn detach_and_reattach_catch_up() {
    let r = Repo::new();
    let store = r.store();
    let all = lines("interject.jsonl");
    let p = r.transcript("s-1", &all[..6]);
    let other = r.transcript("s-0", &relabel(&lines("plain.jsonl"), "z-"));
    attach("dev", "claude", "s-0", Some(&other))
        .apply(&store)
        .unwrap();
    attach("dev", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    detach("claude", "s-1").apply(&store).unwrap();
    let t = store.thread("dev").unwrap();
    let s = t.snapshot().unwrap();
    let b = s.binding("claude", "s-1").unwrap().unwrap();
    assert!(!b.is_attached() && b.graft == Some(3));
    let before = s.len().unwrap();
    r.transcript("s-1", &all);
    let a = attach("dev", "claude", "s-1", None).apply(&store).unwrap();
    let t = store.thread("dev").unwrap();
    let s = t.snapshot().unwrap();
    let b = s.binding("claude", "s-1").unwrap().unwrap();
    assert!(b.is_attached());
    assert_eq!((b.graft, b.transcript.as_deref()), (Some(3), Some(&*p)));
    assert_eq!(a.added.items.start, before);
    let items = s.items().unwrap();
    let parsed = Harness::Claude.adapter().items("s-1", &p).unwrap();
    assert_eq!(entries(&items[4..]), entries(&parsed));
    assert_eq!(links(&items[5..]), links(&parsed[1..]));
}

#[test]
fn a_session_can_attach_to_another_thread_after_explicit_detach() {
    let r = Repo::new();
    let store = r.store();
    create("one").apply(&store).unwrap();
    create("two").apply(&store).unwrap();
    let p = r.transcript("s-1", &lines("plain.jsonl"));
    attach("one", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    let original = store
        .thread("one")
        .unwrap()
        .snapshot()
        .unwrap()
        .items()
        .unwrap();
    assert_eq!(detach("claude", "s-1").apply(&store).unwrap(), ["one"]);
    let a = attach("two", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    assert_eq!(
        a.added.items,
        0..4,
        "the new thread ingests the whole history"
    );
    assert_eq!(
        store.attached("claude", "s-1").unwrap().unwrap().0.name(),
        "two"
    );
    let t = store.thread("one").unwrap();
    let one = t.snapshot().unwrap();
    assert!(!one.binding("claude", "s-1").unwrap().unwrap().is_attached());
    assert_eq!(one.items().unwrap(), original);
    assert_eq!(
        store
            .thread("two")
            .unwrap()
            .snapshot()
            .unwrap()
            .items()
            .unwrap(),
        original
    );
    let head = r.state("two");
    assert!(
        attach("two", "claude", "s-1", None)
            .apply(&store)
            .unwrap()
            .added
            .is_empty()
    );
    assert_eq!(
        r.state("two"),
        head,
        "same-thread reattachment with no new data is a no-op"
    );
    let names: Vec<_> = store
        .threads()
        .unwrap()
        .iter()
        .map(|t| t.name().to_string())
        .collect();
    assert_eq!(names, ["dev", "one", "two"]);
    match synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap() {
        Synced::Attached { thread, added } => assert!(thread == "two" && added.is_empty()),
        Synced::NotAttached => panic!("attached to two"),
    }
}

#[test]
fn attaching_elsewhere_is_rejected_before_reading_new_sources() {
    let r = Repo::new();
    let store = r.store();
    create("one").apply(&store).unwrap();
    create("two").apply(&store).unwrap();
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    attach("one", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let before = r.state("one");
    let empty = r.state("two");
    let agents = path.with_extension("").join("subagents");
    fs::create_dir_all(&agents).unwrap();
    fs::write(agents.join("agent-.invalid.jsonl"), "").unwrap();

    let error = attach("two", "claude", "s-1", None)
        .apply(&store)
        .unwrap_err();
    assert!(error.to_string().contains("Run ai thread detach"));

    assert_eq!(r.state("one"), before);
    assert_eq!(r.state("two"), empty);
    let attached = store.attached("claude", "s-1").unwrap().unwrap();
    assert_eq!(attached.0.name(), "one");
    assert_eq!(attached.1.transcript.as_deref(), Some(path.as_path()));
}

#[test]
fn attaching_elsewhere_is_rejected_without_changing_either_thread() {
    let r = Repo::new();
    let store = r.store();
    create("one").apply(&store).unwrap();
    create("two").apply(&store).unwrap();
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    attach("one", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let before = r.state("one");
    attach("two", "claude", "s-2", None).apply(&store).unwrap();
    let destination = r.state("two");

    let error = attach("two", "claude", "s-1", None)
        .apply(&store)
        .unwrap_err();
    assert!(error.to_string().contains("Run ai thread detach"));

    assert_eq!(r.state("one"), before);
    assert_eq!(r.state("two"), destination);
    assert_eq!(
        store.attached("claude", "s-1").unwrap().unwrap().0.name(),
        "one"
    );
    assert!(matches!(
        sync("claude", "s-1", None).apply(&store).unwrap(),
        Synced::Attached { thread, .. } if thread == "one"
    ));
}

#[test]
fn attaching_records_every_file_of_the_session_and_copies_none() {
    let r = Repo::new();
    let store = r.store();
    let mut original = fs::read(fixture("plain.jsonl")).unwrap();
    original.extend_from_slice(
        b"{\"type\":\"future-event\",\"unknown\":true}\r\n\
          {\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"thinking\",\"thinking\":\"hidden reasoning\"}]}}\n\
          {\"type\":\"user\",\"isMeta\":true,\"message\":{\"content\":\"injected context\"}}\n\
          malformed \xff record\n{\"incomplete\":",
    );
    let path = r.dir.path().join("s-1.jsonl");
    let files = [
        ("s-1.jsonl", original),
        (
            "s-1/subagents/agent-a1b2c3d4e5f6a7b8c.jsonl",
            fs::read(fixture("subagent/subagents/agent-a1b2c3d4e5f6a7b8c.jsonl")).unwrap(),
        ),
        (
            "s-1/subagents/agent-a1b2c3d4e5f6a7b8c.meta.json",
            fs::read(fixture(
                "subagent/subagents/agent-a1b2c3d4e5f6a7b8c.meta.json",
            ))
            .unwrap(),
        ),
        (
            "s-1/tool-results/nested/output.bin",
            vec![0, 255, 128, b'\n', b'\r', 0],
        ),
        ("s-1/.session-artifact", b"unrecognised artifact\n".to_vec()),
        ("s-1/empty", Vec::new()),
    ];
    for (name, bytes) in &files {
        let file = r.dir.path().join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }
    fs::write(r.dir.path().join("unrelated.json"), "outside session").unwrap();

    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();

    let snapshot = store.thread("dev").unwrap().snapshot().unwrap();
    for (name, bytes) in &files {
        assert_source(&r, "dev", &r.dir.path().join(name), bytes);
    }
    assert_eq!(
        source(&r, "dev", &r.dir.path().join("unrelated.json")),
        None
    );
    assert!(!r.store_dir().join("threads/dev/sources").exists());
    assert_eq!(
        snapshot.items().unwrap(),
        Harness::Claude.adapter().items("s-1", &path).unwrap()
    );
}

#[test]
fn sync_records_source_changes_without_new_projected_items() {
    let r = Repo::new();
    let store = r.store();
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let before = r.state("dev");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{\"type\":\"future-event\",\"payload\":true}\nunfinished \xff")
        .unwrap();
    let original = fs::read(&path).unwrap();

    assert!(matches!(
        sync("claude", "s-1", None).apply(&store).unwrap(),
        Synced::Attached { added, .. } if added.is_empty()
    ));

    assert_source(&r, "dev", &path, &original);
    assert_ne!(r.state("dev"), before);
    let recorded = r.state("dev");
    sync("claude", "s-1", None).apply(&store).unwrap();
    assert_eq!(r.state("dev"), recorded, "unchanged sources write nothing");
}

#[test]
fn a_rewritten_companion_file_is_recorded_again() {
    let r = Repo::new();
    let store = r.store();
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    let artifact = path.with_extension("").join("tool-results/output.bin");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(&artifact, b"original\0artifact\xff").unwrap();
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let mut changed = fs::read(&path).unwrap();
    changed.extend_from_slice(b"{\"type\":\"future-event\"}\n");
    fs::write(&path, &changed).unwrap();
    fs::write(&artifact, b"changed artifact").unwrap();

    sync("claude", "s-1", None).apply(&store).unwrap();

    assert_source(&r, "dev", &path, &changed);
    assert_source(&r, "dev", &artifact, b"changed artifact");
}

/// What a sync told of files that no longer hold what the thread read.
fn unheld(s: Synced) -> Vec<String> {
    match s {
        Synced::Attached { added, .. } => added.unheld,
        Synced::NotAttached => panic!("not attached"),
    }
}

/// The source records of thread `thread`, as they are written.
fn records(r: &Repo, thread: &str) -> Vec<serde_json::Value> {
    text(
        &r.store_dir()
            .join(format!("threads/{thread}/sources.jsonl")),
    )
    .lines()
    .map(|l| serde_json::from_str(l).unwrap())
    .collect()
}

#[test]
fn a_harness_file_gone_or_cut_keeps_its_records_and_a_sync_tells_of_it() {
    const CHECK: &str = "`ai thread backup` tells whether the backup holds them.";
    let r = Repo::new();
    let store = r.store();
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    let artifact = path.with_extension("").join("tool-results/output.bin");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(&artifact, b"artifact").unwrap();
    let a = attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    assert_eq!(a.added.unheld, Vec::<String>::new());

    fs::remove_file(&artifact).unwrap();
    let before = r.state("dev");
    let gone = format!(
        "Thread dev: {} is gone; this thread read 8B of it. {CHECK}",
        pretty(&real(&artifact))
    );
    for _ in 0..2 {
        assert_eq!(
            unheld(sync("claude", "s-1", None).apply(&store).unwrap()),
            std::slice::from_ref(&gone),
            "a gone file is told on every sync"
        );
    }
    assert_eq!(r.state("dev"), before, "a gone file records nothing");
    assert_source(&r, "dev", &artifact, b"artifact");

    let all = fs::read(&path).unwrap();
    let cut = &all[..all.len() / 2];
    fs::write(&path, cut).unwrap();
    assert_eq!(
        unheld(sync("claude", "s-1", None).apply(&store).unwrap()),
        [
            format!(
                "Thread dev: {} no longer begins with the {} this thread read of it. {CHECK}",
                pretty(&real(&path)),
                human(all.len() as u64)
            ),
            gone.clone(),
        ]
    );
    assert_source(&r, "dev", &path, cut);
    assert_eq!(
        unheld(sync("claude", "s-1", None).apply(&store).unwrap()),
        [gone],
        "a changed file is told once, on the sync that finds it changed"
    );
    let snap = store.thread("dev").unwrap().snapshot().unwrap();
    let of_path: Vec<u64> = snap
        .versions()
        .unwrap()
        .iter()
        .filter(|v| v.read.path == real(&path))
        .map(|v| v.read.len)
        .collect();
    assert_eq!(
        of_path,
        [all.len() as u64, cut.len() as u64],
        "a cut file begins a version, and the one before stays recorded"
    );
}

#[test]
fn a_subagent_meta_file_rewritten_begins_a_version_untold() {
    let r = Repo::new();
    let dir = r.dir.path().join("s-1/subagents");
    fs::create_dir_all(&dir).unwrap();
    for f in [
        "agent-a1b2c3d4e5f6a7b8c.jsonl",
        "agent-a1b2c3d4e5f6a7b8c.meta.json",
    ] {
        fs::copy(fixture("subagent/subagents").join(f), dir.join(f)).unwrap();
    }
    let meta = dir.join("agent-a1b2c3d4e5f6a7b8c.meta.json");
    let first = fs::read(&meta).unwrap();
    let p = r.transcript("s-1", &lines("subagent.jsonl"));
    let store = r.store();
    attach("dev", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();

    let rewritten = br#"{"agentType":"fork","description":"rewritten"}"#;
    assert!(!rewritten.starts_with(&first));
    fs::write(&meta, rewritten).unwrap();
    assert_eq!(
        unheld(sync("claude", "s-1", None).apply(&store).unwrap()),
        Vec::<String>::new(),
        "Claude Code rewrites a subagent's meta file by design"
    );
    assert_source(&r, "dev", &meta, rewritten);
    let snap = store.thread("dev").unwrap().snapshot().unwrap();
    let of_meta: Vec<u64> = snap
        .versions()
        .unwrap()
        .iter()
        .filter(|v| v.read.path == real(&meta))
        .map(|v| v.read.len)
        .collect();
    assert_eq!(of_meta, [first.len() as u64, rewritten.len() as u64]);
}

#[test]
fn a_harness_file_is_recorded_where_it_really_sits() {
    let r = Repo::new();
    let elsewhere = r.dir.path().join("elsewhere");
    fs::create_dir_all(elsewhere.join("-x")).unwrap();
    let link = r.dir.path().join("linked");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    let path = link.join("-x/s-1.jsonl");
    fs::write(&path, lines("plain.jsonl").concat()).unwrap();
    let store = r.store();
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();

    let sits = fs::canonicalize(&elsewhere).unwrap().join("-x/s-1.jsonl");
    let snap = store.thread("dev").unwrap().snapshot().unwrap();
    assert_eq!(
        snap.bindings().unwrap()[0].transcript.as_deref(),
        Some(sits.as_path())
    );
    let versions = snap.versions().unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].read.path, sits);
    assert_eq!(versions[0].read.host, host().unwrap());

    fs::OpenOptions::new()
        .append(true)
        .open(&sits)
        .unwrap()
        .write_all(b"{\"type\":\"future-event\"}\n")
        .unwrap();
    sync("claude", "s-1", None).apply(&store).unwrap();
    assert_source(&r, "dev", &sits, &fs::read(&sits).unwrap());
}

#[test]
fn a_file_that_grows_is_recorded_as_going_on_from_what_was_read() {
    let r = Repo::new();
    let store = r.store();
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    let artifact = path.with_extension("").join("tool-results/log.txt");
    let empty = path.with_extension("").join("empty");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(&artifact, b"one\n").unwrap();
    fs::write(&empty, b"").unwrap();
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    fs::write(&artifact, b"one\ntwo\n").unwrap();
    fs::write(&empty, b"no longer\n").unwrap();
    sync("claude", "s-1", None).apply(&store).unwrap();

    let of = |p: &Path| -> Vec<serde_json::Value> {
        let at = real(p);
        let mut rows = records(&r, "dev");
        rows.retain(|v| v["path"].as_str() == at.to_str());
        rows
    };
    let mut rows = of(&artifact);
    assert_eq!(rows.len(), 2);
    for row in &mut rows {
        let at = row.as_object_mut().unwrap().remove("at").unwrap();
        at.as_str().unwrap().parse::<jiff::Timestamp>().unwrap();
    }
    assert_eq!(
        rows[1],
        serde_json::json!({
            "harness": "claude",
            "session": "s-1",
            "host": host().unwrap(),
            "path": real(&artifact),
            "from": 4,
            "len": 8,
            "sha256": sha256(b"one\ntwo\n"),
        }),
        "the second record goes on from the first's length"
    );
    assert_eq!(
        (rows[0]["from"].as_u64(), rows[0]["len"].as_u64()),
        (Some(0), Some(4))
    );
    assert_source(&r, "dev", &artifact, b"one\ntwo\n");

    let snap = store.thread("dev").unwrap().snapshot().unwrap();
    let versions = snap.versions().unwrap();
    assert_eq!(
        versions
            .iter()
            .filter(|v| v.read.path == real(&empty))
            .count(),
        1,
        "a version of no bytes gives way to the one that begins next"
    );
    assert_source(&r, "dev", &empty, b"no longer\n");
}

#[test]
fn a_source_record_that_goes_on_from_nothing_is_an_error_naming_it() {
    let r = Repo::new();
    let store = r.store();
    let path = r.transcript("s-1", &lines("plain.jsonl"));
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let file = r.store_dir().join("threads/dev/sources.jsonl");
    let mut row = records(&r, "dev").remove(0);
    row["from"] = 7.into();
    row["path"] = "/elsewhere/s-9.jsonl".into();
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(format!("{row}\n").as_bytes())
        .unwrap();
    let e = store.thread("dev").unwrap().snapshot().unwrap().versions();
    assert_eq!(
        e.unwrap_err().to_string(),
        "Thread dev: source record 2 goes on from byte 7 of /elsewhere/s-9.jsonl, which no record \
         before it began."
    );
}

#[test]
fn subagents_are_kept_beside_the_main_tree() {
    let r = Repo::new();
    let dir = r.dir.path().join("s-1/subagents");
    fs::create_dir_all(&dir).unwrap();
    for f in [
        "agent-a1b2c3d4e5f6a7b8c.jsonl",
        "agent-a1b2c3d4e5f6a7b8c.meta.json",
    ] {
        fs::copy(fixture("subagent/subagents").join(f), dir.join(f)).unwrap();
    }
    let p = r.transcript("s-1", &lines("subagent.jsonl"));
    let store = r.store();
    let a = attach("dev", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    let read = read("claude", "s-1", Some(&p)).unwrap();
    assert_eq!(a.added.items, 0..read.items.len() as u64);
    assert_eq!(a.added.agent_items, 6);
    let thread = store.thread("dev").unwrap();
    let s = thread.snapshot().unwrap();
    assert_eq!(
        s.items().unwrap(),
        read.items,
        "the main tree holds no subagent item"
    );
    let agents = s.agents().unwrap();
    assert_eq!(agents.len(), 1);
    let agent = &agents[0];
    assert_eq!(
        (
            agent.agent.as_str(),
            agent.agent_type.as_str(),
            agent.description.as_str()
        ),
        (
            "a1b2c3d4e5f6a7b8c",
            "general-purpose",
            "Survey thread storage"
        )
    );
    let call = s.item(agent.call.unwrap()).unwrap();
    assert!(matches!(call.kind, Kind::ToolCall { ref id, .. } if id == "toolu_50"));
    let items = s.agent_items("claude", &agent.agent).unwrap();
    assert_eq!(items, read.agents[0].items);
    let head = r.state("dev");
    let again = synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap();
    assert!(matches!(again, Synced::Attached { added, .. } if added.is_empty()));
    assert_eq!(r.state("dev"), head);
}

#[test]
fn a_missing_main_transcript_is_told_gone_and_keeps_subagent_linkage() {
    let r = Repo::new();
    let path = r.transcript("s-1", &lines("subagent.jsonl"));
    let agents = path.with_extension("").join("subagents");
    fs::create_dir_all(&agents).unwrap();
    for name in [
        "agent-a1b2c3d4e5f6a7b8c.jsonl",
        "agent-a1b2c3d4e5f6a7b8c.meta.json",
    ] {
        fs::copy(fixture("subagent/subagents").join(name), agents.join(name)).unwrap();
    }
    let store = r.store();
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let thread = store.thread("dev").unwrap();
    let before = thread.snapshot().unwrap().agents().unwrap();
    assert!(before[0].call.is_some());
    fs::remove_file(&path).unwrap();

    let told = unheld(sync("claude", "s-1", None).apply(&store).unwrap());

    assert!(
        told.len() == 1 && told[0].contains(&format!("{} is gone", pretty(&real(&path)))),
        "{told:?}"
    );
    assert_eq!(thread.snapshot().unwrap().agents().unwrap(), before);
}

#[test]
fn lines_are_built_once() {
    let r = Repo::new();
    let store = r.store();
    let p = r.transcript("s-1", &lines("plain.jsonl"));
    attach("dev", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    let t = store.thread("dev").unwrap();
    let who = Who {
        agent: "claude-code".into(),
        model: "claude-haiku-5-5".into(),
        session: "c-1".into(),
    };
    let put = |key: Key, kind: LineKind, who: &Who, text: &str| {
        let line = Line {
            ts: Timestamp::now(),
            kind,
            who: who.clone(),
            text: text.into(),
        };
        PutLines {
            thread: "dev".into(),
            lines: vec![(key, line)],
        }
        .apply(&store)
        .map(|mut stored| stored.remove(0))
    };
    let key = Key { level: 1, last: 1 };
    let first = put(key, LineKind::Turn, &who, "user: hi; ai: hello").unwrap();
    let again = put(key, LineKind::Turn, &Who::default(), "other").unwrap();
    assert_eq!(again, first, "a built line never changes");
    put(Key { level: 1, last: 3 }, LineKind::Turn, &who, "second").unwrap();
    put(Key { level: 0, last: 3 }, LineKind::Chunk, &who, "chunk").unwrap();
    let s = t.snapshot().unwrap();
    assert_eq!(s.line(key).unwrap(), Some(first.clone()));
    assert_eq!(s.line(Key { level: 2, last: 3 }).unwrap(), None);
    let level: Vec<_> = s
        .lines(1)
        .unwrap()
        .into_iter()
        .map(|l| (l.0, l.1.text))
        .collect();
    assert_eq!(
        level,
        [(1, "user: hi; ai: hello".into()), (3, "second".into())]
    );
    assert_eq!(first.who, who);
    let err = put(Key { level: 0, last: 4 }, LineKind::Chunk, &who, "x").unwrap_err();
    assert_eq!(
        err.to_string(),
        "Line 0@4 is beyond the thread: it holds 4 items."
    );
}

#[test]
fn the_compactor_lock_is_per_thread() {
    let r = Repo::new();
    let store = r.store();
    let (a, b) = (
        create("a").apply(&store).unwrap(),
        create("b").apply(&store).unwrap(),
    );
    let held = a.try_lock().unwrap();
    assert!(held.is_some());
    assert!(r.store().thread("a").unwrap().try_lock().unwrap().is_none());
    assert!(b.try_lock().unwrap().is_some());
    drop(held);
    assert!(a.try_lock().unwrap().is_some());
    assert!(r.local_dir().join("threads/a/compact.lock").is_file());
}

#[test]
fn a_commit_takes_the_projects_folder_and_leaves_the_rest_of_the_repository() {
    let r = Repo::new();
    let store = r.store();
    let p = r.transcript("s-1", &lines("plain.jsonl"));
    attach("dev", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    let t = create("other").apply(&store).unwrap();
    assert!(t.try_lock().unwrap().is_some());
    let ai = r.homes().repo;
    fs::write(ai.join("notes.md"), "staged\n").unwrap();
    git(&ai, &["add", "notes.md"]);
    fs::write(ai.join("draft.md"), "untracked\n").unwrap();
    Commit {
        msg: "ai thread attach dev".into(),
        when: When::Now,
    }
    .apply(&store)
    .unwrap();

    assert_eq!(git(&ai, &["log", "--format=%s"]), "ai thread attach dev\n");
    let files = git(&ai, &["ls-tree", "-r", "--name-only", "HEAD"]);
    for f in [
        "projects/repo/id",
        "projects/repo/ai.toml",
        "projects/repo/format",
        "projects/repo/threads/dev/attachments.jsonl",
        "projects/repo/threads/dev/items.jsonl",
        "projects/repo/threads/dev/sessions.jsonl",
        "projects/repo/threads/dev/sources.jsonl",
    ] {
        assert!(files.lines().any(|l| l == f), "{f} in {files}");
    }
    assert!(
        files.lines().all(|l| l.starts_with("projects/repo/")),
        "only the project's folder is committed: {files}"
    );
    assert!(
        !files.contains(".lock") && !files.contains(".log"),
        "{files}"
    );
    assert_eq!(
        git(&ai, &["status", "--porcelain"]),
        "A  notes.md\n?? draft.md\n",
        "what the user staged stays staged, and the project's folder is clean"
    );

    let mut root: Vec<String> = fs::read_dir(r.store_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    root.sort();
    assert_eq!(
        root,
        ["ai.toml", "format", "id", "threads"],
        "the project's folder holds the store's format; locks are this machine's"
    );
    assert!(r.local_dir().join("threads/other/compact.lock").is_file());

    Commit {
        msg: "again".into(),
        when: When::Now,
    }
    .apply(&store)
    .unwrap();
    assert_eq!(git(&ai, &["log", "--format=%s"]), "ai thread attach dev\n");
    assert_eq!(
        create("dev").apply(&store).err().unwrap().to_string(),
        "Thread dev already exists in this project."
    );
}

#[test]
fn a_session_attached_to_two_threads_is_an_error_until_it_is_detached() {
    let r = Repo::new();
    let store = r.store();
    let p = r.transcript("s-1", &lines("plain.jsonl"));
    attach("dev", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    create("other").apply(&store).unwrap();
    let events = r.store_dir().join("threads/dev/attachments.jsonl");
    fs::copy(
        &events,
        r.store_dir().join("threads/other/attachments.jsonl"),
    )
    .unwrap();
    let e = synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Session claude s-1 is attached to dev and other. Detach it, which detaches it from \
         each (ai thread detach --harness claude --session s-1), then attach it to one."
    );
    assert_eq!(
        detach("claude", "s-1").apply(&store).unwrap(),
        ["dev", "other"]
    );
    assert_eq!(
        synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap(),
        Synced::NotAttached
    );
}

#[test]
fn worktrees_share_the_threads() {
    let r = Repo::new();
    git(&r.path(), &["commit", "-q", "--allow-empty", "-m", "root"]);
    let wt = r.dir.path().join("wt");
    git(&r.path(), &["worktree", "add", "-q", wt.to_str().unwrap()]);
    let p = r.transcript("s-1", &lines("plain.jsonl"));
    let sub = wt.join("deep");
    fs::create_dir_all(&sub).unwrap();
    let store = Store::find_in(&r.homes(), &sub).unwrap().unwrap();
    attach("dev", "claude", "s-1", Some(&p))
        .apply(&store)
        .unwrap();
    let names: Vec<String> = r
        .store()
        .threads()
        .unwrap()
        .iter()
        .map(|t| t.name().into())
        .collect();
    assert_eq!(names, ["dev"]);
    assert!(r.store_dir().join("threads/dev").is_dir());
    assert!(!wt.join(".ai").exists());
    assert!(store.thread("dev").unwrap().try_lock().unwrap().is_some());
    assert!(r.local_dir().join("threads/dev/compact.lock").is_file());
    let main = r.store();
    assert_eq!(
        main.thread("dev")
            .unwrap()
            .snapshot()
            .unwrap()
            .len()
            .unwrap(),
        4
    );
    assert!(matches!(
        synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap(),
        Synced::Attached { .. }
    ));
}

#[test]
fn a_newer_store_is_refused() {
    let r = Repo::new();
    let p = r.transcript("s-1", &lines("plain.jsonl"));
    attach("dev", "claude", "s-1", Some(&p))
        .apply(&r.store())
        .unwrap();
    let before = r.state("dev");
    fs::write(r.store_dir().join("format"), "8\n").unwrap();
    let want = "This thread store is format 8; this ai reads up to 7. Upgrade ai.";
    let found = Store::find_in(&r.homes(), &r.path()).map(|_| ());
    assert_eq!(found.unwrap_err().to_string(), want);
    let s = synced(&r.homes(), &r.path(), "claude", "s-1", None).map(|_| ());
    assert_eq!(s.unwrap_err().to_string(), want);
    assert_eq!(r.state("dev"), before);
}

#[test]
fn rows_keep_source_ids_exact() {
    let r = Repo::new();
    let path = r.transcript("s-1", &relabel(&lines("plain.jsonl"), "with space "));
    let store = r.store();
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&store)
        .unwrap();
    let snapshot = store.thread("dev").unwrap().snapshot().unwrap();

    assert_eq!(
        snapshot.items().unwrap(),
        Harness::Claude.adapter().items("s-1", &path).unwrap()
    );
    let rows = text(&r.store_dir().join("threads/dev/items.jsonl"));
    let first: serde_json::Value = serde_json::from_str(rows.lines().next().unwrap()).unwrap();
    assert_eq!(first["entry"], "with space u1");
    assert_eq!(first["kind"], "user");
}

/// Appends `line` to the file `name` of thread `dev`.
fn corrupt(r: &Repo, name: &str, line: serde_json::Value) {
    let p = r.store_dir().join("threads/dev").join(name);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
        .unwrap();
    writeln!(f, "{line}").unwrap();
}

#[test]
fn corrupt_records_are_errors_naming_thread_and_record() {
    let track = |tip: u64, graft: Option<u64>| serde_json::json!({"harness": "claude", "session": "s-1", "transcript": null, "config": null, "graft": graft, "tip": tip});
    let cases = [
        ("sessions.jsonl", track(9999, None), "tip 9999"),
        ("sessions.jsonl", track(0, Some(9999)), "graft 9999"),
        (
            "sessions.jsonl",
            serde_json::json!({"harness": "claude", "session": "s-1", "graft": null, "tip": 0}),
            "session record 2 is corrupt",
        ),
        (
            "items.jsonl",
            serde_json::json!({"seq": 4, "parent": 4, "harness": "claude", "session": "s-1", "entry": "x", "ts": "2026-10-14T10:00:00Z", "kind": "text", "content": "t"}),
            "item 4 is corrupt",
        ),
        (
            "subagents.jsonl",
            serde_json::json!({"harness": "claude", "agent": "a1", "agent_type": "t", "description": "d", "call": 9999}),
            "call 9999",
        ),
    ];
    for (file, line, want) in cases {
        let r = Repo::new();
        let p = r.transcript("s-1", &lines("plain.jsonl"));
        let store = r.store();
        attach("dev", "claude", "s-1", Some(&p))
            .apply(&store)
            .unwrap();
        corrupt(&r, file, line);
        let s = store.thread("dev").unwrap().snapshot().unwrap();
        let e = match file {
            "subagents.jsonl" => s.agents().map(|_| ()).unwrap_err(),
            "items.jsonl" => s.tree().map(|_| ()).unwrap_err(),
            _ => s.binding("claude", "s-1").map(|_| ()).unwrap_err(),
        };
        let e = ai_tools::error::line(&e);
        assert!(e.contains("Thread dev") && e.contains(want), "{file}: {e}");
        if file != "subagents.jsonl" {
            let e = ai_tools::error::line(&store.list().unwrap_err());
            assert!(e.contains("Thread dev") && e.contains(want), "{file}: {e}");
        }
    }
}

#[test]
fn a_corrupt_thread_leaves_other_sessions_working() {
    let r = Repo::new();
    let store = r.store();
    let pa = r.transcript("s-a", &lines("plain.jsonl"));
    let pb = r.transcript("s-b", &relabel(&lines("plain.jsonl"), "b-"));
    attach("dev", "claude", "s-a", Some(&pa))
        .apply(&store)
        .unwrap();
    create("other").apply(&store).unwrap();
    attach("other", "claude", "s-b", Some(&pb))
        .apply(&store)
        .unwrap();
    corrupt(&r, "items.jsonl", serde_json::json!({"seq": "broken"}));

    assert!(store.list().is_err());
    assert!(store.thread("dev").unwrap().info().is_err());
    let other = store.thread("other").unwrap().info().unwrap();
    assert_eq!((other.name.as_str(), other.turns), ("other", 2));
    assert!(sync("claude", "s-a", None).apply(&store).is_err());
    assert!(matches!(
        sync("claude", "s-b", None).apply(&store).unwrap(),
        Synced::Attached { thread, .. } if thread == "other"
    ));
    assert_eq!(detach("claude", "s-b").apply(&store).unwrap(), ["other"]);
    let e = detach("claude", "s-a")
        .apply(&store)
        .unwrap_err()
        .to_string();
    assert_eq!(e, "Detached from dev without its newest entries");
    attach("other", "claude", "s-a", Some(&pa))
        .apply(&store)
        .unwrap();
}

#[test]
fn names_and_ids_are_checked() {
    let r = Repo::new();
    let store = r.store();
    for bad in ["", "-x", "a/b", "a.b.c", "a.", "a b"] {
        assert!(store.thread(bad).is_err(), "{bad}");
    }
    assert!(attach("dev", "claude", "a/b", None).apply(&store).is_err());
    assert!(attach("dev", "", "s-1", None).apply(&store).is_err());
    assert!(store.attached("claude", "s-1").unwrap().is_none());
}

const CHILD: &str = "AI_THREAD_TEST_SYNC";

/// Run by [`two_processes_syncing_one_thread_lose_nothing`] as a child process: syncs the
/// session `$AI_THREAD_TEST_SYNC` names (`<repo> <session>`); nothing otherwise.
#[test]
fn sync_child() {
    let Ok(arg) = std::env::var(CHILD) else {
        return;
    };
    let (repo, session) = arg.split_once(' ').unwrap();
    let s = synced(
        &homes_of(Path::new(repo)),
        Path::new(repo),
        "claude",
        session,
        None,
    )
    .unwrap();
    assert!(matches!(s, Synced::Attached { .. }));
}

#[test]
fn two_processes_syncing_one_thread_lose_nothing() {
    let r = Repo::new();
    let a = lines("interject.jsonl");
    let b = relabel(&lines("tools.jsonl"), "b-");
    let pa = r.transcript("s-a", &a[..1]);
    let pb = r.transcript("s-b", &b[..1]);
    attach("dev", "claude", "s-a", Some(&pa))
        .apply(&r.store())
        .unwrap();
    attach("dev", "claude", "s-b", Some(&pb))
        .apply(&r.store())
        .unwrap();
    let steps = a.len().max(b.len());
    let me = std::env::current_exe().unwrap();
    for k in 1..=steps {
        r.transcript("s-a", &a[..k.min(a.len())]);
        r.transcript("s-b", &b[..k.min(b.len())]);
        let kids: Vec<_> = ["s-a", "s-b", "s-a", "s-b"]
            .into_iter()
            .map(|s| {
                Command::new(&me)
                    .args(["--exact", "sync_child", "--test-threads", "1"])
                    .env(CHILD, format!("{} {s}", r.path().display()))
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for kid in kids {
            let o = kid.wait_with_output().unwrap();
            assert!(
                o.status.success(),
                "a sync failed at step {k}:\n{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
        }
    }
    let t = r.store().thread("dev").unwrap();
    let s = t.snapshot().unwrap();
    let items = s.items().unwrap();
    let (ia, ib) = (
        Harness::Claude.adapter().items("s-a", &pa).unwrap(),
        Harness::Claude.adapter().items("s-b", &pb).unwrap(),
    );
    let of = |session: &str| -> Vec<Item> {
        items
            .iter()
            .filter(|i| i.id.session == session)
            .cloned()
            .collect()
    };
    assert_eq!(entries(&of("s-a")), entries(&ia));
    assert_eq!(entries(&of("s-b")), entries(&ib));
    assert_eq!(items.len(), ia.len() + ib.len(), "each entry once");
    assert_eq!(links(&of("s-a"))[1..], links(&ia)[1..]);
    assert_eq!(links(&of("s-b"))[1..], links(&ib)[1..]);
    let records = text(&r.store_dir().join("threads/dev/sessions.jsonl"));
    assert!(
        records.lines().count() <= 2 + 2 * steps,
        "a sync with nothing new writes nothing"
    );
}

/// A session `ai` recorded before it kept a peer's message queued mid-run, synced by the `ai`
/// that keeps it: the record held every item but that message's (the fixture without its
/// queued line), and the transcript is whole again, `later` lines after it. The thread before
/// and after the sync. The file no longer begins with what the thread read, so the sync warns;
/// on a real upgrade the file is unchanged or grew. Neither changes an item.
fn upgraded(later: &[String]) -> (Repo, Tree, Snapshot) {
    let all = lines("interject-peer.jsonl");
    let r = Repo::new();
    let mut old = all.clone();
    old.remove(3);
    let path = r.transcript("s-1", &old);
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&r.store())
        .unwrap();
    let thread = r.store().thread("dev").unwrap();
    let before = thread.snapshot().unwrap();
    assert_eq!(
        links(&before.items().unwrap()),
        ["u1<-", "a1<-u1", "r1<-a1", "a2<-r1"],
        "as the old reader recorded it"
    );
    r.transcript("s-1", &[all, later.to_vec()].concat());
    synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap();
    let after = thread.snapshot().unwrap();
    (r, before.tree().unwrap(), after)
}

/// A message the old reader dropped stays out: the record goes on as it was, with one tip, the
/// session's, where a new session grafts. Only what the transcript holds after the record is
/// added.
#[test]
fn a_message_the_old_reader_dropped_stays_out() {
    let at = r#""timestamp":"2026-12-01T10:01:00.000Z","sessionId":"6f7a8b9c-0d1e-4f2a-8b3c-5d6e7f8a9b0c""#;
    let later = [
        format!(
            r#"{{"parentUuid":"a2","uuid":"u2",{at},"type":"user","origin":{{"kind":"human"}},"message":{{"role":"user","content":"Thanks."}}}}"#
        ),
        format!(
            r#"{{"parentUuid":"u2","uuid":"a3",{at},"type":"assistant","message":{{"model":"m","role":"assistant","content":[{{"type":"text","text":"Done."}}],"stop_reason":"end_turn"}}}}"#
        ),
    ]
    .map(|l| l + "\n");
    for (later, added, tip) in [
        (&[][..], &[][..], 3),
        (&later[..], &["u2<-a2", "a3<-u2"][..], 5),
    ] {
        let (r, before, s) = upgraded(later);
        let n = later.len();
        let items = s.items().unwrap();
        assert_eq!(links(&items)[4..], *added, "later {n}");
        assert!(!entries(&items).contains(&"q1".into()), "later {n}");
        assert_eq!(s.tips().unwrap(), [tip], "later {n}: one branch");
        let session = s.binding("claude", "s-1").unwrap().unwrap();
        assert_eq!(session.tip, Some(tip), "later {n}: the session's tip");
        let tree = s.tree().unwrap();
        for i in 0..4 {
            assert_eq!(tree.place(i), before.place(i), "later {n}: item {i}'s turn");
        }
        let (old, new) = (Rollup::new(&before), Rollup::new(&tree));
        for (k, src) in old.lines() {
            assert_eq!(new.source(*k), Some(src), "later {n}: line {k} stands");
        }

        let p = r.transcript("s-2", &relabel(&lines("plain.jsonl"), "n-"));
        attach("dev", "claude", "s-2", Some(&p))
            .apply(&r.store())
            .unwrap();
        let s = r.store().thread("dev").unwrap().snapshot().unwrap();
        let next = s.binding("claude", "s-2").unwrap().unwrap();
        assert_eq!(next.graft, Some(tip), "later {n}: a new session's graft");
    }
}

/// A message queued mid-run that the record has not reached yet is added, in its place.
#[test]
fn a_message_queued_mid_run_is_added_when_the_record_reaches_it() {
    let r = Repo::new();
    let all = lines("interject-peer.jsonl");
    let path = r.transcript("s-1", &all[..3]);
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&r.store())
        .unwrap();
    r.transcript("s-1", &all);
    synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap();
    let s = r.store().thread("dev").unwrap().snapshot().unwrap();
    let items = s.items().unwrap();
    assert_eq!(
        links(&items),
        ["u1<-", "a1<-u1", "r1<-a1", "q1<-r1", "a2<-q1"]
    );
    assert_eq!(
        items[3].kind,
        Kind::Work {
            from: "project.review".into(),
            text: "Also sort the entries by date.".into()
        }
    );
    assert_eq!(s.tips().unwrap(), [4]);
}

/// Nothing the transcripts hold past what the thread read is left out: a fork whose copies run
/// past what its parent's sync read, its parent synced after it, and a transcript cut and
/// written on.
#[test]
fn a_sync_leaves_out_nothing_past_what_the_thread_holds() {
    let r = Repo::new();
    let store = r.store();
    let all = lines("rewind.jsonl");
    let p1 = r.transcript("s-1", &all[..3]);
    attach("dev", "claude", "s-1", Some(&p1))
        .apply(&store)
        .unwrap();
    let forked: Vec<String> = all
        .iter()
        .map(|l| l.replace("3c4d5e6f", "99999999"))
        .collect();
    let p2 = r.transcript("s-2", &forked);
    attach("dev", "claude", "s-2", Some(&p2))
        .apply(&store)
        .unwrap();
    r.transcript("s-1", &all[..8]);
    synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap();
    let items = store
        .thread("dev")
        .unwrap()
        .snapshot()
        .unwrap()
        .items()
        .unwrap();
    assert_eq!(
        entries(&items),
        entries(&Harness::Claude.adapter().items("s-2", &p2).unwrap()),
        "every entry of the fork, its copies included, once"
    );

    let r = Repo::new();
    let all = lines("tools.jsonl");
    let path = r.transcript("s-1", &all);
    attach("dev", "claude", "s-1", Some(&path))
        .apply(&r.store())
        .unwrap();
    let more = relabel(&lines("plain.jsonl"), "n-");
    let mut regrown = all[..4].to_vec();
    regrown.extend(more.iter().cloned());
    r.transcript("s-1", &regrown);
    synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap();
    let items = r
        .store()
        .thread("dev")
        .unwrap()
        .snapshot()
        .unwrap()
        .items()
        .unwrap();
    let parsed = Harness::Claude.adapter().items("s-1", &path).unwrap();
    let fresh: Vec<String> = entries(&parsed)
        .into_iter()
        .filter(|e| e.starts_with("n-"))
        .collect();
    assert!(!fresh.is_empty());
    assert_eq!(
        entries(&items)[items.len() - fresh.len()..],
        fresh,
        "what a cut transcript holds after the cut is added"
    );
}

/// The subagent fixture's transcript with the coordinator's message queued mid-run after its
/// tool result, `cq1`, as Claude Code writes it: no `commandMode`. The reply after it hangs on it.
fn subagent_queued() -> Vec<String> {
    let dir = fixture("subagent/subagents");
    let text = fs::read_to_string(dir.join("agent-a1b2c3d4e5f6a7b8c.jsonl")).unwrap();
    let mut out: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
    let queued = r#"{"parentUuid":"sr1","isSidechain":true,"agentId":"a1b2c3d4e5f6a7b8c","attachment":{"type":"queued_command","prompt":"Only the last year.","source_uuid":"q-src-3","origin":{"kind":"coordinator"},"isMeta":true,"reminderId":"rm-3"},"type":"attachment","uuid":"cq1","timestamp":"2026-10-14T16:00:30.000Z","sessionId":"s-1"}"#;
    out.insert(4, format!("{queued}\n"));
    out[5] = out[5].replace(r#""parentUuid":"sr1""#, r#""parentUuid":"cq1""#);
    out
}

/// Writes session s-1's subagent transcript, its meta file beside it.
fn subagent_lines(r: &Repo, lines: &[String]) {
    let dir = r.dir.path().join("s-1/subagents");
    fs::create_dir_all(&dir).unwrap();
    let meta = "agent-a1b2c3d4e5f6a7b8c.meta.json";
    fs::copy(fixture("subagent/subagents").join(meta), dir.join(meta)).unwrap();
    fs::write(dir.join("agent-a1b2c3d4e5f6a7b8c.jsonl"), lines.concat()).unwrap();
}

/// A subagent's record takes its transcript in order too: the coordinator's message an older
/// reader dropped stays out, and one the record has not reached yet is added.
#[test]
fn a_subagent_takes_its_transcript_in_order() {
    let all = subagent_queued();
    let agent_links = |r: &Repo| {
        let s = r.store().thread("dev").unwrap().snapshot().unwrap();
        s.agent_items("claude", "a1b2c3d4e5f6a7b8c").unwrap()
    };
    for (old, want) in [
        (
            [&all[..4], &all[5..]].concat(),
            &[
                "s1<-", "sa1<-s1", "sr1<-sa1", "sa2<-sr1", "c1<-sa2", "sa3<-c1",
            ][..],
        ),
        (
            all[..4].to_vec(),
            &[
                "s1<-", "sa1<-s1", "sr1<-sa1", "cq1<-sr1", "sa2<-cq1", "c1<-sa2", "sa3<-c1",
            ][..],
        ),
    ] {
        let r = Repo::new();
        subagent_lines(&r, &old);
        let p = r.transcript("s-1", &lines("subagent.jsonl"));
        attach("dev", "claude", "s-1", Some(&p))
            .apply(&r.store())
            .unwrap();
        subagent_lines(&r, &all);
        synced(&r.homes(), &r.path(), "claude", "s-1", None).unwrap();
        let items = agent_links(&r);
        assert_eq!(links(&items), want);
        if let Some(q) = items.iter().find(|i| i.id.entry == "cq1") {
            assert_eq!(
                q.kind,
                Kind::Work {
                    from: "coordinator".into(),
                    text: "Only the last year.".into()
                }
            );
        }
    }
}
