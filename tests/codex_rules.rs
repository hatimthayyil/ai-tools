//! `ai` and Codex, as the programs that they are: whom `ai init` asks for rules and what Enter alone answers, and
//! what `ai` does in a session of Codex.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::symlink,
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    ptr,
    thread::sleep,
    time::{Duration, Instant},
};

use tempfile::TempDir;

mod common;

/// A user with `ai` and a Codex on `PATH`, whose Codex has a home and can read any rules.
struct User(TempDir);

/// A folder for a test that `ai` does not take for a temporary one, as it does `/tmp`.
fn folder() -> TempDir {
    let usual = std::env::temp_dir();
    let all = [
        usual.as_path(),
        Path::new("/var/tmp"),
        Path::new("/dev/shm"),
    ];
    let is_kept = |dir: &&&Path| fs::canonicalize(dir).is_ok_and(|dir| !dir.starts_with("/tmp"));
    let kept = all.iter().find(is_kept).expect("a folder outside /tmp");
    TempDir::new_in(kept).unwrap()
}

impl User {
    fn new() -> User {
        let tmp = folder();
        let root = tmp.path();
        for folder in ["bin", "work", "home/.ai", "home/.codex"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(
            root.join("home/.ai/ai.toml"),
            "[thread]\nharness = \"claude\"\n",
        )
        .unwrap();
        let codex = root.join("codex.sh");
        fs::write(&codex, "#!/bin/sh\necho '{\"decision\":\"allow\"}'\n").unwrap();
        // Another program copies them: one that this process wrote might still be open in a child of it.
        for (from, to) in [
            (Path::new(env!("CARGO_BIN_EXE_ai")), "ai"),
            (&codex, "codex"),
        ] {
            let to = root.join("bin").join(to);
            let copied = Command::new("cp").arg(from).arg(&to).status().unwrap();
            assert!(copied.success());
            fs::set_permissions(&to, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        User(tmp)
    }

    /// `ai init` in a folder that is no project.
    fn init(&self) -> Command {
        let bin = self.0.path().join("bin");
        let mut c = common::isolated(bin.join("ai"), self.0.path());
        c.arg("init")
            .current_dir(self.0.path().join("work"))
            .env("PATH", format!("{}:{}", bin.display(), common::path()));
        c
    }

    /// `ai init` with `keys` typed on its terminal once it asks: what it printed on stdout.
    fn answers(&self, keys: &[u8]) -> String {
        self.shown(self.init(), keys).0
    }

    /// `init` with `keys` typed on its terminal once it asks: what it printed on stdout, and what the terminal
    /// showed.
    fn shown(&self, mut init: Command, keys: &[u8]) -> (String, String) {
        let (mut master, slave) = terminal();
        init.stdin(slave.try_clone().unwrap())
            .stdout(Stdio::piped())
            .stderr(slave.try_clone().unwrap());
        let mut child = init.spawn().unwrap();
        drop(init);
        let deadline = Instant::now() + Duration::from_secs(30);
        while reads_lines(&slave) {
            assert!(child.try_wait().unwrap().is_none(), "it ended unasked");
            assert!(Instant::now() < deadline, "it never asked");
            sleep(Duration::from_millis(10));
        }
        drop(slave);
        master.write_all(keys).unwrap();
        let mut shown = Vec::new();
        let _ = master.read_to_end(&mut shown);
        let out = common::ok(&child.wait_with_output().unwrap());
        (out, String::from_utf8_lossy(&shown).replace('\r', ""))
    }

    fn rules(&self) -> PathBuf {
        self.0.path().join("home/.codex/rules/ai.rules")
    }

    /// That `init` ended well, asked nothing for want of a terminal, and wrote nothing.
    fn is_not_asked(&self, init: &Output) {
        let out = common::ok(init);
        let last = out.lines().last().unwrap();
        assert!(
            last.starts_with(
                "Codex: ~/.codex/rules/ai.rules is not written, as there is no terminal"
            ),
            "{out}"
        );
        assert!(!self.rules().parent().unwrap().exists());
    }
}

/// A pseudo-terminal: its master and slave ends.
fn terminal() -> (File, File) {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty writes the two descriptors, which are then owned here alone.
    unsafe {
        let made = libc::openpty(
            &mut master,
            &mut slave,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
        );
        assert_eq!(made, 0, "openpty: {}", io::Error::last_os_error());
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    }
}

/// Whether `terminal` gives lines, not keys: nothing has been asked yet.
fn reads_lines(terminal: &File) -> bool {
    let mut mode = MaybeUninit::<libc::termios>::uninit();
    // SAFETY: tcgetattr fills `mode` where it succeeds.
    let mode = unsafe {
        assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), mode.as_mut_ptr()), 0);
        mode.assume_init()
    };
    mode.c_lflag & libc::ICANON != 0
}

#[test]
fn enter_alone_is_no() {
    let user = User::new();
    let out = user.answers(b"\n");
    assert!(
        out.ends_with("Codex: ~/.codex/rules/ai.rules is not written.\n"),
        "{out}"
    );
    assert!(!user.rules().exists());
    user.answers(b"y\n");
    assert!(user.rules().exists(), "a yes writes them");
}

#[test]
fn the_rules_are_offered_only_where_both_stdin_and_stderr_are_a_terminal() {
    let user = User::new();
    let (mut master, slave) = terminal();
    master.write_all(b"y\n").unwrap();
    let to_a_file = user.init().stdin(slave.try_clone().unwrap()).output();
    user.is_not_asked(&to_a_file.unwrap());
    let mut from_a_file = user.init();
    from_a_file.stdin(Stdio::null()).stdout(Stdio::piped());
    from_a_file.stderr(slave);
    let child = from_a_file.spawn().unwrap();
    user.is_not_asked(&child.wait_with_output().unwrap());
}

#[test]
fn off_a_terminal_ai_init_writes_no_rules() {
    let user = User::new();
    user.is_not_asked(&user.init().stdin(Stdio::null()).output().unwrap());
}

#[test]
fn the_rules_name_ai_with_every_link_followed_and_the_user_is_warned_of_its_path() {
    let user = User::new();
    let root = user.0.path();
    fs::create_dir(root.join("links")).unwrap();
    symlink(root.join("bin/ai"), root.join("links/ai")).unwrap();
    let mut init = user.init();
    let path = format!("{0}/links:{0}/bin:{1}", root.display(), common::path());
    init.env("PATH", path);
    let (_, shown) = user.shown(init, b"y\n");
    let real = fs::canonicalize(root.join("bin/ai")).unwrap();
    let real = real.display();
    let rules = fs::read_to_string(user.rules()).unwrap();
    assert!(rules.contains(&format!("pattern=[\"{real}\", ")), "{rules}");
    assert!(!rules.contains("/links/"), "{rules}");
    assert!(
        shown.contains(&format!("must not: neither {real}, nor a folder")),
        "{shown}"
    );
    assert!(
        shown.contains("must not be able to write ~/.ai: "),
        "{shown}"
    );
}

#[test]
fn in_a_session_of_a_harness_ai_init_writes_no_rules() {
    let user = User::new();
    let (mut master, slave) = terminal();
    master.write_all(b"y\n").unwrap();
    let mut init = user.init();
    init.env("CODEX_THREAD_ID", "c-1")
        .stdin(slave.try_clone().unwrap())
        .stdout(Stdio::piped())
        .stderr(slave);
    let init = init.spawn().unwrap().wait_with_output().unwrap();
    let out = common::ok(&init);
    assert!(
        out.contains("\nCodex: no rules are offered. This runs in a session of codex"),
        "{out}"
    );
    assert!(!user.rules().exists());
}
