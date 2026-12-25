//! `ai app`: what it reads of the store, whom it answers, and what it leaves alone.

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

use ai_tools::{
    app::{self, Index},
    project::Project,
    settings_file::Homes,
    thread::Store,
};
use jiff::Timestamp;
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
    fn new() -> Sandbox {
        Sandbox(TempDir::new().unwrap())
    }

    /// Four projects: `quiet`, whose one thread is empty; `kiln`, with the newest thread but one,
    /// an older one and an empty one; [`MARKUP`], with the oldest; and [`ARABIC`], with the newest.
    fn full() -> Sandbox {
        let s = Sandbox::new();
        s.project("quiet", &[("main", None)]);
        s.project(
            "kiln",
            &[
                ("aside", None),
                ("glaze", Some(("plain", "08"))),
                ("main", Some(("rewind", "15"))),
                ("main.pair", Some(("tools", "12"))),
            ],
        );
        s.project("markup", &[("main", Some(("plain", "07")))]);
        s.project("arabic", &[("main", Some(("plain", "16")))]);
        // As ai's own commands would not name them, but a rename by hand can.
        s.rename("markup", MARKUP);
        s.rename("arabic", ARABIC);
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

    fn rename(&self, old: &str, new: &str) {
        fs::rename(self.folder(old), self.folder(new)).unwrap();
    }

    /// Makes project `name` with `threads`, each empty or holding a session read from the fixture
    /// given, as if it had run in the hour given.
    fn project(&self, name: &str, threads: &[(&str, Option<(&str, &str)>)]) {
        let checkout = self.root().join(name);
        fs::create_dir(&checkout).unwrap();
        Project::init_in(&checkout, &self.homes()).unwrap();
        let store = self.store(name);
        for (thread, session) in threads {
            create(thread).apply(&store).unwrap();
            if let Some((fixture, hour)) = session {
                let from = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("tests/fixtures/claude/{fixture}.jsonl"));
                let text = fs::read_to_string(from).unwrap();
                let at = text.find("\"2026-10-14T").unwrap();
                let text = text.replace(&text[at..at + 14], &format!("\"2026-10-14T{hour}"));
                let session = format!("s-{name}-{thread}");
                let transcript = self.root().join(format!("{session}.jsonl"));
                fs::write(&transcript, text).unwrap();
                attach(thread, "claude", &session, Some(&transcript))
                    .apply(&store)
                    .unwrap();
            }
        }
    }

    /// The threads of the project whose checkout is `checkout`, as `ai thread list` opens them.
    fn store(&self, checkout: &str) -> Store {
        Store::open_in(&self.homes(), &self.root().join(checkout)).unwrap()
    }

    fn index(&self) -> Index {
        Index::read(&self.homes()).unwrap()
    }

    fn refusal(&self) -> String {
        ai_tools::error::line(&Index::read(&self.homes()).unwrap_err())
    }
}

fn folders(index: &Index) -> Vec<&str> {
    index.projects.iter().map(|p| p.folder.as_str()).collect()
}

fn project<'i>(index: &'i Index, folder: &str) -> &'i app::Project {
    let mut all = index.projects.iter();
    all.find(|p| p.folder == folder).expect("the project is in")
}

#[test]
fn the_index_holds_what_the_library_lists_of_every_project() {
    let s = Sandbox::full();
    let index = s.index();
    assert_eq!(folders(&index), [ARABIC, "kiln", MARKUP, "quiet"]);
    for (checkout, folder) in [
        ("quiet", "quiet"),
        ("kiln", "kiln"),
        ("markup", MARKUP),
        ("arabic", ARABIC),
    ] {
        let p = project(&index, folder);
        let id = Project::require(&s.homes(), &s.root().join(checkout))
            .unwrap()
            .id;
        assert_eq!((p.id.as_ref(), &p.error), (Some(&id), &None));
        let listed: Vec<app::Thread> = s
            .store(checkout)
            .list()
            .unwrap()
            .into_iter()
            .map(|t| app::Thread {
                name: t.name,
                turns: Some(t.turns),
                last_active: t.newest.map(|h| h.ts),
                error: None,
            })
            .collect();
        assert_eq!(p.threads, listed);
    }
    let kiln: Vec<(&str, Option<usize>)> = project(&index, "kiln")
        .threads
        .iter()
        .map(|t| (t.name.as_str(), t.turns))
        .collect();
    let want = [
        // Of its three turns, one is on a branch the user rewound.
        ("main", Some(2)),
        ("main.pair", Some(1)),
        ("glaze", Some(2)),
        ("aside", Some(0)),
    ];
    assert_eq!(kiln, want);
    assert_eq!((index.threads(), index.errors()), (7, 0));
}

#[test]
fn a_thread_that_cannot_be_read_is_listed_with_its_error_among_the_others() {
    let s = Sandbox::full();
    let whole = s.index();
    let threads = s.folder("kiln/threads");
    fs::write(threads.join("glaze/items.jsonl"), "{\"seq\": \"<i>\"}\n").unwrap();
    fs::write(threads.join("main/sources.jsonl"), "{}\n").unwrap();
    let index = s.index();

    let kiln = project(&index, "kiln");
    let names: Vec<&str> = kiln.threads.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["main", "main.pair", "aside", "glaze"]);
    let glaze = &kiln.threads[3];
    assert_eq!((glaze.turns, glaze.last_active), (None, None));
    let e = glaze.error.as_deref().unwrap();
    assert!(e.starts_with("Thread glaze: item 0 is corrupt"), "{e}");

    // What it read of its sessions' files is lost to it, and the rest of it is not.
    let main = &kiln.threads[0];
    let was = &project(&whole, "kiln").threads[0];
    assert_eq!((main.turns, main.last_active), (was.turns, was.last_active));
    assert!(main.error.is_some());

    assert_eq!(kiln.threads[1], project(&whole, "kiln").threads[1]);
    for other in [ARABIC, MARKUP, "quiet"] {
        assert_eq!(project(&index, other), project(&whole, other));
    }
    assert_eq!((index.threads(), index.errors()), (7, 2));
}

#[test]
fn a_project_that_cannot_be_read_is_listed_with_its_error_among_the_others() {
    let s = Sandbox::full();
    let whole = s.index();
    fs::write(s.folder("kiln").join("format"), "8\n").unwrap();
    fs::remove_file(s.folder("quiet").join("id")).unwrap();
    // Neither is a project's: one holds nothing of a project, and the other is no folder.
    fs::create_dir(s.folder("empty")).unwrap();
    fs::write(s.folder("notes.txt"), "").unwrap();
    let index = s.index();

    assert_eq!(folders(&index), [ARABIC, MARKUP, "kiln", "quiet"]);
    let kiln = project(&index, "kiln");
    assert_eq!(kiln.id, project(&whole, "kiln").id);
    assert_eq!(kiln.threads, []);
    assert_eq!(
        kiln.error.as_deref(),
        Some("This thread store is format 8; this ai reads up to 7. Upgrade ai.")
    );
    let quiet = project(&index, "quiet");
    assert_eq!((&quiet.id, quiet.threads.len()), (&None, 0));
    let e = quiet.error.as_deref().unwrap();
    assert!(e.contains("holds threads, but no id"), "{e}");
    for other in [ARABIC, MARKUP] {
        assert_eq!(project(&index, other), project(&whole, other));
    }
}

#[test]
fn two_folders_with_one_id_are_listed_and_each_names_the_other() {
    let s = Sandbox::full();
    fs::copy(s.folder("kiln/id"), s.folder("quiet/id")).unwrap();
    let index = s.index();
    for (one, other) in [("kiln", "quiet"), ("quiet", "kiln")] {
        let p = project(&index, one);
        assert!(!p.threads.is_empty());
        let e = p.error.as_deref().unwrap();
        assert!(
            e.starts_with(&format!("Its id is also the id of {other}.")),
            "{e}"
        );
    }
    assert_eq!(index.errors(), 2);
}

#[test]
fn an_index_with_nothing_to_show_is_an_error() {
    let s = Sandbox::new();
    let e = s.refusal();
    assert!(e.contains("so there are no threads to show"), "{e}");

    s.project("kiln", &[("main", None)]);
    s.project("quiet", &[("main", None)]);
    for p in ["kiln", "quiet"] {
        fs::write(s.folder(p).join("format"), "8\n").unwrap();
    }
    let e = s.refusal();
    assert!(e.starts_with("None of the projects in "), "{e}");
    let first = "The first is kiln: This thread store is format 8; this ai reads up to 7. \
                 Upgrade ai.";
    assert!(e.ends_with(first), "{e}");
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
    // One that cannot be read is among them: an error writes nothing either.
    fs::write(s.folder("kiln/threads/glaze/items.jsonl"), "{}\n").unwrap();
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
fn nothing_but_the_exchange_answers_without_the_secret() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let secret = server.secret.as_str();
    assert_eq!(secret.len(), 32, "128 bits in hex");
    for path in [PATHS, &["/nothing", "/enter", "/enter/"]].concat() {
        server.get(path, &[]).is_refused(path);
    }
    let one_off = match secret.strip_suffix('0') {
        Some(rest) => format!("{rest}1"),
        None => format!("{}0", &secret[..31]),
    };
    let wrong = [
        &one_off,
        &secret[..31],
        &format!("{secret}0"),
        &"0".repeat(32),
    ];
    for given in wrong {
        let path = format!("/enter/{given}");
        server.get(&path, &[]).is_refused(&path);
    }

    let cookie = server.cookie();
    let (name, value) = cookie["Cookie: ".len()..].split_once('=').unwrap();
    assert_eq!(value.len(), 64);
    for wrong in [
        format!("{name}="),
        format!("{name}={}", &value[..63]),
        format!("{name}={value}0"),
        // The secret of the address opens the exchange alone.
        format!("{name}={secret}"),
        format!("other={value}"),
        format!("other-{name}={value}"),
        value.to_owned(),
    ] {
        for path in PATHS {
            let header = format!("Cookie: {wrong}");
            server.get(path, &[&header]).is_refused(&header);
        }
    }
    let post = ["POST / HTTP/1.1", &format!("Host: {}", server.host())];
    server.answer(&post).is_refused("POST /");

    // Beside others, and after one of its own name that another server on 127.0.0.1 set.
    let beside = format!("Cookie: a=b; {name}=x; {name}={value}; c");
    for path in PATHS {
        assert_eq!(server.get(path, &[&beside]).status, 200);
    }
}

#[test]
fn the_secret_is_exchanged_for_a_cookie_and_leaves_the_address() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let entered = server.get(&format!("/enter/{}", server.secret), &[]);
    assert_eq!(entered.status, 303);
    assert_eq!(entered.header("location"), Some("/"));
    let set = entered.header("set-cookie").unwrap();
    assert!(!set.contains(&server.secret), "{set}");
    let (cookie, attributes) = set.split_once("; ").unwrap();
    assert!(cookie.starts_with(&format!("ai-app-{}=", server.port)));
    assert_eq!(attributes, "Path=/; HttpOnly; SameSite=Strict");
}

#[test]
fn each_start_has_a_secret_and_a_cookie_of_its_own() {
    let s = Sandbox::full();
    let (one, two) = (Server::start(&s), Server::start(&s));
    assert_ne!(one.secret, two.secret);
    let value = |s: &Server| s.cookie().split_once('=').unwrap().1.to_owned();
    assert_ne!(value(&one), value(&two));
}

/// DNS rebinding: a site whose name is pointed at 127.0.0.1 reaches the server from its own page,
/// and the browser takes the two for one origin. The host still names the site.
#[test]
fn a_request_for_another_host_is_refused() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let (port, cookie) = (server.port, server.cookie());
    let enter = format!("/enter/{}", server.secret);
    let own = format!("Host: {}", server.host());
    for path in [PATHS, &[enter.as_str()]].concat() {
        let line = format!("GET {path} HTTP/1.1");
        for host in [
            format!("site.example:{port}"),
            format!("localhost:{port}"),
            format!("127.0.0.1.site.example:{port}"),
            format!("[::1]:{port}"),
            "127.0.0.1".into(),
            "127.0.0.1:80".into(),
            String::new(),
        ] {
            let host = format!("Host: {host}");
            server.answer(&[&line, &host, &cookie]).is_refused(&host);
            server
                .answer(&[&line, &own, &host, &cookie])
                .is_refused(&format!("{own}, {host}"));
        }
        server.answer(&[&line, &cookie]).is_refused("no host");
        let whole = format!("GET http://site.example:{port}{path} HTTP/1.1");
        server.answer(&[&whole, &own, &cookie]).is_refused(&whole);
    }
}

#[test]
fn a_request_another_page_made_is_refused() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let cookie = server.cookie();
    let enter = format!("/enter/{}", server.secret);
    let other = match server.port {
        u16::MAX => 1024,
        p => p + 1,
    };
    for (path, status) in PATHS
        .iter()
        .map(|p| (*p, 200))
        .chain([(enter.as_str(), 303)])
    {
        for header in [
            "Origin: https://site.example".into(),
            // The same site as the server's to a browser, and another origin.
            format!("Origin: http://127.0.0.1:{other}"),
            "Origin: http://127.0.0.1".into(),
            format!("Origin: https://{}", server.host()),
            format!("Origin: http://localhost:{}", server.port),
            "Origin: null".into(),
            "Sec-Fetch-Site: same-site".into(),
            "Sec-Fetch-Site: cross-site".into(),
            "Sec-Fetch-Site: anything".into(),
        ] {
            server.get(path, &[&cookie, &header]).is_refused(&header);
        }
        for header in [
            format!("Origin: http://{}", server.host()),
            "Sec-Fetch-Site: same-origin".into(),
            "Sec-Fetch-Site: none".into(),
        ] {
            let a = server.get(path, &[&cookie, &header]);
            assert_eq!(a.status, status, "{path}, {header}");
        }
    }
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
    let s = Sandbox::new();
    fs::create_dir(s.root().join("home")).unwrap();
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
fn the_json_is_the_index() {
    let s = Sandbox::full();
    fs::write(s.folder("kiln/threads/glaze/items.jsonl"), "{}\n").unwrap();
    let index = s.index();
    let server = Server::start(&s);
    let mut got: serde_json::Value = serde_json::from_str(&server.read("/index.json")).unwrap();
    let read: Timestamp = got["read_at"].take().as_str().unwrap().parse().unwrap();
    assert!(index.read < read && read < Timestamp::now());
    let id = |folder| project(&index, folder).id.clone();
    let glaze = &project(&index, "kiln").threads[3];
    let want = serde_json::json!({
        "read_at": null,
        "projects": [
            {"id": id(ARABIC), "folder": ARABIC, "error": null, "threads": [
                {"name": "main", "turns": 2, "last_active": "2026-10-14T16:02:04Z", "error": null},
            ]},
            {"id": id("kiln"), "folder": "kiln", "error": null, "threads": [
                {"name": "main", "turns": 2, "last_active": "2026-10-14T15:02:04Z", "error": null},
                {"name": "main.pair", "turns": 1, "last_active": "2026-10-14T12:00:30Z",
                 "error": null},
                {"name": "aside", "turns": 0, "last_active": null, "error": null},
                {"name": "glaze", "turns": null, "last_active": null, "error": glaze.error},
            ]},
            {"id": id(MARKUP), "folder": MARKUP, "error": null, "threads": [
                {"name": "main", "turns": 2, "last_active": "2026-10-14T07:02:04Z", "error": null},
            ]},
            {"id": id("quiet"), "folder": "quiet", "error": null, "threads": [
                {"name": "main", "turns": 0, "last_active": null, "error": null},
            ]},
        ],
    });
    assert_eq!(got, want);
}

/// A thread's row in the page: its name, last activity and turns.
fn rows(page: &str) -> Vec<[String; 3]> {
    let row = Regex::new(
        "<tr><th scope=\"row\"><span dir=\"auto\">([^<]*)</span></th>\
         <td>(?:<time datetime=\"[^\"]*\">)?([^<]*)(?:</time>)?</td>\
         <td class=\"number\">([^<]*)</td></tr>",
    )
    .unwrap();
    row.captures_iter(page)
        .map(|c| c.extract::<3>().1.map(str::to_owned))
        .collect()
}

#[test]
fn the_page_says_what_ai_thread_list_says_of_each_project() {
    let s = Sandbox::full();
    let page = Server::start(&s).read("/");
    let line = Regex::new(r"^(\S+) +(\d+) turns? +(-|\S+ \S+)").unwrap();
    let sections: Vec<&str> = page.split("<section>").skip(1).collect();
    assert_eq!(sections.len(), 4);
    for (section, checkout) in sections.iter().zip(["arabic", "kiln", "markup", "quiet"]) {
        let mut ai = common::ai(s.root());
        let list = ai.current_dir(s.root().join(checkout));
        let list = common::ok(&list.args(["thread", "list"]).output().unwrap());
        let listed: Vec<[String; 3]> = list
            .lines()
            .filter(|l| !l.starts_with(' '))
            .map(|l| {
                let c = line.captures(l).expect("a thread's line");
                [&c[1], &c[3], &c[2]].map(str::to_owned)
            })
            .collect();
        assert!(!listed.is_empty());
        assert_eq!(rows(section), listed, "{checkout}");
    }
    assert!(page.contains("4 projects, 7 threads. Read at <time datetime=\""));
}

#[test]
fn names_and_errors_come_out_escaped_and_whole() {
    let s = Sandbox::full();
    let item = "{\"seq\": \"<script>&\\\"\"}\n";
    fs::write(s.folder("kiln/threads/glaze/items.jsonl"), item).unwrap();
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

#[test]
fn the_page_shows_each_error_beside_what_it_is_of() {
    let s = Sandbox::full();
    fs::write(s.folder("kiln/threads/glaze/items.jsonl"), "{}\n").unwrap();
    fs::write(s.folder("quiet").join("format"), "8\n").unwrap();
    let index = s.index();
    let page = Server::start(&s).read("/");
    assert!(page.contains("<p class=\"error\">2 errors, shown below.</p>"));
    let glaze = project(&index, "kiln").threads[3].error.clone().unwrap();
    let row = "<tr><th scope=\"row\"><span dir=\"auto\">glaze</span></th><td>-</td>\
               <td class=\"number\">-</td></tr><tr><td class=\"error\" colspan=\"3\" dir=\"auto\">";
    let (_, shown) = page
        .split_once(row)
        .expect("the thread's row and its error's");
    assert!(shown.starts_with(&glaze.replace('"', "&quot;")), "{shown}");
    assert!(page.contains(
        "<h2><span dir=\"auto\">quiet</span></h2><p class=\"error\" dir=\"auto\">This thread \
         store is format 8; this ai reads up to 7. Upgrade ai.</p>"
    ));
    // The rest is as it was.
    assert_eq!(rows(&page).len(), 6);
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
