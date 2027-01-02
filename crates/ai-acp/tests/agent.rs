//! The client against a scripted agent: a shell program that speaks the protocol over its input and
//! output. Each test says what the agent does once it has been sent the first prompt.

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use ai_acp::{
    Agent, Error, Event, Events, Session,
    schema::{ContentBlock, Implementation, PermissionOptionKind, SessionUpdate, StopReason},
};
use tempfile::TempDir;
use tokio::time::timeout;

/// How long a test waits for what should come.
const LIMIT: Duration = Duration::from_secs(60);

/// What the agents share: `take` reads a message into `line`, and its id into `id`; `answer` answers that
/// one; `tell` sends an update of the session, and `say` a piece of the reply.
const WORDS: &str = r#"
take() {
    IFS= read -r line || exit 0
    id=$(printf '%s' "$line" | sed 's/.*"id":"\([^"]*\)".*/\1/')
}
answer() { printf '{"jsonrpc":"2.0","id":"%s","result":%s}\n' "$id" "$1"; }
refuse() { printf '{"jsonrpc":"2.0","id":"%s","error":%s}\n' "$id" "$1"; }
tell() {
    printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":%s}}\n' "$1"
}
say() { tell '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"'"$1"'"}}'; }
ask() {
    echo '{"jsonrpc":"2.0","id":"q1","method":"session/request_permission","params":{"sessionId":"s1",
        "toolCall":{"toolCallId":"t1","title":"Write hello.txt"},"options":[
        {"optionId":"yes","name":"Yes","kind":"allow_once"},
        {"optionId":"no","name":"No","kind":"reject_once"}]}}' | tr -d '\n'
    echo
}
"#;

/// The start that most agents share, up to the first prompt.
const START: &str = r#"
take
answer '{"protocolVersion":1,"agentInfo":{"name":"fake","version":"7"},
    "authMethods":[{"id":"web","name":"On the web"}]}' | tr -d '\n'
echo
take
answer '{"sessionId":"s1"}'
take
prompt=$id
"#;

/// A folder with an agent in it.
struct Fake {
    dir: TempDir,
}

impl Fake {
    /// An agent that does `script` after [`START`].
    fn new(script: &str) -> Fake {
        Fake::whole(&format!("{START}{script}"))
    }

    fn whole(script: &str) -> Fake {
        let fake = Fake {
            dir: TempDir::new().unwrap(),
        };
        fs::write(fake.dir.path().join("agent"), format!("{WORDS}{script}")).unwrap();
        fake
    }

    fn command(&self) -> Command {
        agent_in(self.dir.path())
    }

    async fn start(&self) -> Result<Agent, Error> {
        start(self.command(), self.dir.path(), None).await
    }

    /// Starts it, opens a session and sends it a prompt.
    async fn prompted(&self) -> (Agent, Session, Events) {
        let agent = self.start().await.unwrap();
        let (session, events) = agent.new_session(self.dir.path(), None).await.unwrap();
        session.prompt("hi").unwrap();
        (agent, session, events)
    }
}

/// Runs the agent in `dir`. The shell reads the script, which is not run as a program itself: the system
/// refuses to run a file that is open for writing, and a process that another test is just starting may
/// still hold it open so.
fn agent_in(dir: &Path) -> Command {
    let mut command = Command::new("/bin/sh");
    command.arg(dir.join("agent"));
    command
}

async fn start(mut command: Command, dir: &Path, record: Option<File>) -> Result<Agent, Error> {
    command.current_dir(dir);
    let started = Agent::start(command, Implementation::new("test", "1"), record);
    timeout(LIMIT, started).await.expect("it starts in time")
}

async fn next(events: &mut Events) -> Option<Event> {
    timeout(LIMIT, events.next()).await.expect("it comes")
}

/// The text of the piece of the reply that comes next.
async fn text(events: &mut Events) -> String {
    match next(events).await {
        Some(Event::Update(told)) => match told.update {
            SessionUpdate::AgentMessageChunk(chunk) => match chunk.content {
                ContentBlock::Text(text) => text.text,
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// How the turn ended, which comes next.
async fn end(events: &mut Events) -> Result<StopReason, Error> {
    match next(events).await {
        Some(Event::TurnEnded(answer)) => answer.map(|answer| answer.stop_reason),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_comes_in_pieces_and_every_line_is_recorded() {
    let fake = Fake::new(
        r#"
say 'Hel'
tell '{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"hm"}}'
tell '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Read a file"}'
tell '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}'
tell '{"sessionUpdate":"of_tomorrow","x":1}'
echo '{"jsonrpc":"2.0","method":"_fake/note","params":{"sessionId":"s1"}}'
say 'lo'
answer '{"stopReason":"end_turn"}'
say 'late'
take
answer '{"stopReason":"max_tokens"}'
take
"#,
    );
    let record = fake.dir.path().join("record");
    let agent = start(
        fake.command(),
        fake.dir.path(),
        Some(File::create(&record).unwrap()),
    )
    .await
    .unwrap();
    assert_eq!(agent.declared().agent_info.as_ref().unwrap().name, "fake");
    let (session, mut events) = agent.new_session(fake.dir.path(), None).await.unwrap();
    assert_eq!(session.id().to_string(), "s1");
    session.prompt("Say hello").unwrap();

    assert_eq!(text(&mut events).await, "Hel");
    let mut kinds = Vec::new();
    for _ in 0..3 {
        let Some(Event::Update(told)) = next(&mut events).await else {
            panic!("not an update")
        };
        kinds.push(told.update);
    }
    assert!(
        matches!(
            kinds[..],
            [
                SessionUpdate::AgentThoughtChunk(_),
                SessionUpdate::ToolCall(_),
                SessionUpdate::ToolCallUpdate(_)
            ]
        ),
        "{kinds:?}"
    );
    for (method, field) in [("session/update", "update"), ("_fake/note", "sessionId")] {
        let Some(Event::Other(message)) = next(&mut events).await else {
            panic!("not passed on")
        };
        assert_eq!(message.method, method);
        assert!(message.params.get(field).is_some(), "{message:?}");
    }
    assert_eq!(text(&mut events).await, "lo");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::EndTurn);
    // Between two turns.
    assert_eq!(text(&mut events).await, "late");
    session.prompt("More").unwrap();
    assert_eq!(end(&mut events).await.unwrap(), StopReason::MaxTokens);

    assert!(agent.stop().await.unwrap().success());
    assert!(next(&mut events).await.is_none());
    assert!(matches!(session.prompt("Again"), Err(Error::Stopped)));

    let record = fs::read_to_string(record).unwrap();
    let (mut to, mut from) = (0, 0);
    for line in record.lines() {
        match line.split_at(2) {
            ("> ", _) => to += 1,
            ("< ", _) => from += 1,
            _ => panic!("{line}"),
        }
        let message: serde_json::Value = serde_json::from_str(&line[2..]).unwrap();
        assert_eq!(message["jsonrpc"], "2.0");
    }
    // Four requests and their answers; and eight notifications.
    assert_eq!((to, from), (4, 4 + 8), "{record}");
    assert!(record.contains("Say hello"), "{record}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_for_permission_is_refused() {
    let fake = Fake::new(
        r#"
ask
IFS= read -r got
case $got in
    *'"id":"q1"'*'"optionId":"no"'* | *'"optionId":"no"'*'"id":"q1"'*) say refused ;;
    *) say odd ;;
esac
id=$prompt
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let (agent, session, mut events) = fake.prompted().await;
    let Some(Event::Permission(question)) = next(&mut events).await else {
        panic!("no question")
    };
    assert_eq!(
        question.request.tool_call.fields.title.as_deref(),
        Some("Write hello.txt")
    );
    assert!(matches!(session.prompt("Too soon"), Err(Error::TurnRuns)));
    let no = question
        .request
        .options
        .iter()
        .find(|option| option.kind == PermissionOptionKind::RejectOnce)
        .unwrap()
        .option_id
        .clone();
    question.choose(no).unwrap();
    assert_eq!(text(&mut events).await, "refused");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::EndTurn);
    agent.stop().await.unwrap();
}

/// A question that nobody answers is answered when it is dropped.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_question_is_answered() {
    let fake = Fake::new(
        r#"
ask
IFS= read -r got
case $got in *'"outcome":"cancelled"'*) say cancelled ;; *) say odd ;; esac
id=$prompt
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let (agent, _, mut events) = fake.prompted().await;
    let question = next(&mut events).await;
    assert!(matches!(question, Some(Event::Permission(_))));
    drop(question);
    assert_eq!(text(&mut events).await, "cancelled");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::EndTurn);
    agent.stop().await.unwrap();
}

/// The questions of a cancelled turn are answered with "cancelled": the one that is open, and one that
/// the agent asked before it heard.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_is_cancelled_with_its_questions() {
    let fake = Fake::new(
        r#"
ask
IFS= read -r told
case $told in *'"method":"session/cancel"'*) say heard ;; *) say odd ;; esac
IFS= read -r got
case $got in *'"outcome":"cancelled"'*) say open ;; *) say odd ;; esac
ask
IFS= read -r got
case $got in *'"outcome":"cancelled"'*) say late ;; *) say odd ;; esac
id=$prompt
answer '{"stopReason":"cancelled"}'
take
case $line in *'"method":"session/prompt"'*) say next ;; *) say odd ;; esac
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let (agent, session, mut events) = fake.prompted().await;
    let Some(Event::Permission(question)) = next(&mut events).await else {
        panic!("no question")
    };
    session.cancel().unwrap();
    for word in ["heard", "open", "late"] {
        assert_eq!(text(&mut events).await, word);
    }
    assert_eq!(end(&mut events).await.unwrap(), StopReason::Cancelled);
    assert!(matches!(question.cancel(), Err(Error::Answered)));
    // With no turn there is nothing to cancel: what the agent hears next is the next prompt.
    session.cancel().unwrap();
    session.prompt("More").unwrap();
    assert_eq!(text(&mut events).await, "next");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::EndTurn);
    assert!(agent.stop().await.unwrap().success());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_exits_within_a_turn_ends_it() {
    let fake = Fake::new("say 'I am'\necho 'out of memory' >&2\nexit 3\n");
    let (agent, session, mut events) = fake.prompted().await;
    assert_eq!(text(&mut events).await, "I am");
    let is_it = |e: &Error| {
        matches!(e, Error::Exited { status, said }
            if status.code() == Some(3) && said == "out of memory")
    };
    let e = end(&mut events).await.unwrap_err();
    assert!(is_it(&e), "{e:?}");
    assert!(e.to_string().contains("exit status: 3"), "{e}");
    assert!(next(&mut events).await.is_none());
    let e = session.prompt("Are you there?").unwrap_err();
    assert!(is_it(&e), "{e:?}");
    let e = agent
        .new_session(fake.dir.path(), None)
        .await
        .err()
        .unwrap();
    assert!(is_it(&e), "{e:?}");
    let e = agent.stop().await.unwrap_err();
    assert!(is_it(&e), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_fails_says_why() {
    let dir = TempDir::new().unwrap();
    let e = start(Command::new("ai-no-such-agent"), dir.path(), None).await;
    assert!(
        matches!(e.as_ref().err(), Some(Error::Missing(name)) if name == "ai-no-such-agent"),
        "{:?}",
        e.err()
    );

    let fake = Fake::whole("");
    let nowhere = dir.path().join("nowhere");
    let e = start(fake.command(), &nowhere, None).await.err().unwrap();
    assert!(
        matches!(&e, Error::Directory(dir) if *dir == nowhere),
        "{e:?}"
    );

    let fake = Fake::whole("echo 'no such option' >&2\nexit 2\n");
    let e = fake.start().await.err().unwrap();
    assert!(
        matches!(&e, Error::Exited { status, said }
            if status.code() == Some(2) && said == "no such option"),
        "{e:?}"
    );

    let fake = Fake::whole("take\nanswer '{\"protocolVersion\":2}'\ntake\n");
    let e = fake.start().await.err().unwrap();
    assert!(
        matches!(&e, Error::Refused { method: "initialize", cause } if cause.to_string().contains("version 1")),
        "{e:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_that_is_needed_is_told_as_that() {
    let fake = Fake::whole(
        r#"
take
answer '{"protocolVersion":1,"authMethods":[{"id":"web","name":"On the web"}]}'
take
refuse '{"code":-32000,"message":"Not signed in"}'
take
refuse '{"code":-32603,"message":"Broken"}'
take
"#,
    );
    let agent = fake.start().await.unwrap();
    let e = agent
        .new_session(fake.dir.path(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(
        e.to_string(),
        "The agent asks for a sign-in: Not signed in. It offers: On the web."
    );
    let e = agent
        .new_session(fake.dir.path(), None)
        .await
        .err()
        .unwrap();
    assert!(
        matches!(&e, Error::Refused { method: "session/new", cause } if cause.message == "Broken"),
        "{e:?}"
    );
    agent.stop().await.unwrap();
}

/// A record that cannot be written ends the agent, and says so.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_record_that_cannot_be_written_is_told() {
    let fake = Fake::new("");
    let full = File::options().write(true).open("/dev/full").unwrap();
    let e = start(fake.command(), fake.dir.path(), Some(full)).await;
    let e = e.err().unwrap();
    assert!(matches!(e, Error::Record(_)), "{e:?}");
}

/// What an agent says once it has been told to end is heard: here an update, and the turn's answer.
#[tokio::test(flavor = "multi_thread")]
async fn what_an_agent_says_as_it_ends_is_heard() {
    let fake = Fake::new(
        r#"
say 'busy'
IFS= read -r line
say 'bye'
id=$prompt
answer '{"stopReason":"cancelled"}'
echo 'done' > cleaned
"#,
    );
    let record = fake.dir.path().join("record");
    let file = File::create(&record).unwrap();
    let agent = start(fake.command(), fake.dir.path(), Some(file)).await;
    let agent = agent.unwrap();
    let (session, mut events) = agent.new_session(fake.dir.path(), None).await.unwrap();
    session.prompt("hi").unwrap();
    assert_eq!(text(&mut events).await, "busy");
    assert!(agent.stop().await.unwrap().success());
    assert_eq!(text(&mut events).await, "bye");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::Cancelled);
    assert!(next(&mut events).await.is_none());
    assert!(fs::read_to_string(record).unwrap().contains("bye"));
    assert!(fake.dir.path().join("cleaned").exists());
}

/// The agent takes no more when it is answered, and ends right after its own answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_ended_is_told_as_ended_when_the_agent_exits_after_it() {
    let fake = Fake::new(
        r#"
exec < /dev/null
ask
sleep 0.5
say 'last'
id=$prompt
answer '{"stopReason":"end_turn"}'
"#,
    );
    let (agent, _, mut events) = fake.prompted().await;
    let Some(Event::Permission(question)) = next(&mut events).await else {
        panic!("no question")
    };
    question.cancel().unwrap();
    assert_eq!(text(&mut events).await, "last");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::EndTurn);
    let e = agent.stop().await.unwrap_err();
    assert!(
        matches!(&e, Error::Exited { status, .. } if status.success()),
        "{e:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_the_agent_withdraws_is_told_as_withdrawn() {
    let fake = Fake::new(
        r#"
ask
echo '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"q1"}}'
IFS= read -r got
case $got in *'"outcome":"cancelled"'*) say answered ;; *) say odd ;; esac
id=$prompt
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let (agent, _, mut events) = fake.prompted().await;
    let Some(Event::Permission(question)) = next(&mut events).await else {
        panic!("no question")
    };
    match next(&mut events).await {
        Some(Event::Withdrawn(id)) => assert_eq!(id, *question.id()),
        other => panic!("{other:?}"),
    }
    let yes = question.request.options[0].option_id.clone();
    assert!(matches!(question.choose(yes), Err(Error::Withdrawn)));
    assert_eq!(text(&mut events).await, "answered");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::EndTurn);
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_comes_before_the_answer_to_a_new_session_is_told() {
    let fake = Fake::whole(
        r#"
take
answer '{"protocolVersion":1}'
take
say 'early'
answer '{"sessionId":"s1"}'
say 'late'
take
"#,
    );
    let agent = fake.start().await.unwrap();
    let (_, mut events) = agent.new_session(fake.dir.path(), None).await.unwrap();
    assert_eq!(text(&mut events).await, "early");
    assert_eq!(text(&mut events).await, "late");
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_continued_by_its_id() {
    let fake = Fake::whole(
        r#"
take
answer '{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}'
take
case $line in *'"method":"session/resume"'*'"sessionId":"s1"'*) ;; *) exit 9 ;; esac
answer '{}'
take
say 'again'
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let agent = fake.start().await.unwrap();
    let opened = agent.resume_session("s1", fake.dir.path()).await;
    let (session, mut events) = opened.unwrap();
    assert_eq!(session.id().to_string(), "s1");
    session.prompt("hi").unwrap();
    assert_eq!(text(&mut events).await, "again");
    assert_eq!(end(&mut events).await.unwrap(), StopReason::EndTurn);
    agent.stop().await.unwrap();

    let fake = Fake::whole("take\nanswer '{\"protocolVersion\":1}'\ntake\n");
    let agent = fake.start().await.unwrap();
    let e = agent.resume_session("s1", fake.dir.path()).await.err();
    assert!(matches!(e, Some(Error::NoResume)), "{e:?}");
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_session_is_told_something_where_the_agent_takes_it() {
    let fake = Fake::whole(
        r#"
take
answer '{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}}}}'
take
case $line in
    *'"systemPrompt":{"mode":"append","content":[{"type":"text","text":"It rains."}]}'*) ;;
    *) exit 9 ;;
esac
answer '{"sessionId":"s1"}'
take
"#,
    );
    let agent = fake.start().await.unwrap();
    let told = Some("It rains.".to_owned());
    agent
        .new_session(fake.dir.path(), told.clone())
        .await
        .unwrap();
    agent.stop().await.unwrap();

    let fake = Fake::whole("take\nanswer '{\"protocolVersion\":1}'\ntake\n");
    let agent = fake.start().await.unwrap();
    let e = agent.new_session(fake.dir.path(), told).await.err();
    assert!(matches!(e, Some(Error::NoSystemPrompt)), "{e:?}");
    agent.stop().await.unwrap();
}

/// While one thread sends a prompt, another cancels all the time. The prompt is long, so that it takes a
/// while to send.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_does_not_overtake_its_prompt() {
    let fake = Fake::new("take\nid=$prompt\nanswer '{\"stopReason\":\"cancelled\"}'\ntake\n");
    let record = fake.dir.path().join("record");
    let file = File::create(&record).unwrap();
    let agent = start(fake.command(), fake.dir.path(), Some(file)).await;
    let agent = agent.unwrap();
    let (session, mut events) = agent.new_session(fake.dir.path(), None).await.unwrap();
    let (cancels, is_sent) = (AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !is_sent.load(Ordering::Relaxed) {
                session.cancel().unwrap();
                cancels.store(true, Ordering::Relaxed);
            }
        });
        while !cancels.load(Ordering::Relaxed) {
            std::hint::spin_loop();
        }
        session.prompt("x".repeat(200_000)).unwrap();
        is_sent.store(true, Ordering::Relaxed);
    });
    session.cancel().unwrap();
    assert_eq!(end(&mut events).await.unwrap(), StopReason::Cancelled);
    let record = fs::read_to_string(record).unwrap();
    let at = |method: &str| record.find(&format!(r#""method":"{method}""#)).unwrap();
    assert!(at("session/prompt") < at("session/cancel"));
    agent.stop().await.unwrap();
}

/// That no process is left. They look for it in `/proc`.
#[cfg(target_os = "linux")]
mod ends {
    use std::{os::unix::process::ExitStatusExt, process::Stdio, time::Instant};

    use super::*;

    /// Has the agent write its process id and that of a program it starts. Once its input has closed it
    /// cleans up for a moment, and then goes on for longer than any test.
    const STAYS: &str = r#"
sleep 600 &
echo "$$ $! ." > ids
while IFS= read -r line; do :; done
sleep 0.3
echo 'done' > cleaned
wait
"#;

    /// The process ids that the agent wrote, once they are there.
    fn ids(fake: &Fake) -> Vec<i32> {
        let until = Instant::now() + LIMIT;
        loop {
            let text = fs::read_to_string(fake.dir.path().join("ids")).unwrap_or_default();
            if text.ends_with(".\n") {
                let ids = text.split_whitespace().filter(|id| *id != ".");
                return ids.map(|id| id.parse().unwrap()).collect();
            }
            assert!(Instant::now() < until, "the agent did not write its ids");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until the agent and what it started have ended, which had the time to clean up.
    fn wait_gone(fake: &Fake, ids: Vec<i32>) {
        let until = Instant::now() + LIMIT;
        let is_there = |id: i32| {
            let stat = fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
            let state = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start());
            state.is_some_and(|rest| !rest.starts_with('Z'))
        };
        for id in ids {
            while is_there(id) {
                assert!(Instant::now() < until, "process {id} is still there");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(fake.dir.path().join("cleaned").exists(), "it was cut short");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agent_deaf_to_the_end_of_its_input_is_ended() {
        let fake = Fake::new(STAYS);
        let (agent, _, mut events) = fake.prompted().await;
        let ids = ids(&fake);
        let status = agent.stop().await.unwrap();
        assert_eq!(status.signal(), Some(15), "{status}");
        assert!(matches!(end(&mut events).await, Err(Error::Stopped)));
        wait_gone(&fake, ids);
    }

    #[test]
    fn an_agent_ends_after_the_runtime_it_was_dropped_in() {
        let fake = Fake::new(STAYS);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let held = runtime.block_on(fake.prompted());
        let ids = ids(&fake);
        drop(held);
        drop(runtime);
        wait_gone(&fake, ids);
    }

    /// What [`an_agent_ends_when_its_caller_is_killed`] runs as a program of its own.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "a part of another test"]
    async fn caller() {
        let Some(dir) = std::env::var_os("AI_ACP_TEST_CALLER").map(PathBuf::from) else {
            return;
        };
        let agent = start(agent_in(&dir), &dir, None).await.unwrap();
        let (session, _events) = agent.new_session(&dir, None).await.unwrap();
        session.prompt("hi").unwrap();
        tokio::time::sleep(LIMIT * 2).await;
    }

    #[test]
    fn an_agent_ends_when_its_caller_is_killed() {
        let fake = Fake::new(STAYS);
        let mut caller = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ends::caller", "--ignored"])
            .env("AI_ACP_TEST_CALLER", fake.dir.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let ids = ids(&fake);
        caller.kill().unwrap();
        caller.wait().unwrap();
        wait_gone(&fake, ids);
    }
}
