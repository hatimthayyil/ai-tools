//! A client that converses, through the server, with a harness that is a shell program.

mod common;

use std::{
    fs,
    path::Path,
    process::Command,
    sync::atomic::Ordering::SeqCst,
    thread::{self, sleep},
    time::{Duration, Instant},
};

use ai_server::{
    Snapshots,
    api::{
        BranchId, ConversationId, HarnessFile, HarnessOperation, MessageId, OnThread, Operation,
        Portion, Says, Segment, SegmentId, ThreadId, TurnEnd,
        conversation::{
            Answer, Conversation, Event, Landing, Message, Outcome, Question, Start, State, What,
        },
    },
    client::{Client, Compared, Error, Events},
    conversations::Harnesses,
    server::{self, Server},
    summaries::Setup,
};
use common::Place;
use serde_json::Value;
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
        landing: None,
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

/// Writes each message into the file `s1`, as an item of the user's, and its reply `a`. Words in a message
/// have it do otherwise, and where the file `mute` is, it writes and says nothing. Once it ends, there is one
/// more item.
const WRITES: &str = r#"
trap "echo 'last t' >> s1; echo > gone" EXIT
while :; do
    [ -e s1 ] || echo '- ' > s1
    if [ -e mute ]; then
        answer '{"stopReason":"cancelled"}'
        take
        continue
    fi
    text=$(printf '%s' "$line" | sed 's/.*"text":"0 \([^"]*\)".*/\1/')
    case $text in *nothing*) ;; *) echo "$text" >> s1 ;; esac
    case $text in *unsaid*) ;; *) say a ;; esac
    case $text in
        *torn*) printf 'a t' >> s1; trap - EXIT; exit 1 ;;
        *late*|*nothing*|*unsaid*) ;;
        *) echo 'a t' >> s1 ;;
    esac
    answer '{"stopReason":"end_turn"}'
    take
    case $text in *late*) echo 'a t' >> s1 ;; esac
done
"#;

/// A message of an id and what its harness is to do. Its text is as the reader tells its line.
fn says(id: &str, what: &str) -> Message {
    message(&format!("0 {id} U {what}"))
}

/// A place whose harness does `script`, and a start that lands on a new branch there.
fn landing(script: &str, session: Option<&str>) -> (Place, Start) {
    let here = Place::new();
    fs::write(here.path("harness"), format!("{WORDS}{script}")).unwrap();
    let start = lands(&here, session);
    (here, start)
}

/// A start that lands on a new branch.
fn lands(here: &Place, session: Option<&str>) -> Start {
    let (thread, branch) = here.new_branch();
    Start {
        landing: Some(Landing {
            thread,
            branch,
            segment: SegmentId::new(),
        }),
        ..asked(here.folder.path(), session)
    }
}

/// How many items each turn has in the thread, in the segment that `start` names.
fn landed(here: &Place, start: &Start) -> Vec<usize> {
    let landing = start.landing.unwrap();
    let thread = here.client.thread(landing.thread, LIMIT).unwrap();
    let [segment] = &thread.branches[0].stack[..] else {
        panic!("{thread:?}")
    };
    assert_eq!(segment.id, landing.segment);
    segment.turns.iter().map(|turn| turn.items.len()).collect()
}

/// Sends `message`, and takes its events up to the end of its turn. It says something, unless it is not to.
fn converse(here: &Place, start: &Start, events: &mut Events, message: &Message) {
    here.client.send_message(start.id, message, LIMIT).unwrap();
    assert_sent(&next(events), message);
    if !message.text.contains("unsaid") {
        assert_says(&next(events), "a");
    }
    let ended = next(events);
    assert!(matches!(ended.what, What::TurnEnded { .. }), "{ended:?}");
}

fn assert_kept(event: &Event, of: Option<&Message>) {
    assert_kept_without(event, of, &[]);
}

/// Of what `says` tells, the thread has not all.
fn assert_kept_without(event: &Event, of: Option<&Message>, says: &[&str]) {
    assert!(
        matches!(&event.what, What::Kept { message, left_out }
            if *message == of.map(|of| of.id) && left_out == says),
        "{event:?}"
    );
}

fn assert_not_kept(event: &Event, of: Option<&Message>, reason: &str) {
    assert!(
        matches!(&event.what, What::NotKept { message, why }
            if *message == of.map(|of| of.id) && why.contains(reason)),
        "{event:?}"
    );
}

#[test]
fn each_turn_lands_in_the_thread_and_what_is_written_at_the_end_too() {
    let (here, start) = landing(&format!("{OPENS}{WRITES}"), None);
    let told = here.client.start_conversation(&start, LIMIT).unwrap();
    assert_eq!(told.landing, start.landing);
    assert_eq!(here.client.conversations(LIMIT).unwrap(), [told]);
    let mut events = here.client.events(start.id, 0, LIMIT).unwrap();
    for turns in 1..=2 {
        let hello = says(&format!("u{turns}"), "");
        converse(&here, &start, &mut events, &hello);
        assert_kept(&next(&mut events), Some(&hello));
        assert_eq!(landed(&here, &start), vec![2; turns]);
    }
    here.client.end_conversation(start.id, LIMIT).unwrap();
    assert_kept(&next(&mut events), None);
    assert!(matches!(next(&mut events).what, What::Ended(_)));
    assert_eq!(landed(&here, &start), [2, 3]);
}

/// Where it cannot be read, the harness is not started.
#[test]
fn a_session_that_is_continued_is_read_to_its_end_before_its_harness_starts() {
    let opens = OPENS.replace(r#"{"sessionId":"s1"}"#, "{}").replace(
        r#"{"protocolVersion":1}"#,
        r#"{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}"#,
    );
    let (here, start) = landing(&format!("echo > started\n{opens}{WRITES}"), Some("s1"));
    assert_refused(
        here.client.start_conversation(&start, LIMIT),
        "No file of the fake session s1",
    );
    here.write("s1", "u1 U\na1 t\n");
    here.errs.store(true, SeqCst);
    here.write("s1", "b1 tt\n");
    let refused = here.client.start_conversation(&start, LIMIT);
    assert!(refused.is_err(), "{refused:?}");
    assert!(!here.path("started").exists());

    here.errs.store(false, SeqCst);
    here.client.start_conversation(&start, LIMIT).unwrap();
    let mut events = here.client.events(start.id, 0, LIMIT).unwrap();
    assert_kept(&next(&mut events), None);
    assert_eq!(landed(&here, &start), [4]);
    let more = says("u2", "");
    converse(&here, &start, &mut events, &more);
    assert_kept(&next(&mut events), Some(&more));
    assert_eq!(landed(&here, &start), [4, 2]);
}

#[test]
fn a_turn_is_kept_only_once_the_file_has_its_message_and_its_reply() {
    let (here, start) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&start, LIMIT).unwrap();
    let mut events = here.client.events(start.id, 0, LIMIT).unwrap();
    let late = says("u1", "late");
    converse(&here, &start, &mut events, &late);
    assert_not_kept(&next(&mut events), Some(&late), "and no reply to it.");

    // The reply comes with the next turn, of which there is nothing.
    let nothing = says("u2", "nothing");
    converse(&here, &start, &mut events, &nothing);
    assert_kept(&next(&mut events), Some(&late));
    assert_not_kept(
        &next(&mut events),
        Some(&nothing),
        "after it was sent, 1 item.",
    );
    assert_eq!(landed(&here, &start), [2]);

    let nothing = says("u3", "nothing");
    converse(&here, &start, &mut events, &nothing);
    assert_not_kept(
        &next(&mut events),
        Some(&nothing),
        "has nothing of the turn.",
    );
    let unsaid = says("u4", "unsaid");
    converse(&here, &start, &mut events, &unsaid);
    // The reason for the first that is missing is another now.
    assert!(matches!(next(&mut events).what, What::NotKept { .. }));
    assert!(matches!(next(&mut events).what, What::NotKept { .. }));
    assert_kept(&next(&mut events), Some(&unsaid));
}

#[test]
fn a_turn_whose_reply_the_harness_dies_in_is_not_kept() {
    let (here, start) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&start, LIMIT).unwrap();
    let mut events = here.client.events(start.id, 0, LIMIT).unwrap();
    // The store refuses what the reader makes of two parts of an entry.
    here.write("s1", "b tt\n");
    here.errs.store(true, SeqCst);
    let first = says("u1", "");
    converse(&here, &start, &mut events, &first);
    let told = next(&mut events);
    assert_not_kept(&told, Some(&first), "");
    assert_eq!(state(&here.client), State::Idle);

    here.errs.store(false, SeqCst);
    let torn = says("u2", "torn");
    converse(&here, &start, &mut events, &torn);
    let unfinished = "ends in an unfinished line of 3 bytes.";
    assert_not_kept(&next(&mut events), Some(&first), unfinished);
    assert_not_kept(&next(&mut events), Some(&torn), unfinished);
    let mut last = next(&mut events);
    if matches!(
        &last.what,
        What::NotKept {
            message: Some(_),
            ..
        }
    ) {
        last = next(&mut events);
    }
    assert_not_kept(&last, None, unfinished);
    assert!(matches!(next(&mut events).what, What::Ended(end) if !end.is_asked));
    assert_eq!(landed(&here, &start), [2, 1]);
}

#[test]
fn a_held_read_holds_up_no_turn_and_no_harness_but_the_answer_to_an_end() {
    let (here, start) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&start, LIMIT).unwrap();
    let mut events = here.client.events(start.id, 0, LIMIT).unwrap();
    here.holds.store(true, SeqCst);
    let turns = ["u1", "u2"].map(|id| says(id, ""));
    for turn in &turns {
        converse(&here, &start, &mut events, turn);
    }
    thread::scope(|scope| {
        let end = scope.spawn(|| {
            let client = Client::new(here.folder.path()).unwrap();
            client.end_conversation(start.id, LIMIT).unwrap()
        });
        wait_until("the harness ends", || here.path("gone").exists());
        assert_eq!(state(&here.client), State::Ending);
        for other in [
            asked(here.folder.path(), Some("s1")),
            Start {
                id: ConversationId::new(),
                ..start.clone()
            },
        ] {
            assert_refused(
                here.client.start_conversation(&other, LIMIT),
                "has not ended",
            );
        }
        assert!(!end.is_finished());
        here.holds.store(false, SeqCst);
        assert!(end.join().unwrap().is_asked);
    });
    for turn in &turns {
        assert_kept(&next(&mut events), Some(turn));
    }
    assert_kept(&next(&mut events), None);
    assert!(matches!(next(&mut events).what, What::Ended(_)));
    assert_eq!(landed(&here, &start), [2, 3]);
}

#[test]
fn a_start_that_cannot_land_is_refused_before_its_harness_starts_and_reads_nothing() {
    let (here, start) = landing("echo > started\n", Some("s1"));
    here.write("s1", "u1 U\na1 t\n");
    let (at, other) = (start.landing.unwrap(), here.new_branch().1);
    let thread = ThreadId::new();
    let to = |landing| Start {
        landing: Some(landing),
        ..start.clone()
    };
    let records = here.records();
    for (start, why) in [
        (
            to(Landing { thread, ..at }),
            format!("there is no thread {thread}"),
        ),
        (
            to(Landing {
                branch: other,
                ..at
            }),
            format!("has no branch {other}"),
        ),
        (
            Start {
                harness: "other".into(),
                ..start.clone()
            },
            "no harness other".into(),
        ),
        (
            Start {
                directory: here.path("gone"),
                ..start.clone()
            },
            "not a directory".into(),
        ),
    ] {
        let refused = here.client.start_conversation(&start, LIMIT).unwrap_err();
        assert!(refused.to_string().contains(&why), "{refused}");
    }
    assert!(!here.path("started").exists());
    assert_eq!(here.records(), records);

    let folder = TempDir::new().unwrap();
    let _server = start_whole(folder.path(), "");
    let client = Client::new(&folder.path().join("data")).unwrap();
    assert_refused(
        client.start_conversation(&start, LIMIT),
        "no reader of sessions",
    );
}

/// Has the harness begin the session `s2` from now on, whose entries have ids of their own, and write the
/// request for it into the file `asked`. Gives a start that lands after `start`, in a new session on the same
/// branch.
fn next_on(here: &Place, start: &Start) -> Start {
    let program = here.path("harness");
    let script = fs::read_to_string(&program).unwrap();
    let can = r#"{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{},"systemPrompt":{}}}}"#;
    let script = script
        .replace("s1", "s2")
        .replace("a t", "c t")
        .replace(r#"{"protocolVersion":1}"#, can)
        .replace(
            r#"answer '{"sessionId""#,
            r#"printf '%s' "$line" > asked; answer '{"sessionId""#,
        );
    fs::write(program, script).unwrap();
    Start {
        id: ConversationId::new(),
        landing: Some(Landing {
            segment: SegmentId::new(),
            ..start.landing.unwrap()
        }),
        ..start.clone()
    }
}

/// Of each segment of the branch: whether it is open, and of each of its turns how many items it has and
/// whether it goes on.
fn stack(here: &Place, start: &Start) -> Vec<(bool, Vec<(usize, bool)>)> {
    let thread = here.client.thread(start.landing.unwrap().thread, LIMIT);
    let of = |segment: &Segment| {
        let turns = segment.turns.iter();
        let turns = turns.map(|turn| (turn.items.len(), turn.is_open));
        (segment.is_open, turns.collect())
    };
    thread.unwrap().branches[0].stack.iter().map(of).collect()
}

/// A place where the session `s1` of one turn is open on a branch, and the start of its conversation, which has
/// ended.
fn with_one_open() -> (Place, Start) {
    let (here, first) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&first, LIMIT).unwrap();
    let mut events = here.client.events(first.id, 0, LIMIT).unwrap();
    let hello = says("u1", "");
    converse(&here, &first, &mut events, &hello);
    assert_kept(&next(&mut events), Some(&hello));
    here.client.end_conversation(first.id, LIMIT).unwrap();
    (here, first)
}

/// What ends the turn of the session that is open on the branch of `at`, and folds it.
fn folds(here: &Place, at: Landing) -> Vec<Operation> {
    let of = here.client.thread(at.thread, LIMIT).unwrap();
    let branch = of.branches.iter().find(|its| its.id == at.branch).unwrap();
    let open = branch.stack.last().unwrap();
    let end = HarnessOperation::EndTurn(TurnEnd {
        session: open.session,
        turn: open.turns.last().unwrap().id,
    });
    let sync = OnThread::Sync { segment: open.id };
    let fold = OnThread::FoldBranch { branch: at.branch };
    let rest = [sync, fold].map(|operation| common::on(at.thread, operation));
    [end.into()].into_iter().chain(rest).collect()
}

/// Lands the branch of `at`, on which a session is open.
fn lands_all(here: &Place, at: Landing) {
    let mut all = folds(here, at);
    let land = OnThread::LandBranch { branch: at.branch };
    all.push(common::on(at.thread, land));
    here.client.operate(all, LIMIT).unwrap();
}

/// What is told where the session `s1` said `so_many` after the one that takes its place was told of it.
fn says_since(so_many: &str) -> String {
    format!(
        "After this session was told what was said before it, {so_many} more came there, of which it does not \
         know. The fake session s1, which was open there before, may have been at a turn still: what more it \
         says does not get into the thread."
    )
}

/// Has the server read the session `key`.
fn read(here: &Place, key: &str) {
    let file = HarnessFile {
        harness: "fake".into(),
        key: key.into(),
        path: here.path(key).to_str().unwrap().into(),
    };
    let read = here.client.ingest(&file, None, Compared::End, LIMIT);
    read.unwrap();
}

/// What opens the session `key`, which was read, on the branch of `at`.
fn opens(here: &Place, at: Landing, key: &str) -> Operation {
    let open = OnThread::OpenSegment {
        branch: at.branch,
        session: here.id_of(key),
        segment: SegmentId::new(),
    };
    common::on(at.thread, open)
}

/// What is said on the branch, in its order.
fn said(here: &Place, start: &Start) -> Vec<Says> {
    let thread = start.landing.unwrap().thread;
    let told = here.client.thread(thread, LIMIT).unwrap();
    let address = told.branches[0].address.parse().unwrap();
    let items = here
        .client
        .items_at(thread, address, Portion::default(), LIMIT);
    let items = items.unwrap().items;
    items.into_iter().map(|item| item.says).collect()
}

/// The system prompt that the harness's last session was asked for with.
fn told(here: &Place) -> Value {
    let asked = fs::read_to_string(here.path("asked")).unwrap();
    let asked: Value = serde_json::from_str(&asked).unwrap();
    asked["params"]["systemPrompt"].clone()
}

/// What was said before is told to a new session, and to no other: what is on the trunk below the branch, and
/// on the branch.
#[test]
fn a_new_session_is_told_the_turns_before_it() {
    let (here, first) = landing(&format!("{OPENS}{WRITES}"), None);
    let at = first.landing.unwrap();
    here.client.start_conversation(&first, LIMIT).unwrap();
    let mut events = here.client.events(first.id, 0, LIMIT).unwrap();
    for id in ["u1", "u2"] {
        let message = says(id, "");
        converse(&here, &first, &mut events, &message);
        assert_kept(&next(&mut events), Some(&message));
    }
    here.client.end_conversation(first.id, LIMIT).unwrap();
    here.write("s1", "b1 t\n");

    let second = next_on(&here, &first);
    here.client.start_conversation(&second, LIMIT).unwrap();
    let asked = told(&here);
    assert_eq!(asked["mode"], "append");
    let content = asked["content"].as_array().unwrap();
    assert_eq!((content.len(), &content[0]["type"]), (1, &"text".into()));
    let text = content[0]["text"].as_str().unwrap();
    let turns = "
=== Turn 1 of 2 ===

User:
    0 u1 U

The assistant said:
    0 a t

=== Turn 2 of 2 ===

User:
    0 u2 U

The assistant said:
    0 a t

The assistant said:
    0 last t

The assistant said:
    0 b1 t
";
    assert!(text.ends_with(turns), "{text}");
    let mut events = here.client.events(second.id, 0, LIMIT).unwrap();
    let message = says("v1", "");
    converse(&here, &second, &mut events, &message);
    assert_kept(&next(&mut events), Some(&message));
    here.client.end_conversation(second.id, LIMIT).unwrap();

    let continued = Start {
        id: ConversationId::new(),
        session: Some("s2".into()),
        ..second.clone()
    };
    here.client.start_conversation(&continued, LIMIT).unwrap();
    assert_eq!(told(&here), Value::Null);
    here.client.end_conversation(continued.id, LIMIT).unwrap();

    // What has landed is below the new branch.
    lands_all(&here, at);
    let other = BranchId::new();
    let start = OnThread::StartBranch {
        branch: other,
        name: String::new(),
    };
    let start = vec![common::on(at.thread, start)];
    here.client.operate(start, LIMIT).unwrap();
    let third = Start {
        id: ConversationId::new(),
        landing: Some(Landing {
            branch: other,
            segment: SegmentId::new(),
            ..at
        }),
        ..first.clone()
    };
    here.client.start_conversation(&third, LIMIT).unwrap();
    let asked = told(&here);
    let text = asked["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(&turns.replace(" of 2 ", " of 3 ")), "{text}");
    assert!(
        text.contains("=== Turn 3 of 3 ===\n\nUser:\n    0 v1 U\n"),
        "{text}"
    );
}

/// What has landed since the branch began is below it once the new session stands there. What lands there only
/// after the start is told of with the first turn.
#[test]
fn a_new_session_is_told_the_trunk_as_it_will_be_below_it() {
    let (here, first) = with_one_open();
    let at = first.landing.unwrap();
    let land = |key: &str, text: &str| {
        here.write(key, text);
        read(&here, key);
        let branch = BranchId::new();
        let name = String::new();
        let start = common::on(at.thread, OnThread::StartBranch { branch, name });
        let other = Landing { branch, ..at };
        let all = vec![start, opens(&here, other, key)];
        here.client.operate(all, LIMIT).unwrap();
        lands_all(&here, other);
    };
    land("s3", "w1 U\nw2 t\n");

    let second = next_on(&here, &first);
    here.client.start_conversation(&second, LIMIT).unwrap();
    let asked = told(&here);
    let text = asked["content"][0]["text"].as_str().unwrap();
    for turn in [
        "=== Turn 1 of 2 ===\n\nUser:\n    0 w1 U\n",
        "=== Turn 2 of 2 ===\n\nUser:\n    0 u1 U\n",
    ] {
        assert!(text.contains(turn), "{text}");
    }
    land("s4", "x1 U\nx2 t\nx3 t\n");
    let mut events = here.client.events(second.id, 0, LIMIT).unwrap();
    let hello = says("v1", "");
    converse(&here, &second, &mut events, &hello);
    let since = "After this session was told what was said before it, 3 items more came there, of which it does \
                 not know.";
    assert_kept_without(&next(&mut events), Some(&hello), &[since]);
    let of = here.client.thread(at.thread, LIMIT).unwrap();
    assert_eq!((of.trunk.len(), of.branches[0].base), (2, 2));
}

/// It would answer as if nothing had been said. What it can take is known only once its harness has started, and
/// that is ended then.
#[test]
fn no_session_is_made_in_a_harness_that_cannot_be_told_what_was_said() {
    let (here, first) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&first, LIMIT).unwrap();
    let mut events = here.client.events(first.id, 0, LIMIT).unwrap();
    let message = says("u1", "");
    converse(&here, &first, &mut events, &message);
    assert_kept(&next(&mut events), Some(&message));
    here.client.end_conversation(first.id, LIMIT).unwrap();
    let before = stack(&here, &first);
    let asked = OPENS.replace(
        r#"answer '{"sessionId""#,
        r#"echo > asked; answer '{"sessionId""#,
    );
    let script = format!("{WORDS}trap 'echo > ended' EXIT\n{asked}");
    fs::write(here.path("harness"), script).unwrap();
    let second = Start {
        id: ConversationId::new(),
        landing: Some(Landing {
            segment: SegmentId::new(),
            ..first.landing.unwrap()
        }),
        ..first.clone()
    };
    let refused = here.client.start_conversation(&second, LIMIT).unwrap_err();
    let why = "The agent cannot be told anything before the first message";
    assert!(refused.to_string().contains(why), "{refused}");
    assert!(!here.path("asked").exists(), "a session was asked for");
    assert!(here.path("ended").exists(), "the harness goes on");
    assert_eq!(stack(&here, &first), before);
}

#[test]
fn a_new_session_goes_on_where_another_is_open() {
    let (here, first) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&first, LIMIT).unwrap();
    let mut events = here.client.events(first.id, 0, LIMIT).unwrap();
    let hello = says("u1", "");
    converse(&here, &first, &mut events, &hello);
    assert_kept(&next(&mut events), Some(&hello));
    here.client.end_conversation(first.id, LIMIT).unwrap();
    assert_eq!(stack(&here, &first), [(true, vec![(3, true)])]);

    // What the one before wrote that the server has not read, before the start and after it.
    here.write("s1", "b1 t\n");
    let second = next_on(&here, &first);
    here.client.start_conversation(&second, LIMIT).unwrap();
    assert_eq!(stack(&here, &first), [(true, vec![(4, true)])]);
    here.write("s1", "b2 t\n");
    let since = says_since("1 item");
    let mut events = here.client.events(second.id, 0, LIMIT).unwrap();
    for (id, turns) in [("v1", vec![(2, true)]), ("v2", vec![(2, false), (2, true)])] {
        let hello = says(id, "");
        converse(&here, &second, &mut events, &hello);
        let left_out = match id {
            "v1" => &[&*since][..],
            _ => &[],
        };
        assert_kept_without(&next(&mut events), Some(&hello), left_out);
        assert_eq!(
            stack(&here, &first),
            [(false, vec![(5, false)]), (true, turns)]
        );
    }
    let texts = said(&here, &first).into_iter().map(|says| match says {
        Says::User { text } | Says::Assistant { text } => text,
        other => panic!("{other:?}"),
    });
    let texts: Vec<_> = texts.collect();
    let all = [
        "0 u1 U ", "0 a t", "0 last t", "0 b1 t", "0 b2 t", "0 v1 U ", "0 c t", "0 v2 U ", "0 c t",
    ];
    assert_eq!(texts, all);

    // It is read, and no thread has it.
    here.write("s1", "b3 t\nu2 U\nb4 t\n");
    let file = HarnessFile {
        harness: "fake".into(),
        key: "s1".into(),
        path: here.path("s1").to_str().unwrap().into(),
    };
    let read = here.client.ingest(&file, None, Compared::End, LIMIT);
    assert_eq!(read.unwrap().items, 3);
    assert_eq!(said(&here, &first).len(), all.len());
}

/// Before the harness starts the start is refused, and after that the turn is not kept. Either way the
/// other session has its place still.
#[test]
fn a_new_session_takes_no_place_from_one_that_cannot_be_read_to_its_end() {
    let (here, first) = landing(&format!("echo > started\n{OPENS}{WRITES}"), None);
    here.write("s1", "u1 U\na1 t\n");
    let file = HarnessFile {
        harness: "fake".into(),
        key: "s1".into(),
        path: here.path("s1").to_str().unwrap().into(),
    };
    let read = here.client.ingest(&file, None, Compared::End, LIMIT);
    read.unwrap();
    let at = first.landing.unwrap();
    let sessions = here.client.archived_sessions(LIMIT).unwrap();
    let open = OnThread::OpenSegment {
        branch: at.branch,
        session: sessions[0].files[0].file.session,
        segment: at.segment,
    };
    let open = common::on(at.thread, open);
    here.client.operate(vec![open], LIMIT).unwrap();
    let alone = [(true, vec![(2, true)])];

    // The store refuses what the reader makes of two parts of an entry.
    here.write("s1", "b1 tt\n");
    here.errs.store(true, SeqCst);
    let second = next_on(&here, &first);
    let why = "the fake session s1, which is open there, cannot be read to its end";
    assert_refused(here.client.start_conversation(&second, LIMIT), why);
    assert!(!here.path("started").exists());
    assert_eq!(stack(&here, &first), alone);

    here.errs.store(false, SeqCst);
    here.client.start_conversation(&second, LIMIT).unwrap();
    let alone = [(true, vec![(4, true)])];
    assert_eq!(stack(&here, &first), alone);
    here.write("s1", "b2 tt\n");
    here.errs.store(true, SeqCst);
    let mut events = here.client.events(second.id, 0, LIMIT).unwrap();
    let hello = says("v1", "");
    converse(&here, &second, &mut events, &hello);
    assert_not_kept(&next(&mut events), Some(&hello), why);
    assert_eq!(stack(&here, &first), alone);

    here.errs.store(false, SeqCst);
    let more = says("v2", "");
    converse(&here, &second, &mut events, &more);
    for turn in [&hello, &more] {
        assert_kept_without(&next(&mut events), Some(turn), &[&says_since("2 items")]);
    }
    let both = [
        (false, vec![(6, false)]),
        (true, vec![(2, false), (2, true)]),
    ];
    assert_eq!(stack(&here, &first), both);
}

/// What the one before may have said and nobody has read is told of with the first turns that are kept, though
/// the new session took its place before that.
#[test]
fn a_turn_says_what_may_be_left_out_of_the_session_before() {
    for (is_gone, says_so) in [
        (
            true,
            "No file of the fake session s1 is found, which was open there before. What it said after it was \
             last read, if anything, is not in the thread.",
        ),
        (
            false,
            "The file of the fake session s1, which was open there before, ends in an unfinished line of 4 \
             bytes.",
        ),
    ] {
        let (here, first) = with_one_open();
        let second = next_on(&here, &first);
        here.client.start_conversation(&second, LIMIT).unwrap();
        match is_gone {
            true => fs::remove_file(here.path("s1")).unwrap(),
            false => here.write("s1", "b1 t"),
        }
        let mut events = here.client.events(second.id, 0, LIMIT).unwrap();
        let turns = [("v1", "late"), ("v2", ""), ("v3", "")].map(|(id, what)| says(id, what));
        converse(&here, &second, &mut events, &turns[0]);
        assert_not_kept(&next(&mut events), Some(&turns[0]), "no reply to it");
        assert_eq!(stack(&here, &first).len(), 2);
        converse(&here, &second, &mut events, &turns[1]);
        for turn in &turns[..2] {
            assert_kept_without(&next(&mut events), Some(turn), &[says_so]);
        }
        converse(&here, &second, &mut events, &turns[2]);
        assert_kept(&next(&mut events), Some(&turns[2]));
    }
}

/// Whoever put it there, its turns are not those that were there as the new one started.
#[test]
fn a_new_session_takes_no_place_from_one_that_came_after_its_start() {
    for has_one in [true, false] {
        let (here, second) = match has_one {
            true => {
                let (here, first) = with_one_open();
                let second = next_on(&here, &first);
                (here, second)
            }
            false => landing(&format!("{OPENS}{WRITES}"), None),
        };
        here.client.start_conversation(&second, LIMIT).unwrap();
        let at = second.landing.unwrap();
        here.write("s3", "w1 U\nw2 t\n");
        read(&here, "s3");
        let mut all = match has_one {
            true => folds(&here, at),
            false => Vec::new(),
        };
        all.push(opens(&here, at, "s3"));
        here.client.operate(all, LIMIT).unwrap();
        let (before, text) = (stack(&here, &second), said(&here, &second));
        assert_eq!(before.last(), Some(&(true, vec![(2, true)])));

        let mut events = here.client.events(second.id, 0, LIMIT).unwrap();
        let hello = says("v1", "");
        converse(&here, &second, &mut events, &hello);
        let why = "The thread does not take the session: the fake session s3 is open there, which was not when \
                   the conversation started.";
        assert_not_kept(&next(&mut events), Some(&hello), why);
        assert_eq!(
            (stack(&here, &second), said(&here, &second)),
            (before, text)
        );
    }
}

/// Nothing of that conversation lands, and its session would be closed to the thread while it goes on.
#[test]
fn a_new_session_takes_no_place_from_one_that_a_conversation_has() {
    let (here, first) = with_one_open();
    let program = here.path("harness");
    let script = fs::read_to_string(&program).unwrap();
    let can = r#"{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}"#;
    let resumes = script
        .replace(r#"{"sessionId":"s1"}"#, "{}")
        .replace(r#"{"protocolVersion":1}"#, can);
    fs::write(&program, resumes).unwrap();
    let other = asked(here.folder.path(), Some("s1"));
    here.client.start_conversation(&other, LIMIT).unwrap();
    fs::write(&program, script).unwrap();

    let second = next_on(&here, &first);
    let why = format!(
        "The conversation {} has the session s1 of fake, which is open on the branch {}, and has not ended.",
        other.id,
        first.landing.unwrap().branch
    );
    let before = stack(&here, &first);
    assert_refused(here.client.start_conversation(&second, LIMIT), &why);
    assert_eq!(stack(&here, &first), before);
    here.client.end_conversation(other.id, LIMIT).unwrap();
    here.client.start_conversation(&second, LIMIT).unwrap();
}

#[test]
fn two_conversations_do_not_land_in_one_place() {
    let (here, start) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&start, LIMIT).unwrap();
    let (at, mut other) = (start.landing.unwrap(), lands(&here, None));
    let free = other.landing.unwrap();
    for (landing, why) in [
        (
            Landing {
                segment: free.segment,
                ..at
            },
            format!("lands on the branch {}, and has not ended", at.branch),
        ),
        (
            Landing {
                segment: at.segment,
                ..free
            },
            format!("lands in the segment {}, and has not ended", at.segment),
        ),
    ] {
        other.landing = Some(landing);
        assert_refused(here.client.start_conversation(&other, LIMIT), &why);
    }
    here.client.end_conversation(start.id, LIMIT).unwrap();
    other.landing = Some(at);
    here.client.start_conversation(&other, LIMIT).unwrap();
}

/// The first is stopped before its message is written, and the second is written before the first is looked
/// for.
#[test]
fn a_turn_is_not_kept_on_the_message_of_another_with_the_same_text() {
    let (here, start) = landing(&format!("{OPENS}{WRITES}"), None);
    here.client.start_conversation(&start, LIMIT).unwrap();
    let mut events = here.client.events(start.id, 0, LIMIT).unwrap();
    here.holds.store(true, SeqCst);
    fs::write(here.path("mute"), "").unwrap();
    let [first, second] = ["", ""].map(|what| says("u1", what));
    here.client.send_message(start.id, &first, LIMIT).unwrap();
    assert_sent(&next(&mut events), &first);
    assert!(matches!(next(&mut events).what, What::TurnEnded { .. }));
    fs::remove_file(here.path("mute")).unwrap();
    converse(&here, &start, &mut events, &second);

    here.holds.store(false, SeqCst);
    let why = "was sent 2 times, and the session's file has it 1 time,";
    assert_not_kept(&next(&mut events), Some(&first), why);
    assert_not_kept(&next(&mut events), Some(&second), why);
    let other = says("u2", "");
    converse(&here, &start, &mut events, &other);
    assert_kept(&next(&mut events), Some(&other));
    here.client.end_conversation(start.id, LIMIT).unwrap();
    assert_kept(&next(&mut events), None);
    assert!(matches!(next(&mut events).what, What::Ended(_)));
    assert_eq!(landed(&here, &start), [2, 3]);
}
