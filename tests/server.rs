//! `ai server`, as the process that it is: starting, answering, refusing a second one, stopping, and
//! taking a socket passed to it; and how a command gets to a server that is not older than itself.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{PermissionsExt, symlink},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use ai_server::{
    service::{SERVICE, SOCKET, Service},
    summaries::Setup,
};
use ai_tools::{server::client_of, settings_file::Homes, snapshots};
use tempfile::TempDir;

mod common;

/// How long a test waits for a server.
const LIMIT: Duration = Duration::from_secs(30);

/// `ai server run` for the home of a test, killed with it.
struct Server(Child);

impl Server {
    /// Starts it, and waits until it says that it listens.
    fn start(root: &Path) -> Server {
        let mut child = command(root, "run").stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.contains("listens on"), "{line:?}");
        Server(child)
    }

    fn signal(&self, signal: libc::c_int) {
        // SAFETY: kill takes a process id and a signal, and the child is not yet waited for.
        assert_eq!(unsafe { libc::kill(self.0.id() as libc::pid_t, signal) }, 0);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn command(root: &Path, name: &str) -> Command {
    let mut c = common::ai(root);
    c.args(["server", name]);
    c
}

fn socket(root: &Path) -> PathBuf {
    root.join("home/.ai/server.sock")
}

/// Tries `done` until it holds, up to 30 seconds.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_second_server_is_refused_and_the_first_still_answers() {
    let tmp = TempDir::new().unwrap();
    let none = command(tmp.path(), "status").output().unwrap();
    assert_eq!(common::code(&none), 1);
    assert_eq!(
        common::stderr(&none),
        "No server runs for ~/.ai. `ai server run` starts one.\n"
    );

    let server = Server::start(tmp.path());
    let second = command(tmp.path(), "run").output().unwrap();
    assert_eq!(common::code(&second), 1);
    let why = common::stderr(&second);
    assert!(why.contains("A server already runs for"), "{why}");

    let status = common::ok(&command(tmp.path(), "status").output().unwrap());
    assert!(status.contains("Data folder: ~/.ai\n"), "{status}");
    assert!(
        status.contains(&format!("Process: {}\n", server.0.id())),
        "{status}"
    );
    assert!(status.contains("Device: device_"), "{status}");
    assert!(status.contains("Records: 1\n"), "{status}");
    assert!(status.ends_with("Summaries: all written\n"), "{status}");
    let mode = fs::metadata(socket(tmp.path())).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o600, "others can open the socket");
}

#[test]
fn a_server_starts_where_a_killed_one_left_its_socket() {
    let tmp = TempDir::new().unwrap();
    drop(Server::start(tmp.path()));
    assert!(socket(tmp.path()).exists());
    let _next = Server::start(tmp.path());
    common::ok(&command(tmp.path(), "status").output().unwrap());
}

#[test]
fn a_stop_refuses_new_connections_and_finishes_the_request_in_flight() {
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let tmp = TempDir::new().unwrap();
        let mut server = Server::start(tmp.path());
        let mut request = UnixStream::connect(socket(tmp.path())).unwrap();
        request
            .write_all(b"GET /v1/status HTTP/1.1\r\nHost: ai\r\n")
            .unwrap();
        wait_until("the server reads the request's start", || {
            unread(&request) == 0
        });

        server.signal(signal);
        wait_until("a new connection is refused", || {
            UnixStream::connect(socket(tmp.path())).is_err()
        });
        assert!(server.0.try_wait().unwrap().is_none(), "it did not wait");
        let status = command(tmp.path(), "status").output().unwrap();
        assert!(common::stderr(&status).contains("is stopping"));

        request.write_all(b"\r\n").unwrap();
        let mut answer = String::new();
        request.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
        assert!(server.0.wait().unwrap().success());
    }
}

/// How much of what was written to `stream` its other end has yet to read; 0 once it has read all.
fn unread(stream: &UnixStream) -> libc::c_int {
    let mut bytes = 0;
    // SAFETY: TIOCOUTQ writes one int, to `bytes`.
    let failed = unsafe { libc::ioctl(stream.as_raw_fd(), libc::TIOCOUTQ, &mut bytes) };
    assert_eq!(failed, 0);
    bytes
}

/// As under systemd: the socket is there before the server, and a request made then is answered once
/// it runs. The socket stays open when the server ends, for the next one.
#[test]
fn a_server_answers_on_the_socket_passed_to_it() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("home/.ai")).unwrap();
    let listener = UnixListener::bind(socket(tmp.path())).unwrap();
    let mut early = UnixStream::connect(socket(tmp.path())).unwrap();
    early
        .write_all(b"GET /v1/status HTTP/1.1\r\nHost: ai\r\nConnection: close\r\n\r\n")
        .unwrap();

    // The shell knows the process id that LISTEN_PID is to hold, which the server keeps.
    let mut c = common::isolated("sh", tmp.path());
    c.args([
        "-c",
        "LISTEN_FDS=1 LISTEN_PID=$$ exec \"$0\" server run",
        env!("CARGO_BIN_EXE_ai"),
    ]);
    let fd = listener.as_raw_fd();
    // SAFETY: fcntl and dup2 are async-signal-safe. The copy at 3 is left open for the program.
    unsafe {
        c.pre_exec(move || {
            let passed = match fd {
                3 => libc::fcntl(3, libc::F_SETFD, 0),
                fd => libc::dup2(fd, 3),
            };
            match passed {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
    }
    let mut server = Server(c.spawn().unwrap());
    let mut answer = String::new();
    early.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");

    common::ok(&command(tmp.path(), "stop").output().unwrap());
    assert!(server.0.wait().unwrap().success());
    UnixStream::connect(socket(tmp.path())).unwrap();
}

/// The service of the home in `root`, whose systemd is played by a script. It says that the service runs
/// the process `runs` and starts `program`. What the units themselves do is not seen by it.
fn service(root: &Path, runs: u32, program: &Path) -> Service {
    let home = root.join("home");
    let systemctl = root.join("systemctl");
    let units = home.join(".config/systemd/user");
    fs::write(
        &systemctl,
        format!(
            r#"#!/bin/sh
export HOME='{home}' AI_HOME='{home}'
case "$2 $3 $4" in
"show --property=UnitPath --value") echo '/elsewhere {units}' ;;
"show-environment  ") echo 'HOME={home}' ;;
"show --property LoadState") test -e '{units}/{SOCKET}' && echo loaded || echo not-found ;;
"show --property ActiveState") echo inactive ;;
"show --property MainPID") echo {runs} ;;
"show --property ExecStart") echo '{{ path={program} ; argv[]={program} server run ; }}' ;;
"start {SOCKET} {SERVICE}")
    rm -f '{socket}'
    '{ai}' server run >/dev/null 2>&1 &
    while ! test -S '{socket}'; do sleep 0.01; done ;;
esac
"#,
            home = home.display(),
            units = units.display(),
            socket = socket(root).display(),
            program = program.display(),
            ai = env!("CARGO_BIN_EXE_ai"),
        ),
    )
    .unwrap();
    fs::set_permissions(&systemctl, fs::Permissions::from_mode(0o755)).unwrap();
    Service::new(&systemctl, &home, &home.join(".config"))
}

/// The `ai` under test as one of `version`, with the folder `bin` of `root` as its `PATH`.
fn program(root: &Path, version: &str) -> ai_tools::server::Program {
    ai_tools::server::Program {
        version: version.to_owned(),
        path: env!("CARGO_BIN_EXE_ai").into(),
        search_path: root.join("bin").into(),
    }
}

#[test]
fn a_command_replaces_an_older_server_and_installs_the_service_until_it_is_uninstalled() {
    let tmp = TempDir::new().unwrap();
    let homes = Homes::at(&tmp.path().join("home"));
    let version = env!("CARGO_PKG_VERSION");
    let this = program(tmp.path(), version);
    let installed = tmp.path().join("bin/ai");
    fs::create_dir(tmp.path().join("bin")).unwrap();
    symlink(&this.path, &installed).unwrap();
    // The older server runs in this process.
    let service = service(tmp.path(), std::process::id(), &this.path);

    let snapshots = snapshots::load(&homes).unwrap();
    let older =
        ai_server::server::start(&homes.machine, "0.0.1", snapshots, Setup::none()).unwrap();

    let mut notice = Vec::new();
    let client = client_of(&homes, &this, Some(&service), LIMIT, &mut notice).unwrap();
    older.stop().unwrap();
    let status = client.status(LIMIT).unwrap();
    assert_eq!(status.version, version);
    let notice = String::from_utf8(notice).unwrap();
    assert_eq!(notice.lines().count(), 2, "{notice}");
    let unit = fs::read_to_string(service.units().join(SERVICE)).unwrap();
    let start = format!("ExecStart=\"{}\" server run\n", installed.display());
    assert!(unit.contains(&start), "{unit}");

    client.stop(status.process_id, LIMIT).unwrap();
    assert!(ai_tools::server::uninstall(&homes, &service).unwrap());
    assert!(!service.units().join(SERVICE).exists() && !service.units().join(SOCKET).exists());
    let Err(e) = client_of(&homes, &this, Some(&service), LIMIT, &mut Vec::new()) else {
        panic!("it installed the service again");
    };
    assert!(e.to_string().contains("`ai server install`"), "{e}");
}
