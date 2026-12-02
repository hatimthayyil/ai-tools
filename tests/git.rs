//! Many `ai` committing at once in a repository while git packs its refs there by hand: no commit
//! is lost or takes back another's.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

use common::text;
use tempfile::TempDir;

mod common;

struct Sandbox {
    tmp: TempDir,
}

impl Sandbox {
    fn new() -> Sandbox {
        let s = Sandbox {
            tmp: TempDir::new().unwrap(),
        };
        fs::create_dir(s.tmp.path().join("home")).unwrap();
        s
    }

    /// The notes, in `~/.ai/notes` of this sandbox's home.
    fn notes(&self) -> PathBuf {
        self.tmp.path().join("home/.ai/notes")
    }

    /// `ai notes add` of a note `title`.
    fn add(&self, title: &str) -> Command {
        let mut c = common::ai(self.tmp.path());
        c.args(["notes", "add", "a.b", "A claim."])
            .args(["--confidence", "reported", "--title", title])
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        c
    }

    /// `git args` run by hand in the notes' repository.
    fn git(&self, args: &[&str]) -> Output {
        git_in(&self.notes(), args)
    }

    /// `git args`, which must succeed; its output.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.git(args);
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap()
    }
}

fn git_in(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Hand")
        .env("GIT_AUTHOR_EMAIL", "hand@localhost")
        .env("GIT_COMMITTER_NAME", "Hand")
        .env("GIT_COMMITTER_EMAIL", "hand@localhost")
        .output()
        .unwrap()
}

/// Tells the helpers to stop when dropped, as on a failed assertion, so the scope ends.
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[test]
fn commits_by_ai_while_git_packs_the_refs_lose_nothing() {
    let s = Sandbox::new();
    let first = s.add("first").output().unwrap();
    assert!(first.status.success(), "{}", text(&first));
    // Waits as long as a loaded machine needs, so that no commit fails for a held ref lock.
    s.ok(&["config", "core.filesRefLockTimeout", "60000"]);
    s.ok(&["config", "core.packedRefsTimeout", "60000"]);
    s.ok(&["pack-refs", "--all", "--prune"]);

    let (rounds, n) = (4, 16);
    let done = AtomicBool::new(false);
    let packings = thread::scope(|scope| {
        let packer = scope.spawn(|| {
            let mut packings = 0;
            while !done.load(Ordering::Relaxed) {
                s.ok(&["pack-refs", "--all", "--prune"]);
                packings += 1;
            }
            packings
        });
        let stop = Stop(&done);
        for round in 0..rounds {
            let kids: Vec<_> = (0..n)
                .map(|i| s.add(&format!("parallel {round} {i}")).spawn().unwrap())
                .collect();
            for k in kids {
                let r = k.wait_with_output().unwrap();
                assert!(r.status.success(), "{}", text(&r));
            }
        }
        drop(stop);
        packer.join().unwrap()
    });
    assert!(packings > 0);

    let subjects = s.ok(&["log", "--format=%s"]);
    let subjects: Vec<&str> = subjects.lines().collect();
    assert_eq!(subjects, vec!["add a.b"; rounds * n + 1]);
    assert_eq!(
        s.ok(&["log", "--diff-filter=DM", "--name-only", "--format="]),
        "",
        "a commit took back a note"
    );
    assert_eq!(s.ok(&["ls-files", "a/b"]).lines().count(), rounds * n + 1);
    assert_eq!(s.ok(&["status", "--porcelain"]), "");
    s.ok(&["fsck", "--strict"]);
}
