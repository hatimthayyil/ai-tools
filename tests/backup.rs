//! `ai backup` run against a real restic, on a made-up home in a temporary directory.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::{FileExt, PermissionsExt, symlink},
        process::{CommandExt, ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use ai_server::{
    api::{
        HarnessOperation, Item, ItemId, NewSession, NewTurn, Operation, SessionFile, SessionId,
        TurnId,
    },
    client::{Client, Compared},
};
use ai_tools::{backup::host, file::sha256};
use common::{isolated, ok, stderr, stdout};
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;

mod common;

/// A made-up home with `~/.ai` and Claude Code's folder of transcripts.
struct Machine {
    _tmp: TempDir,
    root: PathBuf,
}

impl Machine {
    fn new() -> Machine {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let m = Machine { _tmp: tmp, root };
        fs::create_dir_all(m.ai()).unwrap();
        fs::create_dir_all(m.claude()).unwrap();
        m
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn ai(&self) -> PathBuf {
        self.home().join(".ai")
    }

    fn claude(&self) -> PathBuf {
        self.home().join(".claude/projects")
    }

    fn repo(&self) -> PathBuf {
        self.ai().join("backup")
    }

    /// The local repository's password, as restic's flag for it.
    fn key(&self) -> String {
        format!("--password-file={}", self.ai().join("backup.key").display())
    }

    /// Writes the user's `ai.toml`.
    fn settings(&self, text: &str) {
        fs::write(self.ai().join("ai.toml"), text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = common::ai(&self.root);
        c.current_dir(self.home()).args(args);
        c
    }

    /// `ai backup args`.
    fn backup(&self, args: &[&str]) -> Output {
        self.command(&["backup"]).args(args).output().unwrap()
    }

    /// `restic args` on `repo`, opened with the flag `password`.
    fn restic(&self, repo: &Path, password: &str, args: &[&str]) -> Output {
        let mut c = isolated("restic", &self.root);
        c.arg("--repo").arg(repo).arg(password).args(args);
        c.output().expect("the tests need restic on PATH")
    }

    /// The snapshots of `repo`, oldest first.
    fn snapshots(&self, repo: &Path, password: &str) -> Vec<Value> {
        let o = self.restic(repo, password, &["snapshots", "--json"]);
        serde_json::from_str(&ok(&o)).unwrap()
    }

    /// The bytes the newest snapshot of `repo` holds of the file `path`.
    fn dump(&self, repo: &Path, password: &str, path: &Path) -> Output {
        self.restic(repo, password, &["dump", "latest", path.to_str().unwrap()])
    }

    /// Records, as a thread of `~/ai` does, that thread `thread` of the project `repo` read
    /// `bytes` from the start of the file at `path` on the machine `host`: a version that goes
    /// on from the `from` bytes its record before tells of, or with 0, a new one.
    fn read_by(&self, thread: &str, host: &str, path: &Path, from: usize, bytes: &[u8]) {
        let record = serde_json::json!({
            "harness": "claude",
            "session": "s-1",
            "host": host,
            "path": path,
            "from": from,
            "len": bytes.len(),
            "sha256": sha256(bytes),
            "at": jiff::Timestamp::now(),
        });
        let sources = self
            .home()
            .join("ai/projects/repo/threads")
            .join(thread)
            .join("sources.jsonl");
        append(&sources, &format!("{record}\n"));
    }

    /// What `ai thread backup` prints, and whether it went well.
    fn thread_backup(&self) -> (String, String, bool) {
        let o = self.command(&["thread", "backup"]).output().unwrap();
        (stdout(&o), stderr(&o), o.status.success())
    }

    /// How many locks of restic's the local repository holds: files named by a SHA-256. A restic
    /// killed as it wrote one leaves a file of another name.
    fn locks(&self) -> usize {
        fs::read_dir(self.repo().join("locks"))
            .unwrap()
            .filter(|f| f.as_ref().unwrap().file_name().len() == 64)
            .count()
    }

    /// A `PATH` whose `restic` is the shell script `script`.
    fn stand_in(&self, script: &str) -> String {
        let bin = self.root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let restic = bin.join("restic");
        fs::write(&restic, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&restic, fs::Permissions::from_mode(0o755)).unwrap();
        format!("{}:{}", bin.display(), common::path())
    }

    /// `ai backup command`, started and come to where it waits for a restic that never ends.
    fn waiting(&self, command: &str) -> Group {
        let waits = self.home().join("waits");
        let mut c = self.command(&["backup", command]);
        c.env("PATH", self.stand_in("touch ~/waits; exec sleep 600"));
        let started = Group::start(c);
        until("restic to be started", || waits.exists());
        fs::remove_file(waits).unwrap();
        started
    }

    /// What the last run left in `~/.ai/backup.json`.
    fn state(&self) -> Value {
        match fs::read(self.ai().join("backup.json")) {
            Ok(b) => serde_json::from_slice(&b).unwrap(),
            Err(_) => Value::Null,
        }
    }
}

/// The error output of a command that failed.
fn failed(o: &Output) -> String {
    assert!(
        !o.status.success(),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    stderr(o)
}

fn append(p: &Path, text: &str) {
    use std::io::Write;
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut f = File::options().create(true).append(true).open(p).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

/// Waits until `done` holds, at most a minute.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(100));
    }
}

/// Whether process `pid` waits for the lock on the file `p`, which another holds. Linux lists
/// each wait in `/proc/locks`, by the waiting process and the file's inode: the device it names
/// is not always the one stat gives, as on btrfs.
fn waits_for(pid: u32, p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let inode = format!(":{}", fs::metadata(p).unwrap().ino());
    let pid = pid.to_string();
    // A wait reads `<id>: -> FLOCK ADVISORY WRITE <pid> <major>:<minor>:<inode> 0 EOF`.
    fs::read_to_string("/proc/locks").unwrap().lines().any(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        f.get(1..3) == Some(&["->", "FLOCK"][..])
            && f.get(5) == Some(&pid.as_str())
            && f.get(6).is_some_and(|d| d.ends_with(&inode))
    })
}

#[test]
fn the_first_run_makes_the_repository_and_its_key_and_later_runs_add_what_changed() {
    let m = Machine::new();
    let transcript = m.claude().join("p/s.jsonl");
    append(&transcript, "{\"n\":1}\n");

    let out = ok(&m.backup(&["run"]));
    assert!(out.contains("Made the repository ~/.ai/backup."), "{out}");
    assert!(out.contains("1 file new or changed"), "{out}");
    let key = m.ai().join("backup.key");
    assert_eq!(
        fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read_to_string(&key).unwrap().trim().len(), 64);
    let snaps = m.snapshots(&m.repo(), &m.key());
    assert_eq!(snaps.len(), 1);
    assert_eq!(m.state()["snapshot"], snaps[0]["id"]);
    assert_eq!(
        m.dump(&m.repo(), &m.key(), &transcript).stdout,
        b"{\"n\":1}\n"
    );

    let out = ok(&m.backup(&["run"]));
    assert_eq!(out, "Nothing changed since the last snapshot.\n");
    assert_eq!(m.snapshots(&m.repo(), &m.key()).len(), 1);

    append(&transcript, "{\"n\":2}\n");
    append(&m.claude().join("p/t.jsonl"), "{}\n");
    let out = ok(&m.backup(&["run"]));
    assert!(out.contains("2 files new or changed"), "{out}");
    assert_eq!(m.snapshots(&m.repo(), &m.key()).len(), 2);
    assert_eq!(
        m.dump(&m.repo(), &m.key(), &transcript).stdout,
        b"{\"n\":1}\n{\"n\":2}\n"
    );

    let status = ok(&m.backup(&["status"]));
    assert!(status.contains("Repository: ~/.ai/backup\n"), "{status}");
    assert!(status.contains("  ~/.claude/projects\n"), "{status}");
    assert!(
        status.contains("  ~/.codex/sessions (missing)\n"),
        "{status}"
    );
    assert!(status.contains("Last run: "), "{status}");
    ok(&m.backup(&["check", "--read-data"]));
}

/// `ai server run`, killed with this.
struct Server(Child);

impl Server {
    /// Starts it, and waits for its first snapshot, so that what a backup finds does not depend on when that
    /// was taken. Its user has another home than the one whose stores it has, as it takes no operation for the
    /// user's own.
    fn start(m: &Machine) -> Server {
        let mut c = m.command(&["server", "run"]);
        c.env("HOME", m.root.join("other"));
        let server = Server(c.stdout(Stdio::null()).spawn().unwrap());
        until("the first snapshot of the store", || {
            let status = m.command(&["server", "status"]).output().unwrap();
            stdout(&status).contains("Last snapshot: ")
        });
        server
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Adds a session to the store, whose one item is `content`.
fn add_to_store(m: &Machine, content: &str) -> SessionId {
    let session = SessionId::new();
    let begin = HarnessOperation::BeginSession(NewSession {
        id: session,
        harness: "claude".to_owned(),
        key: session.to_string(),
    });
    let turn = HarnessOperation::BeginTurn(NewTurn {
        id: TurnId::new(),
        session,
        first_item: Item {
            id: ItemId::new(),
            content: content.to_owned(),
        },
    });
    let operations = [begin, turn].map(Operation::Harness).to_vec();
    let client = Client::new(&m.ai()).unwrap();
    client.operate(operations, Duration::from_secs(30)).unwrap();
    session
}

/// Adds a file of the session to the archive, and gives the block that holds it.
fn add_to_archive(m: &Machine, session: SessionId) -> PathBuf {
    let transcript = m.root.join("s.jsonl");
    append(&transcript, "archived\n");
    let (file, limit) = (SessionFile::of(session), Duration::from_secs(30));
    let client = Client::new(&m.ai()).unwrap();
    client
        .archive(&file, &transcript, Compared::End, limit)
        .unwrap();
    let archive = ai_server::archive_path(&m.ai());
    let mut blocks = fs::read_dir(archive.join(session.to_string())).unwrap();
    blocks.next().unwrap().unwrap().path()
}

/// What the newest snapshot of the backup holds of the store's export: the text of its one device.
fn exported(m: &Machine) -> String {
    let mut files = fs::read_dir(m.ai().join("export/records")).unwrap();
    let file = files.next().unwrap().unwrap().path();
    let dumped = m.root.join("dumped.gz");
    fs::write(&dumped, ok_bytes(&m.dump(&m.repo(), &m.key(), &file))).unwrap();
    ok(&isolated("gzip", &m.root)
        .arg("-dc")
        .arg(&dumped)
        .output()
        .unwrap())
}

#[test]
fn a_backup_holds_the_store_up_to_that_moment_and_not_its_database() {
    let m = Machine::new();
    let _server = Server::start(&m);
    let session = add_to_store(&m, "added after the snapshot");
    let block = add_to_archive(&m, session);
    ok(&m.backup(&["run"]));
    assert!(exported(&m).contains("added after the snapshot"));
    let held = ok_bytes(&m.dump(&m.repo(), &m.key(), &block));
    assert_eq!(held, fs::read(block).unwrap());
    let listed = ok(&m.restic(&m.repo(), &m.key(), &["ls", "latest"]));
    assert!(!listed.contains("store.db"), "{listed}");

    let out = ok(&m.backup(&["run"]));
    assert_eq!(out, "Nothing changed since the last snapshot.\n");
    let status = ok(&m.backup(&["status"]));
    assert!(status.contains("  ~/.ai/export\n"), "{status}");
    assert!(status.contains("  ~/.ai/archive\n"), "{status}");
}

#[test]
fn without_a_server_a_backup_takes_the_rest_and_fails_saying_that_the_store_is_behind() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "kept\n");
    let server = Server::start(&m);
    add_to_store(&m, "not yet exported");
    drop(server);

    let e = failed(&m.backup(&["run"]));
    assert!(
        e.contains("The backup lacks what ai's store added since its last export")
            && e.contains("No server runs for ~/.ai"),
        "{e}"
    );
    assert!(!exported(&m).contains("not yet exported"));
    assert_eq!(m.dump(&m.repo(), &m.key(), &transcript).stdout, b"kept\n");
    assert!(failed(&m.backup(&["status"])).contains("ai's store"));
}

#[test]
fn a_backup_tells_of_an_export_that_the_server_found_damaged() {
    let m = Machine::new();
    m.settings("[snapshots]\nevery = \"1s\"\n");
    let _server = Server::start(&m);
    add_to_store(&m, "after what will be damaged");
    ok(&m.backup(&["run"]));
    let mut files = fs::read_dir(m.ai().join("export/records")).unwrap();
    let file = files.next().unwrap().unwrap().path();
    let mut byte = [0];
    let export = File::options().read(true).write(true).open(file).unwrap();
    export.read_exact_at(&mut byte, 40).unwrap();
    export.write_all_at(&[!byte[0]], 40).unwrap();
    until("a snapshot to find the damage", || {
        let status = m.command(&["server", "status"]).output().unwrap();
        stdout(&status).contains("The snapshot failed")
    });
    add_to_store(&m, "after the damage");
    for command in ["run", "status"] {
        let e = failed(&m.backup(&[command]));
        assert!(e.contains("last snapshot of the store failed"), "{e}");
    }
}

#[test]
fn what_is_wrong_with_the_export_keeps_no_transcript_out_of_a_backup() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    for (n, (settings, why)) in [
        ("[snapshots]\nevery = \"soon\"\n", "snapshots.every"),
        (
            "[snapshots]\nfolder = \"~/.ai/ai.toml/export\"\n",
            "ai.toml/export",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        m.settings(settings);
        append(&transcript, &format!("{n}\n"));
        let e = failed(&m.backup(&["run"]));
        assert!(e.contains(why), "{e}");
        let held = m.dump(&m.repo(), &m.key(), &transcript).stdout;
        assert!(held.ends_with(format!("{n}\n").as_bytes()));
        assert!(stdout(&m.backup(&["status"])).contains("Last run: "));
    }
}

/// And so is an archive.
#[test]
fn a_store_and_export_that_are_both_gone_are_told_of_once_a_backup_held_them() {
    let m = Machine::new();
    append(&m.claude().join("s.jsonl"), "x\n");
    ok(&m.backup(&["run"]));
    let server = Server::start(&m);
    let session = add_to_store(&m, "of a session");
    add_to_archive(&m, session);
    ok(&m.backup(&["run"]));
    let is_told_until_the_note_goes = |gone: &str, note: &str| {
        for _ in 0..2 {
            let e = failed(&m.backup(&["run"]));
            assert!(e.contains(gone), "{e}");
        }
        fs::remove_file(m.ai().join(note)).unwrap();
        ok(&m.backup(&["run"]));
    };
    fs::remove_dir_all(ai_server::archive_path(&m.ai())).unwrap();
    let gone = "The archive of session files is gone from ~/.ai/archive";
    is_told_until_the_note_goes(gone, "backup-archive");

    drop(server);
    fs::remove_file(m.ai().join("store.db")).unwrap();
    fs::remove_dir_all(m.ai().join("export")).unwrap();
    is_told_until_the_note_goes("The store of ai is gone from ~/.ai", "backup-export");
}

#[test]
fn a_linked_harness_folder_and_a_named_folder_are_backed_up_where_they_really_sit() {
    let m = Machine::new();
    let real = m.root.join("config/claude/projects");
    fs::create_dir_all(&real).unwrap();
    fs::remove_dir(m.claude()).unwrap();
    symlink(&real, m.claude()).unwrap();
    append(&real.join("s.jsonl"), "linked\n");
    append(&m.home().join("work/projects/w.jsonl"), "named\n");
    m.settings("[backup]\nextra-folders = [\"~/work/projects\"]\n");

    ok(&m.backup(&["run"]));
    let dump = |p: &Path| m.dump(&m.repo(), &m.key(), p);
    assert_eq!(dump(&real.join("s.jsonl")).stdout, b"linked\n");
    assert_eq!(
        dump(&m.home().join("work/projects/w.jsonl")).stdout,
        b"named\n"
    );
    assert!(!dump(&m.claude().join("s.jsonl")).status.success());
    let status = ok(&m.backup(&["status"]));
    assert!(
        status.contains(&format!("  ~/.claude/projects (at {})\n", real.display())),
        "{status}"
    );
}

#[test]
fn a_remote_gets_a_copy_of_every_snapshot_cut_into_the_same_chunks() {
    let m = Machine::new();
    let remote = m.root.join("remote");
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    ok(&m.backup(&["run"]));

    // The remote can't be opened yet: the snapshot is made, and the run says what failed.
    let settings = |password: &str| {
        m.settings(&format!(
            "[backup.remote]\nrepository = \"{}\"\npassword-command = \"{password}\"\n\
             env-command = \"echo AI_TEST_VARIABLE=1\"\n",
            remote.display()
        ));
    };
    settings("false");
    append(&transcript, "two\n");
    let e = failed(&m.backup(&["run"]));
    assert_eq!(
        e,
        "`[backup.remote] password-command = \"false\"` failed: exit status: 1.\n"
    );
    assert_eq!(m.snapshots(&m.repo(), &m.key()).len(), 2);
    assert_eq!(m.state()["copied"], Value::Null);
    let status = m.backup(&["status"]);
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("not yet copied to the remote"),
        "{status:?}"
    );
    assert!(failed(&status).contains("password-command"));

    settings("echo remote-password");
    let out = ok(&m.backup(&["run"]));
    assert!(
        out.contains("Nothing changed") && out.contains("Made the remote repository"),
        "{out}"
    );
    assert!(out.contains("Copied every snapshot to"), "{out}");
    let password = "--password-command=echo remote-password";
    let local = m.snapshots(&m.repo(), &m.key());
    let copies = m.snapshots(&remote, password);
    assert_eq!(copies.len(), 2);
    for (l, c) in local.iter().zip(&copies) {
        assert_eq!(c["original"], l["id"]);
        assert_eq!(c["tree"], l["tree"]);
    }
    assert_eq!(m.dump(&remote, password, &transcript).stdout, b"one\ntwo\n");
    let polynomial = |repo: &Path, password: &str| {
        let config = ok(&m.restic(repo, password, &["cat", "config"]));
        serde_json::from_str::<Value>(&config).unwrap()["chunker_polynomial"].clone()
    };
    assert_eq!(
        polynomial(&remote, password),
        polynomial(&m.repo(), &m.key())
    );

    // Once copied, a run with nothing new leaves the remote alone; a new snapshot is copied.
    assert_eq!(
        ok(&m.backup(&["run"])),
        "Nothing changed since the last snapshot.\n"
    );
    append(&transcript, "three\n");
    assert!(ok(&m.backup(&["run"])).contains("Copied every snapshot to"));
    assert_eq!(m.snapshots(&remote, password).len(), 3);
    assert!(ok(&m.backup(&["status"])).contains("copied to the remote."));
    ok(&m.backup(&["check"]));
}

#[test]
fn a_database_written_during_a_run_is_backed_up_as_a_whole_copy() {
    let m = Machine::new();
    let db = m.home().join(".local/share/opencode/opencode.db");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let live = Connection::open(&db).unwrap();
    live.pragma_update(None, "journal_mode", "wal").unwrap();
    live.execute_batch("create table t (x); insert into t values (0);")
        .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let writer = thread::spawn({
        let stop = stop.clone();
        move || {
            let mut n = 1;
            while !stop.load(Ordering::Relaxed) {
                live.execute("insert into t values (?1)", [n]).unwrap();
                n += 1;
            }
            n
        }
    });
    ok(&m.backup(&["run"]));
    stop.store(true, Ordering::Relaxed);
    let written = writer.join().unwrap();

    let staged = m
        .ai()
        .join("backup-staging")
        .join(db.strip_prefix("/").unwrap());
    let copy = m.root.join("copy.db");
    fs::write(&copy, ok_bytes(&m.dump(&m.repo(), &m.key(), &staged))).unwrap();
    let copy = Connection::open(&copy).unwrap();
    let check: String = copy
        .query_row("pragma integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    let rows: i64 = copy
        .query_row("select count(*) from t", [], |r| r.get(0))
        .unwrap();
    assert!((1..=written).contains(&rows), "{rows} of {written}");
    assert!(
        !m.dump(&m.repo(), &m.key(), &db).status.success(),
        "the database itself is never read as a file"
    );
    let status = ok(&m.backup(&["status"]));
    assert!(
        status.contains("  ~/.local/share/opencode/opencode.db (as its copy ~/.ai/backup-staging/"),
        "{status}"
    );

    // Once a run has the database as its writer left it, its copy stays as it is, so there is
    // nothing new to back up.
    ok(&m.backup(&["run"]));
    assert_eq!(
        ok(&m.backup(&["run"])),
        "Nothing changed since the last snapshot.\n"
    );
}

/// A database in write-ahead log mode holding one row, open for as long as it is kept.
fn database(p: &Path) -> Connection {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let db = Connection::open(p).unwrap();
    db.pragma_update(None, "journal_mode", "wal").unwrap();
    db.execute_batch("create table t (x); insert into t values ('kept');")
        .unwrap();
    db
}

#[test]
fn antigravitys_conversations_are_backed_up_and_nothing_else_of_googles_folder() {
    let m = Machine::new();
    let gemini = m.home().join(".gemini");
    let put = |rel: &str| append(&gemini.join(rel), "made up\n");
    // What the CLI keeps of its conversations, with the desktop app not yet installed.
    let mut kept = vec![
        "antigravity-cli/brain/c/.system_generated/logs/transcript.jsonl",
        "antigravity-cli/brain/c/.system_generated/steps/3/output.txt",
        "antigravity-cli/brain/c/task.md",
        "antigravity-cli/annotations/c.pbtxt",
        "antigravity-cli/media_cas/cas/m",
        "antigravity-cli/voice_chats/c.json",
        "antigravity-cli/history.jsonl",
    ];
    kept.iter().for_each(|rel| put(rel));
    for rel in [
        "oauth_creds.json",
        "google_accounts.json",
        "settings.json",
        "antigravity-cli/settings.json",
        "antigravity-cli/installation_id",
        "antigravity-cli/cache/onboarding.json",
        "antigravity-cli/bin/agentapi",
        "antigravity-cli/log/cli.log",
        "antigravity-cli/conversations/notes.txt",
    ] {
        put(rel);
    }
    // One database is open, its rows still in the write-ahead log; the other is closed.
    let open = gemini.join("antigravity-cli/conversations/c.db");
    let _live = database(&open);
    assert!(open.with_extension("db-wal").exists());
    let summaries = gemini.join("antigravity-cli/conversation_summaries.db");
    drop(database(&summaries));
    ok(&m.backup(&["run"]));

    let app = [
        "antigravity/brain/d/.system_generated/logs/transcript_full.jsonl",
        "antigravity/annotations/d.pbtxt",
    ];
    app.iter().for_each(|rel| put(rel));
    kept.extend(app);
    put("antigravity/daemon/hub.json");
    let of_app = gemini.join("antigravity/conversations/d.db");
    drop(database(&of_app));
    ok(&m.backup(&["run"]));

    let staged = |db: &Path| {
        m.ai()
            .join("backup-staging")
            .join(db.strip_prefix("/").unwrap())
    };
    let dbs = [open, summaries, of_app];
    let want: BTreeSet<PathBuf> = kept
        .iter()
        .map(|rel| gemini.join(rel))
        .chain(dbs.iter().map(|db| staged(db)))
        .collect();
    let listed = ok(&m.restic(&m.repo(), &m.key(), &["ls", "--json", "latest"]));
    let held: BTreeSet<PathBuf> = listed
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|node| node["type"] == "file")
        .map(|node| node["path"].as_str().unwrap().into())
        .collect();
    assert_eq!(held, want);
    for db in &dbs {
        let copy = m.root.join("copy.db");
        fs::write(&copy, ok_bytes(&m.dump(&m.repo(), &m.key(), &staged(db)))).unwrap();
        let row: String = Connection::open(&copy)
            .unwrap()
            .query_row("select x from t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(row, "kept", "{}", db.display());
    }

    let status = ok(&m.backup(&["status"]));
    for line in [
        "  ~/.gemini/antigravity-cli/brain\n",
        "  ~/.gemini/antigravity-cli/conversations (its databases, as copies in ~/.ai/backup-staging/",
        "  ~/.gemini/antigravity-cli/conversation_summaries.db (as its copy ~/.ai/backup-staging/",
        "  ~/.gemini/antigravity-cli/history.jsonl\n",
        "  ~/.gemini/antigravity/conversations (its databases, as copies in ~/.ai/backup-staging/",
        "  ~/.gemini/antigravity/conversation_summaries.db (missing)\n",
    ] {
        assert!(status.contains(line), "{line}: {status}");
    }

    // A database that can't be copied is named, and the others are still backed up.
    put("antigravity-cli/conversations/b.db");
    let later = gemini.join("antigravity-cli/conversations/e.db");
    drop(database(&later));
    let e = failed(&m.backup(&["run"]));
    assert!(e.contains("conversations/b.db"), "{e}");
    ok_bytes(&m.dump(&m.repo(), &m.key(), &staged(&later)));
}

fn ok_bytes(o: &Output) -> Vec<u8> {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout.clone()
}

#[test]
fn without_restic_a_run_fails_saying_so_and_status_tells_of_it() {
    let m = Machine::new();
    append(&m.claude().join("s.jsonl"), "x\n");
    let empty = m.root.join("bin");
    fs::create_dir_all(&empty).unwrap();
    let run = |args: &[&str]| {
        m.command(&["backup"])
            .args(args)
            .env("PATH", &empty)
            .output()
            .unwrap()
    };
    let e = failed(&run(&["run"]));
    assert!(e.contains("no restic program on PATH"), "{e}");
    assert!(!m.repo().exists());
    let status = run(&["status"]);
    let out = String::from_utf8_lossy(&status.stdout);
    assert!(
        out.contains("no run has gone without a problem yet"),
        "{out}"
    );
    assert!(failed(&status).contains("no restic program on PATH"));

    // With restic back, the next run makes the repository with the key the first one left.
    ok(&m.backup(&["run"]));
    assert_eq!(m.snapshots(&m.repo(), &m.key()).len(), 1);
    ok(&m.backup(&["status"]));
}

#[test]
fn a_second_run_waits_for_the_first() {
    let m = Machine::new();
    append(&m.claude().join("s.jsonl"), "x\n");
    let lock = File::create(m.ai().join("backup.lock")).unwrap();
    lock.lock().unwrap();
    let mut run = m
        .command(&["backup", "run"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(run.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert_eq!(line, "Waiting for another backup run to end.\n");
    assert!(ok(&m.backup(&["status"])).contains("A run is in progress.\n"));
    until("the second run to wait for the lock", || {
        waits_for(run.id(), &m.ai().join("backup.lock"))
    });
    assert!(run.try_wait().unwrap().is_none());
    assert!(!m.repo().exists());

    lock.unlock().unwrap();
    assert!(run.wait().unwrap().success());
    assert_eq!(m.snapshots(&m.repo(), &m.key()).len(), 1);
}

#[test]
fn broken_settings_fail_ai_backup_alone_and_a_projects_file_may_not_hold_the_table() {
    let m = Machine::new();
    m.settings("[backup]\nevery = \"soon\"\n");
    for command in ["run", "status", "check", "watch"] {
        assert_eq!(
            failed(&m.backup(&[command])),
            "~/.ai/ai.toml:2: backup.every: `soon` is no time between runs: give a second or \
             more, such as 5m or 1h\n",
            "{command}"
        );
    }
    assert!(!m.repo().exists());
    ok(&m.command(&["init"]).output().unwrap());
    ok(&m.command(&["memory", "config"]).output().unwrap());

    m.settings("[backup]\nrepository = \"backups\"\n");
    assert_eq!(
        failed(&m.backup(&["run"])),
        "~/.ai/ai.toml:2: backup.repository: 'backups' is neither an absolute path nor one \
         under ~/.\n"
    );

    m.settings("");
    let project = m.home().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("ai.toml"),
        "[backup]\nrepository = \"/tmp/elsewhere\"\n",
    )
    .unwrap();
    let o = m
        .command(&["memory", "config"])
        .current_dir(&project)
        .output()
        .unwrap();
    let e = failed(&o);
    assert!(
        e.starts_with(
            "~/project/ai.toml:1: [backup] belongs in your own ai.toml, not in a project's"
        ),
        "{e}"
    );
    let o = m
        .command(&["backup", "status"])
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("Repository: ~/.ai/backup"),
        "ai backup reads no project's settings"
    );
}

#[test]
fn a_file_that_cant_be_read_fails_the_run_which_still_backs_up_the_rest() {
    let m = Machine::new();
    let (good, bad) = (m.claude().join("good.jsonl"), m.claude().join("bad.jsonl"));
    append(&good, "good\n");
    append(&bad, "bad\n");
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&bad).is_ok() {
        return; // Run as root, which reads everything.
    }
    let e = failed(&m.backup(&["run"]));
    assert!(
        e.contains("bad.jsonl") && e.contains("permission denied"),
        "{e}"
    );
    assert_eq!(m.dump(&m.repo(), &m.key(), &good).stdout, b"good\n");
    assert!(m.state()["error"].as_str().unwrap().contains("bad.jsonl"));
    assert_eq!(m.state()["ok"], Value::Null);
    assert!(failed(&m.backup(&["status"])).contains("bad.jsonl"));

    fs::set_permissions(&bad, fs::Permissions::from_mode(0o644)).unwrap();
    ok(&m.backup(&["run"]));
    assert_eq!(m.dump(&m.repo(), &m.key(), &bad).stdout, b"bad\n");
    assert_eq!(m.state()["error"], Value::Null);
}

#[test]
fn a_folder_that_is_missing_or_holds_the_repository_and_a_lost_key_are_refused() {
    let m = Machine::new();
    append(&m.claude().join("s.jsonl"), "x\n");
    m.settings("[backup]\nextra-folders = [\"~/nowhere\"]\n");
    let e = failed(&m.backup(&["run"]));
    assert!(
        e.contains("[backup] extra-folders names ~/nowhere, which does not exist."),
        "{e}"
    );
    assert_eq!(
        m.snapshots(&m.repo(), &m.key()).len(),
        1,
        "the rest went in"
    );

    m.settings("[backup]\nextra-folders = [\"~/.ai\"]\n");
    let e = failed(&m.backup(&["run"]));
    assert!(
        e.contains("~/.ai holds or sits in the repository ~/.ai/backup"),
        "{e}"
    );

    m.settings("");
    fs::remove_file(m.ai().join("backup.key")).unwrap();
    let e = failed(&m.backup(&["run"]));
    assert!(
        e.contains("~/.ai/backup.key is gone, and it holds the password of the repository"),
        "{e}"
    );
    assert!(!m.ai().join("backup.key").exists(), "no new key is made");
}

#[test]
fn a_sessions_end_starts_a_run_once_the_repository_is_made_unless_switched_off() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    let end = || {
        let mut c = m.command(&["thread", "hook", "claude"]);
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        let event = r#"{"hook_event_name":"SessionEnd","session_id":"s"}"#;
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(event.as_bytes()).unwrap();
        drop(stdin);
        let o = child.wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&o.stderr), "");
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "",
            "attached to nothing"
        );
    };

    // No repository yet: backups begin with a run, not with a session.
    end();
    // Any run it started has ended: what it would have done is done.
    common::ended(&m.root);
    assert!(!m.repo().exists() && m.state().is_null());

    ok(&m.backup(&["run"]));
    let first = m.state()["snapshot"].clone();
    m.settings("[backup]\non-session-end = false\n");
    append(&transcript, "two\n");
    end();
    common::ended(&m.root);
    assert_eq!(m.state()["snapshot"], first);

    m.settings("");
    end();
    until("the run a session's end started", || {
        m.state()["snapshot"] != first
    });
    until("that run to end", || {
        File::open(m.ai().join("backup.lock"))
            .unwrap()
            .try_lock()
            .is_ok()
    });
    assert_eq!(
        m.dump(&m.repo(), &m.key(), &transcript).stdout,
        b"one\ntwo\n"
    );
}

#[test]
fn watch_runs_again_and_again_and_goes_on_after_a_run_that_failed() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    m.settings("[backup]\nevery = \"1s\"\nextra-folders = [\"~/later\"]\n");
    let mut watch = m
        .command(&["backup", "watch"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let snapshots = || m.state()["snapshot"].as_str().map(str::to_owned);
    until("the first snapshot", || snapshots().is_some());
    let first = snapshots();
    let mut err = BufReader::new(watch.stderr.take().unwrap());
    let mut line = String::new();
    err.read_line(&mut line).unwrap();
    assert_eq!(
        line,
        "[backup] extra-folders names ~/later, which does not exist.\n"
    );

    append(&m.home().join("later/l.jsonl"), "later\n");
    append(&transcript, "two\n");
    until("the next snapshot", || snapshots() != first);
    until("a run without a problem", || !m.state()["ok"].is_null());
    until("the watch to rest between runs", || {
        File::open(m.ai().join("backup.lock"))
            .unwrap()
            .try_lock()
            .is_ok()
    });
    watch.kill().unwrap();
    watch.wait().unwrap();
    assert_eq!(
        m.dump(&m.repo(), &m.key(), &transcript).stdout,
        b"one\ntwo\n"
    );
}

#[test]
fn status_tells_whether_a_watch_is_running_and_a_second_watch_is_turned_away() {
    let m = Machine::new();
    append(&m.claude().join("s.jsonl"), "x\n");
    m.settings("[backup]\nevery = \"1h\"\n");
    let off = "Runs: at each session's end and on `ai backup run`; `ai backup watch` (every 1h) \
               isn't running: start it, or enable services.ai-tools.backup in Home Manager\n";
    assert!(ok(&m.backup(&["status"])).contains(off));

    let mut watch = m
        .command(&["backup", "watch"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let lock = m.ai().join("backup-watch.lock");
    until("the watch to hold its lock", || {
        File::open(&lock).is_ok_and(|f| f.try_lock().is_err())
    });
    until("the watch's first run", || !m.state()["ok"].is_null());
    until("the watch to rest between runs", || {
        File::open(m.ai().join("backup.lock"))
            .unwrap()
            .try_lock()
            .is_ok()
    });
    let status = ok(&m.backup(&["status"]));
    assert!(
        status.contains(
            "Runs: every 1h under `ai backup watch` (running), and at each session's end\n"
        ),
        "{status}"
    );
    let e = failed(&m.backup(&["watch"]));
    assert_eq!(
        e,
        "Another `ai backup watch` is running: it holds ~/.ai/backup-watch.lock.\n"
    );
    assert!(watch.try_wait().unwrap().is_none());

    watch.kill().unwrap();
    watch.wait().unwrap();
    assert!(ok(&m.backup(&["status"])).contains(off));
}

#[test]
fn status_on_a_home_that_never_ran_a_backup_says_so_and_writes_nothing() {
    let m = Machine::new();
    fs::remove_dir_all(m.ai()).unwrap();
    let status = ok(&m.backup(&["status"]));
    assert!(
        status.contains("(not made yet: `ai backup run` makes it)"),
        "{status}"
    );
    assert!(status.ends_with("No run yet.\n"), "{status}");
    assert!(!m.ai().exists());
    let e = failed(&m.backup(&["check"]));
    assert!(e.contains("No repository at ~/.ai/backup to check"), "{e}");
}

#[test]
fn thread_backup_tells_where_what_each_thread_read_is_and_fails_on_what_is_lost() {
    let m = Machine::new();
    let host = host().unwrap();
    let a = m.claude().join("p/a.jsonl");
    append(&a, "one\n");
    m.read_by("dev", &host, &a, 0, b"one\n");

    let (out, err, ok_) = m.thread_backup();
    assert_eq!(
        out,
        "Threads in ~/ai read 1 file: 0 backed up, 1 with no backup.\n\
         No repository yet: `ai backup run` makes it.\n",
        "{err}"
    );
    assert!(ok_ && err.is_empty(), "{err}");
    assert!(!m.repo().exists(), "a check makes no repository");

    ok(&m.backup(&["run"]));
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(out, "Threads in ~/ai read 1 file: 1 backed up.\n", "{err}");
    assert!(ok_ && err.is_empty(), "{err}");

    // The file grew, and the thread read on: not in a snapshot until the next run.
    append(&a, "two\n");
    m.read_by("dev", &host, &a, 4, b"one\ntwo\n");
    let (out, _, ok_) = m.thread_backup();
    assert_eq!(
        out,
        "Threads in ~/ai read 1 file: 0 backed up, 1 not yet backed up.\n"
    );
    assert!(ok_);
    ok(&m.backup(&["run"]));

    // Gone from the harness's folder, its bytes are read back from the repository. A file
    // changed under the thread has a version in an older snapshot and one in the file.
    fs::remove_file(&a).unwrap();
    let odd = m.claude().join("p/c[1]*.jsonl");
    append(&odd, "first version\n");
    m.read_by("dev", &host, &odd, 0, b"first version\n");
    ok(&m.backup(&["run"]));
    fs::write(&odd, "second\n").unwrap();
    m.read_by("dev", &host, &odd, 0, b"second\n");
    ok(&m.backup(&["run"]));
    append(
        &m.claude().join("p/c11.jsonl"),
        "another file the pattern must not match\n",
    );
    ok(&m.backup(&["run"]));
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(out, "Threads in ~/ai read 2 files: 2 backed up.\n", "{err}");
    assert!(ok_ && err.is_empty(), "{err}");

    // Bytes neither a file nor a snapshot holds are lost, and so are bytes a snapshot holds
    // only part of. A thread whose records can't be read fails the check too.
    let never = m.claude().join("p/b.jsonl");
    m.read_by("other", &host, &never, 0, b"never\n");
    m.read_by("other", &host, &a, 0, b"one\ntwo\nthree\n");
    m.read_by("away", "elsewhere", Path::new("/far/s.jsonl"), 0, b"far\n");
    append(
        &m.home().join("ai/projects/repo/threads/bad/sources.jsonl"),
        "{\"hash\":\"abc\"}\n",
    );
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(
        out,
        "Threads in ~/ai read 5 files: 2 backed up, 1 on another machine, 2 lost.\n\
         \x20 /far/s.jsonl: repo.away read 4B of it on elsewhere, and no repository here holds \
         them.\n",
        "{err}"
    );
    assert_eq!(
        err,
        "Thread repo.bad: source record 1 is corrupt: missing field `harness` at line 1 column \
         14\n\
         ~/.claude/projects/p/a.jsonl: the 14B repo.other read of it are lost: the file no \
         longer holds them, and no repository does.\n\
         ~/.claude/projects/p/b.jsonl: the 6B repo.other read of it are lost: the file no \
         longer holds them, and no repository does.\n"
    );
    assert!(!ok_);
}

/// A machine whose thread dev read session s-1's transcript and its subagent's meta file, at
/// two versions the meta file was rewritten through before a run backed up the second: the
/// transcript and the meta file.
fn meta_rewritten_before_a_run() -> (Machine, PathBuf, PathBuf) {
    let m = Machine::new();
    let host = host().unwrap();
    let transcript = m.claude().join("p/s-1.jsonl");
    append(&transcript, "one\n");
    m.read_by("dev", &host, &transcript, 0, b"one\n");
    let meta = m.claude().join("p/s-1/subagents/agent-a1.meta.json");
    append(&meta, "{\"agentType\":\"fork\"}");
    m.read_by("dev", &host, &meta, 0, b"{\"agentType\":\"fork\"}");
    fs::write(&meta, "{\"agentType\":\"fork\",\"x\":1}").unwrap();
    m.read_by("dev", &host, &meta, 0, b"{\"agentType\":\"fork\",\"x\":1}");
    ok(&m.backup(&["run"]));
    (m, transcript, meta)
}

#[test]
fn a_replaced_version_of_a_file_its_harness_rewrites_is_not_lost() {
    let (m, _, _) = meta_rewritten_before_a_run();
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(out, "Threads in ~/ai read 2 files: 2 backed up.\n", "{err}");
    assert!(ok_ && err.is_empty(), "{err}");
}

#[test]
fn the_newest_version_of_a_rewritten_file_is_held_while_the_file_is_there() {
    let (m, transcript, meta) = meta_rewritten_before_a_run();
    let host = host().unwrap();
    // Recorded at a newer version, then rewritten with no sync after: the file is there, and
    // the snapshot holds it as it was.
    fs::write(&meta, "{\"agentType\":\"fork\",\"x\":22}").unwrap();
    m.read_by("dev", &host, &meta, 0, b"{\"agentType\":\"fork\",\"x\":22}");
    fs::write(&meta, "{}").unwrap();
    // Another subagent's meta file rewritten the same way, and the transcript grown: on disk
    // and in no snapshot yet, alike.
    let other = meta.with_file_name("agent-b2.meta.json");
    append(&other, "{\"agentType\":\"fork\",\"x\":1}");
    m.read_by("dev", &host, &other, 0, b"{\"agentType\":\"fork\",\"x\":1}");
    fs::write(&other, "{}").unwrap();
    append(&transcript, "two\n");
    m.read_by("dev", &host, &transcript, 4, b"one\ntwo\n");
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(
        out, "Threads in ~/ai read 3 files: 1 backed up, 2 not yet backed up.\n",
        "{err}"
    );
    assert!(ok_ && err.is_empty(), "{err}");
}

#[test]
fn the_newest_version_of_a_rewritten_file_gone_and_any_of_a_transcript_can_still_be_lost() {
    let (m, transcript, meta) = meta_rewritten_before_a_run();
    let host = host().unwrap();
    // The newest version of the meta file, and the transcript as it grew, in no snapshot; the
    // meta file gone, the transcript cut.
    fs::write(&meta, "{\"agentType\":\"fork\",\"x\":22}").unwrap();
    m.read_by("dev", &host, &meta, 0, b"{\"agentType\":\"fork\",\"x\":22}");
    fs::remove_file(&meta).unwrap();
    append(&transcript, "two\n");
    m.read_by("dev", &host, &transcript, 4, b"one\ntwo\n");
    fs::write(&transcript, "cut\n").unwrap();
    m.read_by("dev", &host, &transcript, 0, b"cut\n");
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(
        out, "Threads in ~/ai read 2 files: 0 backed up, 2 lost.\n",
        "{err}"
    );
    assert_eq!(
        err,
        "~/.claude/projects/p/s-1/subagents/agent-a1.meta.json: the 27B repo.dev read of it \
         are lost: the file no longer holds them, and no repository does.\n\
         ~/.claude/projects/p/s-1.jsonl: the 8B repo.dev read of it are lost: the file no \
         longer holds them, and no repository does.\n"
    );
    assert!(!ok_);
}

#[test]
fn what_a_thread_read_comes_back_from_the_remote_and_a_database_from_its_copy() {
    let m = Machine::new();
    let host = host().unwrap();
    let remote = m.root.join("remote");
    m.settings(&format!(
        "[backup.remote]\nrepository = \"{}\"\npassword-command = \"echo remote-password\"\n",
        remote.display()
    ));
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    let db = m.home().join(".local/share/opencode/opencode.db");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES ('kept');")
        .unwrap();
    ok(&m.backup(&["run"]));
    let staged = m
        .ai()
        .join("backup-staging")
        .join(db.strip_prefix("/").unwrap());
    let copy = fs::read(&staged).unwrap();
    m.read_by("dev", &host, &transcript, 0, b"one\n");
    m.read_by("dev", &host, &db, 0, &copy);

    // The database itself may differ from its copy by then; the copy in the snapshot serves.
    fs::remove_file(&db).unwrap();
    fs::remove_file(&transcript).unwrap();
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(out, "Threads in ~/ai read 2 files: 2 backed up.\n", "{err}");
    assert!(ok_ && err.is_empty(), "{err}");

    // With the local repository gone, the remote one holds them still.
    fs::remove_dir_all(m.repo()).unwrap();
    fs::remove_dir_all(m.ai().join("backup-staging")).unwrap();
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(out, "Threads in ~/ai read 2 files: 2 backed up.\n", "{err}");
    assert!(ok_ && err.is_empty(), "{err}");

    // A password command that fails is said, and the check fails rather than call bytes lost.
    m.settings(&format!(
        "[backup.remote]\nrepository = \"{}\"\npassword-command = \"exit 3\"\n",
        remote.display()
    ));
    let (out, err, ok_) = m.thread_backup();
    assert_eq!(out, "", "{err}");
    assert_eq!(
        err,
        "`[backup.remote] password-command = \"exit 3\"` failed: exit status: 3.\n"
    );
    assert!(!ok_);
}

#[test]
fn thread_backup_needs_no_restic_while_every_file_holds_what_was_read() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    m.read_by("dev", &host().unwrap(), &transcript, 0, b"one\n");
    let o = m
        .command(&["thread", "backup"])
        .env("PATH", m.root.join("empty"))
        .output()
        .unwrap();
    assert!(ok(&o).contains("1 with no backup"));
}

/// A child thread's reads are told by its address, which holds the child's whole name.
#[test]
fn thread_backup_tells_a_child_thread_by_its_address() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    m.read_by("dev", &host().unwrap(), &transcript, 0, b"one\n");
    m.read_by("dev.pair", "elsewhere", &transcript, 0, b"one\n");
    let o = m
        .command(&["thread", "backup"])
        .env("PATH", m.root.join("empty"))
        .output()
        .unwrap();
    let said = format!("{}{}", stdout(&o), stderr(&o));
    assert!(said.contains("repo.dev.pair read"), "{said}");
}

/// What a stand-in for restic does as one that works and finds nothing new.
const NOTHING_NEW: &str = r#"mkdir -p ~/.ai/backup && touch ~/.ai/backup/config
case " $* " in
*' snapshots '*) echo '[]' ;;
*) echo '{"message_type":"summary","files_new":0,"files_changed":0,"data_added":0}' ;;
esac"#;

/// A key or a repository on a disk that is not mounted looks like one that is gone.
#[test]
fn no_key_is_made_in_the_place_of_one_that_is_out_of_reach() {
    let m = Machine::new();
    let key = m.ai().join("backup.key");
    let disk = m.root.join("disk");
    symlink(disk.join("key"), &key).unwrap();
    let run = || {
        let mut c = m.command(&["backup", "run"]);
        c.env("PATH", m.stand_in(NOTHING_NEW)).output().unwrap()
    };
    let e = failed(&run());
    assert!(
        e.contains("~/.ai/backup.key is a link to a file that is gone"),
        "{e}"
    );
    assert_eq!(fs::read_link(&key).unwrap(), disk.join("key"));
    assert!(!m.repo().exists());

    fs::create_dir(&disk).unwrap();
    fs::write(disk.join("key"), "kept\n").unwrap();
    ok(&run());
    fs::remove_dir_all(m.repo()).unwrap();
    fs::write(disk.join("key"), "").unwrap();
    fs::remove_file(&key).unwrap();
    let e = failed(&run());
    assert!(e.contains("~/.ai/backup.json tells of a backup"), "{e}");
    assert!(!key.exists() && !m.repo().exists());
}

/// A run stopped between making its key file and filling it left the file empty.
#[test]
fn an_empty_key_is_filled_unless_a_repository_was_made_with_another() {
    let m = Machine::new();
    append(&m.claude().join("s.jsonl"), "x\n");
    let key = m.ai().join("backup.key");
    File::create(&key).unwrap();
    ok(&m.backup(&["run"]));
    assert_eq!(fs::read_to_string(&key).unwrap().trim().len(), 64);
    let mode = fs::metadata(&key).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(m.snapshots(&m.repo(), &m.key()).len(), 1);

    File::create(&key).unwrap();
    let e = failed(&m.backup(&["run"]));
    assert!(
        e.contains("~/.ai/backup.key is empty, and it holds the password of the repository"),
        "{e}"
    );
    assert_eq!(fs::read(&key).unwrap(), b"", "no new key is made");
    // Told as well with no record of a snapshot, which a run asks restic for.
    fs::remove_file(m.ai().join("backup.json")).unwrap();
    assert_eq!(failed(&m.backup(&["run"])), e);
}

/// A program and all it runs, in a process group of their own; killed when dropped.
struct Group(Child);

impl Group {
    fn start(mut c: Command) -> Group {
        Group(c.process_group(0).spawn().unwrap())
    }

    /// Kills the whole group at once, as a power cut or a service stopped by force does; whether
    /// that ended the program, rather than it having ended by itself.
    fn kill(&mut self) -> bool {
        let group = self.0.id().try_into().unwrap();
        // SAFETY: killpg takes a group and a signal; the group is this test's, and stands at
        // least until the child it is named after has been waited for, below.
        unsafe { libc::killpg(group, libc::SIGKILL) };
        self.0.wait().unwrap().signal() == Some(libc::SIGKILL)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|ended| ended.is_none()) {
            self.kill();
        }
    }
}

#[test]
fn a_killed_check_leaves_no_lock_behind() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    m.read_by("dev", &host().unwrap(), &transcript, 0, b"one\n");
    ok(&m.backup(&["run"]));
    until("a check killed before its end", || {
        // Killed, restic leaves its cache for the check in TMPDIR.
        let mut c = m.command(&["backup", "check", "--read-data"]);
        c.stdout(Stdio::piped()).env("TMPDIR", &m.root);
        let mut check = Group::start(c);
        let out = BufReader::new(check.0.stdout.take().unwrap());
        // restic says so once it has opened the repository, locked if it locks it.
        assert!(out.lines().any(|l| l.unwrap() == "load indexes"));
        check.kill()
    });
    assert_eq!(m.locks(), 0);

    // A run, and all that reading a file back asks of restic, go on.
    append(&transcript, "two\n");
    assert!(ok(&m.backup(&["run"])).contains("1 file new or changed"));
    fs::remove_file(&transcript).unwrap();
    let (out, err, _) = m.thread_backup();
    assert_eq!(out, "Threads in ~/ai read 1 file: 1 backed up.\n", "{err}");
}

/// A restic that was killed leaves its lock. `ai` removes none, since restic itself can't always
/// tell a dead program's from a live one's.
#[test]
fn a_check_goes_on_beside_a_killed_backups_lock_and_a_run_that_cant_tells_how_to_remove_it() {
    let m = Machine::new();
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    ok(&m.backup(&["run"]));
    let restic = |args: &[&str]| {
        let mut c = isolated("restic", &m.root);
        c.arg("--repo").arg(m.repo()).arg(m.key()).args(args);
        c.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .env("TMPDIR", &m.root);
        Group::start(c)
    };

    // A backup's lock lets others in, but for a check, which would have the repository alone.
    let mut backup = restic(&["backup", "--stdin"]);
    until("the backup's lock", || m.locks() == 1);
    assert!(backup.kill());
    let out = ok(&m.backup(&["check"]));
    assert!(out.contains("no errors were found"), "{out}");
    append(&transcript, "two\n");
    ok(&m.backup(&["run"]));
    assert_eq!(m.locks(), 1);

    // The lock of a check run by hand lets no one in.
    ok(&m.restic(&m.repo(), &m.key(), &["unlock"]));
    until("the lock of a killed check", || {
        let mut check = restic(&["check", "--read-data"]);
        while m.locks() == 0 && check.0.try_wait().unwrap().is_none() {
            thread::sleep(Duration::from_millis(5));
        }
        check.kill() && m.locks() == 1
    });
    append(&transcript, "three\n");
    let e = failed(&m.backup(&["run"]));
    assert!(e.contains("already locked exclusively by PID"), "{e}");
    assert_eq!(failed(&m.backup(&["status"])), e);
    let told = e.split('`').find(|c| c.starts_with("restic --repo"));
    let mut unlock = isolated("sh", &m.root);
    ok(&unlock.arg("-c").arg(told.expect(&e)).output().unwrap());
    ok(&m.backup(&["run"]));
}

#[test]
fn a_run_that_was_killed_or_could_not_save_how_it_went_is_told_as_not_finished() {
    let m = Machine::new();
    let run = |restic: &str| {
        let mut c = m.command(&["backup", "run"]);
        c.env("PATH", m.stand_in(restic)).output().unwrap()
    };

    let mut first = m.waiting("run");
    assert!(ok(&m.backup(&["status"])).ends_with("A run is in progress.\nNo run yet.\n"));
    assert!(first.kill());
    let o = m.backup(&["status"]);
    let (out, e) = (stdout(&o), failed(&o));
    assert!(out.contains("Last run: started "), "{out}");
    assert!(
        out.ends_with("It did not finish; no run has gone without a problem yet.\n"),
        "{out}"
    );
    assert!(e.contains("stopped before its end"), "{e}");
    assert!(m.state().is_null());

    ok(&run(NOTHING_NEW));
    let out = ok(&m.backup(&["status"]));
    assert!(!out.contains("did not finish"), "{out}");
    // An ai of v0.21.1 or before refuses backup.json with any other field, and then backs up
    // nothing: the file has these alone, and a run that does not finish leaves it as it was.
    let state = m.state();
    let fields: BTreeSet<&str> = state.as_object().unwrap().keys().map(|k| &**k).collect();
    assert_eq!(
        fields,
        BTreeSet::from(["copied", "error", "ok", "ran", "snapshot"])
    );

    // Nothing can be written in ~/.ai by the time the run ends, as on a disk it filled.
    let o = run("chmod 500 ~/.ai; echo no room >&2; exit 1");
    let root = fs::write(m.ai().join("probe"), "").is_ok();
    fs::set_permissions(m.ai(), fs::Permissions::from_mode(0o700)).unwrap();
    if root {
        return; // Root writes everywhere.
    }
    let e = failed(&o);
    assert!(e.contains("no room") && e.contains("~/.ai: "), "{e}");
    assert_eq!(m.state(), state);
    let o = m.backup(&["status"]);
    let (out, _) = (stdout(&o), failed(&o));
    assert!(
        out.contains("It did not finish; the last run without a problem: "),
        "{out}"
    );
}

#[test]
fn a_run_that_did_not_finish_is_told_while_a_check_runs() {
    let m = Machine::new();
    append(&m.repo().join("config"), "made up\n");
    fs::write(m.ai().join("backup.key"), "made up\n").unwrap();
    assert!(m.waiting("run").kill());
    let _check = m.waiting("check");
    let o = m.backup(&["status"]);
    let out = stdout(&o);
    assert!(out.contains("A check is in progress.\n"), "{out}");
    assert!(out.contains("It did not finish; "), "{out}");
    failed(&o);
}

#[test]
fn a_snapshot_a_killed_run_had_not_copied_yet_is_copied_by_the_next() {
    let m = Machine::new();
    let remote = m.root.join("remote");
    m.settings(&format!(
        "[backup.remote]\nrepository = \"{}\"\npassword-command = \"echo remote-password\"\n",
        remote.display()
    ));
    let transcript = m.claude().join("s.jsonl");
    append(&transcript, "one\n");
    ok(&m.backup(&["run"]));

    append(&transcript, "two\n");
    let mut c = m.command(&["backup", "run"]);
    c.env(
        "PATH",
        m.stand_in(
            "case \" $* \" in *' copy '*) touch ~/waits; exec sleep 600 ;; esac\n\
             PATH=${PATH#*:} exec restic \"$@\"",
        ),
    );
    let mut run = Group::start(c);
    until("the copy to start", || m.home().join("waits").exists());
    assert!(run.kill());

    let out = ok(&m.backup(&["run"]));
    assert!(out.contains("Nothing changed"), "{out}");
    assert!(out.contains("Copied every snapshot to"), "{out}");
    let local = m.snapshots(&m.repo(), &m.key());
    let copies = m.snapshots(&remote, "--password-command=echo remote-password");
    assert_eq!((local.len(), copies.len()), (2, 2));
    assert_eq!(m.state()["snapshot"], local[1]["id"]);
}

#[test]
fn a_check_fails_on_a_backup_with_a_changed_byte_or_a_missing_file() {
    let m = Machine::new();
    // Enough of a transcript that its bytes are in the largest file of the repository.
    let text: String = (0u32..1000).map(|n| sha256(&n.to_le_bytes())).collect();
    append(&m.claude().join("s.jsonl"), &text);
    ok(&m.backup(&["run"]));
    let data = fs::read_dir(m.repo().join("data"))
        .unwrap()
        .flat_map(|d| fs::read_dir(d.unwrap().path()).unwrap())
        .map(|f| f.unwrap().path())
        .max_by_key(|f| fs::metadata(f).unwrap().len())
        .unwrap();
    let mut bytes = fs::read(&data).unwrap();
    bytes[1000] ^= 1;
    fs::remove_file(&data).unwrap();
    fs::write(&data, &bytes).unwrap();
    let e = failed(&m.backup(&["check", "--read-data"]));
    assert!(e.contains("repository contains errors"), "{e}");

    fs::remove_file(&data).unwrap();
    let e = failed(&m.backup(&["check"]));
    assert!(e.contains("repository contains errors"), "{e}");
}
