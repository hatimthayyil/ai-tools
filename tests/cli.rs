use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

use ai_tools::{
    config::Homes,
    memory::{Coord, Message, REF, Site, Store},
};
use tempfile::TempDir;

const ISOLATE: [&str; 20] = [
    "AI_MEMORY_DIR",
    "AI_NOTES_DIR",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "AI_AGENT",
    "AI_MODEL",
    "AI_SESSION",
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "GIT_DIR",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "EMAIL",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
];

struct Sandbox {
    tmp: TempDir,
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

    fn store(&self) -> PathBuf {
        self.path().join("m")
    }

    fn isolate(&self, c: &mut Command) {
        let home = self.path().join("home");
        c.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_CACHE_HOME", home.join(".cache"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", self.path().parent().unwrap());
        for k in ISOLATE {
            c.env_remove(k);
        }
        c.env("AI_MEMORY_SUMMARISE", "0")
            .env("AI_NOTES_SUMMARISE", "0");
    }

    fn cmd(&self, cwd: &Path, store: Option<&Path>) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ai"));
        self.isolate(&mut c);
        c.current_dir(cwd).arg("memory");
        if let Some(d) = store {
            c.env("AI_MEMORY_DIR", d);
        }
        c
    }

    /// Writes `text` as the user's `ai.toml`.
    fn user_toml(&self, text: &str) {
        let d = self.path().join("home/.ai");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("ai.toml"), text).unwrap();
    }

    fn ai(&self, args: &[&str]) -> Output {
        self.ai_at(&self.store(), args)
    }

    fn ai_at(&self, d: &Path, args: &[&str]) -> Output {
        self.cmd(self.path(), Some(d)).args(args).output().unwrap()
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut c = Command::new("git");
        self.isolate(&mut c);
        let r = c
            .current_dir(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@t"])
            .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "git {args:?}: {}", text(&r.stderr));
        text(&r.stdout).trim_end().to_string()
    }

    fn store_git(&self, args: &[&str]) -> String {
        self.git_at(&self.store(), args)
    }

    fn git_at(&self, d: &Path, args: &[&str]) -> String {
        let dir = format!("--git-dir={}", d.display());
        self.git(self.path(), &[&[dir.as_str()], args].concat())
    }

    fn memories(&self) -> Vec<Message> {
        let st = Store::open(&Site::whole(&self.store())).unwrap();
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
        let path = std::env::var("PATH").unwrap();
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

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl Sandbox {
    fn home(&self) -> PathBuf {
        self.path().join("home")
    }

    /// The user's memory in this sandbox's home.
    fn user(&self) -> Site {
        Site::User(Homes::at(&self.home()))
    }

    /// Runs `ai memory args` against the user's memory.
    fn mine(&self, args: &[&str]) -> Output {
        self.cmd(self.path(), None).args(args).output().unwrap()
    }

    /// Runs `ai convert args` outside any project.
    fn convert(&self, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ai"));
        self.isolate(&mut c);
        c.current_dir(self.path())
            .arg("convert")
            .args(args)
            .output()
            .unwrap()
    }

    /// Runs git on the user's repository, `~/ai`.
    fn user_git(&self, args: &[&str]) -> String {
        self.git(&self.home().join("ai"), args)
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
        let r = s.mine(args);
        // A grep exits 2 on an error, as grep does.
        let status = if args[0] == "grep" { 2 } else { 1 };
        assert_eq!(r.status.code(), Some(status), "{args:?}");
        assert_eq!(
            text(&r.stderr),
            "No memory at ~/ai.\nTo create one, run: ai memory init\n\
             To use an existing one, point AI_MEMORY_DIR at it.\n"
        );
    }
    assert!(!repo.exists() && !machine.exists());

    let r = s.mine(&["init"]);
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert!(text(&r.stdout).starts_with("Created ~/ai: your memory."));
    assert_eq!(s.user_git(&["rev-parse", "--is-bare-repository"]), "false");
    assert_eq!(s.user_git(&["for-each-ref", "--format=%(refname)"]), "");
    let r = s.mine(&["view"]);
    assert!(r.status.success() && text(&r.stdout).contains("No memories yet"));
    let r = s.mine(&["init"]);
    assert!(text(&r.stdout).starts_with("Found ~/ai: 0 messages."));
}

#[test]
fn a_memory_from_another_machine_is_taken_up_by_init_alone() {
    let s = Sandbox::new();
    let machine = s.home().join(".ai/memory");
    assert!(s.mine(&["init"]).status.success());
    assert!(s.mine(&["note", "from elsewhere"]).status.success());
    let origin = fs::read_to_string(machine.join("origin")).unwrap();
    fs::remove_dir_all(&machine).unwrap();

    for args in [&["view"][..], &["note", "from here"]] {
        let r = s.mine(args);
        assert_eq!(r.status.code(), Some(1), "{args:?}");
        assert!(text(&r.stderr).starts_with("No memory at ~/ai.\n"));
    }
    assert!(!machine.exists());

    let r = s.mine(&["init"]);
    assert!(text(&r.stdout).starts_with("Found ~/ai: 1 message."));
    assert_eq!(
        text(&s.mine(&["note", "from here"]).stdout),
        "Saved as 1.\n"
    );
    assert!(text(&s.mine(&["view"]).stdout).contains("from elsewhere"));
    assert_ne!(fs::read_to_string(machine.join("origin")).unwrap(), origin);
}

#[test]
fn the_users_memory_is_a_ref_of_the_users_repository_and_this_machines_files_stay_out_of_it() {
    let s = Sandbox::new();
    let (repo, machine) = (s.home().join("ai"), s.home().join(".ai/memory"));
    assert!(s.mine(&["init"]).status.success());
    let path = s.fake_claude(FAKE_CLAUDE);
    for i in 0..2 {
        let r = s
            .cmd(s.path(), None)
            .args(["note", &format!("note {i} {}", "z".repeat(250))])
            .env("AI_MEMORY_SUMMARISE", "1")
            .env("PATH", &path)
            .output()
            .unwrap();
        assert_eq!(text(&r.stdout), format!("Saved as {i}.\n"));
    }
    let usage = || fs::read_to_string(machine.join("usage.jsonl")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !usage().contains("\"cmd\":\"build\"") {
        assert!(
            Instant::now() < deadline,
            "no summariser: {}",
            fs::read_to_string(machine.join("summarise.log")).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(50));
    }

    let summary = Store::open(&s.user())
        .unwrap()
        .snapshot()
        .unwrap()
        .node(Coord::new(1, 0))
        .unwrap();
    assert_eq!(summary.unwrap().text, "a fake summary");
    assert_eq!(s.user_git(&["for-each-ref", "--format=%(refname)"]), REF);
    assert_eq!(
        s.user_git(&["ls-tree", "--name-only", REF]),
        "format\nlog\ntrees"
    );
    assert_eq!(s.names(&repo), [".git"], "nothing is checked out");
    assert!(!repo.join(".git/index").exists(), "no index is written");
    assert_eq!(s.user_git(&["status", "--porcelain"]), "");

    assert_eq!(
        s.names(&machine),
        [
            "calls",
            "compact.lock",
            "origin",
            "summarise.log",
            "usage.jsonl"
        ]
    );
    let git = s.names(&repo.join(".git"));
    for name in s.names(&machine) {
        assert!(!git.contains(&name), "{name} is in the repository");
    }
    let origin = fs::read_to_string(machine.join("origin")).unwrap();
    assert_eq!(Store::open(&s.user()).unwrap().origin(), origin.trim());
    assert!(usage().contains("\"cmd\":\"note\""));
}

#[test]
fn memories_are_written_beside_the_commits_of_the_users_repository_and_survive_its_gc() {
    let s = Sandbox::new();
    let repo = s.home().join("ai");
    fs::create_dir_all(repo.join("projects/p")).unwrap();
    s.git(&repo, &["init", "-q"]);
    fs::write(repo.join("projects/p/id"), "p\n").unwrap();
    s.user_git(&["add", "."]);
    s.user_git(&["commit", "-q", "-m", "a thread"]);
    let head = s.user_git(&["rev-parse", "HEAD"]);

    let r = s.mine(&["note", "before init"]);
    assert!(
        text(&r.stderr).starts_with("No memory at ~/ai.\nTo create one, run: ai memory init\n")
    );
    assert!(!s.home().join(".ai/memory").exists());
    assert!(text(&s.mine(&["init"]).stdout).starts_with("Created ~/ai: your memory."));
    assert_eq!(
        text(&s.mine(&["note", "before the gc"]).stdout),
        "Saved as 0.\n"
    );
    s.user_git(&["gc", "-q", "--prune=now"]);
    assert!(
        !repo.join(".git").join(REF).exists(),
        "the gc packed the memory's ref"
    );
    assert_eq!(
        text(&s.mine(&["note", "after the gc"]).stdout),
        "Saved as 1.\n"
    );
    s.user_git(&["pack-refs", "--all", "--prune"]);
    assert_eq!(
        text(&s.mine(&["note", "packed again"]).stdout),
        "Saved as 2.\n"
    );

    let view = text(&s.mine(&["view"]).stdout);
    for note in ["before the gc", "after the gc", "packed again"] {
        assert!(view.contains(note), "{view}");
    }
    assert_eq!(s.user_git(&["rev-list", "--count", REF]), "3");
    assert_eq!(s.user_git(&["rev-parse", "HEAD"]), head);
    assert_eq!(s.user_git(&["status", "--porcelain"]), "");
    s.user_git(&["fsck", "--strict"]);
}

#[test]
fn memories_written_while_the_users_repository_commits_and_runs_ais_gc_lose_nothing() {
    let s = Sandbox::new();
    let repo = s.home().join("ai");
    s.git(s.path(), &["init", "-q", repo.to_str().unwrap()]);
    assert!(s.mine(&["init"]).status.success());
    assert_eq!(
        text(&s.mine(&["note", "the first"]).stdout),
        "Saved as 0.\n"
    );
    let p = 16;
    let mut kids: Vec<_> = (0..p)
        .map(|i| {
            s.cmd(s.path(), None)
                .args(["note", &format!("parallel note {i}")])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut commits = 0;
    while kids.iter_mut().any(|k| k.try_wait().unwrap().is_none()) || commits < 3 {
        fs::write(repo.join("thread"), format!("{commits}\n")).unwrap();
        s.user_git(&["add", "thread"]);
        s.user_git(&["commit", "-q", "-m", "a thread"]);
        s.user_git(&["gc", "-q"]);
        commits += 1;
    }
    for k in kids {
        let r = k.wait_with_output().unwrap();
        assert!(r.status.success(), "{}", text(&r.stderr));
    }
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
    assert_eq!(
        s.user_git(&["rev-list", "--count", "HEAD"]),
        commits.to_string()
    );
    assert_eq!(s.user_git(&["status", "--porcelain"]), "");
    s.user_git(&["fsck", "--strict"]);
}

#[test]
fn memories_written_while_git_packs_the_users_refs_lose_nothing() {
    let s = Sandbox::new();
    let repo = s.home().join("ai");
    s.git(s.path(), &["init", "-q", repo.to_str().unwrap()]);
    // Waits as long as a loaded machine needs, so that no note fails for a held lock.
    s.user_git(&["config", "core.filesRefLockTimeout", "60000"]);
    assert!(s.mine(&["init"]).status.success());
    assert_eq!(
        text(&s.mine(&["note", "the first"]).stdout),
        "Saved as 0.\n"
    );
    s.user_git(&["pack-refs", "--all", "--prune"]);
    let p = 16;
    let mut kids: Vec<_> = (0..p)
        .map(|i| {
            s.cmd(s.path(), None)
                .args(["note", &format!("parallel note {i}")])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    while kids.iter_mut().any(|k| k.try_wait().unwrap().is_none()) {
        s.user_git(&["pack-refs", "--all", "--prune"]);
    }
    for k in kids {
        let r = k.wait_with_output().unwrap();
        assert!(r.status.success(), "{}", text(&r.stderr));
    }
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
    assert_eq!(
        s.user_git(&["rev-list", "--count", REF]),
        (p + 1).to_string()
    );
    s.user_git(&["fsck", "--strict"]);
}

#[test]
fn a_memory_still_where_ai_kept_it_before_is_refused_until_it_is_converted() {
    let s = Sandbox::new();
    let (repo, old) = (s.home().join("ai"), s.home().join(".ai/memory"));
    assert!(s.ai_at(&old, &["init"]).status.success());
    assert!(s.ai_at(&old, &["note", "an old memory"]).status.success());
    let origin = fs::read_to_string(old.join("origin")).unwrap();
    let refused = "Your memory is still in ~/.ai/memory, where ai kept it before; it now lives \
                   in ~/ai. To move it, run: ai convert\n";

    let every: [&[&str]; 9] = [
        &["view"],
        &["init"],
        &["note", "a new memory"],
        &["grep", "old"],
        &["zoom", "0"],
        &["show", "0"],
        &["build"],
        &["stats"],
        &["prompt-hook"],
    ];
    let refuses = |when: &str| {
        for args in every {
            let r = s.mine(args);
            let status = if args[0] == "grep" { 2 } else { 1 };
            assert_eq!(r.status.code(), Some(status), "{when}: {args:?}");
            assert_eq!(text(&r.stderr), refused, "{when}: {args:?}");
            assert_eq!(text(&r.stdout), "", "{when}: {args:?}");
        }
        let mut view = Command::new(env!("CARGO_BIN_EXE_ai"));
        s.isolate(&mut view);
        let r = view.current_dir(s.path()).arg("view").output().unwrap();
        assert_eq!(text(&r.stderr), refused, "{when}: ai view");
    };
    refuses("without the user's repository");
    assert!(
        !repo.exists(),
        "no repository is made to start an empty memory in"
    );

    s.git(s.path(), &["init", "-q", repo.to_str().unwrap()]);
    refuses("with the user's repository");
    assert_eq!(s.user_git(&["for-each-ref", "--format=%(refname)"]), "");
    assert_eq!(
        text(&s.ai_at(&old, &["view"]).stdout)
            .matches("an old memory")
            .count(),
        1
    );

    s.user_git(&[
        "fetch",
        "-q",
        old.to_str().unwrap(),
        &format!("{REF}:{REF}"),
    ]);
    let view = text(&s.mine(&["view"]).stdout);
    assert!(view.contains("an old memory"), "{view}");
    assert_eq!(
        text(&s.mine(&["note", "a new memory"]).stdout),
        "Saved as 1.\n"
    );
    assert_eq!(fs::read_to_string(old.join("origin")).unwrap(), origin);
    assert!(!text(&s.ai_at(&old, &["view"]).stdout).contains("a new memory"));
}

#[test]
fn ai_convert_moves_a_memory_still_where_ai_kept_it_before_into_the_users_repository() {
    let s = Sandbox::new();
    let (repo, old) = (s.home().join("ai"), s.home().join(".ai/memory"));
    assert!(s.ai_at(&old, &["init"]).status.success());
    for note in ["an old memory", "another"] {
        assert!(s.ai_at(&old, &["note", note]).status.success());
    }
    let tip = s.git_at(&old, &["rev-parse", REF]);
    let commits = s.git_at(&old, &["rev-list", "--count", REF]);
    let origin = fs::read_to_string(old.join("origin")).unwrap();
    let usage = fs::read(old.join("usage.jsonl")).unwrap();
    let here = format!(
        "{}: not a project (no ai.toml with a project id), nothing to convert.\n",
        s.path().display()
    );

    let lock = old.join(format!("{REF}.lock"));
    fs::write(&lock, "").unwrap();
    let r = s.convert(&[]);
    assert_eq!(r.status.code(), Some(1));
    assert_eq!(
        text(&r.stderr),
        "memory: An ai is writing your memory (~/.ai/memory/refs/ai/memory.lock is held). Let \
         it finish, then try again.\n"
    );
    assert_eq!(text(&r.stdout), here);
    fs::remove_file(&lock).unwrap();

    let r = s.convert(&["--dry-run"]);
    assert_eq!(
        text(&r.stdout),
        format!(
            "memory: would convert 2 messages ({commits} commits) from ~/.ai/memory to ~/ai.\n\
             {here}"
        )
    );
    assert!(r.status.success());
    assert!(!repo.exists());
    assert_eq!(s.mine(&["view"]).status.code(), Some(1));

    let r = s.convert(&[]);
    assert_eq!(text(&r.stderr), "");
    assert_eq!(
        text(&r.stdout),
        format!(
            "memory: converted 2 messages ({commits} commits) from ~/.ai/memory to ~/ai.\n  \
             ~/.ai/memory keeps this machine's files; the old repository is now \
             ~/.ai/memory-converted.git, no longer read, and once you have checked the \
             conversion, yours to delete.\n{here}"
        )
    );
    assert_eq!(s.user_git(&["rev-parse", REF]), tip);
    assert_eq!(s.user_git(&["rev-list", "--count", REF]), commits);
    s.user_git(&["fsck", "--strict"]);

    let view = text(&s.mine(&["view"]).stdout);
    for note in ["an old memory", "another"] {
        assert!(view.contains(note), "{view}");
    }
    assert_eq!(
        text(&s.mine(&["note", "a new memory"]).stdout),
        "Saved as 2.\n"
    );
    assert_eq!(fs::read_to_string(old.join("origin")).unwrap(), origin);
    assert!(
        fs::read(old.join("usage.jsonl"))
            .unwrap()
            .starts_with(&usage)
    );

    let older = s.ai_at(&old, &["note", "from an older ai"]);
    assert_eq!(older.status.code(), Some(1));
    assert!(
        text(&older.stderr).starts_with("No memory at "),
        "{}",
        text(&older.stderr)
    );
    let aside = s.home().join(".ai/memory-converted.git");
    assert_eq!(s.git_at(&aside, &["rev-parse", REF]), tip);

    let r = s.convert(&[]);
    assert_eq!(
        text(&r.stdout),
        format!("memory: already converted to ~/ai.\n{here}")
    );
    assert!(r.status.success());
}

#[test]
fn exit_codes_and_streams() {
    let s = Sandbox::new();
    let d = s.store();
    let r = s.ai(&["view"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(text(&r.stderr).contains("No memory at") && text(&r.stderr).contains("ai memory init"));
    assert!(!d.exists());

    assert!(s.ai(&["init"]).status.success());
    let r = s.ai(&["view"]);
    assert!(r.status.success() && text(&r.stdout).contains("No memories yet"));
    assert!(!s.ai(&["zoom"]).status.success());

    assert!(s.ai(&["note", "memory 0"]).status.success());
    let r = s.ai(&["zoom", "0+2"]);
    assert_eq!(r.status.code(), Some(1));
    assert_eq!(text(&r.stderr), "No line 0+2.\n");
    assert!(!s.ai(&["frobnicate"]).status.success());
}

#[test]
fn parallel_processes_lose_nothing() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    let p = 16;
    let kids: Vec<_> = (0..p)
        .map(|i| {
            s.cmd(s.path(), Some(&s.store()))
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
    let log = s.store_git(&["log", "--format=%s", REF]);
    assert_eq!(log.lines().filter(|l| *l == "note").count(), p);
}

#[test]
fn the_model_comes_from_the_session_transcript() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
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
        .cmd(s.path(), Some(&s.store()))
        .args(["note", "the model is found"])
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", "sess-9")
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert_eq!(s.memories()[0].who.model, "claude-opus-5-5");
}

#[test]
fn provenance_comes_from_the_cwd_and_env() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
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
        .cmd(&sub, Some(&s.store()))
        .args(["note", "noted inside a repo"])
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", "sess-1")
        .env("AI_MODEL", "big model")
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", text(&r.stderr));
    let r = s
        .cmd(s.path(), Some(&s.store()))
        .args(["note", "noted outside any repo"])
        .env("CLAUDECODE", "1")
        .env("AI_AGENT", "pi")
        .env("AI_SESSION", "s2")
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", text(&r.stderr));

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
    s.cmd(&work, Some(&s.store()))
        .args(["note", "noted in a repo with no remote"])
        .output()
        .unwrap();
    assert_eq!(s.memories()[2].place.repo, "work");

    let show = text(&s.ai(&["show", "0"]).stdout);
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
        let none = text(&r.stdout) == "No match.\n";
        assert_eq!(r.status.code(), Some(none.into()), "{}", text(&r.stderr));
        text(&r.stdout)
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

#[test]
fn every_mutation_is_one_named_commit() {
    let s = Sandbox::new();
    s.ai(&["init"]);
    assert_eq!(s.store_git(&["for-each-ref", "--format=%(refname)"]), "");
    let seed = s.path().join("seed.txt");
    fs::write(&seed, "2020-01-01 an imported memory\n").unwrap();
    s.ai(&["import", seed.to_str().unwrap()]);
    s.ai(&["note", "a noted memory"]);
    s.ai(&["view"]);
    s.ai(&["build"]);
    assert_eq!(
        s.store_git(&["log", "--format=%s|%cn <%ce>", REF]),
        "note|ai memory <ai@localhost>\n\
         import|ai memory <ai@localhost>"
    );
    assert_eq!(
        s.store_git(&["ls-tree", "-r", "--name-only", REF]),
        "format\nlog/0000/00\nlog/0000/01\ntrees/1/0/0000/00\ntrees/1/1/0000/00"
    );
    assert_eq!(s.store_git(&["for-each-ref", "--format=%(refname)"]), REF);
    s.store_git(&["fsck", "--strict", "--no-dangling"]);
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
fn nothing_is_written_outside_the_store() {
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
    let before = listing(s.path(), &s.store());
    let d = s.store();
    for args in [
        vec!["init"],
        vec!["import", seed.to_str().unwrap()],
        vec!["note", "first"],
        vec!["note", "second"],
        vec!["view"],
        vec!["config"],
        vec!["grep", "first", "-t"],
        vec!["zoom", "0+2"],
        vec!["show", "0+2"],
    ] {
        let r = s.cmd(&work, Some(&d)).args(&args).output().unwrap();
        assert!(
            r.status.code().is_some_and(|c| c <= 1) && text(&r.stderr).is_empty(),
            "{args:?}: {}",
            text(&r.stderr)
        );
    }
    assert_eq!(listing(s.path(), &d), before);
    let mut top: Vec<_> = fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    top.sort();
    assert_eq!(
        top,
        [
            "HEAD",
            "ai-ref-locks",
            "ai-ref.lock",
            "config",
            "description",
            "hooks",
            "info",
            "objects",
            "origin",
            "refs",
            "usage.jsonl"
        ]
    );
}

#[test]
fn a_broken_setting_stops_only_the_commands_that_read_it() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    assert!(s.ai(&["note", "a first note"]).status.success());
    let works = |args: &[&str]| {
        let r = s.ai(args);
        assert!(r.status.success(), "{args:?}: {}", text(&r.stderr));
    };
    let stops = |args: &[&str], says: &str| {
        let r = s.ai(args);
        let err = text(&r.stderr);
        assert!(!r.status.success() && err.contains(says), "{args:?}: {err}");
    };
    let reads: [&[&str]; 4] = [
        &["view"],
        &["note", "one more note"],
        &["grep", "note"],
        &["config"],
    ];

    s.user_toml(
        "[agents.a]\nreports-to = [\"b\"]\n\n[agents.b]\nreports-to = [\"a\"]\n\n\
         [agents.c]\nreports-to = [\"nobody\"]\nworktree = \"\"\n",
    );
    reads.into_iter().for_each(works);

    s.user_toml("[summariser]\nmodle = \"haiku\"\n");
    reads.into_iter().for_each(works);
    stops(&["build"], "modle");

    s.user_toml("[memory]\nentry-chars = 513\n");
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

#[test]
fn a_projects_ai_toml_overrides_the_users_key_by_key() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    s.user_toml("[memory]\nentry-chars = 100\n\n[memory.view]\nlines = 50\n");
    let work = s.path().join("work");
    let sub = work.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(work.join("ai.toml"), "[memory]\nentry-chars = 10\n").unwrap();
    let config = |cwd: &Path| s.cmd(cwd, Some(&s.store())).arg("config").output().unwrap();
    assert_eq!(
        text(&config(&sub).stdout),
        "view.lines   50      how many lines view prints (default 96)\n\
         entry-chars  10      the length a note aims for, in characters; 40 more are accepted (default 280)\n"
    );
    assert!(text(&config(s.path()).stdout).contains("entry-chars  100 "));

    fs::write(work.join("ai.toml"), "[memory]\nentry-chars = 513\n").unwrap();
    let r = s
        .cmd(&sub, Some(&s.store()))
        .args(["note", "x"])
        .output()
        .unwrap();
    let err = text(&r.stderr);
    assert!(!r.status.success(), "{err}");
    assert!(
        err.contains(&format!("{}: ", work.join("ai.toml").display()))
            && err.contains("entry-chars = 513")
            && err.contains("is at most 512"),
        "{err}"
    );
    assert_eq!(s.memories().len(), 0);
}

fn usage(s: &Sandbox) -> Vec<serde_json::Value> {
    fs::read_to_string(s.store().join("usage.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn every_command_logs_one_usage_line() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    assert!(!s.store().join("usage.jsonl").exists());
    let work = s.path().join("work");
    fs::create_dir(&work).unwrap();
    s.git(&work, &["init", "-q", "-b", "trunk"]);
    s.git(&work, &["commit", "-q", "--allow-empty", "-m", "c"]);
    s.git(
        &work,
        &["remote", "add", "origin", "git@github.com:acme/widget.git"],
    );
    let by = |args: &[&str], session: &str| {
        s.cmd(&work, Some(&s.store()))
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

    let r = s.ai(&["stats", "--since", "2020-01-01", "--by", "agent"]);
    assert_eq!(
        text(&r.stdout),
        "Since 2020-01-01, UTC.\n\
         agent  view  note  zoom  grep  show\n\
         pi        1     1     1     1     1\n\
         all       1     1     1     1     1\n\
         \n\
         2 sessions, 1 woke.\n\
         Per woken session: 1.0 notes, 1.0 zooms, 1.0 greps, 0.0 shows.\n\
         Of these, 100% noted, 100% zoomed, 100% grepped, 0% showed.\n\
         Failed: 1 note, 1 zoom.\n",
        "{}",
        text(&r.stderr)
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
    assert!(s.ai(&["init"]).status.success());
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
        let ids = text(&r.stdout)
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
    let count = |args: &[&str]| text(&s.ai(&[&["grep", "-c"][..], args].concat()).stdout);
    assert_eq!(count(&[r"one\|four"]), "2 matches.\n");
    assert_eq!(count(&[r"one\|four", "-m", "1"]), "1 match.\n");
    let r = s.ai(&["grep", "nothing here"]);
    assert_eq!(
        (r.status.code(), text(&r.stdout)),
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
            (r.status.code(), text(&r.stderr)),
            (Some(2), err.into()),
            "{args:?}"
        );
    }
    assert_eq!(s.ai(&["grep", "-E", "-F", "x"]).status.code(), Some(2));
    let r = s.ai(&["grep", r"\d"]);
    assert_eq!(text(&r.stderr), "warning: stray \\ before d\n");
    for cmd in ["memory", "notes", "agent"] {
        let help = Command::new(env!("CARGO_BIN_EXE_ai"))
            .args([cmd, "grep", "--help"])
            .output()
            .unwrap();
        let help = text(&help.stdout)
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
    assert!(s.ai(&["init"]).status.success());
    assert!(s.ai(&["note", "one memory"]).status.success());
    let p = 16;
    let pattern = "p".repeat(10_000);
    let kids: Vec<_> = (0..p)
        .map(|_| {
            s.cmd(s.path(), Some(&s.store()))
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
    assert!(s.ai(&["init"]).status.success());
    fs::create_dir(s.store().join("usage.jsonl")).unwrap();
    let r = s.ai(&["note", "still saved"]);
    assert!(r.status.success() && text(&r.stderr).is_empty());
    let r = s.ai(&["view"]);
    assert!(r.status.success() && text(&r.stdout).contains("still saved"));
}

#[test]
fn a_closed_pipe_is_quiet() {
    let s = Sandbox::new();
    s.ai(&["init"]);
    let seed = s.path().join("seed.txt");
    let lines: String = (0..5000)
        .map(|i| format!("2020-01-01 memory number {i} padded to make the output long enough\n"))
        .collect();
    fs::write(&seed, lines).unwrap();
    s.ai(&["import", seed.to_str().unwrap()]);
    let mut child = s
        .cmd(s.path(), Some(&s.store()))
        .args(["grep", "memory"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let r = child.wait_with_output().unwrap();
    assert!(r.status.success(), "{:?}", r.status);
    assert_eq!(text(&r.stderr), "");
}

#[test]
fn the_api_backend_without_its_key_fails_before_building() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    for i in 0..2 {
        s.ai(&["note", &format!("note {i} {}", "z".repeat(250))]);
    }
    s.user_toml("[summariser]\nbackend = \"api\"\nmodel = \"deepseek/deepseek-flash\"\n");
    let r = s
        .cmd(s.path(), Some(&s.store()))
        .arg("build")
        .env_remove("DEEPSEEK_API_KEY")
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(
        text(&r.stderr).contains("Set DEEPSEEK_API_KEY to your deepseek API key"),
        "{}",
        text(&r.stderr)
    );
    let st = Store::open(&Site::whole(&s.store())).unwrap();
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
  printf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"a fake summary\",\"stop_reason\":\"end_turn\",\"session_id\":\"fake-sess\"}'
done
";

#[test]
fn a_note_is_summarised_in_the_background() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    let path = s.fake_claude(FAKE_CLAUDE);
    for i in 0..2 {
        let r = s
            .cmd(s.path(), Some(&s.store()))
            .args(["note", &format!("note {i} {}", "z".repeat(250))])
            .env("AI_MEMORY_SUMMARISE", "1")
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", text(&r.stderr));
        assert_eq!(text(&r.stdout), format!("Saved as {i}.\n"));
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let st = Store::open(&Site::whole(&s.store())).unwrap();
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
            fs::read_to_string(s.store().join("summarise.log")).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(50));
    }
    let r = s
        .cmd(s.path(), Some(&s.store()))
        .arg("build")
        .env("PATH", &path)
        .output()
        .unwrap();
    let out = text(&r.stdout);
    assert!(
        out == "Nothing to build.\n" || out.starts_with("A compactor is already running"),
        "{out}"
    );
}

#[test]
fn a_note_tells_of_a_summariser_that_cannot_start() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    let note = |i: usize| {
        s.cmd(s.path(), Some(&s.store()))
            .args(["note", &format!("note {i} {}", "z".repeat(250))])
            .env("AI_MEMORY_SUMMARISE", "1")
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
        assert!(r.status.success(), "{}", text(&r.stderr));
        assert_eq!(text(&r.stdout), format!("Saved as {i}.\n"));
        let err = text(&r.stderr);
        assert!(
            err.starts_with(
                "No summariser started, so summaries stay out of date until this is fixed: "
            ),
            "{err}"
        );
        assert!(err.contains(says), "{err}");
    }
    assert!(!s.store().join("summarise.log").exists());
    let r = s.ai(&["view"]);
    assert!(r.status.success());
    assert_eq!(text(&r.stderr), "");
}

#[test]
fn a_build_that_finds_another_at_work_runs_no_key_s_command() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    for i in 0..2 {
        s.ai(&["note", &format!("note {i} {}", "z".repeat(250))]);
    }
    let ran = s.path().join("ran");
    s.user_toml(&format!(
        "[summariser]\nbackend = \"api\"\nmodel = \"heabsy/qwen38\"\n\n[summariser.keys]\nheabsy = \"touch '{}'; exit 1\"\n",
        ran.display()
    ));
    let lock = Store::open(&Site::whole(&s.store()))
        .unwrap()
        .try_lock()
        .unwrap();
    assert!(lock.is_some());
    let r = s.ai(&["build"]);
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert!(
        text(&r.stdout).contains("A compactor is already running"),
        "{}",
        text(&r.stdout)
    );
    assert!(!ran.exists(), "the key's command ran behind another build");
    drop(lock);

    let r = s.ai(&["build"]);
    assert!(!r.status.success());
    assert!(
        text(&r.stderr).contains("` failed: exit status: 1."),
        "{}",
        text(&r.stderr)
    );
    assert!(ran.exists());
}

/// A fake `claude` as a summariser (Sonnet) and its witness (Opus): the witness finds a fault in
/// the first summary of a conversation, and none in the next.
const FAKE_WITNESSED: &str = "prev=; model=
for a in \"$@\"; do [ \"$prev\" = --model ] && model=$a; prev=$a; done
n=0
while read -r line; do
  n=$((n+1))
  case $model/$n in
    opus/1) r='- unsupported: \\\"first\\\" is not in the notes' ;;
    opus/*) r=OK ;;
    */1) r='first summary' ;;
    *) r='second summary' ;;
  esac
  printf '%s\\n' \"{\\\"type\\\":\\\"result\\\",\\\"is_error\\\":false,\\\"result\\\":\\\"$r\\\",\\\"stop_reason\\\":\\\"end_turn\\\",\\\"session_id\\\":\\\"s-$model\\\"}\"
done
";

#[test]
fn a_witness_checks_each_summary_until_it_finds_nothing_wrong() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    s.user_toml("[summariser.witness]\nmodel = \"opus\"\n");
    for i in 0..2 {
        s.ai(&["note", &format!("note {i} {}", "z".repeat(250))]);
    }
    let path = s.fake_claude(FAKE_WITNESSED);
    let r = s
        .cmd(s.path(), Some(&s.store()))
        .arg("build")
        .env("PATH", &path)
        .output()
        .unwrap();
    let log = fs::read_to_string(s.store().join("summarise.log")).unwrap();
    assert!(r.status.success(), "{}\n{log}", text(&r.stderr));
    let st = Store::open(&Site::whole(&s.store())).unwrap();
    let n = st
        .snapshot()
        .unwrap()
        .node(Coord::new(1, 0))
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            n.text.as_str(),
            n.who.model.as_str(),
            n.who.session.as_str()
        ),
        ("second summary", "sonnet", "s-sonnet")
    );
    for event in [
        "witness found faults: - unsupported: \"first\" is not in the notes node=0+2 round=1",
        "summariser answered node=0+2 round=1 chars=14 contested=false",
        "witnessed node=0+2 rounds=1 witness=opus",
    ] {
        assert!(log.contains(event), "{event}\n{log}");
    }
}

const V1: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/memory-v1.bundle"
);
const V1_GOLDEN: &str = include_str!("fixtures/memory-v1.golden");

impl Sandbox {
    /// The format-1 fixture, written by ai 0.7.0, as this sandbox's store; its head.
    fn v1_store(&self) -> String {
        let d = self.store();
        self.git(self.path(), &["init", "-q", "--bare", d.to_str().unwrap()]);
        self.store_git(&["fetch", "-q", V1, &format!("{REF}:{REF}")]);
        self.store_git(&["rev-parse", REF])
    }

    /// `git` on the store, fed `input`.
    fn store_git_in(&self, args: &[&str], input: &str) -> String {
        let mut c = Command::new("git");
        self.isolate(&mut c);
        let mut kid = c
            .arg(format!("--git-dir={}", self.store().display()))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut kid.stdin.take().unwrap(), input.as_bytes()).unwrap();
        text(&kid.wait_with_output().unwrap().stdout)
            .trim_end()
            .to_string()
    }

    /// The commits on the memory ref, newest first.
    fn commits(&self) -> Vec<String> {
        let log = self.store_git(&["log", "--format=%H %s", REF]);
        log.lines().map(String::from).collect()
    }
}

/// The golden commands and their output, in order.
fn v1_golden() -> Vec<(Vec<&'static str>, String)> {
    let mut out: Vec<(Vec<&str>, String)> = Vec::new();
    for line in V1_GOLDEN.split_inclusive('\n') {
        match line.strip_prefix("$ ") {
            Some(cmd) => out.push((cmd.trim_end().split(' ').collect(), String::new())),
            None => out.last_mut().unwrap().1 += line,
        }
    }
    out
}

fn upgraded(head: &str) -> String {
    format!("Upgraded memory to format 3; previous state is commit {head}.\n")
}

#[test]
fn a_format_1_store_upgrades_once_and_reads_as_before() {
    let s = Sandbox::new();
    let old = s.v1_store();
    let golden = v1_golden();
    let (args, want) = &golden[0];
    let r = s.ai(args);
    assert_eq!(text(&r.stderr), upgraded(&old));
    assert_eq!((r.status.success(), text(&r.stdout)), (true, want.clone()));
    let commits = s.commits();
    assert_eq!(commits.len(), 16);
    let new = commits[0].split_once(' ').unwrap();
    assert_eq!(new.1, "upgrade format 1 -> 3");
    assert_eq!(s.store_git(&["rev-parse", &format!("{REF}^")]), old);
    assert_eq!(s.store_git(&["show", &format!("{REF}:format")]), "3");

    for (args, want) in &golden[1..] {
        if args[0] == "config" {
            s.user_toml("[memory.view]\nlines = 3\n");
        }
        let r = s.ai(args);
        assert!(
            r.status.success() && text(&r.stderr).is_empty(),
            "{args:?}: {}",
            text(&r.stderr)
        );
        assert_eq!(text(&r.stdout), *want, "{args:?}");
    }
    assert_eq!(
        s.commits()[0],
        commits[0],
        "a reopened store is not upgraded again"
    );

    let paths = s.store_git(&["ls-tree", "-r", "--name-only", &old]);
    let (logs, nodes): (Vec<&str>, Vec<&str>) = paths.lines().partition(|p| p.starts_with("log/"));
    let trees: Vec<String> = nodes
        .iter()
        .map(|p| format!("trees/1/{}", p.strip_prefix("tree/").unwrap()))
        .collect();
    let want: Vec<String> = ["format".to_string()]
        .into_iter()
        .chain(logs.iter().map(|p| p.to_string()))
        .chain(["state".to_string()])
        .chain(trees)
        .collect();
    assert_eq!(
        s.store_git(&["ls-tree", "-r", "--name-only", REF]),
        want.join("\n")
    );
    let blob = |rev: &str, p: &str| s.store_git(&["cat-file", "blob", &format!("{rev}:{p}")]);
    let ms = s.memories();
    let mut nodes = 0;
    for p in paths.lines() {
        let at = match p.strip_prefix("tree/") {
            Some(rest) => format!("trees/1/{rest}"),
            None => p.to_string(),
        };
        let (was, is) = (blob(&old, p), blob(REF, &at));
        if let Some(n) = p.strip_prefix("log/") {
            let i = usize::from_str_radix(&n.replace('/', ""), 16).unwrap();
            assert_eq!(ms[i].text, was.split_once('\n').unwrap().1, "message {i}");
            assert!(is.ends_with(&format!("\n\n{}", ms[i].text)));
            continue;
        }
        let (cols, lines) = is.split_once('\n').unwrap();
        assert_eq!(cols, "ts origin agent model session stale text");
        let (was, is): (Vec<_>, Vec<_>) = (
            was.lines()
                .map(|l| l.splitn(6, ' ').nth(5).map(String::from))
                .collect(),
            lines
                .lines()
                .map(|l| l.splitn(7, ' ').nth(6).map(String::from))
                .collect(),
        );
        assert_eq!(was, is, "{p}");
        nodes += was.len();
    }
    assert_eq!((ms.len(), nodes), (16, 31));
}

#[test]
fn concurrent_opens_upgrade_once() {
    let s = Sandbox::new();
    let old = s.v1_store();
    let want = v1_golden().remove(0).1;
    let kids: Vec<_> = (0..8)
        .map(|_| {
            s.cmd(s.path(), Some(&s.store()))
                .arg("view")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut told = 0;
    for k in kids {
        let r = k.wait_with_output().unwrap();
        assert_eq!((r.status.success(), text(&r.stdout)), (true, want.clone()));
        let err = text(&r.stderr);
        told += err.matches(&upgraded(&old)).count();
        let rest = err.replace(&upgraded(&old), "");
        assert!(rest.lines().all(|l| l.starts_with("Waiting for")), "{err}");
    }
    assert_eq!(told, 1);
    let ups = s
        .commits()
        .iter()
        .filter(|c| c.ends_with(" upgrade format 1 -> 3"))
        .count();
    assert_eq!(ups, 1);
}

#[test]
fn a_newer_format_is_refused_before_any_write() {
    let s = Sandbox::new();
    assert!(s.ai(&["init"]).status.success());
    assert!(s.ai(&["note", "written by this ai"]).status.success());
    let tree = s.store_git(&["ls-tree", REF]);
    let blob = s.store_git_in(&["hash-object", "-w", "--stdin"], "4\n");
    let entries: String = tree
        .lines()
        .map(|l| match l.ends_with("\tformat") {
            true => format!("100644 blob {blob}\tformat\n"),
            false => format!("{l}\n"),
        })
        .collect();
    let tree = s.store_git_in(&["mktree"], &entries);
    let commit = s.store_git(&["commit-tree", "-p", REF, "-m", "from a newer ai", &tree]);
    s.store_git(&["update-ref", REF, &commit]);
    for args in [
        &["note", "x"][..],
        &["view"],
        &["build"],
        &["show", "0"],
        &["init"],
    ] {
        let r = s.ai(args);
        assert_eq!(
            (r.status.success(), text(&r.stderr).as_str()),
            (
                false,
                "This memory is format 4; this ai reads up to 3. Upgrade ai.\n"
            ),
            "{args:?}"
        );
    }
    assert_eq!(s.store_git(&["rev-parse", REF]), commit);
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
    let mut c = Command::new(env!("CARGO_BIN_EXE_ai"));
    s.isolate(&mut c);
    let mut child = c
        .current_dir(s.path())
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
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert!(
        text(&r.stdout).starts_with("Saved as "),
        "{}",
        text(&r.stdout)
    );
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
