//! The stream of an open page: it brings the page on as its thread grows.
//!
//! A page asks for it at its own address, with the marks of what it has ([`Marks`]). Datastar closes it while
//! the page is hidden and asks for another when it is shown, so a page that nobody sees is not followed.

use std::{
    convert::Infallible,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use anyhow::{Result, anyhow};
use app_core::ThreadId;
use axum::response::{
    IntoResponse, Response,
    sse::{Event as Sent, KeepAlive, Sse},
};
use datastar::prelude::{PatchElements, PatchSignals};
use maud::{Html, html};
use serde_json::json;
use tokio::{
    sync::{mpsc, watch},
    task::spawn_blocking,
};
use tokio_stream::wrappers::ReceiverStream;

use super::{
    FAILED, Server,
    drawing::{self, Marks, Page, sent},
    kept::Read,
};
use crate::error;

/// The most events of one drawing: the page's, what there is to tell of it, and the signal that ends it.
const EVENTS: usize = drawing::EVENTS + 2;

/// What makes the page of a thread, or nothing if the thread does not have it.
pub trait Draw: Fn(&Read) -> Option<Page> + Send + Sync + 'static {}

impl<D: Fn(&Read) -> Option<Page> + Send + Sync + 'static> Draw for D {}

/// A page that is followed.
struct Following<D> {
    server: Arc<Server>,
    thread: ThreadId,
    draw: D,
    has: Marks,
    /// What the page was told last of why it does not go on. None before it was told anything.
    told: Option<String>,
    /// None if there is no such thread.
    changes: Option<watch::Receiver<()>>,
}

/// Follows `thread` for a page that `draw` makes and that `has` these parts.
pub fn follow(server: Arc<Server>, thread: ThreadId, has: Marks, draw: impl Draw) -> Response {
    let (out, events) = mpsc::channel(EVENTS);
    let following = Following {
        server,
        thread,
        draw,
        has,
        told: None,
        changes: None,
    };
    tokio::spawn(following.say(out));
    Sse::new(ReceiverStream::new(events))
        .keep_alive(KeepAlive::default())
        .into_response()
}

impl<D: Draw> Following<D> {
    /// Sends what is new until the page has closed the stream.
    async fn say(mut self, out: mpsc::Sender<Result<Sent, Infallible>>) {
        // The page has taken all of the last drawing once there is room for another. One that falls behind is
        // sent the latest, and not each on the way to it.
        while let Ok(room) = out.reserve_many(EVENTS).await {
            let made = spawn_blocking(move || {
                let events = self.events();
                (self, events)
            });
            let Ok((following, events)) = made.await else {
                return;
            };
            self = following;
            room.zip(events).for_each(|(place, e)| place.send(Ok(e)));
            let change = async {
                match &mut self.changes {
                    Some(changes) => changes.changed().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                Ok(()) = change => {}
                () = out.closed() => break,
            }
        }
        self.changes = None;
        spawn_blocking(move || self.server.kept.make_room());
    }

    /// What the page is sent so that it shows the thread as it is now: nothing if it does already.
    fn events(&mut self) -> Vec<Sent> {
        let is_first = self.told.is_none();
        // Before the reading, so that what comes during it is seen after it.
        match &mut self.changes {
            Some(changes) => changes.mark_unchanged(),
            None => {
                let dir = self.server.kept.dir(&self.thread);
                self.changes = dir.map(|dir| self.server.watched.watch(&self.thread, dir));
            }
        }
        let made = catch_unwind(AssertUnwindSafe(|| {
            let read = self.server.kept.read(&self.thread)?;
            anyhow::Ok(read.and_then(|read| (self.draw)(&read.get())))
        }));
        let page = made.unwrap_or_else(|_| Err(anyhow!(FAILED)));
        let mut events: Vec<Sent> = Vec::new();
        let told = match page {
            Ok(Some(page)) => {
                let (has, new) = page.since(&self.has);
                self.has = has;
                events.extend(new.into_iter().map(Sent::from));
                String::new()
            }
            Ok(None) => "The thread no longer has this page. It shows what it had.".into(),
            Err(e) => format!("The thread could not be read again: {}", error::line(&e)),
        };
        if self.told.as_ref() != Some(&told) {
            events.push(PatchElements::new(sent(notice(&told))).into());
            self.told = Some(told);
        }
        // With it the drawing is whole. The first one says that the stream has begun, too.
        if is_first || !events.is_empty() {
            let end = PatchSignals::new(json!({ "drawn": true }).to_string());
            events.push(end.into());
        }
        events
    }
}

/// Why the page does not go on, over whatever is on it.
pub fn notice(says: &str) -> Html {
    html! { p.told #told role="status" dir="auto" hidden[says.is_empty()] { (says) } }
}
