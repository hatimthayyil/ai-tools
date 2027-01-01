//! A client that converses, through the server, with a harness that is a shell program.

use std::{
    fs,
    path::Path,
    process::Command,
    thread::{self, sleep},
    time::{Duration, Instant},
};

use ai_server::{
    Snapshots,
    api::{
        ConversationId, MessageId,
        conversation::{
            Answer, Conversation, Event, Message, Outcome, Question, Start, State, What,
        },
    },
    client::{Client, Error, Events},
    conversations::Harnesses,
    server::{self, Server},
    summaries::Setup,
};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(30);

/// What the harnesses share. `take` reads a message and its id, `answer` answers that one, and
/// `say` tells a piece of the reply.
const WORDS: &str = r#"
take() {
    IFS= read -r line || exit 0
    id=$(printf '%s' "$line" | sed 's/.*"id":"\([^"]*\)".*/\1/')
}
answer() { printf '{"jsonrpc":"2.0","id":"%s","result":%s}\n' "$id" "$1"; }
say() {
    printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":%s}}\n' \
        '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"'"$1"'"}}'
}
"#;

/// The harness's start, up to the first message.
const OPENS: &str = r#"
take
answer '{"protocolVersion":1}'
take
answer '{"sessionId":"s1"}'
take
"#;

/// A server whose harness `fake` does `script` from its first message on.
fn start(folder: &Path, script: &str) -> Server {
    start_whole(folder, &format!("{OPENS}{script}"))
}

/// A server whose harness `fake` does `script`.
fn start_whole(folder: &Path, script: &str) -> Server {
    let program = folder.join("harness");
    fs::write(&program, format!("{WORDS}{script}")).unwrap();
    let snapshots = Snapshots {
        folder: folder.join("export"),
        every: Duration::from_secs(24 * 60 * 60),
    };
    let harnesses = Harnesses::new(move |name| {
        assert_eq!(name, "fake");
        let mut command = Command::new("sh");
        command.arg(&program);
        Ok(command)
    });
    server::start_with(
        &folder.join("data"),
        "1.0.0",
        snapshots,
        Setup::none(),
        server::Harnesses {
            conversations: harnesses,
            ..server::Harnesses::none()
        },
    )
    .unwrap()
}

fn asked(folder: &Path, session: Option<&str>) -> Start {
    Start {
        id: ConversationId::new(),
        harness: "fake".into(),
        directory: folder.to_path_buf(),
        session: session.map(Into::into),
    }
}

fn begin(client: &Client, folder: &Path) -> (Start, Conversation) {
    let start = asked(folder, None);
    let conversation = client.start_conversation(&start, LIMIT).unwrap();
    (start, conversation)
}

fn message(text: &str) -> Message {
    Message {
        id: MessageId::new(),
        text: text.into(),
    }
}

fn state(client: &Client) -> State {
    client.conversations(LIMIT).unwrap()[0].state
}

fn next(events: &mut Events) -> Event {
    events.next().unwrap().expect("the conversation goes on")
}

/// Tries `done` until it holds.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        sleep(Duration::from_millis(5));
    }
}

fn assert_sent(event: &Event, message: &Message) {
    assert!(
        matches!(&event.what, What::Message(sent) if sent.id == message.id && sent.text == message.text),
        "{event:?}"
    );
}

fn assert_says(event: &Event, text: &str) {
    assert!(
        matches!(&event.what, What::Reply(piece) if piece.text == text),
        "{event:?}"
    );
}

fn assert_refused(done: Result<impl std::fmt::Debug, Error>, why: &str) {
    let e = done.unwrap_err();
    assert!(
        matches!(&e, Error::Refused { status, message } if *status == 409 && message.contains(why)),
        "{e}"
    );
}

#[test]
fn a_conversation_is_started_sent_a_message_and_ended() {
    let folder = TempDir::new().unwrap();
    let _server = start(
        folder.path(),
        r#"
say 'Hel'
while [ ! -e go ]; do sleep 0.01; done
say 'lo'
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let client = Client::new(&folder.path().join("data")).unwrap();
    let (asked, conversation) = begin(&client, folder.path());
    let id = conversation.id;
    assert_eq!(conversation.session, "s1");
    assert_eq!(conversation.state, State::Idle);
    // The same request again is known, and starts no other.
    assert_eq!(
        client.start_conversation(&asked, LIMIT).unwrap(),
        conversation
    );
    assert_eq!(client.conversations(LIMIT).unwrap(), [conversation]);

    let hello = message("Say hello");
    for _ in 0..2 {
        assert_eq!(client.send_message(id, &hello, LIMIT).unwrap().after, 0);
    }
    assert_eq!(state(&client), State::InTurn);
    assert_refused(client.send_message(id, &message("More"), LIMIT), "A turn");
    let other = Message {
        text: "Say bye".into(),
        ..hello.clone()
    };
    assert_refused(client.send_message(id, &other, LIMIT), "another text");

    let mut events = client.events(id, 0, LIMIT).unwrap();
    let first = next(&mut events);
    assert_eq!(first.number, 1);
    assert_sent(&first, &hello);
    assert_says(&next(&mut events), "Hel");
    fs::write(folder.path().join("go"), "").unwrap();
    assert_says(&next(&mut events), "lo");
    let ended = next(&mut events);
    assert_eq!(ended.number, 4);
    assert!(
        matches!(&ended.what, What::TurnEnded { message, outcome: Outcome::Reason(reason) }
            if *message == hello.id && reason == "end_turn"),
        "{ended:?}"
    );
    assert_eq!(state(&client), State::Idle);

    let end = client.end_conversation(id, LIMIT).unwrap();
    assert!(end.is_asked, "{end:?}");
    assert_eq!(end.how, "exit status: 0");
    assert!(matches!(next(&mut events).what, What::Ended(_)));
    assert!(events.next().unwrap().is_none());
    assert!(client.conversations(LIMIT).unwrap().is_empty());
    assert_refused(client.send_message(id, &message("More"), LIMIT), "ended");
}

#[test]
fn a_question_is_answered() {
    let folder = TempDir::new().unwrap();
    let _server = start(
        folder.path(),
        r#"
turn=$id
echo '{"jsonrpc":"2.0","id":"q1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","title":"Write hello.txt"},"options":[{"optionId":"yes","name":"Yes","kind":"allow_once"},{"optionId":"no","name":"No","kind":"reject_once"}]}}'
take
case $line in *'"optionId":"no"'*) say 'refused' ;; *) say 'odd' ;; esac
id=$turn
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let client = Client::new(&folder.path().join("data")).unwrap();
    let id = begin(&client, folder.path()).1.id;
    client.send_message(id, &message("Write"), LIMIT).unwrap();
    let mut events = client.events(id, 1, LIMIT).unwrap();
    let asked = next(&mut events);
    let What::Question(Question {
        id: q,
        call,
        options,
    }) = asked.what
    else {
        panic!("{asked:?}")
    };
    assert_eq!(call["title"], "Write hello.txt");
    assert_eq!(
        (options[1].id.as_str(), options[1].means.as_str()),
        ("no", "reject_once")
    );
    assert_eq!(state(&client), State::Waiting);
    assert_refused(client.send_message(id, &message("x"), LIMIT), "a question");

    let answer = |option: &str| Answer {
        question: q.clone(),
        option: option.into(),
    };
    let wrong = client.answer_question(id, &answer("maybe"), LIMIT);
    assert!(matches!(wrong, Err(Error::Refused { status, .. }) if status == 400));
    for _ in 0..2 {
        client.answer_question(id, &answer("no"), LIMIT).unwrap();
    }
    assert_refused(client.answer_question(id, &answer("yes"), LIMIT), "is open");
    assert!(matches!(next(&mut events).what, What::Answered(a) if a.option == "no"));
    assert_says(&next(&mut events), "refused");
    assert!(matches!(next(&mut events).what, What::TurnEnded { .. }));
}

/// The client that reads them again is also there when the server stops, which ends the conversation first.
#[test]
fn events_are_read_again_from_a_number() {
    let folder = TempDir::new().unwrap();
    let server = start(
        folder.path(),
        r#"
turn=$id
say 'one'
say 'two'
say 'three'
take
case $line in *'"session/cancel"'*) echo > stopped ;; esac
id=$turn
answer '{"stopReason":"cancelled"}'
take
"#,
    );
    let data = folder.path().join("data");
    let client = Client::new(&data).unwrap();
    let id = begin(&client, folder.path()).1.id;
    client.send_message(id, &message("Count"), LIMIT).unwrap();
    let mut first = client.events(id, 1, LIMIT).unwrap();
    for text in ["one", "two", "three"] {
        assert_says(&next(&mut first), text);
    }
    drop(first);

    let mut again = client.events(id, 2, LIMIT).unwrap();
    let two = next(&mut again);
    assert_eq!(two.number, 3);
    assert_says(&two, "two");
    assert_says(&next(&mut again), "three");
    server.stop().unwrap();
    assert!(
        matches!(next(&mut again).what, What::TurnEnded { outcome: Outcome::Reason(reason), .. }
            if reason == "cancelled")
    );
    assert!(matches!(next(&mut again).what, What::Ended(end) if end.is_asked));
    assert!(again.next().unwrap().is_none());
    assert!(folder.path().join("stopped").exists());
}

/// Its harness asks outside a turn, and takes a while to end. What is asked of it meanwhile never reaches it.
#[test]
fn a_conversation_that_is_ending_takes_nothing_more() {
    let folder = TempDir::new().unwrap();
    let _server = start(
        folder.path(),
        r#"
turn=$id
answer '{"stopReason":"end_turn"}'
for q in q1 q2; do
    echo '{"jsonrpc":"2.0","id":"'$q'","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1"},"options":[{"optionId":"yes","name":"Yes","kind":"allow_once"}]}}'
    IFS= read -r line
done
while IFS= read -r line; do echo "$line" >> heard; done
while [ ! -e go ]; do sleep 0.01; done
"#,
    );
    let data = folder.path().join("data");
    let client = Client::new(&data).unwrap();
    let id = begin(&client, folder.path()).1.id;
    client.send_message(id, &message("hi"), LIMIT).unwrap();
    let mut events = client.events(id, 1, LIMIT).unwrap();
    assert!(matches!(next(&mut events).what, What::TurnEnded { .. }));
    let withdrawn = |event: Event, id: &str| matches!(event.what, What::Withdrawn { question } if question == id);
    assert!(matches!(next(&mut events).what, What::Question(q) if q.id == "q1"));
    client.stop_turn(id, LIMIT).unwrap();
    assert!(withdrawn(next(&mut events), "q1"));
    assert!(matches!(next(&mut events).what, What::Question(q) if q.id == "q2"));
    assert_eq!(state(&client), State::Waiting);

    thread::scope(|scope| {
        let end = scope.spawn(|| {
            let client = Client::new(&data).unwrap();
            client.end_conversation(id, LIMIT).unwrap()
        });
        wait_until("it is ending", || state(&client) == State::Ending);
        assert!(withdrawn(next(&mut events), "q2"));
        assert_refused(client.send_message(id, &message("x"), LIMIT), "is ending");
        let yes = Answer {
            question: "q2".into(),
            option: "yes".into(),
        };
        assert_refused(client.answer_question(id, &yes, LIMIT), "is ending");
        let same = asked(folder.path(), Some("s1"));
        assert_refused(client.start_conversation(&same, LIMIT), "the session s1");
        fs::write(folder.path().join("go"), "").unwrap();
        assert!(end.join().unwrap().is_asked);
    });
    assert!(matches!(next(&mut events).what, What::Ended(_)));
    assert!(!folder.path().join("heard").exists());
}

/// The harness does not answer, either at its start or for its session, and takes a while to end.
#[test]
fn a_conversation_that_starts_is_ended_with_its_harness() {
    for opens in ["take", "take; answer '{\"protocolVersion\":1}'; take"] {
        for stops_server in [false, true] {
            let folder = TempDir::new().unwrap();
            let waits = "echo > asked; IFS= read -r line; sleep 0.3; echo > gone";
            let server = start_whole(folder.path(), &format!("{opens}\n{waits}\n"));
            let data = folder.path().join("data");
            let start = asked(folder.path(), None);
            thread::scope(|scope| {
                let started = scope.spawn(|| {
                    let client = Client::new(&data).unwrap();
                    client.start_conversation(&start, LIMIT)
                });
                let there = |name: &str| folder.path().join(name).exists();
                wait_until("the harness waits", || there("asked"));
                if stops_server {
                    server.stop().unwrap();
                } else {
                    let client = Client::new(&data).unwrap();
                    let end = client.end_conversation(start.id, LIMIT).unwrap();
                    assert!(end.is_asked, "{end:?}");
                }
                assert!(there("gone"), "the harness goes on");
                assert_refused(started.join().unwrap(), "was ended before");
            });
        }
    }
}

/// The server closes what the client does not read, and ends well.
#[test]
fn a_reader_that_does_not_read_holds_up_no_stop() {
    let folder = TempDir::new().unwrap();
    let server = start(
        folder.path(),
        r#"
long=$(head -c 100000 /dev/zero | tr '\0' x)
for i in $(seq 40); do say "$long"; done
answer '{"stopReason":"end_turn"}'
take
"#,
    );
    let client = Client::new(&folder.path().join("data")).unwrap();
    let id = begin(&client, folder.path()).1.id;
    let _unread = client.events(id, 0, LIMIT).unwrap();
    client.send_message(id, &message("hi"), LIMIT).unwrap();
    wait_until("the turn ends", || state(&client) == State::Idle);
    let asked = Instant::now();
    server.stop().unwrap();
    assert!(
        asked.elapsed() < server::FINISHING / 2,
        "{:?}",
        asked.elapsed()
    );
}
