//! A signal `ai` was started ignoring stays ignored while it commits, and a signal that ends
//! `ai` ends the programs it runs in process groups of their own.

use std::{
    fs,
    io::Write,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use ai_tools::{claude_code, project::Project, settings_file::Homes};
use tempfile::TempDir;

/// A notes store whose next commit stops while its git holds `HEAD.lock`: the lock of the branch
/// HEAD names is held, and the repository's config has ref locks waited on for a minute.
struct Stalled {
    tmp: TempDir,
}

impl Stalled {
    fn new() -> Stalled {
        let s = Stalled {
            tmp: TempDir::new().unwrap(),
        };
        fs::create_dir(s.tmp.path().join("home")).unwrap();
        let out = s.add("first").output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let mut config = fs::OpenOptions::new()
            .append(true)
            .open(s.git_dir().join("config"))
            .unwrap();
        writeln!(config, "[core]\n\tfilesRefLockTimeout = 60000").unwrap();
        fs::write(s.branch_lock(), "").unwrap();
        s
    }

    /// The git directory of the notes, in `~/.ai/notes` of this sandbox's home.
    fn git_dir(&self) -> PathBuf {
        self.tmp.path().join("home/.ai/notes/.git")
    }

    fn branch_lock(&self) -> PathBuf {
        let head = fs::read_to_string(self.git_dir().join("HEAD")).unwrap();
        let branch = head.trim().strip_prefix("ref: ").unwrap();
        self.git_dir().join(format!("{branch}.lock"))
    }

    fn head_lock(&self) -> PathBuf {
        self.git_dir().join("HEAD.lock")
    }

    /// `ai notes add` of a note `title`.
    fn add(&self, title: &str) -> Command {
        let home = self.tmp.path().join("home");
        let mut c = Command::new(env!("CARGO_BIN_EXE_ai"));
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_CACHE_HOME", home.join(".cache"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("AI_NOTES_SUMMARISE", "0")
            .current_dir(self.tmp.path())
            .args(["notes", "add", "a.b", "A claim."])
            .args(["--confidence", "reported", "--title", title])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    /// Starts `c` and returns once its git holds `HEAD.lock`, waiting for the branch's.
    fn stall(&self, mut c: Command) -> Running {
        let r = Running(Some(c.spawn().unwrap()));
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.head_lock().exists() {
            assert!(Instant::now() < deadline, "git never took HEAD.lock");
            thread::sleep(Duration::from_millis(5));
        }
        r
    }
}

/// A child killed if the test ends before it does.
struct Running(Option<Child>);

impl Running {
    fn signal(&self, sig: libc::c_int) {
        // SAFETY: kill takes a pid and a signal; the pid is our own unreaped child's.
        assert_eq!(
            unsafe { libc::kill(self.0.as_ref().unwrap().id() as libc::pid_t, sig) },
            0
        );
    }

    fn wait(mut self) -> Output {
        self.0.take().unwrap().wait_with_output().unwrap()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(c) = &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn a_signal_ignored_when_ai_starts_stays_ignored() {
    let s = Stalled::new();
    let mut c = s.add("second");
    // SAFETY: between fork and exec this only sets a signal's disposition, which is
    // async-signal-safe.
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let ai = s.stall(c);
    ai.signal(libc::SIGHUP);
    fs::remove_file(s.branch_lock()).unwrap();
    let out = ai.wait();
    assert!(out.status.success(), "{}", text(&out));
    assert!(!s.head_lock().exists());
}

/// A project with thread `dev`, to which Claude Code session `s-1` is attached, and a fake
/// `claude` whose `claude agents --json` starts a grandchild and never answers.
struct Listing {
    tmp: TempDir,
}

impl Listing {
    fn new() -> Listing {
        let l = Listing {
            tmp: TempDir::new().unwrap(),
        };
        for d in ["home/.ai", "claude", "bin", "out", "repo"] {
            fs::create_dir_all(l.path(d)).unwrap();
        }
        fs::write(l.path("home/.ai/ai.toml"), "[thread]\nbackground = false\n").unwrap();
        Project::init_in(&l.repo(), &Homes::at(&l.path("home"))).unwrap();
        let sh = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("sh"))
            .find(|p| p.is_file())
            .expect("sh on PATH");
        let claude = l.path("bin/claude");
        fs::write(
            &claude,
            format!(
                "#!{sh}\nif [ \"$1\" = agents ]; then\n  sleep 600 &\n  echo $! > {out}/grandchild\n  \
                 echo $$ > {out}/claude\n  wait\nfi\n",
                sh = sh.display(),
                out = l.path("out").display()
            ),
        )
        .unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
        let out = l.ai(&["new", "dev"]).output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let project = l
            .path("claude/projects")
            .join(claude_code::project_dir(&l.repo()));
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("s-1.jsonl"),
            concat!(
                r#"{"type":"user","uuid":"u0","parentUuid":null,"timestamp":"2026-10-14T10:00:00.000Z","origin":{"kind":"human"},"message":{"role":"user","content":"ask"}}"#,
                "\n",
                r#"{"type":"assistant","uuid":"a0","parentUuid":"u0","timestamp":"2026-10-14T10:00:00.000Z","message":{"model":"claude-opus-5-5","role":"assistant","content":[{"type":"text","text":"reply"}]}}"#,
                "\n"
            ),
        )
        .unwrap();
        let out = l
            .ai(&["attach", "dev"])
            .env("CLAUDE_CODE_SESSION_ID", "s-1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        l
    }

    fn path(&self, p: &str) -> PathBuf {
        self.tmp.path().join(p)
    }

    fn repo(&self) -> PathBuf {
        self.path("repo")
    }

    /// `ai thread args`, run in the project.
    fn ai(&self, args: &[&str]) -> Command {
        let home = self.path("home");
        let path = std::env::var_os("PATH").unwrap();
        let mut paths = vec![self.path("bin")];
        paths.extend(std::env::split_paths(&path));
        let mut c = Command::new(env!("CARGO_BIN_EXE_ai"));
        c.env_clear()
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("HOME", &home)
            .env("CLAUDE_CONFIG_DIR", self.path("claude"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_CACHE_HOME", home.join(".cache"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", self.tmp.path())
            .env("AI_MEMORY_SUMMARISE", "0")
            .current_dir(self.repo())
            .arg("thread")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    /// The pid the fake `claude` wrote to `out/name`, once it has.
    fn pid(&self, name: &str) -> Option<libc::pid_t> {
        fs::read_to_string(self.path("out").join(name))
            .ok()?
            .trim()
            .parse()
            .ok()
    }
}

/// Kills, when dropped, the processes a test found that outlived `ai`.
struct Stray(Vec<libc::pid_t>);

impl Drop for Stray {
    fn drop(&mut self) {
        for &pid in &self.0 {
            if alive(pid) {
                // SAFETY: kill takes a pid and a signal; this pid is the test's fake program's.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

/// Whether `pid` runs: it exists and is not a zombie waiting to be reaped.
fn alive(pid: libc::pid_t) -> bool {
    fs::read_to_string(Path::new("/proc").join(pid.to_string()).join("stat")).is_ok_and(|s| {
        s.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'))
    })
}

/// `ai thread remove`, waiting on `claude agents --json`, is sent `sig`; the fake `claude` and
/// the grandchild it started end with `ai`.
fn ends_with_ai(sig: libc::c_int) {
    let l = Listing::new();
    let ai = Running(Some(l.ai(&["remove", "dev"]).spawn().unwrap()));
    let deadline = Instant::now() + Duration::from_secs(30);
    let pids = loop {
        if let (Some(c), Some(g)) = (l.pid("claude"), l.pid("grandchild")) {
            break Stray(vec![c, g]);
        }
        assert!(Instant::now() < deadline, "claude agents never started");
        thread::sleep(Duration::from_millis(5));
    };
    ai.signal(sig);
    let out = ai.wait();
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&out.status),
        Some(sig),
        "{}",
        text(&out)
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while pids.0.iter().any(|&p| alive(p)) {
        assert!(
            Instant::now() < deadline,
            "outlived ai: {:?}",
            pids.0.iter().filter(|&&p| alive(p)).collect::<Vec<_>>()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn sigint_ends_what_ai_runs_in_a_group_of_its_own() {
    ends_with_ai(libc::SIGINT);
}

#[test]
fn sigterm_ends_what_ai_runs_in_a_group_of_its_own() {
    ends_with_ai(libc::SIGTERM);
}
