//! `ai server`, as the process that it is: starting, answering, refusing a second one, and stopping.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use tempfile::TempDir;

mod common;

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
