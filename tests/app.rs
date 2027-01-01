//! `ai app` as a program: what it prints and where it listens, that it leaves the store alone, and
//! what its page and its headers say to a browser, with an `ai server` that is a process of its own.

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::{ffi::OsStringExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant, SystemTime},
};

use ai_server::{
    api::{
        BranchId, HarnessOperation, OnThread, Operation, OperationId, SegmentId, ThreadId,
        ThreadOperation, TurnEnd,
    },
    client::Client,
};
use ai_tools::{project::Project, settings_file::Homes, thread::Store};
use regex::Regex;
use serde_json::json;
use tempfile::TempDir;

use common::{attach, create};

mod common;

/// The name of a project's folder that means something to HTML.
const MARKUP: &str = "<b title=\"x\">&amp;'";
/// The name of a project's folder in Arabic.
const ARABIC: &str = "مشروع";
/// What the server answers at, but for the exchange of the secret and the stream of a page.
const PATHS: &[&str] = &[
    "/",
    "/threads/thread_1",
    "/shape/kiln/main/branch/main",
    "/shape/kiln/main/branch/main/0/1",
    "/shape/kiln/main/sidethreads/1",
    "/shape/kiln/main/misfits/1",
    "/shape.js",
    "/style.css",
    "/page.js",
    "/datastar.js",
];

/// Where the server has nothing to answer with. The second is of a thread by its name, and the last two are of routes of their own, for a sidethread and a
/// tool call that no thread here has.
const NOTHING: &[&str] = &[
    "/nothing",
    "/threads/kiln/gone",
    "/shape/kiln/main/sidethread/0/1",
    "/shape/kiln/main/call/0/start",
];

/// A user's home with projects in it, each with a checkout beside the home. Its threads are read
/// from the transcripts of `tests/fixtures/claude`.
struct Sandbox(TempDir);

impl Sandbox {
    /// A user with nothing of `ai`'s.
    fn bare() -> Sandbox {
        let s = Sandbox(TempDir::new().unwrap());
        fs::create_dir(s.root().join("home")).unwrap();
        fs::create_dir(s.root().join("moved")).unwrap();
        s
    }

    /// `ai` by a user whose stores `AI_HOME` moves out of the home: the server reads no session into the
    /// store of a home.
    fn ai(&self) -> Command {
        let mut ai = common::ai(self.root());
        ai.env("AI_HOME", self.root().join("moved"));
        ai
    }

    /// Starts an `ai server`.
    fn serve(&self) -> AiServer {
        let mut child = self
            .ai()
            .args(["server", "run"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = lines(child.stdout.take().unwrap());
        assert!(next(&out).is_some_and(|line| line.contains("listens on")));
        AiServer {
            child,
            _out: out,
            client: Client::new(&self.homes().machine).unwrap(),
        }
    }

    /// Has the server read the file of the session `key`, which then is of the lines `said`, by whom and what.
    fn say(&self, key: &str, said: &[(&str, &str)]) {
        let line = |(nth, (by, text)): (usize, &(&str, &str))| {
            let line = json!({
                "uuid": format!("{key}-{nth}"), "type": by, "sessionId": key,
                "timestamp": format!("2026-12-01T00:00:{nth:02}Z"), "origin": {"kind": "human"},
                "message": {"role": by, "content": [{"type": "text", "text": text}]},
            });
            format!("{line}\n")
        };
        let file = self.root().join(format!("{key}.jsonl"));
        let text: String = said.iter().enumerate().map(line).collect();
        fs::write(&file, text).unwrap();
        let mut ingest = self.ai();
        ingest.args(["thread", "ingest", "--harness", "claude", "--session", key]);
        common::ok(&ingest.arg("--transcript").arg(file).output().unwrap());
    }

    /// The id of the project of the folder `name`.
    fn id(&self, name: &str) -> String {
        let id = fs::read_to_string(self.folder(name).join("id")).unwrap();
        id.trim().to_owned()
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
        Homes::at(&self.root().join("moved"))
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

/// An `ai server`, killed when dropped.
struct AiServer {
    child: Child,
    _out: Receiver<String>,
    client: Client,
}

impl Drop for AiServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl AiServer {
    fn operate(&self, thread: ThreadId, operations: impl IntoIterator<Item = OnThread>) {
        let of = |operation| {
            Operation::Thread(ThreadOperation {
                id: OperationId::new(),
                thread,
                operation,
            })
        };
        let operations = operations.into_iter().map(of).collect();
        self.client.operate(operations, LIMIT).unwrap();
    }

    /// Makes the thread `name` of the project with the id `project`.
    fn thread(&self, project: &str, name: &str) -> ThreadId {
        let thread = ThreadId::new();
        let new = OnThread::NewThread {
            name: name.into(),
            project: project.parse().unwrap(),
        };
        self.operate(thread, [new]);
        thread
    }

    /// Opens the session `key` on a new branch of `thread`.
    fn open(&self, thread: ThreadId, key: &str) -> BranchId {
        let branch = BranchId::new();
        let start = OnThread::StartBranch {
            branch,
            name: String::new(),
        };
        self.operate(thread, [start]);
        self.go_on(thread, branch, key);
        branch
    }

    /// Opens the session `key` on `branch` of `thread`.
    fn go_on(&self, thread: ThreadId, branch: BranchId, key: &str) {
        let sessions = self.client.archived_sessions(LIMIT).unwrap();
        let its = sessions.into_iter().find(|its| its.key == key).unwrap();
        let open = OnThread::OpenSegment {
            branch,
            session: its.files[0].file.session,
            segment: SegmentId::new(),
        };
        self.operate(thread, [open]);
    }

    /// Ends the turn that `branch` of `thread` is in, and folds the branch.
    fn fold(&self, thread: ThreadId, branch: BranchId) {
        let told = self.client.thread(thread, LIMIT).unwrap();
        let of = told.branches.iter().find(|b| b.id == branch).unwrap();
        let segment = of.stack.last().unwrap();
        let turn = TurnEnd {
            session: segment.session,
            turn: segment.turns.last().unwrap().id,
        };
        let ended = vec![HarnessOperation::EndTurn(turn).into()];
        self.client.operate(ended, LIMIT).unwrap();
        let segment = segment.id;
        self.operate(
            thread,
            [OnThread::Sync { segment }, OnThread::FoldBranch { branch }],
        );
    }

    /// Folds `branch` of `thread` and lands it.
    fn land(&self, thread: ThreadId, branch: BranchId) {
        self.fold(thread, branch);
        self.operate(thread, [OnThread::LandBranch { branch }]);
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
        let mut child = s
            .ai()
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

    /// The answer to `lines`, a request's first line and headers, and `body`.
    fn answer(&self, lines: &[&str], body: &str) -> Answer {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        stream.set_write_timeout(Some(LIMIT)).unwrap();
        let request = format!("{}\r\nConnection: close\r\n\r\n{body}", lines.join("\r\n"));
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
        self.answer(&[&[line.as_str(), host.as_str()], headers].concat(), "")
    }

    /// The header that brings the cookie its address gives.
    fn cookie(&self) -> String {
        let entered = self.get(&format!("/enter/{}", self.secret), &[]);
        let set = entered.header("set-cookie").expect("a cookie");
        format!("Cookie: {}", set.split(';').next().unwrap())
    }

    /// A stream for a page at `address`, as its script asks for it. `tab` is the id of the tab it has, or
    /// nothing, and `shown` the last request to bring a block into sight that it carried out.
    fn stream(&self, tab: &str, address: &str, shown: u64) -> Stream {
        let page = format!("{{\"tab\":\"{tab}\",\"address\":\"{address}\",\"shown\":{shown}}}");
        let page: String = page.bytes().map(|b| format!("%{b:02X}")).collect();
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        // In HTTP/1.0 a body goes on until the connection ends, and is not cut into chunks.
        let request = format!(
            "GET /events?datastar={page} HTTP/1.0\r\nHost: {}\r\n{}\r\n\r\n",
            self.host(),
            self.cookie()
        );
        stream.write_all(request.as_bytes()).unwrap();
        Stream(BufReader::new(stream))
    }

    /// The status of the answer to event `number` of the page `tab`: the reader picked the thread at
    /// `address`.
    fn pick(&self, tab: &str, number: u64, address: &str) -> u16 {
        let event = format!("{{\"tab\":\"{tab}\",\"number\":{number},\"open\":\"{address}\"}}");
        self.post("/events", &event)
    }

    /// The status of the answer to a page that sends `event` to `path`.
    fn post(&self, path: &str, event: &str) -> u16 {
        let lines: [&str; 5] = [
            &format!("POST {path} HTTP/1.1"),
            &format!("Host: {}", self.host()),
            &self.cookie(),
            "Content-Type: application/json",
            &format!("Content-Length: {}", event.len()),
        ];
        self.answer(&lines, event).status
    }
}

/// What a page is sent for as long as it is open.
struct Stream(BufReader<TcpStream>);

impl Stream {
    /// What it says up to the end of the line that holds `text`.
    fn until(&mut self, text: &str) -> String {
        let mut said = String::new();
        while !said.contains(text) {
            let read = self.0.read_line(&mut said).expect(text);
            assert_ne!(read, 0, "it ended without {text}: {said}");
        }
        said
    }

    /// The id that the tab of a new page is given.
    fn tab(&mut self) -> String {
        let said = self.until("\"tab\":\"");
        let (_, tab) = said.rsplit_once("\"tab\":\"").unwrap();
        tab.split_once('"').unwrap().0.to_owned()
    }

    /// The address in the line that tells of the branch at `address`, which nobody named, and what came up to
    /// that line.
    fn until_told_of(&mut self, address: &str) -> (String, String) {
        let told = self.until("has new turns");
        let of =
            format!("<a href=\"([^\"]*\\?branch=[^\"]*)\">The branch <bdi>{address}</bdi> has");
        let link = Regex::new(&of).unwrap();
        let link = link.captures(&told).expect("a link")[1].to_owned();
        (link, told)
    }
}

/// What a page is sent where no branch beside the one it shows has new turns.
const NO_OTHERS: &str = "id=\"others\" role=\"status\" hidden";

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
        } else if meta.is_file() {
            fs::read(&p).unwrap()
        } else {
            // The socket of ai's server.
            Vec::new()
        };
        all.insert(p, (meta.modified().unwrap(), meta.len(), holds));
    }
    all
}

/// Rule 1: read only.
#[test]
fn a_start_and_its_answers_leave_every_file_as_it_was() {
    let s = Sandbox::full();
    let store = s.serve();
    s.say("glaze", &[("user", "Is it dry?")]);
    let glaze = store.thread(&s.id("kiln"), "glaze");
    store.open(glaze, "glaze");
    let before = state(s.root());
    assert!(before.len() > 50, "only {} files", before.len());
    let server = Server::start(&s);
    let cookie = server.cookie();
    for path in PATHS {
        assert_eq!(server.get(path, &[&cookie]).status, 200);
        server.get(path, &[]).is_refused(path);
    }
    for path in NOTHING {
        assert_eq!(server.get(path, &[&cookie]).status, 404);
        server.get(path, &[]).is_refused(path);
    }
    let mut stream = server.stream("", &format!("/threads/{glaze}"), 0);
    stream.until("Is it dry?");
    drop(server);
    let after = state(s.root());
    let changed: Vec<&PathBuf> = before
        .keys()
        .chain(after.keys())
        .filter(|p| before.get(*p) != after.get(*p))
        // SQLite's marks of who reads, which the server makes.
        .filter(|p| !p.ends_with("store.db-shm"))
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
    answers.extend(NOTHING.iter().map(|p| server.get(p, &[&cookie])));
    answers.push(server.get(&enter, &[]));
    answers.push(server.get("/", &[]));
    answers.push(server.get("/", &["Origin: null"]));
    for a in answers {
        for (name, value) in [
            (
                "content-security-policy",
                "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'self'; \
                 base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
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

/// All but the last would lead to the thread `main` of `kiln` if they were put into a path as they are.
#[test]
fn a_name_in_an_address_leads_out_of_no_folder() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let cookie = server.cookie();
    for names in [
        "%2E%2E%2Fprojects%2Fkiln/main",
        "%2E%2E%2Fprojects%2F.%2Fkiln/main",
        "kiln%2F./main",
        ".%2Fkiln/main",
        "kiln/%2E%2E%2Fthreads%2Fmain",
        "kiln/.%2Fmain",
        "%2E%2E/main",
    ] {
        let path = format!("/shape/{names}/branch/main");
        assert_eq!(server.get(&path, &[&cookie]).status, 404, "{path}");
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
#[ignore = "ai app no longer reads ~/ai/projects: without threads it serves an empty list"]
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
    assert_eq!(server.get("/", &[&cookie]).status, 200);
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
    let store = s.serve();
    let main = store.thread(&s.id(MARKUP), "main");
    store.thread(&s.id(ARABIC), "main");
    let server = Server::start(&s);
    let mut stream = server.stream("", "/threads/%3Cscript%3E%26", 0);
    let page = stream.until("</main>");
    let markup = "<h2 class=\"name\" dir=\"auto\">&lt;b title=&quot;x&quot;&gt;&amp;amp;'</h2>";
    assert!(page.contains(markup), "{page}");
    let link = format!("<a class=\"name\" href=\"/threads/{main}\"");
    assert!(page.contains(&link), "{page}");
    assert!(
        page.contains(&format!("<h2 class=\"name\" dir=\"auto\">{ARABIC}</h2>")),
        "{page}"
    );
    assert_eq!(page.matches("<b title").count(), 0, "{page}");
    // What the address names, where no thread has it.
    assert!(page.contains("&lt;script&gt;&amp;"), "{page}");
    assert!(!page.contains("<script"), "{page}");
}

/// A page is sent each thread that the reader picks, whatever its project is named, and one that cannot
/// be read shows why. It follows its address to no thread too, and to one that there is not. While the
/// page is hidden it has no stream, and its tab goes on: what was picked last is there when it comes
/// back. The tab ends with the page's goodbye. The rest of what a tab does is in `spec/app_tab.qnt`.
#[test]
fn a_page_follows_the_reader_and_comes_back_to_where_it_was() {
    let s = Sandbox::full();
    let store = s.serve();
    for key in ["arabic", "main"] {
        s.say(key, &[("user", &format!("This is {key}."))]);
    }
    let arabic = store.thread(&s.id(ARABIC), "main");
    let main = store.thread(&s.id("kiln"), "main");
    store.open(arabic, "arabic");
    store.open(main, "main");
    let server = Server::start(&s);
    let mut stream = server.stream("", "/", 0);
    let first = stream.until("\"tab\":\"");
    let (_, tab) = first.rsplit_once("\"tab\":\"").unwrap();
    let (tab, _) = tab.split_once('"').unwrap();
    assert_eq!(server.pick(tab, 1, &format!("/threads/{arabic}")), 204);
    stream.until("This is arabic.");
    assert!(stream.until("\"show\"").contains("\"number\":1"));
    drop(store);
    stream.until("Trying again.");
    assert_eq!(server.pick(tab, 2, &format!("/threads/{main}")), 204);
    let failed = stream.until("Try again");
    assert!(failed.contains("No server runs for "), "{failed}");
    // It comes by itself once it can be read.
    let _store = s.serve();
    stream.until("This is main.");
    assert_eq!(server.pick(tab, 9, &format!("/threads/{main}")), 409);
    assert_eq!(server.pick(tab, 3, "/threads/thread_gone"), 204);
    let missing = stream.until("There is no thread");
    assert!(missing.contains("There is no thread <b dir=\"auto\">thread_gone</b>"));
    assert_eq!(server.pick(tab, 4, "/"), 204);
    stream.until("No thread is open.");
    // An address that is no text is no thread's either.
    assert_eq!(server.pick(tab, 5, &format!("/threads/{main}")), 204);
    stream.until("This is main.");
    assert_eq!(server.pick(tab, 6, "/threads/%FF"), 204);
    stream.until("No thread is open.");
    drop(stream);
    assert_eq!(server.pick(tab, 7, &format!("/threads/{main}")), 204);
    let mut stream = server.stream(tab, &format!("/threads/{arabic}"), 1);
    // The page names the thread that it had before, and is sent the one that was picked since.
    let back = stream.until("This is main.");
    assert!(!back.contains("This is arabic."), "{back}");
    stream.until("\"show\"");
    let goodbye = format!("{{\"tab\":\"{tab}\"}}");
    assert_eq!(server.post("/leave", &goodbye), 204);
    let mut rest = String::new();
    stream.0.read_to_string(&mut rest).unwrap();
    assert_eq!(server.pick(tab, 8, &format!("/threads/{main}")), 404);
    assert_eq!(server.post("/leave", "{\"tab\":\"none\"}"), 404);
}

/// An open page needs no reload, also where there was no server when `ai app` started.
#[test]
fn a_page_shows_what_comes_to_the_list_and_to_its_thread() {
    let s = Sandbox::full();
    let server = Server::start(&s);
    let mut stream = server.stream("", "/", 0);
    let first = stream.until("\"tab\":\"");
    assert!(first.contains("No server runs for "), "{first}");
    let (_, tab) = first.rsplit_once("\"tab\":\"").unwrap();
    let (tab, _) = tab.split_once('"').unwrap();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "bowls");
    stream.until(">bowls</a>");
    assert_eq!(server.pick(tab, 1, &format!("/threads/{thread}")), 204);
    stream.until("This thread has no turns yet.");
    s.say("bowls", &[("user", "Are they dry?")]);
    store.open(thread, "bowls");
    let begun = stream.until(">Working<");
    assert!(begun.contains("Are they dry?"), "{begun}");
    s.say(
        "bowls",
        &[("user", "Are they dry?"), ("assistant", "They are.")],
    );
    let more = stream.until("</header>");
    assert!(more.contains("They are."), "{more}");
    assert!(!more.contains(">Working<"), "{more}");
    let name = "plates".into();
    store.operate(thread, [OnThread::RenameThread { name }]);
    let renamed = stream.until("</header>") + &stream.until("</header>");
    assert!(
        renamed.contains("<title>plates · kiln</title>"),
        "{renamed}"
    );
    assert!(!renamed.contains(">bowls<"), "{renamed}");
    // What was there is not sent again.
    assert!(!renamed.contains("They are."), "{renamed}");
    // By its name, as the pages of a thread's shape lead to it.
    let by_name = server.get("/threads/kiln/plates", &[&server.cookie()]);
    let to = format!("/threads/{thread}");
    assert_eq!(by_name.header("location"), Some(&*to));
}

/// The branch of its newest item, whichever began last, as the page opens it. It stays that one, and a link
/// leads to the other that goes on. A page that opens the thread then has that, unless its address names one.
#[test]
fn a_thread_is_the_branch_of_its_newest_item() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    let mut first = vec![("user", "Of the first."), ("assistant", "Yes.")];
    s.say("first", &first);
    s.say("second", &[("user", "Of the second.")]);
    for key in ["first", "second"] {
        store.open(thread, key);
    }
    let server = Server::start(&s);
    let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
    let shown = stream.until("Of the ");
    assert!(shown.contains("Of the first."), "{shown}");
    let second = [("user", "Of the second."), ("assistant", "It goes on.")];
    s.say("second", &[second, second].concat());
    let (link, told) = stream.until_told_of("b1");
    assert!(!told.contains("It goes on."), "{told}");
    let mut other = server.stream("", &format!("/threads/{thread}"), 0);
    let shown = other.until("Of the ");
    assert!(shown.contains("Of the second."), "{shown}");
    first.extend([
        ("user", "And now?"),
        ("assistant", "Soon."),
        ("user", "So?"),
    ]);
    s.say("first", &first);
    let more = stream.until("And now?");
    assert!(!more.contains("It goes on."), "{more}");
    // The first has the newest item again.
    let mut by_link = server.stream("", &link, 0);
    let shown = by_link.until("Of the ");
    assert!(shown.contains("Of the second."), "{shown}");
}

/// Also where its session has ended, which can bring it nothing more: the branch that goes on is told of.
#[test]
fn a_page_stays_with_the_branch_that_its_reader_chose() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    s.say("first", &[("user", "Of the first."), ("assistant", "Yes.")]);
    s.say("second", &[("user", "Of the second.")]);
    store.open(thread, "first");
    let second = store.open(thread, "second");
    let server = Server::start(&s);
    let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
    let tab = stream.tab();
    stream.until("Of the first.");
    let gained = [("user", "Of the second."), ("assistant", "It goes on.")];
    s.say("second", &gained);
    let (link, _) = stream.until_told_of("b1");
    store.fold(thread, second);
    assert_eq!(server.pick(&tab, 1, &link), 204);
    stream.until("It goes on.");
    store.operate(thread, [OnThread::LandBranch { branch: second }]);
    let mut by_address = server.stream("", &link, 0);
    by_address.until("It goes on.");
    s.say(
        "first",
        &[
            ("user", "Of the first."),
            ("assistant", "Yes."),
            ("user", "And now?"),
        ],
    );
    for page in [&mut stream, &mut by_address] {
        let (_, told) = page.until_told_of("b0");
        assert!(!told.contains("And now?"), "{told}");
        // What the reader has before him is left as it is.
        assert!(!told.contains("<article"), "{told}");
    }
}

/// The turns of a branch that has landed stand on the page of another once that one's base is above them.
#[test]
fn a_branch_is_told_of_only_while_it_has_turns_that_the_page_does_not_show() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    s.say("first", &[("user", "Of the first."), ("assistant", "Yes.")]);
    s.say("second", &[("user", "Of the second.")]);
    let first = store.open(thread, "first");
    let second = store.open(thread, "second");
    let server = Server::start(&s);
    let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
    stream.until("Of the first.");
    let gained = [("user", "Of the second."), ("assistant", "It goes on.")];
    s.say("second", &gained);
    stream.until_told_of("b1");
    store.land(thread, second);
    let more = [
        ("user", "Of the first."),
        ("assistant", "Yes."),
        ("user", "And now?"),
    ];
    s.say("first", &more);
    let told = stream.until("And now?") + &stream.until("</header>");
    assert!(!told.contains(NO_OTHERS), "{told}");
    store.fold(thread, first);
    stream.until(NO_OTHERS);
}

/// What the page loads is the server's own, and no script stands in it.
#[test]
fn the_page_loads_its_style_sheet_and_its_script_and_nothing_else() {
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
    assert_eq!(loaded, ["/style.css", "/page.js"]);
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

/// All of a thread has landed and a session goes on in one of its branches: a page that shows the trunk tells
/// of it, until that lands too.
#[test]
fn a_page_of_the_trunk_tells_of_the_branch_that_gains() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    s.say("first", &[("user", "Of the first."), ("assistant", "Yes.")]);
    let branch = store.open(thread, "first");
    store.land(thread, branch);
    let server = Server::start(&s);
    let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
    stream.until("Of the first.");
    s.say("second", &[("user", "It goes on.")]);
    store.go_on(thread, branch, "second");
    let (link, told) = stream.until_told_of("b0");
    assert!(!told.contains("It goes on."), "{told}");
    assert!(!told.contains("<article"), "{told}");
    server.stream("", &link, 0).until("It goes on.");
    store.land(thread, branch);
    let landed = stream.until(NO_OTHERS);
    assert!(landed.contains("It goes on."), "{landed}");
}
