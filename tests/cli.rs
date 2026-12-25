use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

use ai_tools::{
    memory::{Message, Site, Store},
    settings_file::Homes,
    summariser::Who,
    tree::Coord,
};
use common::{committed, isolated, stderr, stdout};
use tempfile::TempDir;

mod common;

struct Sandbox {
    tmp: TempDir,
}

/// Before its directory goes, waits for every process its runs of `ai` started to end.
impl Drop for Sandbox {
    fn drop(&mut self) {
        common::ended(self.path());
    }
}

impl Sandbox {
    fn new() -> Sandbox {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("home")).unwrap();
        Sandbox { tmp }
    }

    fn path(&self) -> &Path {
        self.tmp.path()
    }

    /// `ai` run in `cwd`, with this sandbox's home.
    fn bin(&self, cwd: &Path) -> Command {
        let mut c = common::ai(self.path());
        c.current_dir(cwd);
        c
    }

    /// `ai memory` run in `cwd`, on the user's memory in this sandbox's home.
    fn cmd(&self, cwd: &Path) -> Command {
        let mut c = self.bin(cwd);
        c.arg("memory");
        c
    }

    /// Writes `text` as the user's `ai.toml`.
    fn user_toml(&self, text: &str) {
        let d = self.path().join("home/.ai");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("ai.toml"), text).unwrap();
    }

    /// Runs `ai memory args` in the sandbox.
    fn ai(&self, args: &[&str]) -> Output {
        self.cmd(self.path()).args(args).output().unwrap()
    }

    /// Runs `ai init` in the sandbox, which is no project, off a terminal: it sets up the memory
    /// alone.
    fn init(&self) -> Output {
        self.bin(self.path()).arg("init").output().unwrap()
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let r = isolated("git", self.path())
            .current_dir(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@t"])
            .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "git {args:?}: {}", stderr(&r));
        stdout(&r).trim_end().to_string()
    }

    fn memories(&self) -> Vec<Message> {
        let st = Store::open(&self.user()).unwrap();
        let snap = st.snapshot().unwrap();
        let mut out = Vec::new();
        snap.scan(u64::MAX, |_, m| {
            out.push(m);
            Ok(())
        })
        .unwrap();
        out
    }

    /// Installs `body` as a bash `claude` in `bin/` and returns a `PATH` that finds it first.
    fn fake_claude(&self, body: &str) -> String {
        let path = common::path();
        let bash = std::env::split_paths(&path)
            .map(|d| d.join("bash"))
            .find(|p| p.is_file())
            .expect("bash on PATH");
        let bin = self.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let src = self.path().join("claude.sh");
        fs::write(&src, format!("#!{}\n{body}", bash.display())).unwrap();
        let claude = bin.join("claude");
        assert!(
            Command::new("cp")
                .arg(&src)
                .arg(&claude)
                .status()
                .unwrap()
                .success()
        );
        fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        format!("{}:{path}", bin.display())
    }
}

impl Sandbox {
    fn home(&self) -> PathBuf {
        self.path().join("home")
    }

    /// The user's memory in this sandbox's home.
    fn user(&self) -> Site {
        Site(Homes::at(&self.home()))
    }

    /// The folder of the memory's record, `~/ai/memory`.
    fn record(&self) -> PathBuf {
        self.user().root()
    }

    /// The directory of this machine's files of the memory, `~/.ai/memory`.
    fn machine(&self) -> PathBuf {
        self.user().dir()
    }

    /// Runs git on the user's repository, `~/ai`.
    fn user_git(&self, args: &[&str]) -> String {
        self.git(&self.home().join("ai"), args)
    }

    /// git on the user's repository, `~/ai`, with `args`, to run as the caller chooses.
    fn user_git_cmd(&self, args: &[&str]) -> Command {
        let mut c = isolated("git", self.path());
        c.current_dir(self.home().join("ai"))
            .args(["-c", "user.name=T", "-c", "user.email=t@t"])
            .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
            .args(args);
        c
    }

    /// Runs `git args` by hand on the user's repository, `~/ai`, which must refuse it as a commit
    /// by hand, leaving HEAD where it was.
    fn refused(&self, args: &[&str]) {
        let head = self.user_git(&["rev-parse", "HEAD"]);
        let out = self.user_git_cmd(args).output().unwrap();
        let e = stderr(&out);
        assert!(!out.status.success(), "git {args:?} succeeded: {e}");
        assert!(e.contains(REFUSED), "git {args:?}: {e}");
        assert_eq!(self.user_git(&["rev-parse", "HEAD"]), head, "git {args:?}");
    }

    /// Waits until no commit of the user's repository is queued or being made, up to a minute.
    fn committed(&self) {
        committed(&self.home().join("ai"));
    }

    /// The names in `dir`, in order.
    fn names(&self, dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn the_first_command_on_a_new_machine_makes_no_memory_and_init_makes_the_users_repository() {
    let s = Sandbox::new();
    let (repo, machine) = (s.home().join("ai"), s.home().join(".ai/memory"));
    for args in [&["note", "a fact"][..], &["view"], &["grep", "fact"]] {
        let r = s.ai(args);
        // A grep exits 2 on an error, as grep does.
        let status = if args[0] == "grep" { 2 } else { 1 };
        assert_eq!(r.status.code(), Some(status), "{args:?}");
        assert_eq!(
            stderr(&r),
            "No memory at ~/ai/memory.\nTo create one, run: ai init\n"
        );
    }
    assert!(!repo.exists() && !machine.exists());

    let r = s.init();
    assert!(r.status.success(), "{}", stderr(&r));
    let out = stdout(&r);
    let (memory, rest) = out.split_once("\n\n").unwrap();
    assert_eq!(memory, "Memory: created ~/ai/memory.");
    let (block, steps) = rest.rsplit_once("\n\n").unwrap();
    assert!(
        block.starts_with(
            "Paste this at the top of your agent's AGENTS.md (or CLAUDE.md):\n\n## Memory\n"
        ),
        "{block}"
    );
    assert_eq!(
        steps,
        format!(
            "Harness: not chosen, as there is no terminal to ask on; until one is chosen, a \
             thread's first session needs --harness. Choose one with ai init --harness claude.\n\
             Project: skipped, as {} is not the top directory of a git checkout and holds no \
             ai.toml. To make it a project, run git init or create an empty ai.toml in it, then \
             ai init again.\n",
            s.path().display()
        )
    );
    assert!(
        !s.home().join(".ai/ai.toml").exists(),
        "no harness is written"
    );
    assert_eq!(s.user_git(&["rev-parse", "--is-bare-repository"]), "false");
    assert_eq!(s.names(&repo.join("memory")), ["format"]);
    assert_eq!(
        fs::read_to_string(repo.join("memory/format")).unwrap(),
        "4\n"
    );
    let r = s.ai(&["view"]);
    assert!(r.status.success() && stdout(&r).contains("The memory holds no notes yet"));
    let r = s.init();
    assert!(stdout(&r).starts_with("Memory: ~/ai/memory, 0 messages.\n"));
    assert!(
        !stdout(&r).contains("## Memory"),
        "the block is printed once"
    );
}

/// The memory's instructions are printed straight after its line, before the steps after it
/// run: a later step that fails loses neither, though the next init finds the memory and prints
/// them no more.
#[test]
fn a_later_step_that_fails_still_prints_the_new_memorys_instructions() {
    let s = Sandbox::new();
    let work = s.path().join("work");
    fs::create_dir(&work).unwrap();
    s.git(&work, &["init", "-q"]);
    fs::create_dir(work.join(".gitignore")).unwrap();
    let r = s.bin(&work).arg("init").output().unwrap();
    assert_eq!(r.status.code(), Some(1), "{}", stderr(&r));
    assert!(
        stderr(&r).contains(&work.join(".gitignore").display().to_string()),
        "{}",
        stderr(&r)
    );
    let out = stdout(&r);
    assert!(
        out.starts_with(
            "Memory: created ~/ai/memory.\n\nPaste this at the top of your agent's AGENTS.md (or \
             CLAUDE.md):\n\n## Memory\n"
        ),
        "{out}"
    );
    assert!(
        out.ends_with(
            "\n\nHarness: not chosen, as there is no terminal to ask on; until one is chosen, a \
             thread's first session needs --harness. Choose one with ai init --harness claude.\n"
        ),
        "{out}"
    );
    assert!(!out.contains("Project:"), "{out}");
}

/// A step's line is written as the step ends, and a write that fails stops no later step: its
/// error is told once all have run.
#[test]
fn an_output_that_cannot_be_written_stops_no_step() {
    let s = Sandbox::new();
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let r = s
        .bin(s.path())
        .args(["init", "--harness", "claude"])
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(r.status.code(), Some(1));
    assert!(
        stderr(&r).contains("No space left on device"),
        "{}",
        stderr(&r)
    );
    assert!(s.home().join("ai/memory/format").is_file());
    assert_eq!(
        fs::read_to_string(s.home().join(".ai/ai.toml")).unwrap(),
        "[thread]\nharness = \"claude\"\n"
    );
}

/// What can be refused before anything is written is: settings that do not read, and a project
/// step that would refuse the directory's name, leave no memory made.
#[test]
fn init_refuses_before_any_step_what_it_can() {
    let s = Sandbox::new();
    s.user_toml("[thread\n");
    let r = s.init();
    assert_eq!(r.status.code(), Some(1));
    assert_eq!(stdout(&r), "");
    assert!(!s.home().join("ai").exists());

    fs::remove_file(s.home().join(".ai/ai.toml")).unwrap();
    let dotted = s.path().join("my.app");
    fs::create_dir(&dotted).unwrap();
    s.git(&dotted, &["init", "-q"]);
    let r = s.bin(&dotted).arg("init").output().unwrap();
    assert_eq!(r.status.code(), Some(1));
    assert!(
        stderr(&r).starts_with("The project name 'my.app' holds a dot"),
        "{}",
        stderr(&r)
    );
    assert_eq!(stdout(&r), "");
    assert!(!s.home().join("ai").exists());
}

#[test]
fn a_memory_from_another_machine_is_taken_up_by_init_alone() {
    let s = Sandbox::new();
    let machine = s.home().join(".ai/memory");
    assert!(s.init().status.success());
    assert!(s.ai(&["note", "from elsewhere"]).status.success());
    s.committed();
    let origin = fs::read_to_string(machine.join("origin")).unwrap();
    fs::remove_dir_all(&machine).unwrap();

    for args in [&["view"][..], &["note", "from here"]] {
        let r = s.ai(args);
        assert_eq!(r.status.code(), Some(1), "{args:?}");
        assert!(stderr(&r).starts_with("No memory at ~/ai/memory.\n"));
    }
    assert!(!machine.exists());

    let r = s.init();
    assert!(stdout(&r).starts_with("Memory: ~/ai/memory, 1 message, set up on this machine.\n"));
    assert!(
        stdout(&r).contains("## Memory"),
        "the block is printed again"
    );
    assert_eq!(stdout(&s.ai(&["note", "from here"])), "Saved as 1.\n");
    assert!(stdout(&s.ai(&["view"])).contains("from elsewhere"));
    assert_ne!(fs::read_to_string(machine.join("origin")).unwrap(), origin);
}

#[test]
fn the_users_memory_is_files_of_the_users_repository_and_this_machines_files_stay_out_of_it() {
    let s = Sandbox::new();
    let (repo, machine) = (s.home().join("ai"), s.home().join(".ai/memory"));
    s.user_toml("[memory]\nsummarise-in-background = false\n");
    assert!(s.init().status.success());
    let path = s.fake_claude(FAKE_CLAUDE);
    for i in 0..2 {
        let r = s.ai(&["note", &format!("note {i} {}", "z".repeat(250))]);
        assert_eq!(stdout(&r), format!("Saved as {i}.\n"));
    }
    let r = s
        .cmd(s.path())
        .arg("build")
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", stderr(&r));
    let usage = || fs::read_to_string(machine.join("usage.jsonl")).unwrap();
    s.committed();

    let summary = Store::open(&s.user())
        .unwrap()
        .snapshot()
        .unwrap()
        .node(Coord::new(1, 0))
        .unwrap();
    assert_eq!(summary.unwrap().text, "a fake summary");
    assert_eq!(s.names(&repo), [".git", "memory"]);
    assert_eq!(
        s.names(&repo.join("memory")),
        ["format", "notes.jsonl", "trees"]
    );
    assert_eq!(
        s.user_git(&["ls-tree", "-r", "--name-only", "HEAD"]),
        "memory/format\nmemory/notes.jsonl\nmemory/trees/1.jsonl"
    );
    for file in ["notes.jsonl", "trees/1.jsonl"] {
        let committed = s.user_git(&["show", &format!("HEAD:memory/{file}")]);
        let on_disk = fs::read_to_string(repo.join("memory").join(file)).unwrap();
        assert_eq!(committed, on_disk.trim_end(), "{file}");
    }
    assert_eq!(s.user_git(&["status", "--porcelain"]), "");
    assert_eq!(
        s.user_git(&["for-each-ref", "--format=%(refname)", "refs/ai"]),
        ""
    );

    assert_eq!(
        s.names(&machine),
        [
            "calls",
            "compact.lock",
            "origin",
            "summarise.log",
            "usage.jsonl",
            "write.lock"
        ]
    );
    let origin = fs::read_to_string(machine.join("origin")).unwrap();
    assert_eq!(Store::open(&s.user()).unwrap().origin(), origin.trim());
    assert!(usage().contains("\"cmd\":\"note\""));
}

#[test]
fn every_write_of_the_users_memory_is_committed_beside_the_repositorys_own_commits() {
    let s = Sandbox::new();
    let repo = s.home().join("ai");
    fs::create_dir_all(repo.join("projects/p")).unwrap();
    s.git(&repo, &["init", "-q"]);
    fs::write(repo.join("projects/p/id"), "p\n").unwrap();
    s.user_git(&["add", "."]);
    s.user_git(&["commit", "-q", "-m", "a thread"]);

    let r = s.ai(&["note", "before init"]);
    assert!(stderr(&r).starts_with("No memory at ~/ai/memory.\nTo create one, run: ai init\n"));
    assert!(!s.home().join(".ai/memory").exists());
    assert!(stdout(&s.init()).starts_with("Memory: created ~/ai/memory.\n"));
    s.committed();
    let seed = s.path().join("seed.txt");
    fs::write(&seed, "2020-01-01 an imported memory\n").unwrap();
    assert!(s.ai(&["import", seed.to_str().unwrap()]).status.success());
    s.committed();
    assert_eq!(stdout(&s.ai(&["note", "a noted memory"])), "Saved as 1.\n");
    s.committed();
    s.user_git(&["gc", "-q", "--prune=now"]);
    for args in [&["view"][..], &["build"], &["grep", "memory"]] {
        assert!(s.ai(args).status.success(), "{args:?}");
    }
    s.committed();

    common::snapshot!(s.user_git(&["log", "--format=%s|%cn <%ce>"]));
    assert_eq!(
        s.user_git(&["ls-tree", "-r", "--name-only", "HEAD"]),
        "memory/format\nmemory/notes.jsonl\nmemory/trees/1.jsonl\nprojects/p/id"
    );
    assert_eq!(s.user_git(&["status", "--porcelain"]), "");
    s.user_git(&["fsck", "--strict"]);
}

#[test]
fn memories_written_while_the_users_repository_runs_its_gc_lose_nothing() {
    let s = Sandbox::new();
    s.user_toml("[memory]\nsummarise-in-background = false\n");
    let repo = s.home().join("ai");
    s.git(s.path(), &["init", "-q", repo.to_str().unwrap()]);
    assert!(s.init().status.success());
    assert_eq!(stdout(&s.ai(&["note", "the first"])), "Saved as 0.\n");
    let p = 16;
    let mut kids: Vec<_> = (0..p)
        .map(|i| {
            s.cmd(s.path())
                .args(["note", &format!("parallel note {i}")])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut gcs = 0;
    while kids.iter_mut().any(|k| k.try_wait().unwrap().is_none()) || gcs < 3 {
        s.user_git(&["gc", "-q"]);
        gcs += 1;
    }
    for k in kids {
        let r = k.wait_with_output().unwrap();
        assert!(r.status.success(), "{}", stderr(&r));
    }
    s.committed();
    let mut texts = Vec::new();
    Store::open(&s.user())
        .unwrap()
        .snapshot()
        .unwrap()
        .scan(u64::MAX, |_, m| {
            texts.push(m.text);
            Ok(())
        })
        .unwrap();
    texts.sort();
    let mut want: Vec<_> = (0..p).map(|i| format!("parallel note {i}")).collect();
    want.push("the first".into());
    want.sort();
    assert_eq!(texts, want);
    let notes = fs::read_to_string(repo.join("memory/notes.jsonl")).unwrap();
    assert_eq!(
        s.user_git(&["show", "HEAD:memory/notes.jsonl"]),
        notes.trim_end()
    );
    assert_eq!(s.user_git(&["status", "--porcelain"]), "");
    s.user_git(&["fsck", "--strict"]);
}

/// What the user's repository says to a commit by hand.
const REFUSED: &str = "~/ai is committed by ai, not by hand.\n";

#[test]
fn the_users_repository_refuses_a_commit_or_a_merge_commit_by_hand() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    assert_eq!(stdout(&s.ai(&["note", "the first"])), "Saved as 0.\n");
    s.committed();
    s.refused(&["commit", "-q", "--allow-empty", "-m", "by hand"]);
    let side = s.user_git(&["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "side"]);
    s.user_git(&["branch", "side", &side]);
    s.refused(&["merge", "-q", "--no-ff", "-m", "a merge", "side"]);
}

#[test]
fn a_users_repository_without_the_guard_gets_it_back_from_ais_next_commit() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    s.committed();
    s.user_git(&["config", "--remove-section", "hook.ai-guard"]);
    s.user_git(&["commit", "-q", "--allow-empty", "-m", "by hand"]);
    assert_eq!(stdout(&s.ai(&["note", "the first"])), "Saved as 0.\n");
    s.committed();
    s.refused(&["commit", "-q", "--allow-empty", "-m", "by hand again"]);
    assert_eq!(
        s.user_git(&["log", "--format=%s"]),
        "memory: note\nby hand\nmemory: init"
    );
}

/// The user's own git config signs every commit with a program that fails, runs hooks that fail
/// and ignores the memory's notes. None of it reaches ai's commit, which takes only its identity
/// from there.
#[test]
fn of_the_users_own_git_config_ais_commit_takes_only_the_identity() {
    use std::os::unix::fs::PermissionsExt;

    let s = Sandbox::new();
    let hooks = s.path().join("hooks");
    fs::create_dir(&hooks).unwrap();
    let ran = s.path().join("a-hook-ran");
    for hook in [
        "pre-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-commit",
        "post-index-change",
        "reference-transaction",
    ] {
        let script = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display());
        fs::write(hooks.join(hook), script).unwrap();
        fs::set_permissions(hooks.join(hook), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::create_dir_all(s.home().join(".config/git")).unwrap();
    fs::write(s.home().join(".config/git/ignore"), "notes.jsonl\n").unwrap();
    let config = format!(
        "[user]\n\tname = Their Name\n\temail = they@example.org\n[commit]\n\tgpgSign = true\n\
         [gpg]\n\tprogram = false\n[core]\n\thooksPath = {}\n",
        hooks.display()
    );
    fs::write(s.home().join(".gitconfig"), config).unwrap();

    assert!(s.init().status.success());
    s.committed();
    assert_eq!(stdout(&s.ai(&["note", "the first"])), "Saved as 0.\n");
    s.committed();
    let who = "Their Name <they@example.org>";
    assert_eq!(
        s.user_git(&["log", "--format=%s|%an <%ae>|%cn <%ce>|%G?"]),
        format!("memory: note|{who}|{who}|N\nmemory: init|{who}|{who}|N")
    );
    assert_eq!(
        s.user_git(&["show", "HEAD:memory/notes.jsonl"])
            .lines()
            .count(),
        1
    );
    assert!(!ran.exists(), "a hook of the user's ran");

    let by_hand = ["commit", "--allow-empty", "--no-verify", "-m", "by hand"];
    let hand = s.user_git_cmd(&by_hand).output().unwrap();
    assert!(!hand.status.success(), "the user's config stops no commit");
}

/// A `git commit` reads the index before it takes the index's lock, and writes back what it read.
/// One that ai's commit meets there is refused before it moves HEAD, so HEAD keeps ai's commit;
/// ai's next commit stages its folders again over the index that commit left.
#[test]
fn a_commit_by_hand_racing_ais_is_refused_and_head_keeps_every_note() {
    let s = Sandbox::new();
    let repo = s.home().join("ai");
    assert!(s.init().status.success());
    assert_eq!(stdout(&s.ai(&["note", "the first"])), "Saved as 0.\n");
    s.committed();

    // git runs core.fsmonitor's command once it has read the index, before it locks it: the
    // first run says so and holds git there until `go` exists. git appends arguments, which
    // `false` ignores.
    let at = |name: &str| s.path().join(name).to_str().unwrap().to_owned();
    let (read, go) = (at("read"), at("go"));
    let fsmonitor = format!(
        "core.fsmonitor=if mkdir '{}' 2>/dev/null; then touch '{read}'; \
         while [ ! -e '{go}' ]; do sleep 0.01; done; fi; false",
        at("first")
    );
    let args = [
        "-c",
        &fsmonitor,
        "commit",
        "--allow-empty",
        "-qm",
        "by hand",
    ];
    let hand = s
        .user_git_cmd(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !Path::new(&read).exists() {
        assert!(Instant::now() < deadline, "git never read the index");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(stdout(&s.ai(&["note", "the second"])), "Saved as 1.\n");
    s.committed();
    let head = s.user_git(&["rev-parse", "HEAD"]);
    fs::write(&go, "").unwrap();
    let out = hand.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert_eq!(stderr(&out), REFUSED);
    assert_eq!(s.user_git(&["rev-parse", "HEAD"]), head);
    let committed = s.user_git(&["show", "HEAD:memory/notes.jsonl"]);
    assert_eq!(committed.lines().count(), 2, "{committed}");

    assert_eq!(stdout(&s.ai(&["note", "the third"])), "Saved as 2.\n");
    s.committed();
    let notes = fs::read_to_string(repo.join("memory/notes.jsonl")).unwrap();
    assert_eq!(notes.lines().count(), 3);
    assert_eq!(
        s.user_git(&["show", "HEAD:memory/notes.jsonl"]),
        notes.trim_end()
    );
    assert_eq!(s.user_git(&["status", "--porcelain"]), "");
}

#[test]
fn exit_codes_and_streams() {
    let s = Sandbox::new();
    let r = s.ai(&["view"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(stderr(&r).contains("No memory at") && stderr(&r).contains("ai init"));
    assert_eq!(s.names(&s.home()), Vec::<String>::new());

    assert!(s.init().status.success());
    let r = s.ai(&["view"]);
    assert!(r.status.success() && stdout(&r).contains("The memory holds no notes yet"));
    assert!(!s.ai(&["zoom"]).status.success());

    assert!(s.ai(&["note", "memory 0"]).status.success());
    let r = s.ai(&["zoom", "0+2"]);
    assert_eq!(r.status.code(), Some(1));
    assert_eq!(stderr(&r), "No line 0+2.\n");
    assert!(!s.ai(&["frobnicate"]).status.success());
}

#[test]
fn parallel_processes_lose_nothing() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    s.user_toml("[memory]\nsummarise-in-background = false\n");
    let p = 16;
    let kids: Vec<_> = (0..p)
        .map(|i| {
            s.cmd(s.path())
                .args(["note", &format!("parallel note {i}")])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut k in kids {
        assert!(k.wait().unwrap().success());
    }
    let all = s.memories();
    let mut texts: Vec<_> = all.iter().map(|m| m.text.clone()).collect();
    texts.sort();
    let mut want: Vec<_> = (0..p).map(|i| format!("parallel note {i}")).collect();
    want.sort();
    assert_eq!(texts, want);
    assert!(all.windows(2).all(|w| w[0].ts <= w[1].ts));
    let notes = fs::read_to_string(s.record().join("notes.jsonl")).unwrap();
    let numbers: Vec<u64> = notes
        .lines()
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(l).unwrap()["n"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(numbers, (0..p as u64).collect::<Vec<_>>());
}

#[test]
fn the_model_comes_from_the_session_transcript() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    let dir = s.path().join("home/.claude/projects/-started-elsewhere");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("sess-9.jsonl"),
        concat!(
            r#"{"type":"assistant","message":{"model":"claude-opus-5-5","role":"assistant"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":"run it"}}"#,
            "\n",
        ),
    )
    .unwrap();
    let r = s
        .cmd(s.path())
        .args(["note", "the model is found"])
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", "sess-9")
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", stderr(&r));
    assert_eq!(s.memories()[0].who.model, "claude-opus-5-5");
}

/// Claude Code sets `AI_AGENT` in the commands it runs, so a Codex session started inside one of
/// its sessions inherits it with the session's id.
#[test]
fn a_note_in_a_session_of_two_harnesses_is_saved_with_a_warning_and_no_agent() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    let both = |args: &[&str]| {
        s.cmd(s.path())
            .args(args)
            .env("CLAUDECODE", "1")
            .env("AI_AGENT", "claude-code_2-1-346_agent")
            .env("CLAUDE_CODE_SESSION_ID", "sess-1")
            .env("CODEX_THREAD_ID", "0199c0de-0001-7000-8000-00000000c0de")
            .output()
            .unwrap()
    };
    let r = both(&["note", "noted in a session of both"]);
    assert!(r.status.success(), "{}", stderr(&r));
    assert_eq!(stdout(&r), "Saved as 0.\n");
    assert_eq!(
        stderr(&r),
        "Both CLAUDE_CODE_SESSION_ID and CODEX_THREAD_ID are set, as when one harness's session \
         is started inside the other's, so ai cannot tell which session runs this command. This \
         note records no agent, model or session.\n"
    );
    let m = s.memories();
    assert_eq!(m[0].text, "noted in a session of both");
    assert_eq!(m[0].who, Who::default());
    let used = &usage(&s)[0];
    let told = ["cmd", "agent", "model", "session"].map(|k| &used[k]);
    assert_eq!(told, ["note", "-", "-", "-"], "nor does its usage record");

    let r = both(&["zoom", "0"]);
    assert!(r.status.success(), "{}", stderr(&r));
    assert_eq!(stderr(&r), "", "a read warns of nothing");
    let r = both(&["note", &"x".repeat(100_000)]);
    assert!(!r.status.success());
    assert!(!stderr(&r).contains("Both"), "no note, no warning");
}

#[test]
fn provenance_comes_from_the_cwd_and_env() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    let work = s.path().join("work");
    let sub = work.join("deep/er");
    fs::create_dir_all(&sub).unwrap();
    s.git(&work, &["init", "-q", "-b", "trunk"]);
    s.git(&work, &["commit", "-q", "--allow-empty", "-m", "c"]);
    s.git(
        &work,
        &["remote", "add", "origin", "git@github.com:acme/widget.git"],
    );
    let head = s.git(&work, &["rev-parse", "--short=12", "HEAD"]);
    let project = "project_01h455vb4pex5vsknk084sn02q";
    fs::write(
        work.join("ai.toml"),
        format!("[project]\nid = \"{project}\"\n"),
    )
    .unwrap();

    let r = s
        .cmd(&sub)
        .args(["note", "noted inside a repo"])
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", "sess-1")
        .env("AI_MODEL", "big model")
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", stderr(&r));
    let r = s
        .cmd(s.path())
        .args(["note", "noted outside any repo"])
        .env("CLAUDECODE", "1")
        .env("AI_AGENT", "pi")
        .env("AI_SESSION", "s2")
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", stderr(&r));

    let m = s.memories();
    let (a, b) = (&m[0], &m[1]);
    assert_eq!(
        (
            a.place.repo.as_str(),
            a.place.head.as_str(),
            a.place.branch.as_str()
        ),
        ("acme/widget", head.as_str(), "trunk")
    );
    assert_eq!(
        (
            a.who.agent.as_str(),
            a.who.model.as_str(),
            a.who.session.as_str()
        ),
        ("claude-code", "big_model", "sess-1")
    );
    assert_eq!(
        (
            b.place.repo.as_str(),
            b.place.head.as_str(),
            b.place.branch.as_str()
        ),
        ("", "", "")
    );
    assert_eq!(
        (
            b.who.agent.as_str(),
            b.who.model.as_str(),
            b.who.session.as_str()
        ),
        ("pi", "", "s2")
    );
    assert_eq!(
        (a.place.project.as_str(), b.place.project.as_str()),
        (project, "")
    );
    assert!(a.ts.len() == 16 && a.ts.ends_with('Z') && a.ts <= b.ts);

    s.git(&work, &["remote", "remove", "origin"]);
    s.cmd(&work)
        .args(["note", "noted in a repo with no remote"])
        .output()
        .unwrap();
    assert_eq!(s.memories()[2].place.repo, "work");

    let show = stdout(&s.ai(&["show", "0"]));
    for f in [
        "kind    note\n".into(),
        format!("origin  {}\n", a.origin),
        "repo    acme/widget\n".into(),
        format!("project {project}\n"),
        format!("head    {head}\n"),
        "branch  trunk\n".into(),
        "agent   claude-code\n".into(),
        "model   big_model\n".into(),
        "session sess-1\n".into(),
        "text    noted inside a repo\n".into(),
    ] {
        assert!(show.contains(&f), "{f:?} missing from:\n{show}");
    }
    let grep = |args: &[&str]| -> String {
        let r = s.ai(&[&["grep", "noted"], args].concat());
        let none = stdout(&r) == "No match.\n";
        assert_eq!(r.status.code(), Some(none.into()), "{}", stderr(&r));
        stdout(&r)
    };
    let first = |args: &[&str]| grep(args).lines().take(2).collect::<Vec<_>>().join("\n");
    let (ts, date) = (
        &a.ts,
        format!("{}-{}-{}", &a.ts[..4], &a.ts[4..6], &a.ts[6..8]),
    );
    assert_eq!(
        first(&[]),
        format!("{date}\n2|noted in a repo with no remote"),
        "newest first"
    );
    assert_eq!(
        first(&[
            "--repo",
            "acme/widget",
            "--time",
            "--fields",
            "origin,repo,kind"
        ]),
        format!(
            "{date}\n0|{}:{}|{}|acme/widget|note|noted inside a repo",
            &ts[9..11],
            &ts[11..13],
            a.origin
        )
    );
    let heads = |args: &[&str]| -> Vec<String> {
        grep(args)
            .lines()
            .filter(|l| *l != date)
            .map(|l| l.split(['|', ' ']).next().unwrap().to_string())
            .collect()
    };
    assert_eq!(heads(&["--repo", "acme/widget"]), ["0", "1"]);
    assert_eq!(heads(&["--repo", "work"]), ["2", "1"]);
    assert_eq!(heads(&["--agent", "pi"]), ["1", "1"]);
    assert_eq!(heads(&["--session", "SESS-1"]), ["0", "1"]);
    assert_eq!(heads(&["--origin", &a.origin]), ["2", "1", "0", "3"]);
    assert_eq!(grep(&["--origin", "NOPE"]), "No match.\n");
    assert_eq!(heads(&["--kind", "note"]), ["2", "1", "0", "3"]);
    assert_eq!(
        heads(&["--since", "2000-01-01", "--agent", "claude-code"]),
        ["0", "1"]
    );
    assert_eq!(grep(&["--agent", "pi", "--repo", "work"]), "No match.\n");
    assert_eq!(grep(&["--since", "2999-01-01"]), "No match.\n");
}

fn listing(root: &Path, skip: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(p) = stack.pop() {
        for e in fs::read_dir(p).unwrap() {
            let p = e.unwrap().path();
            if p == skip {
                continue;
            }
            let m = fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                stack.push(p.clone());
            }
            out.insert(p, (m.len(), m.modified().unwrap()));
        }
    }
    out
}

#[test]
fn nothing_is_written_outside_the_memory() {
    let s = Sandbox::new();
    let work = s.path().join("work");
    fs::create_dir(&work).unwrap();
    s.git(&work, &["init", "-q"]);
    s.git(&work, &["commit", "-q", "--allow-empty", "-m", "c"]);
    fs::write(
        work.join("ai.toml"),
        "[project]\nid = \"project_01h455vb4pex5vsknk084sn02q\"\n",
    )
    .unwrap();
    let seed = s.path().join("seed.txt");
    fs::write(&seed, "2020-01-01 an imported memory\n").unwrap();
    assert!(s.init().status.success());
    let before = listing(s.path(), &s.home());
    for args in [
        vec!["import", seed.to_str().unwrap()],
        vec!["note", "first"],
        vec!["note", "second"],
        vec!["view"],
        vec!["config"],
        vec!["grep", "first", "-t"],
        vec!["zoom", "0+2"],
        vec!["show", "0+2"],
    ] {
        let r = s.cmd(&work).args(&args).output().unwrap();
        assert!(
            r.status.code().is_some_and(|c| c <= 1) && stderr(&r).is_empty(),
            "{args:?}: {}",
            stderr(&r)
        );
    }
    s.committed();
    assert_eq!(listing(s.path(), &s.home()), before);
    assert_eq!(s.names(&s.home()), [".ai", "ai"]);
    assert_eq!(s.names(&s.home().join(".ai")), ["memory"]);
    assert_eq!(s.names(&s.home().join("ai")), [".git", "memory"]);
    assert_eq!(s.names(&s.record()), ["format", "notes.jsonl", "trees"]);
    assert_eq!(
        s.names(&s.machine()),
        ["origin", "usage.jsonl", "write.lock"]
    );
}

#[test]
fn a_broken_setting_stops_only_the_commands_that_read_it() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    assert!(s.ai(&["note", "a first note"]).status.success());
    let works = |args: &[&str]| {
        let r = s.ai(args);
        assert!(r.status.success(), "{args:?}: {}", stderr(&r));
    };
    let stops = |args: &[&str], says: &str| {
        let r = s.ai(args);
        let err = stderr(&r);
        assert!(!r.status.success() && err.contains(says), "{args:?}: {err}");
    };
    let reads: [&[&str]; 4] = [
        &["view"],
        &["note", "one more note"],
        &["grep", "note"],
        &["config"],
    ];

    s.user_toml("[threads.a]\nharness = \"pi\"\n\n[threads.c]\nworktree = \"\"\n");
    reads.into_iter().for_each(works);

    s.user_toml("[summariser]\nmodle = \"haiku\"\n");
    reads.into_iter().for_each(works);
    stops(&["build"], "modle");

    s.user_toml("[memory]\nnote-chars = 513\n");
    works(&["grep", "note"]);
    works(&["stats"]);
    for args in [&["view"][..], &["note", "x"], &["config"]] {
        stops(args, "is at most 512");
    }

    s.user_toml("[memory\n");
    works(&["grep", "note"]);
    for args in [&["view"][..], &["note", "x"], &["build"]] {
        stops(args, "unclosed table");
    }
}

/// An error on a stderr that is not a terminal is plain text: no frame, no lines of the file and
/// no colour, whatever the terminal the environment names.
#[test]
fn an_error_on_a_piped_stderr_has_no_escape_codes() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    s.user_toml("[memory\n");
    let r = s
        .cmd(s.path())
        .arg("view")
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .output()
        .unwrap();
    let err = stderr(&r);
    assert!(!r.status.success(), "{err}");
    assert_eq!(err, "~/.ai/ai.toml:1: unclosed table, expected `]`\n");
}

#[test]
fn a_projects_ai_toml_overrides_the_users_key_by_key() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    s.user_toml("[memory]\nnote-chars = 100\n\n[memory.view]\nlines = 50\n");
    let work = s.path().join("work");
    let sub = work.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(work.join("ai.toml"), "[memory]\nnote-chars = 10\n").unwrap();
    let config = |cwd: &Path| s.cmd(cwd).arg("config").output().unwrap();
    assert_eq!(
        stdout(&config(&sub)),
        "view.lines    50      how many lines view prints (default 96)\n\
         note-chars    10      the length a note aims for, in characters; 40 more are accepted (default 280)\n\
         source-levels 4       how many levels beneath a summary its writer is shown; 1 is the two texts it combines\n"
    );
    assert!(stdout(&config(s.path())).contains("note-chars    100 "));

    fs::write(work.join("ai.toml"), "[memory]\nnote-chars = 513\n").unwrap();
    let r = s.cmd(&sub).args(["note", "x"]).output().unwrap();
    let err = stderr(&r);
    assert!(!r.status.success(), "{err}");
    assert_eq!(
        err,
        format!(
            "{}:2: memory.note-chars: is at most 512: a note has to fit one line of the view\n",
            work.join("ai.toml").display()
        )
    );
    assert_eq!(s.memories().len(), 0);
}

#[test]
fn ai_home_moves_the_memory_the_threads_the_notes_and_the_settings_together() {
    let s = Sandbox::new();
    let (moved, work) = (s.path().join("moved"), s.path().join("work"));
    fs::create_dir_all(moved.join(".ai")).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(
        moved.join(".ai/ai.toml"),
        "[thread]\nsummarise-in-background = false\n\n[memory.view]\nlines = 50\n",
    )
    .unwrap();
    let ai = |args: &[&str]| {
        let r = s
            .bin(&work)
            .env("AI_HOME", &moved)
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "{args:?}: {}", stderr(&r));
        stdout(&r)
    };
    s.git(&work, &["init", "-q"]);
    ai(&["init", "--harness", "claude"]);
    assert_eq!(ai(&["memory", "note", "a moved note"]), "Saved as 0.\n");
    ai(&["thread", "new", "dev"]);
    let add = ["notes", "add", "a.b", "A claim.", "--title", "T"];
    ai(&[&add[..], &["--confidence", "verified"]].concat());
    assert!(ai(&["memory", "config"]).starts_with("view.lines    50 "));
    let repo = moved.join("ai");
    committed(&repo);

    assert_eq!(s.names(&repo), [".git", "memory", "projects"]);
    assert_eq!(s.names(&moved.join(".ai")), ["ai.toml", "memory", "notes"]);
    assert_eq!(
        fs::read_to_string(moved.join(".ai/ai.toml")).unwrap(),
        "[thread]\nsummarise-in-background = false\nharness = \"claude\"\n\n[memory.view]\nlines = 50\n",
        "the harness is written into the moved home's settings"
    );
    assert!(repo.join("projects/work/threads/dev").is_dir());
    let notes = fs::read_to_string(repo.join("memory/notes.jsonl")).unwrap();
    assert!(notes.contains("a moved note"), "{notes}");
    assert_eq!(
        s.git(&repo, &["show", "HEAD:memory/notes.jsonl"]),
        notes.trim_end()
    );
    let log = s.git(&repo, &["log", "--format=%s"]);
    // The commit of the memory's init can carry the note too, leaving the note's own ask nothing.
    assert!(
        log.contains("memory: ") && log.contains("ai thread new dev"),
        "{log}"
    );
    assert_eq!(
        s.git(&moved.join(".ai/notes"), &["log", "--format=%s"]),
        "add a.b"
    );
    assert!(!s.home().join("ai").exists() && !s.home().join(".ai").exists());
}

#[test]
fn without_ai_home_the_stores_and_the_settings_are_in_home() {
    let s = Sandbox::new();
    s.user_toml("[memory.view]\nlines = 50\n");
    let moved = s.path().join("moved");
    fs::create_dir_all(moved.join(".ai")).unwrap();
    fs::write(moved.join(".ai/ai.toml"), "[memory.view]\nlines = 60\n").unwrap();
    let run = |moves: bool, args: &[&str]| {
        let mut c = s.bin(s.path());
        if args != ["init"] {
            c.arg("memory");
        }
        if moves {
            c.env("AI_HOME", &moved);
        } else {
            c.env_remove("AI_HOME");
        }
        let r = c.args(args).output().unwrap();
        assert!(r.status.success(), "{args:?}: {}", stderr(&r));
        stdout(&r)
    };
    run(false, &["init"]);
    assert_eq!(run(false, &["note", "at home"]), "Saved as 0.\n");
    assert!(run(false, &["config"]).starts_with("view.lines    50 "));
    run(true, &["init"]);
    assert!(run(true, &["config"]).starts_with("view.lines    60 "));
    s.committed();
    committed(&moved.join("ai"));

    assert_eq!(s.names(&s.home()), [".ai", "ai"]);
    assert_eq!(s.names(&s.home().join(".ai")), ["ai.toml", "memory"]);
    let notes = fs::read_to_string(s.record().join("notes.jsonl")).unwrap();
    assert!(notes.contains("at home"), "{notes}");
    assert_eq!(
        s.names(&moved.join("ai/memory")),
        ["format"],
        "the note stays at home"
    );
}

#[test]
fn an_empty_or_relative_ai_home_is_refused_before_anything_is_written() {
    let s = Sandbox::new();
    let work = s.path().join("work");
    fs::create_dir(&work).unwrap();
    fs::write(
        work.join("ai.toml"),
        "[project]\nid = \"project_01h455vb4pex5vsknk084sn02q\"\n",
    )
    .unwrap();
    let before = listing(s.path(), &s.path().join("none"));
    let empty = "AI_HOME is empty: set it to an absolute path, or unset it.\n";
    let relative = |v: &str| {
        format!("AI_HOME is '{v}', a relative path: set it to an absolute path, or unset it.\n")
    };
    let add = [
        "notes",
        "add",
        "a",
        "x",
        "--title",
        "T",
        "--confidence",
        "verified",
    ];
    for (value, says) in [
        ("", empty.to_string()),
        ("moved", relative("moved")),
        ("./moved", relative("./moved")),
    ] {
        for args in [
            &["memory", "note", "x"][..],
            &["memory", "grep", "x"],
            &["view"],
            &add,
            &["notes", "grep", "x"],
            &["init"],
            &["thread", "new", "dev"],
            &["thread", "list"],
            &["resume", "dev"],
            &["backup", "status"],
            &["convert"],
        ] {
            let r = s
                .bin(&work)
                .env("AI_HOME", value)
                .args(args)
                .output()
                .unwrap();
            // A grep exits 2 on an error, as grep does.
            let status = if args.contains(&"grep") { 2 } else { 1 };
            assert_eq!(
                (r.status.code(), stdout(&r), stderr(&r)),
                (Some(status), String::new(), says.clone()),
                "AI_HOME={value:?} {args:?}"
            );
        }
    }
    assert_eq!(listing(s.path(), &s.path().join("none")), before);
}

fn usage(s: &Sandbox) -> Vec<serde_json::Value> {
    fs::read_to_string(s.machine().join("usage.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn every_command_logs_one_usage_line() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    assert!(!s.machine().join("usage.jsonl").exists());
    let work = s.path().join("work");
    fs::create_dir(&work).unwrap();
    s.git(&work, &["init", "-q", "-b", "trunk"]);
    s.git(&work, &["commit", "-q", "--allow-empty", "-m", "c"]);
    s.git(
        &work,
        &["remote", "add", "origin", "git@github.com:acme/widget.git"],
    );
    let by = |args: &[&str], session: &str| {
        s.cmd(&work)
            .args(args)
            .env("AI_AGENT", "pi")
            .env("AI_MODEL", "m1")
            .env("AI_SESSION", session)
            .output()
            .unwrap()
    };
    for (args, session) in [
        (&["view"][..], "s1"),
        (&["note", "a noted memory"], "s1"),
        (&["note", "two\nlines"], "s1"),
        (&["zoom", "0", "--time", "--fields", "repo"], "s1"),
        (&["zoom", "9"], "s1"),
        (&["grep", "it's", "-t", "-m", "3"], "s1"),
        (&["show", "0"], "s2"),
    ] {
        by(args, session);
    }
    let log = usage(&s);
    let fields = |k: &str| -> Vec<String> {
        log.iter()
            .map(|u| match &u[k] {
                serde_json::Value::String(v) => v.clone(),
                v => v.to_string(),
            })
            .collect()
    };
    assert_eq!(
        fields("cmd"),
        ["view", "note", "note", "zoom", "zoom", "grep", "show"]
    );
    assert_eq!(
        fields("args"),
        [
            "[]",
            "[]",
            "[]",
            r#"["0","--time","--fields","repo"]"#,
            r#"["9"]"#,
            r#"["it's","-t","-m","3"]"#,
            r#"["0"]"#
        ]
    );
    assert_eq!(
        fields("ok"),
        ["true", "true", "false", "true", "false", "true", "true"]
    );
    assert_eq!(log[4]["error"], "No line 9.");
    assert!(log[2]["error"].as_str().unwrap().contains("one line"));
    assert!(log[0].get("error").is_none());
    assert_eq!(log[1]["lines"], 1);
    assert_eq!(log[1]["bytes"], "Saved as 0.\n".len());
    assert_eq!(log[6]["lines"], 12);
    assert_eq!(log[4]["bytes"], 0);
    for (k, v) in [
        ("agent", "pi"),
        ("model", "m1"),
        ("repo", "acme/widget"),
        ("branch", "trunk"),
    ] {
        assert!(fields(k).iter().all(|f| f == v), "{k}: {:?}", fields(k));
    }
    assert_eq!(fields("session")[5..], ["s1", "s2"]);
    let ts = |t: &String| t.len() == 16 && t[8..9] == *"T" && t.ends_with('Z');
    assert!(fields("ts").iter().all(ts), "{:?}", fields("ts"));

    common::cmd_snapshot!(
        s.cmd(s.path())
            .args(["stats", "--since", "2020-01-01", "--by", "agent"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    Since [DATE], UTC.
    agent  view  note  zoom  grep index  show
    pi        1     1     1     1     0     1
    all       1     1     1     1     0     1

    2 sessions, 1 woke.
    Per woken session: 1.0 notes, 1.0 zooms, 1.0 greps, 0.0 indexes, 0.0 shows.
    Of these, 100% noted, 100% zoomed, 100% grepped, 0% indexed, 0% showed.
    Failed: 1 note, 1 zoom.

    ----- stderr -----
    "
    );
    assert_eq!(usage(&s).last().unwrap()["cmd"], "stats");
    assert_eq!(
        usage(&s).last().unwrap()["args"],
        serde_json::json!(["--since", "2020-01-01", "--by", "agent"])
    );
}

#[test]
fn grep_reads_patterns_and_flags_as_gnu_grep() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    for n in [
        "alpha one",
        "beta two",
        "abab twice",
        "Gamma three",
        "omega four",
    ] {
        assert!(s.ai(&["note", n]).status.success());
    }
    let ids = |args: &[&str]| -> (Option<i32>, Vec<String>) {
        let r = s.ai(&[&["grep"][..], args].concat());
        let ids = stdout(&r)
            .lines()
            .filter_map(|l| l.split_once('|').map(|(id, _)| id.to_string()))
            .collect();
        (r.status.code(), ids)
    };
    let found = |ids: &[&str]| (Some(0), ids.iter().map(|i| i.to_string()).collect());
    let none = (Some(1), Vec::new());
    assert_eq!(ids(&[r"one\|two"]), found(&["1", "0"]), "\\| alternates");
    assert_eq!(ids(&["one|two"]), none, "a bare | is itself");
    assert_eq!(ids(&["-E", "one|two"]), found(&["1", "0"]));
    assert_eq!(ids(&[r"\(ab\)\{2\}"]), found(&["2"]));
    assert_eq!(ids(&["-E", "(ab){2}"]), found(&["2"]));
    assert_eq!(ids(&["-e", "one", "-e", "four"]), found(&["4", "0"]));
    assert_eq!(ids(&["-F", "a.p"]), none);
    assert_eq!(ids(&["gamma"]), none, "case matters");
    assert_eq!(ids(&["-i", "gamma"]), found(&["3"]));
    assert_eq!(ids(&["-w", "ab"]), none);
    assert_eq!(ids(&["-w", "abab"]), found(&["2"]));
    assert_eq!(ids(&["-n", "^beta"]), found(&["1"]), "-n changes nothing");
    assert_eq!(ids(&["abab", "-A", "1"]), found(&["2", "3"]));
    assert_eq!(ids(&["abab", "-B", "1"]), found(&["1", "2"]));
    assert_eq!(ids(&["abab", "-C", "1", "-A", "0"]), found(&["1", "2"]));
    assert_eq!(ids(&["-e", "one", "-e", "four", "-m", "1"]), found(&["4"]));
    let count = |args: &[&str]| stdout(&s.ai(&[&["grep", "-c"][..], args].concat()));
    assert_eq!(count(&[r"one\|four"]), "2 matches.\n");
    assert_eq!(count(&[r"one\|four", "-m", "1"]), "1 match.\n");
    let r = s.ai(&["grep", "nothing here"]);
    assert_eq!(
        (r.status.code(), stdout(&r)),
        (Some(1), "No match.\n".into())
    );
    for (args, err) in [
        (
            &["-P", "x"][..],
            "There are no Perl regexes (-P) here: use -E for an extended regex.\n",
        ),
        (&[r"\(a"], "Unmatched ( or \\(\n"),
        (&[r"\(a\)\1"], "Back-references (\\1) aren't supported.\n"),
    ] {
        let r = s.ai(&[&["grep"][..], args].concat());
        assert_eq!(
            (r.status.code(), stderr(&r)),
            (Some(2), err.into()),
            "{args:?}"
        );
    }
    assert_eq!(s.ai(&["grep", "-E", "-F", "x"]).status.code(), Some(2));
    let r = s.ai(&["grep", r"\d"]);
    assert_eq!(stderr(&r), "warning: stray \\ before d\n");
    for cmd in ["memory", "notes", "thread"] {
        let help = s
            .bin(s.path())
            .args([cmd, "grep", "--help"])
            .output()
            .unwrap();
        let help = stdout(&help)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for said in [
            "at most 20,000 bytes",
            "Don't pipe it through head, tail or grep.",
            "-m, --max-count <N>",
            "-A, --after-context <N>",
            "-B, --before-context <N>",
            "-C, --context <N>",
            "-c, --count",
            "-m and -c count matches, and -A, -B and -C count",
        ] {
            assert!(help.contains(said), "ai {cmd} grep: {said}: {help}");
        }
        assert!(!help.contains("-s,") && !help.contains("-o,"), "{help}");
    }
}

#[test]
fn parallel_reads_log_whole_lines() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    assert!(s.ai(&["note", "one memory"]).status.success());
    let p = 16;
    let pattern = "p".repeat(10_000);
    let kids: Vec<_> = (0..p)
        .map(|_| {
            s.cmd(s.path())
                .args(["grep", &pattern])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut k in kids {
        assert_eq!(k.wait().unwrap().code(), Some(1), "matches nothing");
    }
    let log = usage(&s);
    assert_eq!(log.len(), p + 1);
    assert!(log[1..].iter().all(|u| u["args"][0] == pattern.as_str()));
}

#[test]
fn an_unwritable_usage_log_fails_nothing() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    fs::create_dir(s.machine().join("usage.jsonl")).unwrap();
    let r = s.ai(&["note", "still saved"]);
    assert!(r.status.success() && stderr(&r).is_empty());
    let r = s.ai(&["view"]);
    assert!(r.status.success() && stdout(&r).contains("still saved"));
}

#[test]
fn a_closed_pipe_is_quiet() {
    let s = Sandbox::new();
    s.init();
    let seed = s.path().join("seed.txt");
    let lines: String = (0..5000)
        .map(|i| format!("2020-01-01 memory number {i} padded to make the output long enough\n"))
        .collect();
    fs::write(&seed, lines).unwrap();
    s.ai(&["import", seed.to_str().unwrap()]);
    let mut child = s
        .cmd(s.path())
        .args(["grep", "memory"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let r = child.wait_with_output().unwrap();
    assert!(r.status.success(), "{:?}", r.status);
    assert_eq!(stderr(&r), "");
}

#[test]
fn a_closed_pipe_is_quiet_for_every_command() {
    let s = Sandbox::new();
    let project = s.path().join("project");
    fs::create_dir(&project).unwrap();
    s.git(&project, &["init", "-q"]);
    let mut child = s
        .bin(&project)
        .arg("init")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let r = child.wait_with_output().unwrap();
    assert!(r.status.success(), "{:?}", r.status);
    assert_eq!(stderr(&r), "");
    assert!(project.join("ai.toml").exists());
}

#[test]
fn the_api_backend_without_its_key_fails_before_building() {
    let s = Sandbox::new();
    s.user_toml("[memory]\nsummarise-in-background = false\n");
    assert!(s.init().status.success());
    for i in 0..2 {
        s.ai(&["note", &format!("note {i} {}", "z".repeat(250))]);
    }
    s.user_toml("[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n");
    let r = s.cmd(s.path()).arg("build").output().unwrap();
    assert!(!r.status.success());
    assert!(
        stderr(&r).contains("Set DEEPSEEK_API_KEY to your deepseek API key"),
        "{}",
        stderr(&r)
    );
    let st = Store::open(&s.user()).unwrap();
    assert!(
        st.snapshot()
            .unwrap()
            .node(Coord::new(1, 0))
            .unwrap()
            .is_none()
    );
}

/// A fake `claude`: answers every stream-json message with a fixed result.
const FAKE_CLAUDE: &str = "while read -r line; do
  printf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"<summary>a fake summary</summary>\",\"stop_reason\":\"end_turn\",\"session_id\":\"fake-sess\"}'
done
";

#[test]
fn a_note_is_summarised_in_the_background() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    let path = s.fake_claude(FAKE_CLAUDE);
    for i in 0..2 {
        let r = s
            .cmd(s.path())
            .args(["note", &format!("note {i} {}", "z".repeat(250))])
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", stderr(&r));
        assert_eq!(stdout(&r), format!("Saved as {i}.\n"));
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let st = Store::open(&s.user()).unwrap();
        if let Some(n) = st.snapshot().unwrap().node(Coord::new(1, 0)).unwrap() {
            assert_eq!(
                (
                    n.text.as_str(),
                    n.who.agent.as_str(),
                    n.who.model.as_str(),
                    n.who.session.as_str(),
                    n.origin.as_str()
                ),
                (
                    "a fake summary",
                    "claude-code",
                    "sonnet",
                    "fake-sess",
                    st.origin()
                )
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no summariser: {}",
            fs::read_to_string(s.machine().join("summarise.log")).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(50));
    }
    let r = s
        .cmd(s.path())
        .arg("build")
        .env("PATH", &path)
        .output()
        .unwrap();
    let out = stdout(&r);
    assert!(
        out == "Nothing to build.\n" || out.starts_with("A compactor is already running"),
        "{out}"
    );
}

#[test]
fn a_note_tells_of_a_summariser_that_cannot_start() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    let note = |i: usize| {
        s.cmd(s.path())
            .args(["note", &format!("note {i} {}", "z".repeat(250))])
            .output()
            .unwrap()
    };
    s.ai(&["note", &format!("note 0 {}", "z".repeat(250))]);
    for (i, (toml, says)) in [
        (
            "[summariser]\nbackend = \"api\"\nmodel = \"sonnet\"\n",
            "names no provider",
        ),
        ("[summariser]\nnosuch = 1\n", "unknown field `nosuch`"),
    ]
    .into_iter()
    .enumerate()
    {
        let i = i + 1;
        s.user_toml(toml);
        let r = note(i);
        assert!(r.status.success(), "{}", stderr(&r));
        assert_eq!(stdout(&r), format!("Saved as {i}.\n"));
        let err = stderr(&r);
        assert!(
            err.starts_with(
                "No summariser started, so summaries stay out of date until this is fixed: "
            ),
            "{err}"
        );
        assert!(err.contains(says), "{err}");
    }
    assert!(!s.machine().join("summarise.log").exists());
    let r = s.ai(&["view"]);
    assert!(r.status.success());
    assert_eq!(stderr(&r), "");
}

#[test]
fn a_build_that_finds_another_at_work_runs_no_key_s_command() {
    let s = Sandbox::new();
    s.user_toml("[memory]\nsummarise-in-background = false\n");
    assert!(s.init().status.success());
    for i in 0..2 {
        s.ai(&["note", &format!("note {i} {}", "z".repeat(250))]);
    }
    let ran = s.path().join("ran");
    s.user_toml(&format!(
        "[summariser]\nbackend = \"api\"\nmodel = \"heabsy/qwen38\"\n\n[summariser.key-commands]\nheabsy = \"touch '{}'; exit 1\"\n",
        ran.display()
    ));
    let lock = Store::open(&s.user()).unwrap().try_lock().unwrap();
    assert!(lock.is_some());
    let r = s.ai(&["build"]);
    assert!(r.status.success(), "{}", stderr(&r));
    assert!(
        stdout(&r).contains("A compactor is already running"),
        "{}",
        stdout(&r)
    );
    assert!(!ran.exists(), "the key's command ran behind another build");
    drop(lock);

    let r = s.ai(&["build"]);
    assert!(!r.status.success());
    assert!(
        stderr(&r).contains("` failed: exit status: 1."),
        "{}",
        stderr(&r)
    );
    assert!(ran.exists());
}

#[test]
fn a_record_of_another_format_is_refused_before_any_write() {
    let s = Sandbox::new();
    assert!(s.init().status.success());
    assert!(s.ai(&["note", "written by this ai"]).status.success());
    let notes = fs::read(s.record().join("notes.jsonl")).unwrap();
    for (format, said) in [
        (
            "5",
            "This memory store is format 5; this ai reads up to 4. Upgrade ai.\n",
        ),
        (
            "3",
            "This memory store is format 3, which this ai does not read.\n",
        ),
    ] {
        fs::write(s.record().join("format"), format!("{format}\n")).unwrap();
        for args in [&["note", "x"][..], &["view"], &["build"], &["show", "0"]] {
            let r = s.ai(args);
            assert_eq!(
                (r.status.success(), stderr(&r).as_str()),
                (false, said),
                "{args:?}"
            );
        }
        let r = s.init();
        assert_eq!((r.status.success(), stderr(&r).as_str()), (false, said));
        assert_eq!(fs::read(s.record().join("notes.jsonl")).unwrap(), notes);
    }
}

/// A fake `claude` writing summaries: a scope line, a blank line, a gist.
const FAKE_SUMMARIES: &str = "while read -r line; do
  printf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"a fake scope\\n\\na fake gist\",\"stop_reason\":\"end_turn\"}'
done
";

#[test]
fn a_note_from_stdin_is_summarised_in_the_background() {
    let s = Sandbox::new();
    let path = s.fake_claude(FAKE_SUMMARIES);
    let mut child = common::ai(s.path())
        .args([
            "notes",
            "add",
            "physics.qm",
            "--title",
            "Decoherence explains collapse",
        ])
        .args(["--confidence", "verified"])
        .env("AI_NOTES_SUMMARISE", "1")
        .env("PATH", &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"Decoherence explains apparent collapse.\n")
        .unwrap();
    let r = child.wait_with_output().unwrap();
    assert!(r.status.success(), "{}", stderr(&r));
    assert!(stdout(&r).starts_with("Saved as "), "{}", stdout(&r));
    let notes = s.path().join("home/.ai/notes");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let log = s.git(&notes, &["log", "--format=%s"]);
        if log == "summary physics\nsummary physics.qm\nadd physics.qm" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "{log}\nsummarise.log: {}",
            fs::read_to_string(notes.join(".git/summarise.log")).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(50));
    }
    let sum = fs::read_to_string(notes.join("physics/qm/_summary.md")).unwrap();
    assert!(sum.ends_with("---\na fake scope\n\na fake gist\n"), "{sum}");
    assert_eq!(s.git(&notes, &["status", "--porcelain"]), "");
}

/// A format-3 memory as `refs/ai/memory` of a bundle, written by the format-3 store that
/// `fixtures/memory-v3.sh` builds.
const V3: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/memory-v3.bundle"
);

/// What that store printed from [`V3`]: each a `$ <args of ai memory>` line, then the output.
const V3_PRINTED: [&str; 6] = [
    include_str!("fixtures/memory-v3/view"),
    include_str!("fixtures/memory-v3/grep"),
    include_str!("fixtures/memory-v3/zoom-note"),
    include_str!("fixtures/memory-v3/show-note"),
    include_str!("fixtures/memory-v3/zoom-summary"),
    include_str!("fixtures/memory-v3/show-summary"),
];

#[test]
fn the_memory_converted_from_its_ref_reads_as_the_format_3_store_printed_it() {
    let s = Sandbox::new();
    let repo = s.home().join("ai");
    s.git(s.path(), &["init", "-q", repo.to_str().unwrap()]);
    s.git(&repo, &["fetch", "-q", V3, "refs/ai/memory:refs/ai/memory"]);
    let refused = "Your memory is still in refs/ai/memory of ~/ai, where an earlier ai kept it; \
                   this ai keeps it in ~/ai/memory. To move it there, run: ai convert\n";
    for args in [&["memory", "view"][..], &["init"]] {
        let r = s.bin(s.path()).args(args).output().unwrap();
        assert_eq!(
            (r.status.code(), stdout(&r), stderr(&r)),
            (Some(1), String::new(), refused.to_string()),
            "{args:?}"
        );
    }
    assert!(!repo.join("memory").exists());

    let convert = || common::ai(s.path()).arg("convert").output().unwrap();
    let r = convert();
    assert!(r.status.success(), "{}", stderr(&r));
    let said = stdout(&r);
    assert!(
        said.starts_with(
            "memory: converted 160 notes and 3 trees (tree 1: 255 summaries, tree 2: 318 \
             summaries, tree 3: 318 summaries) from refs/ai/memory of ~/ai to ~/ai/memory.\n  \
             refs/ai/memory is unchanged, and no longer read: its commits keep the memory's \
             history.\n"
        ),
        "{said}"
    );
    let tip = s.git(&repo, &["rev-parse", "refs/ai/memory"]);
    let r = convert();
    assert_eq!((r.status.code(), stderr(&r)), (Some(0), String::new()));
    let said = stdout(&r);
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 2, "{said}");
    assert_eq!(
        lines[0],
        "memory: already converted to ~/ai/memory, which holds notes."
    );
    assert!(
        lines[1].ends_with(": not a project (no ai.toml with a project id), nothing to convert."),
        "{said}"
    );
    assert_eq!(s.git(&repo, &["rev-parse", "refs/ai/memory"]), tip);

    for printed in V3_PRINTED {
        let (command, want) = printed.split_once('\n').unwrap();
        let args: Vec<&str> = command.strip_prefix("$ ").unwrap().split(' ').collect();
        let r = s
            .cmd(s.path())
            .env("TZ", "UTC")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(
            (r.status.code(), stderr(&r)),
            (Some(0), String::new()),
            "{args:?}"
        );
        assert_eq!(stdout(&r), want, "{args:?}");
    }
}
