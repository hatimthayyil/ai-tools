//! Conversing with a thread's session, against `tests/fixtures/converse/claude`, which stands in for
//! Claude Code. No test here starts the real one.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use ai_tools::{
    converse::{
        Answer, Conversation, Conversations, End, Event, Limits, Listener, Piece, Refused, Sent,
        State, TurnEnd, Why,
    },
    project::Project,
    settings_file::Homes,
    thread::{Kind, Store},
};
use tempfile::TempDir;
use tokio::time::timeout;
use uuid::Uuid;

use common::{attach, claude_project_dir, create};

mod common;

/// How long a test waits for something that is to happen.
const LONG: Duration = Duration::from_secs(60);

/// A project `repo` whose thread `dev` has a session of Claude Code's.
struct Sandbox {
    _tmp: TempDir,
    root: PathBuf,
}

/// Before its directory goes, waits for every process it started to end.
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::write(self.stand_in("go"), "");
        common::ended(&self.root);
    }
}

impl Sandbox {
    fn new() -> Sandbox {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for dir in ["home/.ai", "claude", "stand-in", "repo"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(
            root.join("home/.ai/ai.toml"),
            "[thread]\nsummarise-in-background = false\nharness = \"claude\"\n",
        )
        .unwrap();
        let s = Sandbox { _tmp: tmp, root };
        Project::init_in(&s.root.join("repo"), &s.homes()).unwrap();
        s.thread("dev");
        s
    }

    fn homes(&self) -> Homes {
        Homes::at(&self.root.join("home"))
    }

    fn store(&self) -> Store {
        Store::open_in(&self.homes(), &self.root.join("repo")).unwrap()
    }

    /// A thread with a session, `s-<name>`, that said something once.
    fn thread(&self, name: &str) {
        create(name).apply(&self.store()).unwrap();
        self.session(name, &format!("s-{name}"), "first");
    }

    /// A newer session of thread `name`, with one message, `uuid`.
    fn session(&self, name: &str, session: &str, uuid: &str) {
        let repo = self.root.join("repo");
        let dir = self
            .root
            .join("claude/projects")
            .join(claude_project_dir(&repo));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{session}.jsonl"));
        let line = format!(
            r#"{{"parentUuid":null,"uuid":"{uuid}","timestamp":"2026-12-01T10:00:00.000Z","sessionId":"{session}","cwd":"{}","type":"user","promptSource":"sdk","message":{{"role":"user","content":"Hello."}}}}"#,
            repo.display()
        );
        fs::write(&path, line + "\n").unwrap();
        attach(name, "claude", session, Some(&path))
            .apply(&self.store())
            .unwrap();
    }

    fn conversations(&self) -> Conversations {
        self.within(Limits::default())
    }

    /// With little patience for a process that was told to end.
    fn impatient(&self) -> Conversations {
        self.within(Limits {
            stay: Duration::from_millis(500),
            turn: Duration::from_millis(1500),
            ..Limits::default()
        })
    }

    fn within(&self, limits: Limits) -> Conversations {
        let root = self.root.clone();
        Conversations::within(limits, self.homes(), move || ai(&root))
    }

    /// A file of the stand-in's.
    fn stand_in(&self, name: &str) -> PathBuf {
        self.root.join("stand-in").join(name)
    }

    /// The lines of a file of the stand-in's, none while there is no file.
    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.stand_in(name)).unwrap_or_default();
        text.lines().map(String::from).collect()
    }

    /// What thread `name` has, in short.
    fn said(&self, name: &str) -> Vec<String> {
        let snapshot = self.store().thread(name).unwrap().snapshot().unwrap();
        let items = snapshot.items().unwrap().into_iter();
        items
            .map(|item| match item.kind {
                Kind::User(text) => format!("user: {text}"),
                Kind::Text(text) => format!("text: {text}"),
                Kind::ToolCall { name, .. } => format!("call: {name}"),
                Kind::ToolResult { output, .. } => format!("came: {output}"),
                other => format!("{other:?}"),
            })
            .collect()
    }
}

/// `ai` with the stand-in as its `claude`.
fn ai(root: &Path) -> Command {
    let mut ai = common::ai(root);
    let stand_in = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/converse");
    ai.env("PATH", format!("{stand_in}:{}", common::path()))
        .env("CLAUDE_CONFIG_DIR", root.join("claude"))
        .env("STAND_IN", root.join("stand-in"));
    ai
}

/// The next event, which must come.
async fn next(listener: &mut Listener) -> Option<Arc<Event>> {
    let next = timeout(LONG, listener.next()).await;
    next.expect("an event, or the end of them")
}

/// The events up to one that `is` holds of, with that one.
async fn until(listener: &mut Listener, is: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut events = Vec::new();
    loop {
        let Some(event) = next(listener).await else {
            panic!("it ended after {events:#?}");
        };
        events.push((*event).clone());
        if is(&event) {
            return events;
        }
    }
}

fn is_stored(event: &Event) -> bool {
    matches!(event, Event::Stored { .. } | Event::NotStored { .. })
}

fn is_asking(event: &Event) -> bool {
    matches!(event, Event::Asks(_))
}

fn is_text(event: &Event) -> bool {
    matches!(event, Event::Piece(Piece::Text(_)))
}

/// Everything until the conversation has ended.
async fn rest(listener: &mut Listener) -> Vec<Event> {
    let mut events = Vec::new();
    while let Some(event) = next(listener).await {
        events.push((*event).clone());
    }
    events
}

fn the_end(events: &[Event]) -> &End {
    let ends = events.iter().find_map(|e| match e {
        Event::Ended(end) => Some(end),
        _ => None,
    });
    ends.expect("the end is told")
}

fn text(s: &str) -> Event {
    Event::Piece(Piece::Text(s.into()))
}

fn said(entry: String, text: &str) -> Event {
    let text = text.into();
    Event::Piece(Piece::Said { entry, text })
}

/// Sends `text` as a new message, and gives its id.
fn send(it: &Conversation, text: &str) -> Uuid {
    let id = Uuid::new_v4();
    assert_eq!(it.send(id, text), Ok(Sent::Now));
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_comes_as_it_goes_and_then_the_thread_has_it() {
    let s = Sandbox::new();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    let status = it.status();
    assert_eq!(status.state, State::Idle);
    assert_eq!(status.mode.as_deref(), Some("auto"));
    assert_eq!(status.version.as_deref(), Some("2.1.358"));
    assert_eq!(status.process.unwrap().to_string(), s.lines("pid")[0]);
    let mut listener = it.listen();

    let id = send(&it, "call");
    assert_eq!(it.status().state, State::Running);
    let message = Uuid::new_v4();
    assert_eq!(it.send(message, "Too soon."), Err(Refused::Busy));
    let events = until(&mut listener, is_stored).await;
    assert_eq!(
        events,
        [
            Event::Trouble("A warning at the start.".into()),
            Event::Began { turn: 1 },
            Event::Taken { message: id },
            text("Look"),
            text("ing."),
            said(format!("a1-{id}"), "Looking."),
            Event::Piece(Piece::Called {
                entry: format!("a2-{id}"),
                call: format!("c-{id}"),
                tool: "Bash".into(),
                input: serde_json::json!({"command": "ls"}),
            }),
            Event::Piece(Piece::Returned {
                entry: format!("u3-{id}"),
                call: format!("c-{id}"),
                output: "a.txt".into(),
                is_error: false,
            }),
            text("One file."),
            said(format!("a4-{id}"), "One file."),
            Event::TurnEnded {
                turn: 1,
                how: TurnEnd::Done
            },
            Event::Stored { turn: 1 },
        ]
    );
    let turn = [
        "user: Hello.",
        "user: call",
        "text: Looking.",
        "call: Bash",
        "came: a.txt",
        "text: One file.",
    ];
    assert_eq!(s.said("dev"), turn);
    let status = it.status();
    assert_eq!(status.state, State::Idle);
    assert_eq!(status.session.as_deref(), Some("s-dev"));

    // The same process takes the next one, and what a shell would run is only text.
    let shell = "$(touch owned) `touch owned`; touch owned";
    send(&it, shell);
    until(&mut listener, is_stored).await;
    let shell = [format!("user: {shell}"), format!("text: You said {shell}.")];
    assert_eq!(s.said("dev")[turn.len()..], shell);
    assert!(!s.root.join("repo/owned").exists());
    assert_eq!(s.lines("starts").len(), 1);
    let argv = s.lines("argv");
    assert_eq!(argv[..3], ["--resume", "s-dev", "--name=repo.dev"]);
    assert!(!argv.iter().any(|a| a.contains("touch") || a == "call"));

    // A command would do more than say something.
    let command = Uuid::new_v4();
    assert_eq!(it.send(command, "/clear"), Err(Refused::IsCommand));

    // One who comes later is told the last turn from its beginning.
    let late = next(&mut it.listen()).await;
    assert_eq!(late.as_deref(), Some(&Event::Began { turn: 2 }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_is_stopped_and_the_thread_has_what_was_said_of_it() {
    let s = Sandbox::new();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    assert_eq!(it.stop(), Err(Refused::NothingRuns));
    let mut listener = it.listen();

    send(&it, "count");
    until(&mut listener, is_text).await;
    it.stop().unwrap();
    let events = until(&mut listener, is_stored).await;
    let stopped = Event::TurnEnded {
        turn: 1,
        how: TurnEnd::Stopped,
    };
    assert!(events.contains(&stopped), "{events:#?}");
    assert_eq!(events.last(), Some(&Event::Stored { turn: 1 }));
    assert_eq!(
        s.said("dev")[..3],
        ["user: Hello.", "user: count", "text: one two"]
    );

    // One that is stopped before it said anything is looked for by its message.
    let id = send(&it, "think");
    let taken = Event::Taken { message: id };
    until(&mut listener, |e| *e == taken).await;
    it.stop().unwrap();
    let events = until(&mut listener, is_stored).await;
    assert_eq!(events.last(), Some(&Event::Stored { turn: 2 }));
    assert!(s.said("dev").contains(&"user: think".to_string()));

    assert_eq!(it.status().state, State::Idle, "the process lives on");
    send(&it, "more");
    until(&mut listener, is_stored).await;
    assert_eq!(s.said("dev").last().unwrap(), "text: You said more.");
    assert_eq!(s.lines("starts").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_is_allowed_once_or_denied() {
    let s = Sandbox::new();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    let came = |events: &[Event]| {
        let came = events.iter().find_map(|e| match e {
            Event::Piece(Piece::Returned {
                output, is_error, ..
            }) => Some((output.clone(), *is_error)),
            _ => None,
        });
        came.expect("the call came back")
    };

    send(&it, "ask");
    until(&mut listener, is_asking).await;
    let status = it.status();
    assert_eq!(status.state, State::Asking);
    let ask = &status.asks[0];
    assert_eq!((ask.tool.as_str(), ask.is_question), ("Write", false));
    assert_eq!(ask.input["file_path"], "a.txt");
    it.answer(&ask.id, &Answer::AllowOnce).unwrap();
    assert_eq!(it.status().state, State::Running);
    assert_eq!(
        it.answer(&ask.id, &Answer::AllowOnce),
        Err(Refused::NoSuchAsk)
    );
    let events = until(&mut listener, is_stored).await;
    assert_eq!(came(&events), ("Written.".into(), false));
    // The stand-in offers to allow for the whole session, and that is not taken up.
    let answered = s.lines("in").pop().unwrap();
    assert!(answered.contains("\"behavior\":\"allow\""), "{answered}");
    assert!(!answered.contains("updatedPermissions"), "{answered}");

    send(&it, "ask");
    until(&mut listener, is_asking).await;
    let deny = Answer::Deny("Not that file.".into());
    it.answer(&it.status().asks[0].id, &deny).unwrap();
    let events = until(&mut listener, is_stored).await;
    assert_eq!(came(&events), ("Not that file.".into(), true));

    // A question is answered by words alone.
    send(&it, "question");
    until(&mut listener, is_asking).await;
    let ask = it.status().asks[0].clone();
    assert!(ask.is_question);
    assert_eq!(
        it.answer(&ask.id, &Answer::AllowOnce),
        Err(Refused::IsQuestion)
    );
    it.answer(&ask.id, &Answer::Deny("Coffee.".into())).unwrap();
    let events = until(&mut listener, is_stored).await;
    assert_eq!(came(&events).0, "Coffee.");

    // A turn that is stopped waits for no answer.
    send(&it, "ask");
    until(&mut listener, is_asking).await;
    it.stop().unwrap();
    until(&mut listener, is_stored).await;
    assert_eq!(it.status().state, State::Idle);
    assert_eq!(it.status().asks, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_sent_again_runs_no_second_turn() {
    let s = Sandbox::new();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    let id = send(&it, "once");
    assert_eq!(it.send(id, "once"), Ok(Sent::Before), "while its turn runs");
    until(&mut listener, is_stored).await;
    assert_eq!(it.send(id, "once"), Ok(Sent::Before));
    it.close();
    rest(&mut listener).await;
    assert_eq!(it.send(id, "once"), Err(Refused::Ended));

    // A new process on the session knows it from the session's file.
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    assert_eq!(it.send(id, "once"), Ok(Sent::Now));
    let known = Event::KnownBefore { message: id };
    until(&mut listener, |e| *e == known).await;
    assert_eq!((it.status().state, it.status().turn), (State::Idle, 0));
    assert_eq!(s.lines("starts").len(), 2);
    assert_eq!(s.lines("turns"), ["once"]);
    it.close();
    rest(&mut listener).await;

    // A newer session does not, but the thread has it.
    s.session("dev", "s-new", "second");
    let it = all.open("repo", "dev").await.unwrap();
    assert_eq!(s.lines("argv")[1], "s-new");
    assert_eq!(it.send(id, "once"), Ok(Sent::Before));
    assert_eq!(s.lines("turns"), ["once"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_that_dies_within_a_turn_is_told_and_the_next_one_goes_on() {
    let s = Sandbox::new();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "die");
    let events = rest(&mut listener).await;
    let cut = Event::TurnEnded {
        turn: 1,
        how: TurnEnd::Cut,
    };
    assert!(events.contains(&cut), "{events:#?}");
    let end = the_end(&events);
    assert!(matches!(&end.why, Why::Died(how) if how.contains("signal: 9")));
    assert!(end.is_cut);
    assert_eq!(end.said, "Out of memory.", "not what it said at its start");
    assert_eq!(it.status().state, State::Ended(end.clone()));
    assert!(
        matches!(events.last(), Some(Event::NotStored { turn: 1, .. })),
        "the text it was writing is told as lost: {events:#?}"
    );
    assert_eq!(s.said("dev"), ["user: Hello.", "user: die"]);

    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "again");
    until(&mut listener, is_stored).await;
    assert_eq!(s.said("dev").last().unwrap(), "text: You said again.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_that_closes_its_input_is_told_and_ended() {
    let s = Sandbox::new();
    let all = s.impatient();
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "deaf");
    until(&mut listener, is_stored).await;
    // It may be that the first of these is still taken by the pipe.
    let began = Instant::now();
    while !matches!(it.status().state, State::Ended(_)) && began.elapsed() < LONG {
        let _ = it.send(Uuid::new_v4(), "Hello?");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let State::Ended(end) = it.status().state else {
        panic!("{:?}", it.status());
    };
    assert_eq!(end.why, Why::PipeClosed);
    assert_eq!(it.status().process, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_process_is_ended_and_one_with_a_turn_is_not() {
    let s = Sandbox::new();
    let all = s.within(Limits {
        idle: Duration::from_millis(600),
        ..Limits::default()
    });
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "ask");
    until(&mut listener, is_asking).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let state = it.status().state;
    assert_eq!(state, State::Asking, "one that waits for an answer is kept");
    let id = it.status().asks[0].id.clone();
    it.answer(&id, &Answer::AllowOnce).unwrap();
    let events = rest(&mut listener).await;
    let end = the_end(&events);
    assert_eq!((&end.why, end.is_cut), (&Why::Idle, false));
    assert!(events.contains(&Event::Stored { turn: 1 }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn there_are_three_processes_and_a_fourth_is_refused() {
    let s = Sandbox::new();
    for name in ["b", "c", "d"] {
        s.thread(name);
    }
    let all = s.conversations();
    // Asked for twice at once, a thread gets one process.
    let (one, same) = tokio::join!(all.open("repo", "dev"), all.open("repo", "dev"));
    one.unwrap();
    same.unwrap();
    let it = all.open("repo", "b").await.unwrap();
    all.open("repo", "c").await.unwrap();
    assert_eq!(s.lines("starts").len(), 3);

    let full = all.open("repo", "d").await.err().unwrap();
    assert_eq!(full.downcast_ref(), Some(&Refused::Full(3)));
    assert_eq!(s.lines("starts").len(), 3);
    let mut listener = it.listen();
    it.close();
    let events = rest(&mut listener).await;
    assert_eq!(the_end(&events).why, Why::Closed);
    all.open("repo", "d").await.unwrap();

    all.close();
    let closed = all.open("repo", "dev").await.err().unwrap();
    assert_eq!(closed.downcast_ref(), Some(&Refused::AllClosed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_is_finished_when_the_conversation_is_closed() {
    let s = Sandbox::new();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "count");
    until(&mut listener, is_text).await;
    all.close();
    assert!(it.status().is_closing);
    let id = Uuid::new_v4();
    assert_eq!(it.send(id, "And?"), Err(Refused::Closing));
    let events = rest(&mut listener).await;
    let done = Event::TurnEnded {
        turn: 1,
        how: TurnEnd::Done,
    };
    assert!(events.contains(&done), "{events:#?}");
    let end = the_end(&events);
    assert_eq!((&end.why, end.is_cut), (&Why::Closed, false));
    assert_eq!(s.said("dev").last().unwrap(), "text: one two three");
}

#[test]
fn a_turn_is_finished_when_the_server_is_gone() {
    let s = Sandbox::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let all = s.conversations();
    runtime.block_on(async {
        let it = all.open("repo", "dev").await.unwrap();
        let mut listener = it.listen();
        send(&it, "count");
        until(&mut listener, is_text).await;
    });
    // With it go the tasks that hold the pipes, as they would with the program.
    drop(runtime);
    common::ended(&s.root);
    let dir = s.root.join("claude/projects");
    let dir = dir.join(claude_project_dir(&s.root.join("repo")));
    let session = fs::read_to_string(dir.join("s-dev.jsonl")).unwrap();
    assert!(session.contains("one two three"), "{session}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_starts_when_the_session_runs_elsewhere_or_may() {
    let s = Sandbox::new();
    let all = s.conversations();
    let refused = async |thread: &str| {
        let e = all.open("repo", thread).await.err().unwrap();
        e.to_string()
    };
    fs::write(s.stand_in("agents.json"), r#"[{"sessionId": "s-dev"}]"#).unwrap();
    let e = refused("dev").await;
    assert!(e.contains("session claude s-dev is running in"), "{e}");
    assert!(matches!(
        all.get("repo", "dev").unwrap().status().state,
        State::Ended(End {
            why: Why::NotStarted,
            ..
        })
    ));

    fs::write(s.stand_in("agents.fail"), "").unwrap();
    let e = refused("dev").await;
    assert!(
        e.contains("Cannot tell whether thread dev's sessions are running"),
        "{e}"
    );

    create("empty").apply(&s.store()).unwrap();
    let e = refused("empty").await;
    assert!(
        e.contains("Thread empty has no session to go on with"),
        "{e}"
    );
    let e = refused("none").await;
    assert!(e.contains("none"), "{e}");
    assert_eq!(s.lines("starts"), Vec::<String>::new());

    // Once it runs no more, it goes on.
    fs::remove_file(s.stand_in("agents.fail")).unwrap();
    fs::write(s.stand_in("agents.json"), "[]").unwrap();
    all.open("repo", "dev").await.unwrap();
}

/// The variables are set for `ai`, as they would be in the server's own environment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_other_payer_reaches_the_session_and_one_it_finds_itself_ends_it() {
    let s = Sandbox::new();
    let others = [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
    ];
    let root = s.root.clone();
    let all = Conversations::new(s.homes(), move || {
        let mut ai = ai(&root);
        ai.env("ANTHROPIC_MODEL", "m");
        ai.envs(others.map(|name| (name, "x")));
        ai
    });
    let it = all.open("repo", "dev").await.unwrap();
    let names = s.lines("env");
    assert!(names.contains(&"ANTHROPIC_MODEL".into()), "{names:?}");
    for name in others {
        assert!(!names.contains(&name.into()), "{name} arrived");
    }
    let mut listener = it.listen();
    it.close();
    rest(&mut listener).await;

    // As when a settings file brings it.
    let account = r#"{"apiProvider":"firstParty","apiKeySource":"apiKeyHelper"}"#;
    fs::write(s.stand_in("account.json"), account).unwrap();
    fs::remove_file(s.stand_in("in")).unwrap();
    let e = all.open("repo", "dev").await.err().unwrap().to_string();
    assert!(e.contains("an API key from apiKeyHelper"), "{e}");
    // As when a later version says it in another way.
    fs::write(s.stand_in("account.json"), "null").unwrap();
    let e = all.open("repo", "dev").await.err().unwrap().to_string();
    assert!(e.contains("cannot tell who would pay"), "{e}");
    let sent = s.lines("in");
    assert_eq!(sent.len(), 2, "only the question was sent: {sent:?}");
    assert!(sent.iter().all(|line| line.contains("initialize")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn of_two_servers_that_open_a_thread_at_once_one_is_refused() {
    let s = Sandbox::new();
    let (one, other) = (s.conversations(), s.conversations());
    let (a, b) = tokio::join!(one.open("repo", "dev"), other.open("repo", "dev"));
    let e = match (a, b) {
        (Ok(_), Err(e)) | (Err(e), Ok(_)) => e.to_string(),
        (Ok(_), Ok(_)) => panic!("two processes on one session"),
        (Err(a), Err(b)) => panic!("{a}, {b}"),
    };
    assert!(e.contains("ai app has session claude s-dev open"), "{e}");
    assert_eq!(s.lines("starts").len(), 1);
}

/// `claude agents --json` tells nothing here: what refuses is ai's own.
#[test]
fn a_server_that_starts_again_waits_for_the_process_of_the_one_before() {
    let s = Sandbox::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let before = s.impatient();
    runtime.block_on(async {
        let it = before.open("repo", "dev").await.unwrap();
        let mut listener = it.listen();
        send(&it, "endless");
        until(&mut listener, is_text).await;
    });
    drop(runtime);

    let pid = s.lines("pid")[0].clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let all = s.conversations();
        let e = all.open("repo", "dev").await.err().unwrap().to_string();
        assert!(e.contains(&format!("through process {pid}.")), "{e}");
        let terminal = ai(&s.root)
            .current_dir(s.root.join("repo"))
            .args(["thread", "resume", "dev"])
            .output()
            .unwrap();
        let said = common::stderr(&terminal);
        assert!(!terminal.status.success());
        assert!(said.contains("idle for 15 minutes"), "{said}");
        assert!(
            said.contains(&format!("To end it now: kill {pid}\n")),
            "{said}"
        );
        assert!(
            said.contains("beside it: ai thread resume dev --new"),
            "{said}"
        );
        assert_eq!(s.lines("starts").len(), 1);

        // Nobody is left who could end it but the guard.
        let began = Instant::now();
        while Path::new("/proc").join(&pid).exists() {
            assert!(began.elapsed() < LONG, "it was never ended");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        all.open("repo", "dev").await.unwrap();
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_that_stays_after_it_was_told_to_end_is_ended() {
    let s = Sandbox::new();
    let all = s.impatient();
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "stay");
    until(&mut listener, is_stored).await;
    it.close();
    let events = rest(&mut listener).await;
    let end = the_end(&events);
    assert!(matches!(end.why, Why::Stayed(_)), "{end:?}");
    assert!(!end.is_cut);

    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "endless");
    until(&mut listener, is_text).await;
    it.close();
    let events = rest(&mut listener).await;
    let end = the_end(&events);
    assert!(matches!(end.why, Why::TurnTooLong(_)), "{end:?}");
    assert!(end.is_cut);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_that_is_not_text_is_told_and_the_turn_goes_on() {
    let s = Sandbox::new();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "bytes");
    let events = until(&mut listener, is_stored).await;
    let told = |e: &Event| matches!(e, Event::Trouble(t) if t.contains("cannot read"));
    assert!(events.iter().any(told), "{events:#?}");
    assert_eq!(events.last(), Some(&Event::Stored { turn: 1 }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_is_not_idle_while_work_runs_in_the_background() {
    let s = Sandbox::new();
    let all = s.within(Limits {
        idle: Duration::from_millis(600),
        ..Limits::default()
    });
    let it = all.open("repo", "dev").await.unwrap();
    let mut listener = it.listen();
    send(&it, "task");
    until(&mut listener, is_stored).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let status = it.status();
    assert_eq!((status.state, status.is_closing), (State::Idle, false));
    assert_eq!(status.background, ["Build."], "and not what is ambient");

    fs::write(s.stand_in("go"), "").unwrap();
    let ended = Instant::now();
    let events = rest(&mut listener).await;
    assert!(events.contains(&Event::Background { running: vec![] }));
    assert_eq!(the_end(&events).why, Why::Idle);
    assert!(
        ended.elapsed() >= Duration::from_millis(600),
        "counted anew"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_lock_file_is_told_once_and_keeps_nothing_from_going_on() {
    let s = Sandbox::new();
    let project = Project::find(&s.homes(), &s.root.join("repo"))
        .unwrap()
        .unwrap();
    let file =
        ai_tools::thread::local(&s.homes(), &project.id).join("sessions/claude/s-dev.process");
    let terminal = || {
        let ran = ai(&s.root)
            .current_dir(s.root.join("repo"))
            .args(["thread", "resume", "dev"])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(ran.status.success(), "{}", common::text(&ran));
        common::stderr(&ran)
    };
    let damaged = "s-dev.process is damaged";

    fs::write(&file, "{\"id\":12").unwrap();
    assert!(terminal().contains(damaged));
    assert!(!terminal().contains(damaged), "told once");

    fs::write(&file, b"\xff\xfe").unwrap();
    let all = s.conversations();
    let it = all.open("repo", "dev").await.unwrap();
    let told = |e: &Event| matches!(e, Event::Trouble(t) if t.contains(damaged));
    until(&mut it.listen(), told).await;
    // It holds the session all the same.
    let e = s.conversations().open("repo", "dev").await.err().unwrap();
    assert!(e.to_string().contains("ai app has session"), "{e}");
}
