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
        self, BranchId, HarnessOperation, NameProject, OnThread, Operation, OperationId, SegmentId,
        ThreadId, ThreadOperation, TurnEnd,
    },
    client::Client,
};
use ai_tools::{project::Project, settings_file::Homes, thread::Store};
use regex::Regex;
use serde_json::{Value, json};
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

    /// Starts an `ai server`, which can converse with the stand-ins for Claude Code and Codex.
    fn serve(&self) -> AiServer {
        let bin = self.root().join("bin");
        fs::create_dir_all(&bin).unwrap();
        common::program(&bin.join("claude-agent-acp"), &stand_in(CLAUDE));
        common::program(&bin.join("codex-acp"), &stand_in(CODEX));
        common::program(&bin.join("codex"), "#!/bin/sh\n");
        let path = format!("{}:{}", bin.display(), common::path());
        let mut child = self
            .ai()
            .env("PATH", path)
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
                "cwd": self.root(),
                "message": {"role": by, "content": [{"type": "text", "text": text}]},
            });
            format!("{line}\n")
        };
        // Where Claude Code keeps it.
        let folder = self.root().join("home/.claude/projects/all");
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("{key}.jsonl"));
        let text: String = said.iter().enumerate().map(line).collect();
        fs::write(&file, text).unwrap();
        self.ingest("claude", key, &file);
    }

    /// Has the server read a session of Codex in the sandbox's folder, and gives its key.
    fn say_in_codex(&self) -> &'static str {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex/plain.jsonl");
        let text = fs::read_to_string(fixture).unwrap();
        let file = self.root().join("codex.jsonl");
        fs::write(
            &file,
            text.replace("/work/app", self.root().to_str().unwrap()),
        )
        .unwrap();
        let key = "0199c0de-0001-7000-8000-00000000c0de";
        self.ingest("codex", key, &file);
        key
    }

    fn ingest(&self, harness: &str, key: &str, file: &Path) {
        let mut ingest = self.ai();
        ingest.args(["thread", "ingest", "--harness", harness, "--session", key]);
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

    /// Names the project with the id `project`.
    fn name(&self, project: &str, name: &str) {
        let name = NameProject {
            id: OperationId::new(),
            project: project.parse().unwrap(),
            name: name.into(),
        };
        self.client.operate(vec![name.into()], LIMIT).unwrap();
    }

    /// What the session of each segment of `branch` says, by its turns.
    fn of_branch(&self, thread: ThreadId, branch: BranchId) -> Vec<usize> {
        let told = self.client.thread(thread, LIMIT).unwrap();
        let branch = told.branches.into_iter().find(|b| b.id == branch).unwrap();
        branch.stack.iter().map(|s| s.turns.len()).collect()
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
        Answer::of(self.ask(lines, body))
    }

    /// Asks, and waits for no answer.
    fn ask(&self, lines: &[&str], body: &str) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        stream.set_write_timeout(Some(LIMIT)).unwrap();
        let request = format!("{}\r\nConnection: close\r\n\r\n{body}", lines.join("\r\n"));
        stream.write_all(request.as_bytes()).unwrap();
        stream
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
        Stream {
            from: BufReader::new(stream),
            came: String::new(),
        }
    }

    /// The status of the answer to event `number` of the page `tab`: the reader picked the thread at
    /// `address`.
    fn pick(&self, tab: &str, number: u64, address: &str) -> u16 {
        let event = format!("{{\"tab\":\"{tab}\",\"number\":{number},\"open\":\"{address}\"}}");
        self.post("/events", &event)
    }

    /// The status of the answer to a page that sends `event` to `path`.
    fn post(&self, path: &str, event: &str) -> u16 {
        self.posted(path, event).status
    }

    /// The answer to the message `text` from the field of the page `tab`, which shows `thread`.
    fn send(&self, tab: &str, thread: ThreadId, text: &str) -> Answer {
        self.send_to("claude", tab, thread, text)
    }

    fn send_to(&self, harness: &str, tab: &str, thread: ThreadId, text: &str) -> Answer {
        let message = json!({
            "tab": tab, "thread": format!("/threads/{thread}"), "harness": harness, "text": text,
            "failure": {"run": "", "number": 0},
        });
        self.posted("/send", &message.to_string())
    }

    fn posted(&self, path: &str, event: &str) -> Answer {
        Answer::of(self.posting(path, event))
    }

    fn posting(&self, path: &str, event: &str) -> TcpStream {
        let lines: [&str; 5] = [
            &format!("POST {path} HTTP/1.1"),
            &format!("Host: {}", self.host()),
            &self.cookie(),
            "Content-Type: application/json",
            &format!("Content-Length: {}", event.len()),
        ];
        self.ask(&lines, event)
    }
}

/// What a page is sent for as long as it is open.
struct Stream {
    from: BufReader<TcpStream>,
    /// What came of it and is still to be looked at.
    came: String,
}

impl Stream {
    /// What it says up to the end of the line that holds `text`.
    fn until(&mut self, text: &str) -> String {
        self.until_is(|said| said.contains(text))
    }

    /// What it says up to the end of the line with which that `is` so.
    fn until_is(&mut self, is: impl Fn(&str) -> bool) -> String {
        let mut said = String::new();
        while !is(&said) {
            if let Some(end) = self.came.find('\n') {
                said.extend(self.came.drain(..=end));
                continue;
            }
            let read = self.from.read_line(&mut said);
            let read = read.unwrap_or_else(|e| panic!("it says no more, {e}: {said}"));
            assert_ne!(read, 0, "it ended: {said}");
        }
        said
    }

    /// The id that the tab of a new page is given. It comes at the end of the first drawing, which has the
    /// thread and its field already where that was read by then. So what came with it is still to be looked at.
    fn tab(&mut self) -> String {
        let said = self.until("\"tab\":\"");
        let (_, tab) = said.rsplit_once("\"tab\":\"").unwrap();
        let tab = tab.split_once('"').unwrap().0.to_owned();
        self.came.insert_str(0, &said);
        tab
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

/// Where a stand-in keeps its sessions, and how it writes them: as Claude Code does.
const CLAUDE: &str = r#"
key=s-$$
mkdir -p "$HOME/.claude/projects/all"
write() {
    file="$HOME/.claude/projects/all/$key.jsonl"
    touch "$file"
    printf '{"type":"%s","uuid":"%s-%s","sessionId":"%s","cwd":"%s","timestamp":"%s","origin":{"kind":"human"},"message":{"role":"%s","content":[{"type":"text","text":"%s"}]}}\n' \
        "$1" "$key" "$(wc -l <"$file")" "$key" "$PWD" "$(now)" "$1" "$2" >>"$file"
}
"#;

/// And as Codex does.
const CODEX: &str = r#"
key=$(printf '0199c0de-0002-7000-8000-%012x' $$)
mkdir -p "$HOME/.codex/sessions/2026/12/12"
write() {
    file="$HOME/.codex/sessions/2026/12/12/rollout-2026-12-12T10-00-00-$key.jsonl"
    [ -e "$file" ] || printf '{"timestamp":"%s","ordinal":0,"type":"session_meta","payload":{"session_id":"%s","id":"%s","timestamp":"%s","cwd":"%s","originator":"codex-acp","cli_version":"0.177.3","source":"vscode","thread_source":"user","model_provider":"openai","base_instructions":{"text":"You are Codex."},"history_mode":"paginated"}}\n' \
        "$(now)" "$key" "$key" "$(now)" "$PWD" >"$file"
    count=$(wc -l <"$file")
    case $1 in user) kind=user.text type=input_text ;; *) kind=unknown type=output_text ;; esac
    printf '{"timestamp":"%s","ordinal":%s,"type":"response_item","payload":{"type":"message","id":"msg_%s","role":"%s","content":[{"type":"%s","text":"%s"}],"internal_chat_message_metadata_passthrough":{"turn_id":"turn-%s","content_item_kinds":["%s"],"content_item_metadata":[{"provenance":{"type":"%s"}}]}},"metadata":{"history_sequence":%s}}\n' \
        "$(now)" "$count" "$count" "$1" "$type" "$2" "$count" "$kind" "$1" "$count" >>"$file"
}
"#;

/// Speaks the Agent Client Protocol as the adapter of a harness does, and answers each message with it. It
/// writes the session as `writes` says, but nothing of a message with `silence`, one with `tardy` only as it
/// ends, to one with `half` its answer only before the next, and one with `otherwise` in other words. The turn of one with `slowly` ends once the
/// home has a file `go`.
fn stand_in(writes: &str) -> String {
    format!("{SPEAKS}{writes}{CONVERSES}")
}

const SPEAKS: &str = r#"#!/bin/sh
now() { date -u +%Y-%m-%dT%H:%M:%S.%NZ; }
take() {
    IFS= read -r line || { [ -z "$last" ] || { write user "$last"; write assistant "You said: $last"; }; exit 0; }
    id=$(printf '%s' "$line" | sed 's/.*"id":"\([^"]*\)".*/\1/')
}
answer() { printf '{"jsonrpc":"2.0","id":"%s","result":%s}\n' "$id" "$1"; }
"#;

const CONVERSES: &str = r#"
later= last=
take; answer '{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{},"systemPrompt":{}}}}'
take
case $line in
    *session/resume*) key=$(printf '%s' "$line" | sed 's/.*"sessionId":"\([^"]*\)".*/\1/'); answer '{}' ;;
    *) answer '{"sessionId":"'$key'"}' ;;
esac
while take; do
    text=$(printf '%s' "$line" | sed 's/.*"text":"\([^"]*\)".*/\1/')
    printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"You said: %s"}}}}\n' "$key" "$text"
    if [ -n "$later" ]; then write assistant "You said: $later"; fi
    later=
    case $text in
        *silence*) ;;
        *tardy*) last=$text ;;
        *slowly*)
            while [ -e "$HOME" ] && [ ! -e "$HOME/go" ]; do sleep 0.02; done
            write user "$text"; write assistant "You said: $text" ;;
        *half*) write user "$text"; later=$text ;;
        *otherwise*) write user "/$text (MCP)"; write assistant "You said: $text" ;;
        *) write user "$text"; write assistant "You said: $text" ;;
    esac
    answer '{"stopReason":"end_turn"}'
done
"#;

/// What a page is sent where no branch beside the one it shows has new turns.
const NO_OTHERS: &str = "id=\"others\" role=\"status\" hidden";

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answer {
    fn of(mut stream: TcpStream) -> Answer {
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
    let (named, unnamed) = (s.id("kiln"), s.id(ARABIC));
    let main = store.thread(&named, "main");
    store.thread(&unnamed, "main");
    store.name(&named, "pottery");
    s.say("markup", &[("user", MARKUP), ("assistant", ARABIC)]);
    store.open(main, "markup");
    let server = Server::start(&s);
    let mut stream = server.stream("", "/threads/%3Cscript%3E%26", 0);
    let page = stream.until("</main>");
    let link = format!("<a class=\"name\" href=\"/threads/{main}\"");
    assert!(page.contains(&link), "{page}");
    // The name that the project was given, and where it was given none its id. No folder is asked.
    for name in ["pottery", &unnamed] {
        let heading = format!("<h2 class=\"name\" dir=\"auto\">{name}</h2>");
        assert!(page.contains(&heading), "{page}");
    }
    // What the address names, where no thread has it.
    assert!(page.contains("&lt;script&gt;&amp;"), "{page}");
    assert!(!page.contains("<script"), "{page}");
    let mut stream = server.stream("", &format!("/threads/{main}"), 0);
    let page = stream.until(ARABIC);
    assert!(page.contains("&lt;b title="), "{page}");
    assert!(!page.contains("<b title"), "{page}");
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
    // It alone says so.
    let beside = "id=\"server-lost\" role=\"status\" dir=\"auto\" hidden";
    assert!(failed.contains(beside), "{failed}");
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
    stream.from.read_to_string(&mut rest).unwrap();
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
    store.name(&s.id("kiln"), "kiln");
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

/// The stored turn that says `text`, as an element of the page.
fn stored(page: &str, by: &str, text: &str) -> bool {
    let block = format!("(?s)<article class=\"block {by}[^>]*id=\"bitem_[^>]*>(.*?)</article>");
    let block = Regex::new(&block).unwrap();
    block.captures_iter(page).any(|c| c[1].contains(text))
}

/// The branch in an address.
fn branch(address: &Value) -> BranchId {
    let (_, id) = address.as_str().unwrap().split_once("?branch=").unwrap();
    id.parse().unwrap()
}

/// On a branch of its own, where the page shows the trunk, and later on that one.
/// The page goes there, and has each turn from the thread once it is there.
#[test]
fn what_is_written_in_the_field_is_kept_in_its_thread() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    let first = store.open(thread, s.say_in_codex());
    store.land(thread, first);
    let server = Server::start(&s);
    let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
    let tab = stream.tab();
    let page = stream.until("id=\"send\"");
    assert!(page.contains("<option value=\"codex\" selected>"), "{page}");
    assert!(page.contains(s.root().to_str().unwrap()), "{page}");

    let sent = server.send(&tab, thread, "Fire it.");
    assert_eq!(sent.status, 200, "{}", sent.body);
    let lands: Value = serde_json::from_str(&sent.body).unwrap();
    assert_eq!(lands["shown"], *format!("/threads/{thread}?branch=trunk"));
    let own = branch(&lands["show"]);
    assert_ne!(own, first);
    assert_eq!(server.pick(&tab, 1, lands["show"].as_str().unwrap()), 204);
    let page = stream.until_is(|page| stored(page, "assistant", "You said: Fire it."));
    assert!(stored(&page, "user", "Fire it."), "{page}");
    // In place of what was under the thread.
    let live = stream.until("id=\"live\"");
    assert!(!live.contains("Fire it."), "{live}");
    assert_eq!(store.of_branch(thread, own), [1]);

    let sent = server.send(&tab, thread, "And glaze it.");
    assert_eq!((sent.status, &*sent.body), (204, ""));
    let page = stream.until_is(|page| stored(page, "assistant", "You said: And glaze it."));
    assert!(!stored(&page, "user", "Fire it."), "{page}");
    assert_eq!(store.of_branch(thread, own), [2]);
    // A page that is opened now has each turn once.
    let mut other = server.stream("", &format!("/threads/{thread}"), 0);
    let page = other.until("id=\"send\"");
    for text in ["Fire it.", "And glaze it."] {
        assert_eq!(
            page.matches(&format!("You said: {text}")).count(),
            1,
            "{page}"
        );
    }
}

/// The harness can be chosen while no turn runs, whichever wrote last. The turns of each stand one below the
/// other, and of the conversations only the latest goes on.
#[test]
fn a_message_to_another_harness_goes_on_where_the_page_is() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    let first = store.open(thread, s.say_in_codex());
    let server = Server::start(&s);
    let address = format!("/threads/{thread}");
    let (mut stream, tab, page) = opened(&server, &address);
    assert!(page.contains("It listens on port 8000."), "{page}");
    let conversation = || {
        let all = store.client.conversations(LIMIT).unwrap();
        assert_eq!(all.len(), 1, "{all:?}");
        (all[0].id, all[0].harness.clone())
    };

    // The thread has nothing of this one, and still the session of Codex in its place.
    assert_eq!(server.send(&tab, thread, "silence").status, 204);
    stream.until("This turn is not kept in the thread.");
    assert_eq!(store.of_branch(thread, first), [1]);
    let with_claude = conversation();
    assert_eq!(with_claude.1, "claude");
    assert_eq!(server.send(&tab, thread, "Fire it slowly.").status, 204);
    stream.until("You said: Fire it slowly.");
    let (.., page) = opened(&server, &address);
    assert!(!page.contains("aria-label=\"Harness\""), "{page}");
    fs::write(s.root().join("home/go"), "").unwrap();
    stream.until_is(|page| stored(page, "assistant", "You said: Fire it slowly."));
    assert_eq!(store.of_branch(thread, first), [1, 1]);
    assert_eq!(conversation(), with_claude);

    let (.., page) = opened(&server, &address);
    assert!(
        page.contains("<option value=\"claude\" selected>"),
        "{page}"
    );
    let sent = server.send_to("codex", &tab, thread, "And glaze it.");
    assert_eq!((sent.status, &*sent.body), (204, ""));
    stream.until_is(|page| stored(page, "assistant", "You said: And glaze it."));
    assert_eq!(store.of_branch(thread, first), [1, 1, 1]);
    assert_eq!(conversation().1, "codex");
    let told = store.client.thread(thread, LIMIT).unwrap();
    assert_eq!(told.branches.len(), 1);
    let is_open = told.branches[0].stack.iter().map(|segment| segment.is_open);
    assert_eq!(is_open.collect::<Vec<_>>(), [false, false, true]);

    let (.., page) = opened(&server, &address);
    assert!(page.contains("<option value=\"codex\" selected>"), "{page}");
    let all = [
        "It listens on port 8000.",
        "You said: Fire it slowly.",
        "You said: And glaze it.",
    ];
    let at = all.map(|text| {
        assert_eq!(page.matches(text).count(), 1, "{page}");
        page.find(text)
    });
    assert!(at.is_sorted(), "{page}");
    assert!(!page.contains("The conversation ended"), "{page}");
}

/// Which session is open on the branch is then known only once the conversation before has ended.
#[test]
fn a_message_to_another_harness_goes_on_after_what_the_one_before_wrote_last() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    let first = store.open(thread, s.say_in_codex());
    let server = Server::start(&s);
    let (mut stream, tab, _) = opened(&server, &format!("/threads/{thread}"));
    assert_eq!(server.send(&tab, thread, "A tardy one.").status, 204);
    stream.until("This turn is not kept in the thread.");
    assert_eq!(store.of_branch(thread, first), [1]);
    let sent = server.send_to("codex", &tab, thread, "And glaze it.");
    assert_eq!((sent.status, &*sent.body), (204, ""));
    let page = stream.until_is(|page| {
        page.contains("was not sent") || stored(page, "assistant", "You said: And glaze it.")
    });
    assert!(!page.contains("was not sent"), "{page}");
    assert_eq!(store.of_branch(thread, first), [1, 1, 1]);
}

/// It says why, and it is there once, though the thread has its message.
#[test]
fn a_turn_that_is_not_kept_stays_under_the_thread() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    s.say("first", &[("user", "Is it dry?"), ("assistant", "Yes.")]);
    let first = store.open(thread, "first");
    store.fold(thread, first);
    let server = Server::start(&s);
    let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
    let tab = stream.tab();
    stream.until("id=\"send\"");
    // The branch has no session open, so it takes this one.
    assert_eq!(server.send(&tab, thread, "half of it").status, 204);
    let page = stream.until("This turn is not kept in the thread.");
    assert!(page.contains("and no reply to it."), "{page}");
    assert!(!stored(&page, "user", "half of it"), "{page}");
    assert_eq!(store.of_branch(thread, first), [1, 1]);
    let mut other = server.stream("", &format!("/threads/{thread}"), 0);
    let page = other.until("id=\"send\"");
    assert_eq!(page.matches("You said: half of it").count(), 1, "{page}");
    assert!(!stored(&page, "user", "half of it"), "{page}");

    assert_eq!(server.send(&tab, thread, "silence").status, 204);
    let page = stream
        .until_is(|page| page.contains("The message is not in what the session's file gained"));
    // The file has the reply to the one before it by now.
    if !stored(&page, "assistant", "You said: half of it") {
        stream.until_is(|page| stored(page, "assistant", "You said: half of it"));
    }
    let mut other = server.stream("", &format!("/threads/{thread}"), 0);
    let page = other.until("id=\"send\"");
    for text in ["half of it", "silence"] {
        assert_eq!(
            page.matches(&format!("You said: {text}")).count(),
            1,
            "{page}"
        );
    }
    assert_eq!(page.matches("This turn is not kept").count(), 1, "{page}");
}

/// The trunk is shared, and a deleted branch takes nothing: each message gets a new branch, also where a
/// conversation goes on that another began.
#[test]
fn a_message_from_the_trunk_or_a_deleted_branch_lands_on_a_new_branch() {
    let s = Sandbox::full();
    let store = s.serve();
    for (name, is_deleted) in [("trunk", false), ("deleted", true)] {
        let thread = store.thread(&s.id("kiln"), name);
        s.say(name, &[("user", "Is it dry?"), ("assistant", "Yes.")]);
        let first = store.open(thread, name);
        let server = Server::start(&s);
        if !is_deleted {
            store.land(thread, first);
        }
        let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
        let tab = stream.tab();
        stream.until("id=\"send\"");
        if is_deleted {
            store.fold(thread, first);
            store.operate(thread, [OnThread::DeleteBranch { branch: first }]);
        }
        let sent = server.send(&tab, thread, "Fire it.");
        let lands: Value = serde_json::from_str(&sent.body).unwrap();
        let shown = match is_deleted {
            true => first.to_string(),
            false => "trunk".to_owned(),
        };
        let back = format!("/threads/{thread}?branch={shown}");
        assert_eq!(lands["shown"], *back);
        let own = branch(&lands["show"]);
        assert_ne!(own, first);
        // The page has not gone there, and is told of it.
        let (link, told) = stream.until_told_of("b1");
        assert!(!told.contains("Fire it."), "{told}");
        assert_eq!(lands["show"], *link);
        let again = loop {
            let sent = server.send(&tab, thread, "And now?");
            if sent.status != 409 {
                break sent;
            }
            assert!(sent.body.contains("A turn is running"), "{}", sent.body);
            thread::sleep(Duration::from_millis(5));
        };
        let lands: Value = serde_json::from_str(&again.body).unwrap();
        assert_eq!(lands["shown"], *back);
        assert_ne!(branch(&lands["show"]), own);
        stream.until_told_of("b2");
        assert_eq!(store.of_branch(thread, own), [1]);
        let of_own = |told: api::Thread| told.branches.into_iter().find(|b| b.id == own).unwrap();
        let told = of_own(store.client.thread(thread, LIMIT).unwrap());
        assert_eq!(told.base, usize::from(!is_deleted));
    }
}

/// Opens a page at `address` and waits for its field. Its tab, and what it was sent.
fn opened(server: &Server, address: &str) -> (Stream, String, String) {
    let mut stream = server.stream("", address, 0);
    let tab = stream.tab();
    let page = stream.until("id=\"send\"");
    (stream, tab, page)
}

impl Server {
    /// Ends it as Ctrl-C does, with its conversations.
    fn interrupt(self) {
        // SAFETY: kill takes a pid and a signal; the pid is our own unreaped child's.
        let sent = unsafe { libc::kill(self.ai.child.id() as i32, libc::SIGINT) };
        assert_eq!(sent, 0);
        self.ai.end();
    }
}

/// Whoever began it, and again once `ai app` was started anew. What it said before is there once, also where
/// the same is said again.
#[test]
fn a_page_goes_on_in_the_session_that_is_open() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    s.say("first", &[("user", "Fire it."), ("assistant", "I did.")]);
    let first = store.open(thread, "first");
    let address = format!("/threads/{thread}");
    for turns in [2, 3] {
        let server = Server::start(&s);
        let (mut stream, tab, page) = opened(&server, &address);
        assert!(stored(&page, "assistant", "I did."), "{page}");
        let sent = server.send(&tab, thread, "Fire it.");
        assert_eq!((sent.status, &*sent.body), (204, ""));
        let page = stream.until_is(|page| stored(page, "assistant", "You said: Fire it."));
        // No turn of before was taken for this one.
        assert!(!page.contains("mode remove"), "{page}");
        assert_eq!(store.of_branch(thread, first), [turns]);
        let (.., page) = opened(&server, &address);
        let times = page.matches("You said: Fire it.").count();
        assert_eq!(times, turns - 1, "{page}");
        server.interrupt();
    }
}

/// Not where the conversation goes on that an earlier message began: that one is ended. While a turn of it runs,
/// no message is taken.
#[test]
fn a_message_lands_on_the_branch_that_its_page_shows() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    let of = |key: &str| {
        let text = format!("This is {key}.");
        s.say(key, &[("user", &text), ("assistant", "Yes.")]);
        store.open(thread, key)
    };
    let (first, second) = (of("first"), of("second"));
    let server = Server::start(&s);
    let at = |branch: BranchId| opened(&server, &format!("/threads/{thread}?branch={branch}"));
    let ((mut on_first, tab, _), (mut on_second, other, page)) = (at(first), at(second));
    assert!(page.contains("This is second."), "{page}");

    assert_eq!(server.send(&tab, thread, "Fire it slowly.").status, 204);
    on_first.until("You said: Fire it slowly.");
    let refused = server.send(&other, thread, "And glaze it.");
    assert_eq!(refused.status, 409);
    let why = "A turn is running on another branch of this thread.";
    assert!(refused.body.contains(why), "{}", refused.body);
    // Its button would stop that turn.
    let (.., page) = at(second);
    assert!(page.contains("data-does=\"send\""), "{page}");

    fs::write(s.root().join("home/go"), "").unwrap();
    on_first.until_is(|page| stored(page, "assistant", "You said: Fire it slowly."));
    let sent = server.send(&other, thread, "And glaze it.");
    assert_eq!((sent.status, &*sent.body), (204, ""));
    on_second.until_is(|page| stored(page, "assistant", "You said: And glaze it."));
    for branch in [first, second] {
        assert_eq!(store.of_branch(thread, branch), [2]);
    }
}

/// A conversation that is in the way of that is ended.
#[test]
fn a_message_goes_to_no_conversation_that_lands_no_more() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    s.say("first", &[("user", "Is it dry?"), ("assistant", "Yes.")]);
    let first = store.open(thread, "first");
    store.fold(thread, first);
    let server = Server::start(&s);
    let (mut stream, tab, _) = opened(&server, &format!("/threads/{thread}"));
    for (text, turns) in [("Fire it.", &[1, 1][..]), ("Glaze it.", &[1, 1, 1])] {
        let sent = server.send(&tab, thread, text);
        assert_eq!((sent.status, &*sent.body), (204, ""));
        let said = format!("You said: {text}");
        let page = stream.until_is(|page| stored(page, "assistant", &said));
        assert!(!page.contains("not kept"), "{page}");
        assert_eq!(store.of_branch(thread, first), turns);
        store.fold(thread, first);
    }
    store.operate(thread, [OnThread::DeleteBranch { branch: first }]);
    let sent = server.send(&tab, thread, "And now?");
    let lands: Value = serde_json::from_str(&sent.body).unwrap();
    assert_ne!(branch(&lands["show"]), first);
    let (mut stream, ..) = opened(&server, lands["show"].as_str().unwrap());
    stream.until_is(|page| stored(page, "assistant", "You said: And now?"));
    // Nothing of the two that ended is left under what is shown.
    let (.., page) = opened(&server, lands["show"].as_str().unwrap());
    assert!(!page.contains("The conversation ended"), "{page}");
}

/// Where the harness does not start, and where two pages send at once.
#[test]
fn a_branch_that_no_conversation_took_is_removed() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    let first = store.open(thread, s.say_in_codex());
    store.land(thread, first);
    let server = Server::start(&s);
    let address = format!("/threads/{thread}");
    let (mut stream, tab, _) = opened(&server, &address);
    let claude = s.root().join("bin/claude-agent-acp");
    common::program(&claude, "#!/bin/sh\nexit 1\n");
    let sent = server.send(&tab, thread, "Fire it.");
    let lands: Value = serde_json::from_str(&sent.body).unwrap();
    let failed = stream.until("The message was not sent.");
    for (way, to) in [("to", &lands["show"]), ("from", &lands["shown"])] {
        let way = format!("data-{way}=\"{}\"", to.as_str().unwrap());
        assert!(failed.contains(&way), "{failed}");
    }
    assert_eq!(lands["shown"], *format!("{address}?branch=trunk"));
    let branches = || {
        let told = store.client.thread(thread, LIMIT).unwrap();
        told.branches.iter().map(|b| b.id).collect::<Vec<_>>()
    };
    assert_eq!(branches(), [first]);

    common::program(&claude, &stand_in(CLAUDE));
    let run = Regex::new("data-run=\"([^\"]*)\" data-number=\"([0-9]*)\"").unwrap();
    let known = run.captures(&failed).unwrap();
    let message = json!({
        // So that the turn of the one runs still as the others are judged.
        "tab": tab, "thread": address, "harness": "claude", "text": "Fire it slowly.",
        "failure": {"run": known[1], "number": known[2].parse::<u64>().unwrap()},
    });
    let answers = [(); 3].map(|()| server.posting("/send", &message.to_string()));
    let answers = answers.map(Answer::of);
    let taken: Vec<_> = answers.iter().filter(|a| a.status == 200).collect();
    assert_eq!(taken.len(), 1);
    let lands: Value = serde_json::from_str(&taken[0].body).unwrap();
    assert_eq!(branches(), [first, branch(&lands["show"])]);
}

/// The server never takes such a message for the one that was sent.
#[test]
fn a_turn_that_the_harness_wrote_in_other_words_is_there_once() {
    let s = Sandbox::full();
    let store = s.serve();
    let thread = store.thread(&s.id("kiln"), "main");
    s.say("first", &[("user", "Is it dry?"), ("assistant", "Yes.")]);
    let first = store.open(thread, "first");
    store.fold(thread, first);
    let server = Server::start(&s);
    let address = format!("/threads/{thread}");
    let (mut stream, tab, _) = opened(&server, &address);
    assert_eq!(server.send(&tab, thread, "say it otherwise").status, 204);
    stream.until("This turn is not kept in the thread.");
    assert_eq!(store.of_branch(thread, first), [1, 1]);
    let (.., page) = opened(&server, &address);
    assert_eq!(
        page.matches("You said: say it otherwise").count(),
        1,
        "{page}"
    );
    assert!(!stored(&page, "user", "say it otherwise"), "{page}");
}

/// Those pages read the folder of the project's name. Another project can have had that name.
#[test]
fn the_way_to_the_trunk_and_branches_is_there_where_the_folder_is_the_projects() {
    let s = Sandbox::full();
    let store = s.serve();
    let server = Server::start(&s);
    let other = api::ProjectId::new().to_string();
    for (project, name, is_there) in [(&s.id("kiln"), "kiln", true), (&other, "arabic", false)] {
        store.name(project, name);
        if !is_there {
            fs::rename(s.folder(ARABIC), s.folder(name)).unwrap();
        }
        let thread = store.thread(project, "main");
        let mut stream = server.stream("", &format!("/threads/{thread}"), 0);
        let page = stream.until("This thread has no turns yet.");
        assert_eq!(page.contains("Trunk and branches"), is_there, "{page}");
    }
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
