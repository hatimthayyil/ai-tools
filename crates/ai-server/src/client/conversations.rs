use std::time::Duration;

use axum::http::{Method, Request, header::HOST};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use tokio::time::timeout;

use super::{Client, Error, refused};
use crate::api::{
    ConversationId,
    conversation::{
        self as api, Answer, Conversation, Conversations, End, Event, Message, Sent, Start,
    },
};

impl Client {
    /// Starts a conversation, and waits until the harness has opened its session, which takes seconds. One
    /// that has not within a minute is ended, which can take some seconds more, and is an error. Before that, a
    /// session to continue in a conversation that lands is read, however long it takes. It is safe
    /// to ask again with the same [`Start`] where no answer came.
    pub fn start_conversation(
        &self,
        start: &Start,
        limit: Duration,
    ) -> Result<Conversation, Error> {
        self.post(api::CONVERSATIONS, start, limit)
    }

    /// The conversations that live.
    pub fn conversations(&self, limit: Duration) -> Result<Vec<Conversation>, Error> {
        let Conversations { conversations } = self.get(api::CONVERSATIONS, limit)?;
        Ok(conversations)
    }

    /// Sends the harness a message. What comes of it is told by [`Client::events`]. It is safe to ask again
    /// with the same [`Message`] where no answer came.
    pub fn send_message(
        &self,
        id: ConversationId,
        message: &Message,
        limit: Duration,
    ) -> Result<Sent, Error> {
        self.post(&of(id, api::MESSAGES), message, limit)
    }

    /// Answers a question for permission.
    pub fn answer_question(
        &self,
        id: ConversationId,
        answer: &Answer,
        limit: Duration,
    ) -> Result<Conversation, Error> {
        self.post(&of(id, api::ANSWERS), answer, limit)
    }

    /// Has the harness stop the turn that runs, if one does, and does not wait for it.
    pub fn stop_turn(&self, id: ConversationId, limit: Duration) -> Result<Conversation, Error> {
        self.post(&of(id, api::STOP_TURN), &(), limit)
    }

    /// Ends a conversation, and waits until its harness has ended, which can take some seconds, and its
    /// session is read for the last time where it lands.
    pub fn end_conversation(&self, id: ConversationId, limit: Duration) -> Result<End, Error> {
        self.post(&of(id, api::END), &(), limit)
    }

    /// The events of a conversation after the number `after`, 0 for all: those that were, and then those
    /// that come. The answer is to begin within `limit`.
    pub fn events(
        &self,
        id: ConversationId,
        after: u64,
        limit: Duration,
    ) -> Result<Events<'_>, Error> {
        let path = format!("{}?after={after}", of(id, api::EVENTS));
        let request = Request::builder()
            .method(Method::GET)
            .uri(path)
            .header(HOST, "ai")
            .body(Full::default())
            .expect("an id and a number can stand in a path as they are");
        let begun = async {
            let (head, body) = self.begin(request).await?.into_parts();
            match head.status.is_success() {
                true => Ok(body),
                false => Err(refused(head.status, &body.collect().await?.to_bytes())),
            }
        };
        let body = self
            .runtime
            .block_on(async { timeout(limit, begun).await })
            .unwrap_or_else(|_| Err(self.not_serving(Some(Error::TimedOut(limit)))))?;
        Ok(Events {
            client: self,
            body,
            read: Vec::new(),
        })
    }
}

fn of(id: ConversationId, path: &str) -> String {
    format!("{}/{id}/{path}", api::CONVERSATIONS)
}

/// The events of a conversation, as they come.
pub struct Events<'a> {
    client: &'a Client,
    body: Incoming,
    /// What has come of the lines that are not yet told.
    read: Vec<u8>,
}

impl Events<'_> {
    /// The next one, which may be long in coming. None once the conversation has ended.
    #[expect(clippy::should_implement_trait, reason = "one that fails ends it")]
    pub fn next(&mut self) -> Result<Option<Event>, Error> {
        loop {
            if let Some(end) = self.read.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.read.drain(..=end).collect();
                let event = serde_json::from_slice(&line).map_err(Error::Unreadable)?;
                return Ok(Some(event));
            }
            let Some(frame) = self.client.runtime.block_on(self.body.frame()) else {
                return Ok(None);
            };
            let piece: Option<Bytes> = frame?.into_data().ok();
            self.read.extend_from_slice(&piece.unwrap_or_default());
        }
    }
}
