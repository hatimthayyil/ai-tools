//! What passes between ai and a process of a harness that ai converses with
//! ([`crate::converse`]): lines on the process's input, and lines on its output. A harness's
//! [`Wire`] writes the first and reads the second, so that what converses knows a message, a turn
//! and its [`Piece`]s, and nothing of how a harness puts them.

use serde_json::Value;
use uuid::Uuid;

/// The lines of one process. It may remember what it has read, as one process has one wire. No line
/// it gives ends in a newline; whoever writes it adds that.
pub trait Wire: Send {
    /// The arguments for the harness that make its process converse this way, for the end of
    /// [`Launch::args`](super::Launch::args).
    fn args(&self) -> Vec<String>;

    /// Whether the harness sets the environment variable `name` for what it runs inside one of its
    /// sessions, so that a session started from there must not have it.
    fn sets(&self, name: &str) -> bool;

    /// Whether the environment variable `name` changes who pays for the harness's model, or where its
    /// requests go. The user's own login pays for a conversation, so its process gets none of these.
    fn diverts(&self, name: &str) -> bool;

    /// Whether the harness would take the message `text` as a command of its own, and not say it to
    /// the assistant.
    fn is_command(&self, text: &str) -> bool;

    /// What asks a process that has just started to say that it listens. It begins no turn. The
    /// answer is read as [`News::Ready`] or [`News::NotReady`].
    fn hello(&self) -> String;

    /// The user's message `text`. The harness knows it by `id`, also in a later process on the
    /// same session, and runs no second turn for one it has.
    fn message(&self, id: Uuid, text: &str) -> String;

    /// What stops the turn that runs, and drops a message that waits for its turn.
    fn stop(&self) -> String;

    /// `answer` to `ask`. It holds for that one call, and changes no rule or setting.
    fn answer(&self, ask: &Ask, answer: &Answer) -> String;

    /// What `line`, a line of the process's output, says; nothing for one of no interest.
    fn read(&mut self, line: &str) -> Vec<News>;
}

/// What a process says.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// It listens.
    Ready,
    /// It cannot take messages, or must not be sent any, and why.
    NotReady(String),
    /// The harness's version.
    Version(String),
    /// What the assistant left running in the background, each in the harness's words: all that runs
    /// now. A harness says it at each change; until then nothing runs.
    Background(Vec<String>),
    /// The session it runs, whenever that is another than before.
    Session(String),
    /// The permission mode it is in, by the harness's name for it.
    Mode(String),
    /// A turn began. A harness may say so twice of one turn.
    Began,
    /// A message of the user's was taken into the conversation.
    Taken(Uuid),
    /// Nothing more comes of a message of the user's: its turn is over, or the session had it
    /// already and it began none.
    Settled(Uuid),
    /// A message of the user's was dropped, and is not in the conversation unless it was taken.
    Dropped(Uuid),
    /// Something of the turn.
    Piece(Piece),
    /// It waits for an answer.
    Asks(Ask),
    /// It waits no longer for the answer to the request of this id.
    Withdrawn(String),
    /// The turn ended.
    Ended(TurnEnd),
    /// Something ai could not read, or that the harness refused.
    Trouble(String),
    /// A line to be written to it: what it asked for, and ai answers by itself.
    Reply(String),
}

/// A part of a turn, in the order it comes. An `entry` is the id the harness keeps that part by, and
/// so the one the thread has it under once it is there
/// ([`SourceId::entry`](crate::thread::SourceId)).
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// More of a text that is being written. The [`Piece::Said`] that follows has all of it.
    Text(String),
    /// A text of the assistant's, whole.
    Said { entry: String, text: String },
    /// A tool call. `call` is its id.
    Called {
        entry: String,
        call: String,
        tool: String,
        input: Value,
    },
    /// What came of the tool call `call`.
    Returned {
        entry: String,
        call: String,
        output: String,
        is_error: bool,
    },
    /// What the harness or a plugin of it tells the user, such as why it cannot answer. The thread
    /// does not keep it.
    Notice(String),
}

/// A request that a turn waits on.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    /// The id to answer it by.
    pub id: String,
    /// The tool call it is about.
    pub call: Option<String>,
    pub tool: String,
    pub input: Value,
    /// What the call would do, in the harness's words.
    pub about: Option<String>,
    /// Whether it is a question for the user, whose words answer it, and not a call to allow. What it
    /// asks is in `input`, as the harness puts it.
    pub is_question: bool,
}

/// The user's answer to an [`Ask`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The call may run, this once.
    AllowOnce,
    /// It may not, and the assistant is told this.
    Deny(String),
}

/// How a turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    /// The assistant was done.
    Done,
    /// The user stopped it.
    Stopped,
    /// It failed, and what the harness says of it.
    Failed(String),
    /// The process ended before the turn did.
    Cut,
}
