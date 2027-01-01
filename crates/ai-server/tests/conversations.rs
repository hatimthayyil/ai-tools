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
        ConversationId, MessageId, SegmentId, ThreadId,
        conversation::{
            Answer, Conversation, Event, Landing, Message, Outcome, Question, Start, State, What,
        },
    },
    client::{Client, Error, Events},
    conversations::Harnesses,
    server::{self, Server},
    summaries::Setup,
};
use common::Place;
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
    assert!(
        matches!(&event.what, What::Kept { message, left_out }
            if *message == of.map(|of| of.id) && left_out.is_empty()),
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
