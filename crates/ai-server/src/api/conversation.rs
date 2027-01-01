//! Conversations: each is a harness that the server runs in a directory, a user who writes to it, and
//! what the harness tells meanwhile. They are held in the server's memory alone, and are gone with it. What
//! a harness keeps of its session is the harness's own; by its id another conversation continues it.
//!
//! The client gives the ids of a conversation and of a message, so a request that is sent again is known
//! for what it is, and does nothing more.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ConversationId, MessageId};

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

/// `POST`: ends the conversation, and answers with its [`End`] once the harness has ended. Meanwhile it is
/// [`State::Ending`], and takes no message and no answer. One that is still starting is ended too.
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: ConversationId,
    pub harness: String,
    pub directory: PathBuf,
    /// The harness's own id of the session.
    pub session: String,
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
    /// It was told to end, and its harness has not ended yet.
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
