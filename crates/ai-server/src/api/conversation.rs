//! Conversations: each is a harness that the server runs in a directory, a user who writes to it, and
//! what the harness tells meanwhile. They are held in the server's memory alone, and are gone with it. What
//! a harness keeps of its session is the harness's own; by its id another conversation continues it. Where
//! a conversation has a [`Landing`], the server reads that into the store, and a thread takes it in.
//!
//! The client gives the ids of a conversation and of a message, so a request that is sent again is known
//! for what it is, and does nothing more.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{BranchId, ConversationId, MessageId, SegmentId, ThreadId};

/// `GET`: the [`Conversations`] that live. `POST` with a [`Start`]: starts one, and answers with the
/// [`Conversation`] once the harness has opened its session.
///
/// Under it, each conversation has the paths that follow, after its id.
pub const CONVERSATIONS: &str = "/v1/conversations";

/// `POST` with a [`Message`]: sends it, which begins a turn. It answers with [`Sent`], and with 409 while a
/// turn runs or a question is open.
pub const MESSAGES: &str = "messages";

/// `GET`: every [`Event`] after the number `after`, 0 by default, each on a line of its own. The answer stays open
/// and goes on with what comes, until the conversation has ended. A reader that takes nothing for a second
/// after that is cut off.
pub const EVENTS: &str = "events";

/// `POST` with an [`Answer`]: answers a question for permission. It answers with the [`Conversation`].
pub const ANSWERS: &str = "answers";

/// `POST`: stops the turn that runs, if one does; the event [`What::TurnEnded`] tells when it has. Every
/// open question is withdrawn. It answers with the [`Conversation`].
pub const STOP_TURN: &str = "stop";

/// `POST`: ends the conversation. The harness is told to end at once. The answer, its [`End`], comes once it
/// has and, where the conversation lands, the last read of its session is done. Until then it is
/// [`State::Ending`]: it takes no message and no answer, and no other conversation can have its session or
/// land where it lands. One that is still starting is ended too.
pub const END: &str = "end";

/// A conversation to start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub id: ConversationId,
    pub harness: String,
    /// Where the harness works, an absolute path.
    pub directory: PathBuf,
    /// The harness's own id of the session to continue; a new one without it. One that another conversation
    /// has is refused until that one has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Where it lands. Without it, nothing of it is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
}

/// Where a conversation lands: the branch of a thread that takes in each of its turns. The server reads the
/// harness's session after each turn and once the harness has ended, beside the conversation, and tells how
/// that went by [`What::Kept`] and [`What::NotKept`]. A session that is continued is read to its end before
/// its harness starts.
///
/// A new session goes on where the branch stands. Where another is open there, of whichever harness, that one
/// is read to its end, before the harness starts and again before the first turn lands. As that turn lands,
/// the other's turn ends, its branch is folded and the segment of the new one opens, all at once or, where the
/// thread refuses any of it, not at all. What the other session says later does not get into the thread. The
/// start is refused while a conversation that has not ended has that other session. The new one takes the place
/// of no session that came to be open there only after the start: its turns are told as not kept then.
///
/// A new session is told the turns before it on the branch and on the trunk below that, in the system prompt
/// of the protocol: the newest that fit into 120,000 bytes, and of what tools gave only how long it was. That
/// more came there after its start is told with its first turn that is kept. A session that is continued is told
/// nothing. Where there are turns and the harness's adapter takes no system prompt, the start fails.
///
/// It has one segment. Once that is open no more, as after its branch was folded, later turns of the
/// conversation do not land, and are told as not kept for that reason. To go on in the thread, end it and
/// start another that continues the session, with a new segment.
///
/// The start is refused, with 409, where it can be known then that the conversation cannot land, and where
/// one that has not ended lands on the same branch or in the same segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Landing {
    pub thread: ThreadId,
    pub branch: BranchId,
    /// The id of the segment to open on the branch for the session, once the store has a turn of it. It is
    /// left unused where the open segment of the branch is of that session already.
    pub segment: SegmentId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: ConversationId,
    pub harness: String,
    pub directory: PathBuf,
    /// The harness's own id of the session.
    pub session: String,
    /// Where it lands, as its [`Start`] said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
    pub state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// It can be sent a message.
    Idle,
    InTurn,
    /// A question for permission is open.
    Waiting,
    /// It was told to end, or its harness has ended by itself, and it has not ended yet: its harness has not,
    /// or its session is being read for the last time.
    Ending,
    /// Told only to a request that is sent again after the end.
    Ended,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conversations {
    /// Those that live, the one that was started first as the first.
    pub conversations: Vec<Conversation>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub id: MessageId,
    pub text: String,
}

/// The answer to a [`Message`] that was sent, now or before.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Sent {
    /// The number of the last event before it, 0 for none. Its own is the next, and then what comes of it.
    pub after: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// The [`Question::id`].
    pub question: String,
    /// The [`Choice::id`] of one of its options.
    pub option: String,
}

/// Something that the harness told, or was told.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    /// From 1, in the order in which they came.
    pub number: u64,
    pub at: Timestamp,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum What {
    /// A message was sent, which began a turn.
    Message(Message),
    Reply(Piece),
    Thought(Piece),
    /// The `ToolCall` of the Agent Client Protocol. `toolCallId` tells it from others.
    ToolCall {
        call: Value,
    },
    /// The `ToolCallUpdate` of the protocol: the parts of a tool call that have changed.
    ToolCallChanged {
        call: Value,
    },
    /// Any other notification of the protocol, as it came.
    Update {
        method: String,
        params: Value,
    },
    /// The harness asks for permission, and waits for the answer.
    Question(Question),
    /// A question was answered.
    Answered(Answer),
    /// A question takes no answer any more: the harness withdrew it, or its turn was stopped or ended.
    Withdrawn {
        question: String,
    },
    TurnEnded {
        /// The message that began the turn.
        message: MessageId,
        #[serde(flatten)]
        outcome: Outcome,
    },
    /// With a message: the turn that it began is in the thread. The session's file was read to its very end,
    /// and has the message, and behind it a reply of the assistant; the message alone where the harness told
    /// no text of a reply. It is not seen whether the reply is there in full. The message is known by its
    /// text, and the messages of one text by their number. So where the file has fewer of them than were
    /// sent, or more, as when the user said it another way too, no turn of that text is told as kept that
    /// was not before, as long as that is so.
    ///
    /// Without one: the session's file was read to its very end, and each turn that the store has of the
    /// session is in the thread. What the store has of another session, as this one has a copy of it, is
    /// there, and not in this thread for that.
    ///
    /// Only a conversation that lands has this and the next. Of each turn, one of the two comes after its
    /// end, and events of later turns may come before it. That of a turn that an end cut off comes after the
    /// harness has ended. Without a message, one comes at the start where a session is continued, and one
    /// as the last event before [`What::Ended`]; but none then where no message was sent and the harness
    /// wrote no file.
    Kept {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<MessageId>,
        /// Why files that go with the session were not read, such as one of a subagent.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        left_out: Vec<String>,
    },
    /// With a message: the turn that it began is not in the thread, or not known to be. It is looked for
    /// again each time that the session is read, which is after each later turn and at the end, and told as
    /// kept if it is found then. Where the reason has become another, this is told again.
    ///
    /// Without one: the session's file was not read to its very end, or the thread does not take the session.
    NotKept {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<MessageId>,
        why: String,
    },
    /// The harness has ended, and the conversation with it. Nothing comes after it.
    Ended(End),
}

/// A piece of a text, which goes on where the piece before it stopped.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Piece {
    pub text: String,
    /// What the harness calls the text that it is a piece of, if it tells. Where it changes, another begins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Question {
    /// What tells it from the others that are open.
    pub id: String,
    /// What it is about: a `ToolCallUpdate` of the protocol.
    pub call: Value,
    pub options: Vec<Choice>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    /// What the user is shown.
    pub name: String,
    /// What it means, in the word of the protocol: `allow_once`, `allow_always`, `reject_once` or
    /// `reject_always`.
    pub means: String,
}

/// How a turn ended.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// In the word of the protocol, such as `end_turn`, or `cancelled` for one that was stopped.
    Reason(String),
    /// The harness refused the message, or ended, or had not ended when the server did.
    Error(String),
}

/// How the harness of a conversation ended.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct End {
    /// Whether it was told to, by a client or as the server stopped.
    pub is_asked: bool,
    pub how: String,
}
