//! `ai app` as a program: what it prints and where it listens, that it leaves the store alone, and
//! what its page and its headers say to a browser. Which threads it lists and whom it answers is in
//! `spec/app.qnt`, and `src/app/replay.rs` tests it from there.

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::{ffi::OsStringExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Child, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant, SystemTime},
};

use ai_tools::{project::Project, settings_file::Homes, thread::Store};
use regex::Regex;
use tempfile::TempDir;

use common::{attach, create};

mod common;

/// The name of a project's folder that means something to HTML.
const MARKUP: &str = "<b title=\"x\">&amp;'";
/// The name of a project's folder in Arabic.
const ARABIC: &str = "مشروع";
/// What the server answers at, but for the exchange of the secret.
const PATHS: &[&str] = &["/", "/index.json", "/style.css"];

/// A user's home with projects in it, each with a checkout beside the home. Its threads are read
/// from the transcripts of `tests/fixtures/claude`.
struct Sandbox(TempDir);

impl Sandbox {
    /// A user with nothing of `ai`'s.
    fn bare() -> Sandbox {
        let s = Sandbox(TempDir::new().unwrap());
        fs::create_dir(s.root().join("home")).unwrap();
        s
    }

    /// `kiln` has a thread that is whole, one that cannot be read and an empty one, and two projects
    /// have names that `ai`'s own commands would not give them, but a rename by hand can.
    fn full() -> Sandbox {
        let s = Sandbox::bare();
        s.project("kiln", &["glaze", "main"]);
        create("aside").apply(&s.threads("kiln")).unwrap();
        let glaze = s.folder("kiln").join("threads/glaze/items.jsonl");
        fs::write(glaze, "{\"seq\": \"<script>&\"}\n").unwrap();
        for (name, renamed) in [("markup", MARKUP), ("arabic", ARABIC)] {
            s.project(name, &["main"]);
            fs::rename(s.folder(name), s.folder(renamed)).unwrap();
        }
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

    /// Makes project `name` with `threads`, each with a session.
    fn project(&self, name: &str, threads: &[&str]) {
        let checkout = self.root().join(name);
        fs::create_dir(&checkout).unwrap();
        Project::init_in(&checkout, &self.homes()).unwrap();
        let transcript =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/plain.jsonl");
        for thread in threads {
            let store = self.threads(name);
            create(thread).apply(&store).unwrap();
            attach(thread, "claude", &format!("of-{thread}"), Some(&transcript))
                .apply(&store)
                .unwrap();
        }
    }

    /// The threads of the project whose checkout is `checkout`.
    fn threads(&self, checkout: &str) -> Store {
        Store::open_in(&self.homes(), &self.root().join(checkout)).unwrap()
    }
}

/// How long a test waits for what `ai app` does at once: to print its address, to answer, to end.
const LIMIT: Duration = Duration::from_secs(10);

/// An `ai app` run on the home of a [`Sandbox`]. A test waits for nothing of it past [`LIMIT`],
/// which fails the test, and it is killed when dropped, also as a failed test unwinds: one that
/// serves where it should have ended holds up nothing.
struct Running {
    child: Child,
    /// The lines it prints on stdout and on stderr, as they come.
    out: Receiver<String>,
    err: Receiver<String>,
}

impl Running {
    fn start(s: &Sandbox, port: u16) -> Running {
        let mut child = common::ai(s.root())
            .args(["app", "--port", &port.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Running {
            out: lines(child.stdout.take().unwrap()),
            err: lines(child.stderr.take().unwrap()),
            child,
        }
    }

    /// How it ended, with what it had left to print on stdout and on stderr.
    fn end(mut self) -> (ExitStatus, String, String) {
        let deadline = Instant::now() + LIMIT;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "ai app did not end");
            thread::sleep(Duration::from_millis(5));
        };
        let rest = |from: &Receiver<String>| {
            let mut all = String::new();
            while let Some(line) = next(from) {
                all += &line;
            }
            all
        };
        let (out, err) = (rest(&self.out), rest(&self.err));
        (status, out, err)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The lines of `from`, each with its newline, read on a thread of their own.
fn lines(from: impl Read + Send + 'static) -> Receiver<String> {
    let (to, lines) = mpsc::channel();
    thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut line = String::new();
        while from.read_line(&mut line).is_ok_and(|n| n > 0) {
            if to.send(std::mem::take(&mut line)).is_err() {
                break;
            }
        }
    });
    lines
}

/// The next of `lines`; `None` once they have ended.
fn next(lines: &Receiver<String>) -> Option<String> {
    match lines.recv_timeout(LIMIT) {
        Ok(line) => Some(line),
        Err(RecvTimeoutError::Disconnected) => None,
        Err(RecvTimeoutError::Timeout) => panic!("ai app printed nothing more, and did not end"),
    }
}

/// `ai app` once it has printed its address, on a port the system chose.
struct Server {
    ai: Running,
    port: u16,
    /// The secret in the address it printed.
    secret: String,
}

impl Server {
    fn start(s: &Sandbox) -> Server {
        let ai = Running::start(s, 0);
        let address = loop {
            let Some(line) = next(&ai.out) else {
                panic!("ai app ended without an address: {:?}", ai.end());
            };
            if let Some(address) = line.strip_prefix("Open: http://127.0.0.1:") {
                break address.trim_end().to_owned();
            }
        };
        let (port, secret) = address.split_once("/enter/").unwrap();
        Server {
            port: port.parse().unwrap(),
            secret: secret.into(),
            ai,
        }
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// The answer to `lines`, a request's first line and headers.
    fn answer(&self, lines: &[&str]) -> Answer {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        stream.set_write_timeout(Some(LIMIT)).unwrap();
        let request = format!("{}\r\nConnection: close\r\n\r\n", lines.join("\r\n"));
        stream.write_all(request.as_bytes()).unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").expect("a whole answer");
        let mut head = head.lines();
        let status = head.next().unwrap().split(' ').nth(1).unwrap();
        Answer {
            status: status.parse().unwrap(),
            headers: head
                .map(|l| l.split_once(": ").unwrap())
                .map(|(n, v)| (n.to_ascii_lowercase(), v.to_owned()))
                .collect(),
            body: body.into(),
        }
    }

    /// The answer to a `GET` of `path` with this server's host and `headers`.
    fn get(&self, path: &str, headers: &[&str]) -> Answer {
        let (line, host) = (
            format!("GET {path} HTTP/1.1"),
            format!("Host: {}", self.host()),
        );
        self.answer(&[&[line.as_str(), host.as_str()], headers].concat())
    }

    /// The header that brings the cookie its address gives.
    fn cookie(&self) -> String {
        let entered = self.get(&format!("/enter/{}", self.secret), &[]);
        let set = entered.header("set-cookie").expect("a cookie");
        format!("Cookie: {}", set.split(';').next().unwrap())
    }

    /// What a browser it let in gets at `path`.
    fn read(&self, path: &str) -> String {
        let a = self.get(path, &[&self.cookie()]);
        assert_eq!(a.status, 200, "{path}: {}", a.body);
        a.body
    }
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answer {
    /// The value of header `name`, when it comes once.
    fn header(&self, name: &str) -> Option<&str> {
        let mut all = self.headers.iter().filter(|(n, _)| n == name);
        let one = all.next().map(|(_, v)| v.as_str());
        assert!(all.next().is_none(), "{name} comes twice");
        one
    }

    /// Panics unless this is a refusal that gives nothing away.
    fn is_refused(&self, asked: &str) {
        assert_eq!(self.status, 403, "{asked}: {}", self.body);
        assert_eq!(self.header("set-cookie"), None, "{asked}");
        assert!(!self.body.contains("kiln"), "{asked}: {}", self.body);
    }
}

/// Everything under `dir`: each path with its time of change, its size and what it holds.
fn state(dir: &Path) -> BTreeMap<PathBuf, (SystemTime, u64, Vec<u8>)> {
    let mut all = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(p) = todo.pop() {
        let meta = fs::symlink_metadata(&p).unwrap();
        let holds = if meta.is_dir() {
            todo.extend(fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            Vec::new()
        } else if meta.is_symlink() {
            fs::read_link(&p).unwrap().into_os_string().into_vec()
        } else {
            fs::read(&p).unwrap()
        };
        all.insert(p, (meta.modified().unwrap(), meta.len(), holds));
    }
    all
}

/// Rule 1: read only.
#[test]
fn a_start_and_its_answers_leave_every_file_as_it_was() {
    let s = Sandbox::full();
    let before = state(s.root());
    assert!(before.len() > 50, "only {} files", before.len());
    let server = Server::start(&s);
    let cookie = server.cookie();
    for path in PATHS {
        assert_eq!(server.get(path, &[&cookie]).status, 200);
        server.get(path, &[]).is_refused(path);
    }
    assert_eq!(server.get("/nothing", &[&cookie]).status, 404);
    drop(server);
    let after = state(s.root());
    let changed: Vec<&PathBuf> = before
        .keys()
        .chain(after.keys())
        .filter(|p| before.get(*p) != after.get(*p))
        .collect();
    assert!(changed.is_empty(), "{changed:?}");
}

#[test]
fn the_secret_is_exchanged_for_a_cookie_and_leaves_the_address() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let entered = server.get(&format!("/enter/{}", server.secret), &[]);
    assert_eq!(entered.status, 303);
    assert_eq!(server.secret.len(), 32, "128 bits in hex");
    assert_eq!(entered.header("location"), Some("/"));
    let set = entered.header("set-cookie").unwrap();
    assert!(!set.contains(&server.secret), "{set}");
    let (cookie, attributes) = set.split_once("; ").unwrap();
    assert!(cookie.starts_with(&format!("ai-app-{}=", server.port)));
    assert_eq!(attributes, "Path=/; HttpOnly; SameSite=Strict");
}

#[test]
fn every_answer_has_the_headers_that_keep_it_to_its_own_page() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let cookie = server.cookie();
    let enter = format!("/enter/{}", server.secret);
    let mut answers: Vec<Answer> = PATHS.iter().map(|p| server.get(p, &[&cookie])).collect();
    answers.push(server.get("/nothing", &[&cookie]));
    answers.push(server.get(&enter, &[]));
    answers.push(server.get("/", &[]));
    answers.push(server.get("/", &["Origin: null"]));
    for a in answers {
        for (name, value) in [
            (
                "content-security-policy",
                "default-src 'none'; style-src 'self'; base-uri 'none'; form-action 'none'; \
                 frame-ancestors 'none'",
            ),
            ("cross-origin-resource-policy", "same-origin"),
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
        ] {
            assert_eq!(a.header(name), Some(value), "{}: {}", a.status, a.body);
        }
        let cors = |(n, _): &&(String, String)| n.starts_with("access-control-");
        assert_eq!(a.headers.iter().find(cors), None);
    }
}

/// Read from Linux's own list of listeners.
#[cfg(target_os = "linux")]
#[test]
fn it_listens_on_127_0_0_1_alone() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let ends = format!(":{:04X}", server.port);
    let mut listeners = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let table = fs::read_to_string(table).unwrap_or_default();
        for l in table.lines().skip(1) {
            let fields: Vec<&str> = l.split_whitespace().collect();
            // State 0A is LISTEN.
            if fields[1].ends_with(&ends) && fields[3] == "0A" {
                listeners.push(fields[1].to_owned());
            }
        }
    }
    // 127.0.0.1, its bytes in the machine's order.
    let own = format!("{:08X}{ends}", u32::from_ne_bytes([127, 0, 0, 1]));
    assert_eq!(listeners, [own]);
}

#[test]
fn a_port_in_use_is_told_by_its_number() {
    let s = Sandbox::full();
    let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let (status, out, err) = Running::start(&s, port).end();
    assert_eq!((status.code(), out.as_str()), (Some(1), ""));
    let want = format!(
        "Port {port} is in use, perhaps by another ai app. Name another: ai app --port <n>, or \
         --port 0 for any free one.\n"
    );
    assert_eq!(err, want);
}

#[test]
fn with_nothing_to_show_it_ends_before_it_prints_an_address() {
    let s = Sandbox::bare();
    let (status, out, err) = Running::start(&s, 0).end();
    assert_eq!((status.code(), out.as_str()), (Some(1), ""));
    let want = "There is no ~/ai/projects, so there are no threads to show. Run `ai init` in a \
                project's top directory.\n";
    assert_eq!(err, want);
}

/// Ctrl-C sends SIGINT. It ends `ai app` as it ends any command, so that a shell knows it was
/// interrupted; nothing is printed, and the port is free again.
#[test]
fn ctrl_c_ends_it() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let port = server.port;
    let cookie = server.cookie();
    assert_eq!(server.get("/index.json", &[&cookie]).status, 200);
    // SAFETY: kill takes a pid and a signal; the pid is our own unreaped child's.
    let sent = unsafe { libc::kill(server.ai.child.id() as i32, libc::SIGINT) };
    assert_eq!(sent, 0);
    let (status, out, err) = server.ai.end();
    assert_eq!(status.signal(), Some(libc::SIGINT));
    assert_eq!((out.as_str(), err.as_str()), ("Ctrl-C ends it.\n", ""));
    TcpListener::bind(("127.0.0.1", port)).unwrap();
}

#[test]
fn names_and_errors_come_out_escaped_and_whole() {
    let s = Sandbox::full();
    let page = Server::start(&s).read("/");
    let markup = "<h2><span dir=\"auto\">&lt;b title=&quot;x&quot;&gt;&amp;amp;'</span></h2>";
    assert!(page.contains(markup), "{page}");
    assert!(
        page.contains(&format!("<h2><span dir=\"auto\">{ARABIC}</span></h2>")),
        "{page}"
    );
    // That one is <body>.
    assert_eq!(page.matches("<b").count(), 1, "{page}");
    // The error quotes what the file holds.
    assert!(page.contains("&lt;script&gt;&amp;"), "{page}");
    assert!(!page.contains("<script"), "{page}");
}

/// The page has no script, and what it loads is the server's own.
#[test]
fn the_page_loads_its_style_sheet_and_nothing_else() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let page = server.get("/", &[&server.cookie()]);
    assert_eq!(
        page.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    let loads = Regex::new("(?:src|href)=\"([^\"]*)\"").unwrap();
    let loaded: Vec<&str> = loads
        .captures_iter(&page.body)
        .map(|c| c.extract::<1>().1[0])
        .collect();
    assert_eq!(loaded, ["/style.css"]);
    let style = server.get("/style.css", &[&server.cookie()]);
    assert_eq!(
        style.header("content-type"),
        Some("text/css; charset=utf-8")
    );
    let physical = Regex::new(r"\b(left|right|top|bottom|width|height)\b").unwrap();
    assert!(
        !physical.is_match(&style.body),
        "sides and sizes are logical"
    );
}
