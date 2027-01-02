//! The conversations that the user has from the page, one for each thread, with Claude Code or Codex.
//! `ai`'s server holds them ([`ai_server::api::conversation`]). Here is what ties each to its thread, for
//! as long as `ai app` runs: whether it has started, what was said in it, and whether a turn runs.
//!
//! - `POST /send` brings a message. It lands in the thread, on the branch that the page shows, or on a new one
//!   where that takes none ([`place`]). Then the answer names the new one, for the page to go to. The first
//!   message starts the conversation, in the session that is open there or in a new one. So does one to
//!   another harness or another branch than those of the conversation, or where that lands no more: that one
//!   is ended first. While a turn of it runs, no message is taken on any branch.
//! - `POST /answer` answers a question for permission.
//! - `POST /stop` stops the turn that runs.
//!
//! They drive a harness and answer for the user, so they are behind the whole [`guard`](super::guard). Inside
//! a session of a harness they refuse, as `ai conversation` does: a program there must do neither.
//!
//! The client of the server waits for its answers, so it is called on threads of their own. One follows the
//! events of each conversation from its start to its end. Each page's stream is told of every change, and
//! then asks what there is to draw ([`Conversations::drawing`]). Once a turn is told as kept, the thread is
//! read on, and a page that has the turn from there shows it no more as a part of the conversation.

mod exchange;
mod page;
mod place;

use std::{
    collections::{HashMap, HashSet},
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use ai_server::{
    api::{
        self, BranchId, ConversationId, LatestSession, MessageId,
        conversation::{Answer, Landing, Message, Start, What},
    },
    client::{Client, Error},
};
use anyhow::{Context, Result, anyhow, bail};
use app_core::{BranchKey, ThreadKey};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::StatusCode,
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::post,
};
use datastar::axum::ReadSignals;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{mpsc::UnboundedSender, watch},
    task::spawn_blocking,
};
use uuid::Uuid;

use self::{
    exchange::{Exchange, Part},
    place::{Ground, Place},
};
pub use self::{
    exchange::{Landed, Said},
    page::{exchange, field, parts, pieces},
};
use super::{address, list::running, reading::segments, tab::Tabs};
use crate::{error, harness::Harness, server, settings_file::Homes};

/// How long the server may take to answer, but where a harness has to start or to end.
const ANSWER: Duration = Duration::from_secs(10);

/// How long a harness may take to start, a while longer than the server gives it.
const START: Duration = Duration::from_secs(90);

/// How long the conversations may take to end when `ai app` stops.
const END: Duration = Duration::from_secs(15);

/// The harnesses to choose from. The first is for a thread whose latest session had another.
const HARNESSES: [Harness; 2] = [Harness::Claude, Harness::Codex];

pub struct Conversations {
    homes: Homes,
    /// Why there are none, where `ai app` runs inside a session of a harness.
    refusal: Option<String>,
    inner: Mutex<Inner>,
    /// Told of every change.
    news: watch::Sender<()>,
    /// Told of each thread that is to be read on: a message was sent to it, or taken back, or its turn is kept.
    said: UnboundedSender<ThreadKey>,
}

#[derive(Default)]
struct Inner {
    /// Of each thread that was read.
    threads: HashMap<ThreadKey, Held>,
    /// The conversations that the server may hold still.
    started: Vec<ConversationId>,
    failures: Count,
    /// `ai app` stops, and starts and sends no more.
    is_closed: bool,
}

/// Numbers the messages that could not be sent.
struct Count {
    /// What tells this start of `ai app` from every other. A page can be left open from an earlier one.
    run: Uuid,
    last: u64,
}

impl Default for Count {
    fn default() -> Count {
        Count {
            run: Uuid::new_v4(),
            last: 0,
        }
    }
}

struct Held {
    /// Where the next conversation works. The error says to the user why that is not known.
    place: Result<Place, String>,
    /// That of the conversation or, where none goes on, the one that the next is to have.
    harness: Harness,
    phase: Phase,
    /// Where the conversation lands, or the last one did.
    landing: Option<Landing>,
    /// Whether a turn runs, as the events tell.
    runs: bool,
    /// The message that is on its way to begin one.
    sends: Option<Message>,
    /// The messages that the server has not said whether it has, as the events may tell still.
    unsure: Vec<Message>,
    /// Whether the turn is to be stopped as soon as it runs.
    is_stopped: bool,
    exchange: Exchange,
    /// Of the messages since the last that was taken, the oldest first.
    failures: Vec<Failure>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// No conversation has started, or the last one has ended.
    None,
    /// It is ended as soon as it has started where [`Held::is_stopped`].
    Starts(ConversationId),
    Lives(ConversationId),
}

/// A message, or more than one, that could not be sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// Of its [`Count`]. With the number it is told from every other, of any thread.
    run: Uuid,
    number: u64,
    why: String,
    /// The message, for the field to have it back.
    text: String,
    /// Where a page went for it.
    went: Option<Went>,
}

/// The way of a page to a branch that was made for a conversation, and was removed as that did not start.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Went {
    to: BranchId,
    /// The branch that it had shown, or the trunk.
    from: Option<BranchId>,
}

/// What the message field shows of a thread's conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// Without it there is no field, and the error stands in its place.
    pub place: Result<Place, String>,
    harness: Harness,
    /// Whether the harness can be chosen.
    is_free: bool,
    /// Whether a turn runs, or is to begin.
    is_in_turn: bool,
    failures: Vec<Failure>,
}

/// What there is to draw of a thread's conversation.
pub struct Drawing {
    pub field: Field,
    /// The parts to draw, each with its place among all.
    parts: Vec<(usize, Part)>,
    /// How many there are in all.
    pub len: usize,
    /// The latest revision of a part.
    pub revision: u64,
}

/// What of a thread's conversations stands under its stored turns on a page: what was said to the branch that
/// it shows, and not what the thread has of that.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Under {
    /// `None` for the trunk, where no conversation lands.
    pub branch: Option<BranchId>,
    /// The messages whose turns are among the stored ones.
    pub kept: HashSet<MessageId>,
}

impl Drawing {
    /// The parts to draw that stand `under` the stored turns.
    pub fn parts_of(&self, under: &Under) -> Vec<(usize, Part)> {
        let is_drawn = |part: &Part| {
            let is_kept = part.of.is_some_and(|of| under.kept.contains(&of));
            part.on.is_some() && part.on == under.branch && !is_kept
        };
        let parts = self.parts.iter().filter(|(_, part)| is_drawn(part));
        parts.cloned().collect()
    }
}

impl Held {
    fn new(place: Result<Place, String>) -> Held {
        Held {
            harness: Held::harness_at(&place),
            place,
            phase: Phase::None,
            landing: None,
            runs: false,
            sends: None,
            unsure: Vec::new(),
            is_stopped: false,
            exchange: Exchange::default(),
            failures: Vec::new(),
        }
    }

    /// The harness to offer first.
    fn harness_at(place: &Result<Place, String>) -> Harness {
        let latest = place.as_ref().ok().map(|p| p.harness);
        let offered = latest.filter(|h| HARNESSES.contains(h));
        offered.unwrap_or(HARNESSES[0])
    }

    /// Why a message from a page that shows the branch `shown` cannot be taken now, if it cannot. `known` is
    /// the last failure that the page has.
    fn takes(&self, known: &Known, shown: Option<BranchId>) -> Result<(), String> {
        self.place.as_ref()?;
        if self.is_in_turn() {
            return Err(match self.goes_on(shown) {
                true => "A turn is running. The message was not sent.",
                false => {
                    "A turn is running on another branch of this thread. The message was not sent. Wait until \
                     that turn has ended, or stop it there."
                }
            }
            .into());
        }
        if self.failures.last().is_some_and(|f| !known.has(f)) {
            // The page would not get back what failed.
            return Err("The message before it was not sent, and neither was this one.".into());
        }
        Ok(())
    }

    fn is_in_turn(&self) -> bool {
        self.runs || self.sends.is_some()
    }

    /// Whether a conversation goes on that lands on the branch `shown`.
    fn goes_on(&self, shown: Option<BranchId>) -> bool {
        self.phase != Phase::None && self.landing.map(|landing| landing.branch) == shown
    }

    /// The message field on a page that shows the branch `shown`. A conversation on another says nothing of it.
    fn field(&self, shown: Option<BranchId>) -> Field {
        let is_in_turn = self.goes_on(shown) && self.is_in_turn();
        Field {
            place: self.place.clone(),
            harness: self.harness,
            is_free: !is_in_turn,
            is_in_turn,
            failures: self.failures.clone(),
        }
    }

    /// Takes in the message `id` of an event: the server has it.
    fn has_come(&mut self, id: MessageId) {
        self.runs = true;
        self.sends.take_if(|m| m.id == id);
        self.unsure.retain(|m| m.id != id);
    }

    /// Has the field tell that `messages`, if there are any, were not sent, and gives them back to it.
    fn fail(&mut self, count: &mut Count, why: String, messages: Vec<Message>) {
        if !messages.is_empty() {
            let texts: Vec<String> = messages.into_iter().map(|m| m.text).collect();
            self.tell(count, why, texts.join("\n\n"), None);
        }
    }

    fn tell(&mut self, count: &mut Count, why: String, text: String, went: Option<Went>) {
        count.last += 1;
        self.failures.push(Failure {
            run: count.run,
            number: count.last,
            why,
            text,
            went,
        });
    }

    /// Whether what is said in the conversation that goes on still gets into the thread, which is as `told`:
    /// its segment is open, or can be opened still, also where that of another session is.
    fn lands(&self, told: &api::Thread) -> bool {
        let Some(landing) = self.landing else {
            return false;
        };
        let branch = told.branches.iter().find(|b| b.id == landing.branch);
        // It may have been deleted.
        branch.is_some_and(|branch| {
            let last = branch.stack.last();
            last.is_some_and(|last| last.is_open && last.id == landing.segment)
                || segments(told).all(|s| s.id != landing.segment)
        })
    }

    /// The conversation has ended, and no event comes any more. What it is not known of then goes back to
    /// the field, whether or not the server had it.
    fn is_over(&mut self) -> Vec<Message> {
        self.phase = Phase::None;
        self.runs = false;
        self.is_stopped = false;
        let mut rest = mem::take(&mut self.unsure);
        rest.extend(self.sends.take());
        rest
    }
}

impl Conversations {
    /// `within` is the harness inside a session of which `ai app` runs, if it does.
    pub fn new(
        homes: Homes,
        news: watch::Sender<()>,
        said: UnboundedSender<ThreadKey>,
        within: Option<Harness>,
    ) -> Conversations {
        Conversations {
            homes,
            refusal: within.map(|harness| {
                format!(
                    "ai app was started inside a session of {harness}, where a program must not drive \
                     another harness. Start it in a terminal of your own to write from here."
                )
            }),
            inner: Mutex::default(),
            news,
            said,
        }
    }

    /// Has `thread` read on.
    fn read_on(&self, thread: &ThreadKey) {
        // It fails where nobody reads threads any more.
        let _ = self.said.send(thread.clone());
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes in the latest session of `thread`, which says where the next conversation works: one that goes on
    /// stays where it is. Each reading of the thread tells it, before any page shows what was read.
    pub fn place(&self, thread: &ThreadKey, latest: Option<&LatestSession>) {
        let place = match &self.refusal {
            Some(why) => Err(why.clone()),
            None => Place::of(latest),
        };
        {
            let mut inner = self.inner();
            let held = inner.threads.entry(thread.clone());
            let held = held.or_insert_with(|| Held::new(place.clone()));
            if held.phase != Phase::None || held.place == place {
                return;
            }
            if held.exchange.len() == 0 {
                held.harness = Held::harness_at(&place);
            }
            held.place = place;
        }
        self.news.send_replace(());
    }

    /// What was said of `thread` from the page.
    pub fn landed(&self, thread: &ThreadKey) -> Vec<Landed> {
        let inner = self.inner();
        let held = inner.threads.get(thread);
        held.map_or_else(Vec::new, |held| held.exchange.landed().to_vec())
    }

    /// What there is to draw of `thread` for a page that has the parts up to the revision `after`, 0 for
    /// none of them, and shows the branch `shown`. `None` for a thread that was not read yet.
    pub fn drawing(
        &self,
        thread: &ThreadKey,
        after: u64,
        shown: Option<BranchId>,
    ) -> Option<Drawing> {
        let inner = self.inner();
        let held = inner.threads.get(thread)?;
        Some(Drawing {
            field: held.field(shown),
            parts: held.exchange.since(after),
            len: held.exchange.len(),
            revision: held.exchange.revision(),
        })
    }

    /// Whether there is something to draw of `thread` for a page that has the parts up to `revision`, and
    /// the message field as `field` shows it, and shows the branch `shown`.
    pub fn has_more(
        &self,
        thread: &ThreadKey,
        revision: u64,
        field: &Field,
        shown: Option<BranchId>,
    ) -> bool {
        let inner = self.inner();
        let held = inner.threads.get(thread);
        held.is_some_and(|h| h.exchange.revision() > revision || h.field(shown) != *field)
    }

    /// Changes what is held of `thread`, and tells the streams.
    fn change<T>(&self, thread: &ThreadKey, change: impl FnOnce(&mut Held) -> T) -> T {
        self.change_all(thread, |held, _| change(held))
    }

    /// [`Self::change`], for what counts the failures too.
    fn change_all<T>(
        &self,
        thread: &ThreadKey,
        change: impl FnOnce(&mut Held, &mut Count) -> T,
    ) -> T {
        let done = {
            let mut inner = self.inner();
            let Inner {
                threads, failures, ..
            } = &mut *inner;
            let held = threads.get_mut(thread);
            let held = held.expect("only a thread that was read has a conversation");
            change(held, failures)
        };
        self.news.send_replace(());
        done
    }

    /// Sends `text` to `harness`, which is the one that the page shows, with the branch `shown`. `known` is the
    /// last failure that the page has. It tells the branch where the message lands. An error says why the
    /// message was not taken. That it was taken and could not be sent is told later, in [`Field::failures`].
    fn send(
        self: &Arc<Self>,
        thread: &ThreadKey,
        harness: Harness,
        text: String,
        known: &Known,
        shown: Option<BranchId>,
    ) -> Result<BranchId, String> {
        let client = || server::client(&self.homes, ANSWER);
        let ground = self.ground(thread, harness, known, shown, client)?;
        let made = ground.as_ref().filter(|g| g.is_new).map(|g| g.landing);
        let sent = self.take(thread, harness, text, known, shown, ground);
        // Another page began a conversation meanwhile.
        if let Some(made) = made
            && sent != Ok(made.branch)
            && let Ok(client) = client()
        {
            let _ = place::remove(&client, made.thread, made.branch, ANSWER);
        }
        sent
    }

    /// Where the conversation is to land that a message to `harness` begins, for which this can make a branch;
    /// `None` where one with that harness goes on that lands on the branch `shown`. Any other is ended first. An
    /// error says why no message is taken.
    fn ground(
        &self,
        thread: &ThreadKey,
        harness: Harness,
        known: &Known,
        shown: Option<BranchId>,
        client: impl FnOnce() -> Result<Client>,
    ) -> Result<Option<Ground>, String> {
        let phase = {
            let inner = self.inner();
            let held = inner.threads.get(thread).ok_or(NOT_OPEN)?;
            held.takes(known, shown)?;
            held.phase
        };
        let found = || {
            let client = client()?;
            let mut told = client.thread(thread.0.parse()?, ANSWER)?;
            if let Phase::Lives(id) | Phase::Starts(id) = phase {
                let inner = self.inner();
                if let Some(held) = inner.threads.get(thread) {
                    // Another page may have sent a message meanwhile, whose turn is not to be ended.
                    if let Err(why) = held.takes(known, shown) {
                        return Ok(Err(why));
                    }
                    if held.goes_on(shown) && held.harness == harness && held.lands(&told) {
                        return Ok(Ok(None));
                    }
                }
                drop(inner);
                self.end_and_wait(thread, &client, id)?;
                // What its harness wrote last can have landed only now, in the place of another session.
                told = client.thread(told.id, ANSWER)?;
            }
            let ground = place::ground(&client, &told, shown, harness, ANSWER)?;
            anyhow::Ok(Ok(Some(ground)))
        };
        found().map_err(|e| format!("The message was not sent. {}", error::line(&e)))?
    }

    /// Ends the conversation `id` of `thread`, and waits until that was told.
    fn end_and_wait(&self, thread: &ThreadKey, client: &Client, id: ConversationId) -> Result<()> {
        match client.end_conversation(id, END) {
            Err(e) if !is_gone(&e) => return Err(e.into()),
            _ => {}
        }
        let limit = Instant::now() + ANSWER;
        loop {
            let phase = self.inner().threads.get(thread).map(|held| held.phase);
            if phase != Some(Phase::Lives(id)) {
                return Ok(());
            }
            if Instant::now() > limit {
                bail!("The conversation before it was told to end, and has not ended.");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Takes in the message, and has it sent: to the conversation that goes on, or to one that begins on
    /// `ground`.
    fn take(
        self: &Arc<Self>,
        thread: &ThreadKey,
        harness: Harness,
        text: String,
        known: &Known,
        shown: Option<BranchId>,
        ground: Option<Ground>,
    ) -> Result<BranchId, String> {
        let message = Message {
            id: MessageId::new(),
            text,
        };
        let (phase, branch, begins) = {
            let mut inner = self.inner();
            if inner.is_closed {
                return Err("ai app is stopping. The message was not sent.".into());
            }
            let held = inner.threads.get_mut(thread).ok_or(NOT_OPEN)?;
            held.takes(known, shown)?;
            let directory = held.place.as_ref()?.directory.clone();
            let phase = held.phase;
            if phase != Phase::None && !held.goes_on(shown) {
                let why = "Another page has just written to another branch of this thread. The message was \
                           not sent.";
                return Err(why.into());
            }
            if phase != Phase::None && held.harness != harness {
                return Err(format!(
                    "Another page has just written to {} in this thread. The message was not sent.",
                    page::called(held.harness)
                ));
            }
            let mut begins = None;
            let mut started = None;
            if phase == Phase::None {
                let Ground {
                    landing,
                    is_new,
                    continues,
                } = ground.ok_or("The conversation has just ended. The message was not sent.")?;
                let id = ConversationId::new();
                held.harness = harness;
                held.phase = Phase::Starts(id);
                held.landing = Some(landing);
                let before = continues.as_ref().map(|its| its.turns.clone());
                held.exchange.begin(landing, before.unwrap_or_default());
                let (session, folder) = continues.map(|its| (its.key, its.directory)).unzip();
                let start = Start {
                    id,
                    harness: harness.name().into(),
                    directory: folder.flatten().unwrap_or(directory),
                    session,
                    landing: Some(landing),
                };
                let went = is_new.then_some(Went {
                    to: landing.branch,
                    from: shown,
                });
                begins = Some((start, went));
                started = Some(id);
            }
            let branch = held.landing.ok_or(NOT_OPEN)?.branch;
            held.sends = Some(message.clone());
            held.is_stopped = false;
            held.failures.clear();
            held.exchange.say(&message, harness, Timestamp::now());
            inner.started.extend(started);
            (phase, branch, begins)
        };
        self.news.send_replace(());
        self.read_on(thread);
        let (own, thread) = (self.clone(), thread.clone());
        thread::spawn(move || match (phase, begins) {
            (_, Some((start, went))) => own.converse(&thread, &start, went, message),
            (Phase::Lives(id) | Phase::Starts(id), None) => {
                let client = own.client();
                let sent = client.and_then(|c| own.pass_on(&thread, &c, id, &message));
                if let Err(e) = sent {
                    own.not_sent(&thread, message, &e, None);
                }
            }
            (Phase::None, None) => unreachable!("it begins on a ground"),
        });
        Ok(branch)
    }

    /// Sends a message to the conversation `id`, which goes on. An error says that the server does not have
    /// it. Where that is not known, the events tell.
    fn pass_on(
        &self,
        thread: &ThreadKey,
        client: &Client,
        id: ConversationId,
        message: &Message,
    ) -> Result<()> {
        match client.send_message(id, message, ANSWER) {
            Ok(_) => Ok(()),
            // It was refused, or there was no connection to send it on.
            Err(
                e @ (Error::Refused { .. }
                | Error::NoServer(_)
                | Error::NotListening { .. }
                | Error::Unreachable { .. }),
            ) => Err(e.into()),
            Err(e) => {
                let why = format!(
                    "It is not known whether this was sent. {}",
                    error::line(&e.into())
                );
                self.change(thread, |held| {
                    // Otherwise an event has told of it meanwhile.
                    if let Some(message) = held.sends.take_if(|m| m.id == message.id) {
                        held.exchange.doubt(message.id, &why);
                        held.unsure.push(message);
                    }
                });
                Ok(())
            }
        }
    }

    /// A client of the server that holds the conversations. One that started only now would hold none.
    fn client(&self) -> Result<Client> {
        running(&self.homes)
    }

    /// Starts a conversation with `message`, and follows it to its end. Where it does not start, the branch to
    /// which the page `went` for it is removed.
    fn converse(&self, thread: &ThreadKey, start: &Start, went: Option<Went>, message: Message) {
        let id = start.id;
        let client = match self.begin(thread, start, &message) {
            Ok(client) => client,
            Err(e) => {
                let is_stopped = self.change(thread, |held| {
                    let phase = mem::replace(&mut held.phase, Phase::None);
                    phase == Phase::Starts(id) && mem::take(&mut held.is_stopped)
                });
                let e = match is_stopped {
                    true => anyhow!("You stopped it before the harness had started."),
                    false => e,
                };
                if let (Some(went), Some(landing)) = (went, start.landing)
                    && let Ok(client) = self.client()
                {
                    // Where the server does not answer either, an empty branch is left.
                    let _ = place::remove(&client, landing.thread, went.to, ANSWER);
                }
                return self.not_sent(thread, message, &e, went);
            }
        };
        match self.follow(thread, &client, id) {
            Ok(()) => self.inner().started.retain(|other| *other != id),
            // It may go on in the server, without this hearing of it, so it is still to be ended.
            Err(e) => self.change_all(thread, |held, failures| {
                let rest = held.is_over();
                let why = "It is not known whether this was sent.";
                for message in &rest {
                    held.exchange.doubt(message.id, why);
                }
                let e = error::line(&e);
                held.exchange.end(format!("The conversation is lost. {e}"));
                let why = "It is not known whether the message was sent.";
                held.fail(failures, why.into(), rest);
            }),
        }
    }

    /// Starts the conversation and sends `message` to it. Where it cannot, no conversation is left.
    fn begin(&self, thread: &ThreadKey, start: &Start, message: &Message) -> Result<Client> {
        let client = server::client(&self.homes, ANSWER)?;
        let begun = || {
            let go_on = |phase| {
                self.change(thread, |held| match held.is_stopped {
                    true => bail!("It was stopped."),
                    false => {
                        held.phase = phase;
                        Ok(())
                    }
                })
            };
            go_on(Phase::Starts(start.id))?;
            client.start_conversation(start, START).map_err(|e| match e {
                // A server that knows of conversations answers so to no start.
                Error::Refused { status, .. } if status == StatusCode::NOT_FOUND => anyhow!(
                    "ai's server is older than this ai, and holds no conversations yet. Restart it: run \
                     `ai server stop`, and send again."
                ),
                e => e.into(),
            })?;
            if let (Some(_), Some(landing)) = (&start.session, start.landing) {
                // The server has read by now what the session said since.
                let told = client.thread(landing.thread, ANSWER)?;
                let segment = segments(&told).find(|s| s.id == landing.segment);
                let turns = segment.into_iter().flat_map(|s| &s.turns);
                let before = turns.map(|turn| turn.id).collect();
                self.change(thread, |held| held.exchange.goes_on_after(before));
            }
            go_on(Phase::Lives(start.id))?;
            self.pass_on(thread, &client, start.id, message)
        };
        let Err(e) = begun() else {
            return Ok(client);
        };
        match client.end_conversation(start.id, ANSWER) {
            Err(other) if !is_gone(&other) => Err(e.context(format!(
                "The conversation that was begun could not be ended either: {other}"
            ))),
            _ => {
                self.inner().started.retain(|id| *id != start.id);
                Err(e)
            }
        }
    }

    /// Takes in the events of the conversation `id` until it has ended.
    fn follow(&self, thread: &ThreadKey, client: &Client, id: ConversationId) -> Result<()> {
        let mut events = client.events(id, 0, ANSWER)?;
        while let Some(event) = events.next()? {
            let has_ended = matches!(event.what, What::Ended(_));
            let is_kept = matches!(&event.what, What::Kept { message, .. } if message.is_some());
            let stops = self.change_all(thread, |held, failures| {
                let mut stops = false;
                match &event.what {
                    What::Message(message) => {
                        held.has_come(message.id);
                        stops = mem::take(&mut held.is_stopped);
                    }
                    What::TurnEnded { .. } => held.runs = false,
                    _ => {}
                }
                held.exchange.take(event, held.harness);
                if has_ended {
                    // The server takes no message after it, and would have told of one before it.
                    let rest = held.is_over();
                    for message in &rest {
                        held.exchange.take_back(message.id);
                    }
                    let why = "The message was not sent. The conversation has ended.";
                    held.fail(failures, why.into(), rest);
                }
                stops
            });
            if is_kept {
                self.read_on(thread);
            }
            if has_ended {
                return Ok(());
            }
            if stops && let Err(e) = self.stop_turn(id) {
                let why = format!("The turn was not stopped. {}", error::line(&e));
                self.change_all(thread, |held, failures| {
                    held.tell(failures, why, String::new(), None)
                });
            }
        }
        bail!("The server stopped telling what comes of it.")
    }

    fn stop_turn(&self, id: ConversationId) -> Result<()> {
        self.client()?.stop_turn(id, ANSWER)?;
        Ok(())
    }

    fn not_sent(
        &self,
        thread: &ThreadKey,
        message: Message,
        e: &anyhow::Error,
        went: Option<Went>,
    ) {
        let why = format!("The message was not sent. {}", error::line(e));
        self.change_all(thread, |held, failures| {
            // Otherwise the end of the conversation has given it back.
            if held.sends.take_if(|m| m.id == message.id).is_some() {
                held.exchange.take_back(message.id);
                held.tell(failures, why, message.text, went);
            }
        });
        self.read_on(thread);
    }

    /// Answers the question at `place` of the exchange with the option of the id `option`.
    fn answer(&self, thread: &ThreadKey, place: usize, option: String) -> Result<()> {
        let (id, question) = {
            let inner = self.inner();
            let held = inner.threads.get(thread).context(NOT_OPEN)?;
            match (held.phase, held.exchange.question(place)) {
                (Phase::Lives(id), Some(question)) => (id, question.to_owned()),
                _ => bail!("The question takes no answer any more."),
            }
        };
        let answer = Answer { question, option };
        self.client()?.answer_question(id, &answer, ANSWER)?;
        Ok(())
    }

    /// Stops the turn that runs, if one does. One that is still to begin is stopped as soon as it runs, and
    /// a conversation that is starting is ended.
    fn stop(&self, thread: &ThreadKey) -> Result<()> {
        let (phase, is_to_begin) = {
            let mut inner = self.inner();
            let held = inner.threads.get_mut(thread).context(NOT_OPEN)?;
            let is_to_begin = held.is_in_turn() && !held.runs;
            held.is_stopped |= is_to_begin;
            (held.phase, is_to_begin)
        };
        match phase {
            Phase::Lives(id) if !is_to_begin => self.stop_turn(id)?,
            Phase::None | Phase::Lives(_) => {}
            // It is ended once its start is answered. This ends it sooner, if the server has it by now.
            Phase::Starts(id) => {
                let _ = self.client().map(|c| c.end_conversation(id, ANSWER));
            }
        }
        Ok(())
    }

    /// Ends every conversation that it started, all at once, and waits until they have. It starts and sends
    /// no more from now on.
    pub fn end(&self) {
        let started = {
            let mut inner = self.inner();
            inner.is_closed = true;
            for held in inner.threads.values_mut() {
                held.is_stopped |= matches!(held.phase, Phase::Starts(_));
            }
            mem::take(&mut inner.started)
        };
        thread::scope(|scope| {
            for id in started {
                scope.spawn(move || {
                    if let Err(e) = self.end_one(id) {
                        let e = error::line(&e);
                        eprintln!("Cannot end the conversation {id}, which may go on: {e}");
                    }
                });
            }
        });
    }

    fn end_one(&self, id: ConversationId) -> Result<()> {
        let limit = Instant::now() + END;
        let client = Client::new(&self.homes.machine)?;
        loop {
            let starts = {
                let inner = self.inner();
                let mut all = inner.threads.values();
                all.any(|held| held.phase == Phase::Starts(id))
            };
            let left = limit.saturating_duration_since(Instant::now());
            let ended = match client.holder() {
                Ok(None) => None,
                // It ends its conversations itself.
                Ok(Some(holder)) if holder.is_stopping => None,
                Ok(Some(_)) => match client.end_conversation(id, left) {
                    Err(e) if is_gone(&e) => None,
                    ended => Some(ended.map(|_| ())),
                },
                Err(e) => Some(Err(e)),
            };
            match ended {
                Some(Ok(())) => return Ok(()),
                // The request to start it may be on its way still.
                _ if starts && !left.is_zero() => thread::sleep(Duration::from_millis(20)),
                Some(Err(e)) => return Err(e.into()),
                None if starts => bail!("It was still starting."),
                None => return Ok(()),
            }
        }
    }
}

/// Whether the server does not hold the conversation that was asked for, or no server runs to hold it.
fn is_gone(e: &Error) -> bool {
    match e {
        // That it does not hold it, or why it could not start.
        Error::NoServer(_) | Error::Refused { .. } => true,
        _ => false,
    }
}

const NOT_OPEN: &str = "This thread is not open. Load the page again.";

const FAILED: &str = "ai app failed. The terminal it runs in says where.";

pub fn routes(tabs: Arc<Tabs>) -> Router<Arc<Tabs>> {
    Router::new()
        .route("/send", post(send))
        .route("/answer", post(answer))
        .route("/stop", post(stop))
        .route_layer(from_fn_with_state(tabs, outside_session))
}

/// Refuses where `ai app` runs inside a session of a harness.
async fn outside_session(State(tabs): State<Arc<Tabs>>, request: Request, next: Next) -> Response {
    match &tabs.conversations().refusal {
        None => next.run(request).await,
        Some(why) => (StatusCode::FORBIDDEN, why.clone()).into_response(),
    }
}

#[derive(Deserialize)]
struct Sent {
    /// The page's tab.
    tab: String,
    /// The address of the thread, as in the two others.
    thread: String,
    harness: String,
    text: String,
    failure: Known,
}

/// The last failure that a page has given back to its field: nothing, and 0, before the first.
#[derive(Deserialize)]
struct Known {
    run: String,
    number: u64,
}

impl Known {
    fn has(&self, failure: &Failure) -> bool {
        self.run == failure.run.to_string() && self.number >= failure.number
    }
}

/// The answer to a message that lands on another branch than the page shows, which is to show it now.
#[derive(Serialize)]
struct Lands {
    /// The address of that branch.
    show: String,
    /// That of what the page shows, for the way back.
    shown: String,
}

/// The address of a branch of `thread`, or of its trunk.
fn address_of(thread: &ThreadKey, branch: Option<BranchId>) -> String {
    let branch = branch.map_or_else(|| address::TRUNK.to_owned(), |id| id.to_string());
    address::of_branch(thread, &BranchKey(branch))
}

async fn send(State(tabs): State<Arc<Tabs>>, ReadSignals(sent): ReadSignals<Sent>) -> Response {
    let harness = sent.harness.parse();
    let Some(harness) = harness.ok().filter(|h| HARNESSES.contains(h)) else {
        return refuse(format!("ai app does not converse with '{}'.", sent.harness));
    };
    let Some(thread) = address::thread(&sent.thread) else {
        return refuse(NOT_OPEN.into());
    };
    let work = move || {
        let shown = tabs.shown(&sent.tab, &thread).ok_or(NOT_OPEN)?;
        let all = tabs.conversations();
        let branch = all.send(&thread, harness, sent.text, &sent.failure, shown)?;
        if shown == Some(branch) {
            return Ok(None);
        }
        // The page asks for it next, and it may be new.
        tabs.has_changed(&thread);
        Ok(Some(Lands {
            show: address_of(&thread, Some(branch)),
            shown: address_of(&thread, shown),
        }))
    };
    match spawn_blocking(work).await {
        Ok(Ok(None)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Ok(Some(lands))) => Json(lands).into_response(),
        Ok(Err(why)) => refuse(why),
        Err(_) => refuse(FAILED.into()),
    }
}

#[derive(Deserialize)]
struct Answered {
    thread: String,
    /// The place of the question among the parts of the exchange.
    question: usize,
    option: String,
}

async fn answer(
    State(tabs): State<Arc<Tabs>>,
    ReadSignals(said): ReadSignals<Answered>,
) -> Response {
    ask(tabs, said.thread, move |all, thread| {
        all.answer(thread, said.question, said.option)
    })
    .await
}

#[derive(Deserialize)]
struct Stopped {
    thread: String,
}

async fn stop(State(tabs): State<Arc<Tabs>>, ReadSignals(said): ReadSignals<Stopped>) -> Response {
    ask(tabs, said.thread, Conversations::stop).await
}

/// The answer to what `does` asks of the server about the thread at the address `thread`.
async fn ask(
    tabs: Arc<Tabs>,
    thread: String,
    does: impl FnOnce(&Conversations, &ThreadKey) -> Result<()> + Send + 'static,
) -> Response {
    let Some(thread) = address::thread(&thread) else {
        return refuse(NOT_OPEN.into());
    };
    match spawn_blocking(move || does(tabs.conversations(), &thread)).await {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e)) => refuse(error::line(&e)),
        Err(_) => refuse(FAILED.into()),
    }
}

fn refuse(why: String) -> Response {
    (StatusCode::CONFLICT, why).into_response()
}

#[cfg(test)]
mod tests {
    use ai_server::{
        Snapshots,
        api::{OnThread, Operation, OperationId, ProjectId, SegmentId, ThreadId, ThreadOperation},
        summaries::Setup,
    };
    use axum::{
        body::Body,
        http::header::{CONTENT_TYPE, COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE},
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::mpsc::unbounded_channel;
    use tower::ServiceExt;

    use crate::app::{guard::Guard, router};

    use super::*;

    /// Two pages show a branch where no turn runs. The one sends a message to another harness, and while the
    /// thread is fetched for it, the turn of the other's begins.
    #[test]
    fn a_turn_that_begins_meanwhile_is_not_ended() {
        let dir = TempDir::new().unwrap();
        let homes = Homes::at(dir.path());
        let snapshots = Snapshots {
            folder: dir.path().join("export"),
            every: Duration::from_secs(24 * 60 * 60),
        };
        let started = ai_server::server::start(&homes.machine, "1.0.0", snapshots, Setup::none());
        let _server = started.unwrap();
        let client = Client::new(&homes.machine).unwrap();
        let (id, branch) = (ThreadId::new(), BranchId::new());
        let new = OnThread::NewThread {
            name: "kiln".into(),
            project: ProjectId::new(),
        };
        let name = String::new();
        let operations = [new, OnThread::StartBranch { branch, name }].map(|operation| {
            Operation::Thread(ThreadOperation {
                id: OperationId::new(),
                thread: id,
                operation,
            })
        });
        client.operate(operations.into(), ANSWER).unwrap();

        let (news, said) = (watch::channel(()).0, unbounded_channel().0);
        let all = Conversations::new(homes, news, said, None);
        let thread = ThreadKey(id.to_string());
        let mut held = Held::new(Ok(Place {
            harness: Harness::Claude,
            directory: dir.path().into(),
        }));
        held.phase = Phase::Lives(ConversationId::new());
        held.landing = Some(Landing {
            thread: id,
            branch,
            segment: SegmentId::new(),
        });
        all.inner().threads.insert(thread.clone(), held);
        let known = Known {
            run: String::new(),
            number: 0,
        };
        let other_sends = || {
            all.change(&thread, |held| held.runs = true);
            Ok(client)
        };
        let ground = all.ground(&thread, Harness::Codex, &known, Some(branch), other_sends);
        let why = ground.err().expect("the message is refused");
        assert_eq!(why, "A turn is running. The message was not sent.");
    }

    /// A request that the page did not make, or that does not bring the cookie, drives no harness. Inside a
    /// session of a harness none does.
    #[tokio::test]
    async fn only_the_page_drives_a_harness() {
        // The page's own comes through, and there is no such thread.
        asked(None, 409, "This thread is not open.").await;
        asked(Some(Harness::Codex), 403, "inside a session of codex").await;
    }

    /// Asks an `ai app` inside a session of `within`. The page's own request is answered with `status` and
    /// what `says`, and every other is refused.
    async fn asked(within: Option<Harness>, status: u16, says: &str) {
        let dir = TempDir::new().unwrap();

        let guard = Guard::new(7424).unwrap();
        let address = guard.address();
        let tabs = Tabs::new(Homes::at(dir.path()), Ok(Vec::new())).within(within);
        let app = router(tabs.into(), guard);
        let own = "http://127.0.0.1:7424";
        let enter = Request::get(address.strip_prefix(own).unwrap())
            .header(HOST, "127.0.0.1:7424")
            .body(Body::empty())
            .unwrap();
        let entered = app.clone().oneshot(enter).await.unwrap();
        assert_eq!(entered.headers()[LOCATION], "/");
        let cookie = entered.headers()[SET_COOKIE].to_str().unwrap();
        let cookie = cookie.split(';').next().unwrap();

        let body = json!({
            "tab": "", "thread": "/threads/thread_1", "harness": "claude", "text": "hi",
            "failure": {"run": "", "number": 0},
            "question": 0, "option": "yes",
        });
        for path in ["/send", "/answer", "/stop"] {
            for (host, origin, site, cookie, is_page) in [
                ("127.0.0.1:7424", own, "same-origin", cookie, true),
                ("127.0.0.1:7424", own, "same-origin", "", false),
                (
                    "127.0.0.1:7424",
                    "https://site.example",
                    "cross-site",
                    cookie,
                    false,
                ),
                (
                    "127.0.0.1:7424",
                    "http://127.0.0.1:80",
                    "same-site",
                    cookie,
                    false,
                ),
                (
                    "site.example:7424",
                    "http://site.example:7424",
                    "same-origin",
                    cookie,
                    false,
                ),
            ] {
                let request = Request::post(path)
                    .header(HOST, host)
                    .header(ORIGIN, origin)
                    .header("sec-fetch-site", site)
                    .header(COOKIE, cookie)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap();
                let answer = app.clone().oneshot(request).await.unwrap();
                let got = answer.status();
                let text = axum::body::to_bytes(answer.into_body(), 1 << 16).await;
                let text = String::from_utf8(text.unwrap().to_vec()).unwrap();
                let about = format!("{path} from {origin} to {host}: {got} {text}");
                match is_page {
                    true => assert!(got == status && text.contains(says), "{about}"),
                    false => assert!(got == 403 && !text.contains(says), "{about}"),
                }
            }
        }
    }
}
