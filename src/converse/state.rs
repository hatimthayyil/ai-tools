//! What is known of one conversation, and how a caller's wish and a process's news change it. It
//! writes to the process through a queue and otherwise does nothing: [`super::process`] acts.

use std::{collections::HashSet, sync::Arc, time::Duration};

use tokio::{sync::mpsc::UnboundedSender, time::Instant};
use uuid::Uuid;

use super::{Answer, Ask, End, Event, Limits, Piece, Refused, Sent, State, Status, TurnEnd, Why};
use crate::harness::wire::{News, Wire};

/// One conversation.
#[derive(Default)]
pub struct Inner {
    /// Once its process runs.
    wire: Option<Box<dyn Wire>>,
    /// To the process's input, until that is closed.
    to: Option<UnboundedSender<String>>,
    is_ready: bool,
    session: Option<String>,
    mode: Option<String>,
    version: Option<String>,
    process: Option<u32>,
    /// The number of the last turn that began.
    turn: u64,
    /// The turn that runs.
    open: Option<Open>,
    /// Every message this process was sent, but one that was dropped, and what the thread has of
    /// earlier sessions.
    sent: HashSet<Uuid>,
    /// The message that was sent last, until its turn is over.
    pending: Option<Pending>,
    asks: Vec<Ask>,
    background: Vec<String>,
    /// Since when it has nothing to do: no turn runs, and nothing in the background.
    idle_since: Option<Instant>,
    /// Why its input was closed.
    closing: Option<Why>,
    /// When it was, and when the last turn ended.
    closed_at: Option<Instant>,
    turn_ended_at: Option<Instant>,
    end: Option<End>,
    is_finished: bool,
    /// What happened in the last two turns, and since; the number of the first of them, and of the
    /// first of the last turn.
    events: Vec<Arc<Event>>,
    first: u64,
    turn_at: u64,
}

/// A turn that runs.
#[derive(Default)]
struct Open {
    /// The entry of the last piece of it that the thread keeps.
    last: Option<String>,
    /// Whether more text came after that piece than any whole one has.
    is_mid_text: bool,
    /// The message that is in it.
    message: Option<Uuid>,
}

struct Pending {
    id: Uuid,
    /// Whether the process said it while no turn ran: just before its turn, or as one that the
    /// session had.
    is_said: bool,
    /// Whether it is in the turn that runs.
    is_taken: bool,
}

/// A turn that ended, for the thread to be given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToStore {
    pub turn: u64,
    pub session: Option<String>,
    /// The entry that the thread has once it has all of the turn: the last piece's, else the
    /// message's; `None` for a turn that has neither.
    pub last: Option<String>,
    /// Whether it ended within a text, which the session does not have then.
    pub is_mid_text: bool,
}

/// What a line of the process's had for whoever runs it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Heard {
    pub to_store: Vec<ToStore>,
    /// Why the process will not listen.
    pub not_ready: Option<String>,
}

impl Inner {
    pub fn status(&self) -> Status {
        Status {
            state: match &self.end {
                Some(end) => State::Ended(end.clone()),
                None if !self.is_ready => State::Starting,
                None if !self.asks.is_empty() => State::Asking,
                None if self.open.is_some() || self.pending.is_some() => State::Running,
                None => State::Idle,
            },
            session: self.session.clone(),
            mode: self.mode.clone(),
            version: self.version.clone(),
            process: self.process.filter(|_| self.end.is_none()),
            turn: self.turn,
            asks: self.asks.clone(),
            background: self.background.clone(),
            is_closing: self.closing.is_some(),
        }
    }

    pub fn turn_at(&self) -> u64 {
        self.turn_at
    }

    /// Whether the conversation has ended, and with it its process.
    pub fn is_over(&self) -> bool {
        self.end.is_some()
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn is_finished(&self) -> bool {
        self.is_finished
    }

    /// The event of number `at`, or `None` when it has not happened yet; the number of the first that
    /// is still here when that one is not.
    pub fn event(&self, at: u64) -> Result<Option<Arc<Event>>, u64> {
        let place = at.checked_sub(self.first).ok_or(self.first)?;
        Ok(self.events.get(place as usize).cloned())
    }

    fn tell(&mut self, event: Event) {
        self.events.push(Arc::new(event));
    }

    /// Queues `line` for the process's input, if that is open. That the process closed it is told by
    /// whoever writes there.
    fn write(&self, line: String) {
        if let Some(to) = &self.to {
            let _ = to.send(line);
        }
    }

    // What a caller wishes.

    /// The wire, for a wish; an error when the process takes none.
    fn listening(&self) -> Result<&dyn Wire, Refused> {
        if self.end.is_some() {
            return Err(Refused::Ended);
        }
        if self.closing.is_some() {
            return Err(Refused::Closing);
        }
        let wire = self.wire.as_deref().filter(|_| self.is_ready);
        wire.ok_or(Refused::Starting)
    }

    pub fn send(&mut self, id: Uuid, text: &str) -> Result<Sent, Refused> {
        let wire = self.listening()?;
        if self.sent.contains(&id) {
            return Ok(Sent::Before);
        }
        if wire.is_command(text) {
            return Err(Refused::IsCommand);
        }
        if self.status().state != State::Idle {
            return Err(Refused::Busy);
        }
        self.write(wire.message(id, text));
        self.sent.insert(id);
        self.pending = Some(Pending {
            id,
            is_said: false,
            is_taken: false,
        });
        self.settle_idle();
        Ok(Sent::Now)
    }

    pub fn stop(&mut self) -> Result<(), Refused> {
        let wire = self.listening()?;
        if self.open.is_none() && self.pending.is_none() {
            return Err(Refused::NothingRuns);
        }
        self.write(wire.stop());
        Ok(())
    }

    pub fn answer(&mut self, ask: &str, answer: &Answer) -> Result<(), Refused> {
        let wire = self.listening()?;
        let at = self.asks.iter().position(|a| a.id == ask);
        let at = at.ok_or(Refused::NoSuchAsk)?;
        if self.asks[at].is_question && *answer == Answer::AllowOnce {
            return Err(Refused::IsQuestion);
        }
        self.write(wire.answer(&self.asks[at], answer));
        self.withdraw(at);
        Ok(())
    }

    /// Closes the process's input, once what was written before is there. The first reason stays.
    pub fn close(&mut self, why: Why) {
        self.to = None;
        if self.end.is_none() && self.closing.is_none() {
            self.closing = Some(why);
            self.closed_at = Some(Instant::now());
            // None can be answered any more.
            self.withdraw_all();
        }
    }

    /// When the process is to be ended by a signal, and why, once its input is closed. A turn that
    /// begins after that, as one does when a background command ends, makes it no later than
    /// `limits.turn` allows.
    pub fn overstays(&self, limits: &Limits) -> Option<(Instant, Why)> {
        let closed = self.closed_at?;
        let last = (closed + limits.turn, Why::TurnTooLong(limits.turn));
        if self.open.is_some() && self.closing != Some(Why::PipeClosed) {
            return Some(last);
        }
        let idle = self.turn_ended_at.map_or(closed, |at| at.max(closed));
        let stay = (idle + limits.stay, Why::Stayed(limits.stay));
        Some(if stay.0 < last.0 { stay } else { last })
    }

    /// Closes the input of a process that has been idle for `idle`; one that was sent a message just
    /// now is not.
    pub fn close_idle(&mut self, idle: Duration) {
        if self.idle_since.is_some_and(|i| i.elapsed() >= idle) {
            self.close(Why::Idle);
        }
    }

    // What becomes of the process.

    /// The process `id` runs, and the thread has the entries `known` of earlier sessions. Until it says
    /// that it listens, nothing is sent to it but the question.
    pub fn runs(
        &mut self,
        id: u32,
        wire: Box<dyn Wire>,
        to: UnboundedSender<String>,
        known: HashSet<Uuid>,
    ) {
        self.process = Some(id);
        self.sent = known;
        let hello = wire.hello();
        self.wire = Some(wire);
        // Closed before it ran, it is not asked: `to` is dropped, which closes the input.
        if self.closing.is_none() {
            self.to = Some(to);
            self.write(hello);
        }
    }

    /// Takes in `line`, a line of the process's output.
    pub fn hear(&mut self, line: &str) -> Heard {
        let mut heard = Heard::default();
        let news = self.wire.as_mut().map(|w| w.read(line));
        for one in news.into_iter().flatten() {
            self.hear_one(one, &mut heard);
        }
        self.settle_idle();
        heard
    }

    fn hear_one(&mut self, news: News, heard: &mut Heard) {
        match news {
            News::Ready => self.is_ready = true,
            News::NotReady(why) => heard.not_ready = Some(why),
            News::Session(session) => self.session = Some(session),
            News::Mode(mode) => self.mode = Some(mode),
            News::Version(version) => self.version = Some(version),
            News::Background(running) => {
                if running != self.background {
                    self.background = running.clone();
                    self.tell(Event::Background { running });
                }
            }
            News::Began => self.begin(),
            News::Taken(id) => {
                if let Some(p) = self.pending.as_mut().filter(|p| p.id == id) {
                    p.is_said = true;
                    self.take_message();
                }
            }
            News::Settled(id) => {
                if self.take_pending(id).is_some_and(|p| !p.is_taken) {
                    self.tell(Event::KnownBefore { message: id });
                }
            }
            News::Dropped(id) => {
                if self.take_pending(id).is_some_and(|p| !p.is_taken) {
                    self.sent.remove(&id);
                    self.tell(Event::Dropped { message: id });
                }
            }
            News::Piece(piece) => self.piece(piece),
            // It begins no turn: a subagent in the background can ask when none runs.
            News::Asks(ask) => {
                if self.closing.is_none() && !self.asks.iter().any(|a| a.id == ask.id) {
                    self.asks.push(ask.clone());
                    self.tell(Event::Asks(ask));
                }
            }
            News::Withdrawn(id) => {
                if let Some(at) = self.asks.iter().position(|a| a.id == id) {
                    self.withdraw(at);
                }
            }
            News::Ended(how) => heard.to_store.extend(self.end_turn(how)),
            News::Trouble(what) => self.tell(Event::Trouble(what)),
            News::Reply(line) => self.write(line),
        }
    }

    /// The pending message, taken out, if it is `id` and its turn does not run. While that runs, its
    /// end settles the message.
    fn take_pending(&mut self, id: Uuid) -> Option<Pending> {
        self.pending
            .take_if(|p| p.id == id && !(p.is_taken && self.open.is_some()))
    }

    /// A turn runs from now on, if none does.
    fn begin(&mut self) {
        if self.open.is_some() {
            return;
        }
        self.open = Some(Open::default());
        self.turn += 1;
        // The turn before this one stays for whoever is still at it.
        self.events.drain(..(self.turn_at - self.first) as usize);
        self.first = self.turn_at;
        self.turn_at = self.first + self.events.len() as u64;
        self.tell(Event::Began { turn: self.turn });
        self.take_message();
    }

    /// The message that was sent is part of the turn, once the process has said it and a turn runs.
    fn take_message(&mut self) {
        let is_open = self.open.is_some();
        let taken = |p: &&mut Pending| is_open && p.is_said && !p.is_taken;
        if let Some(p) = self.pending.as_mut().filter(taken) {
            p.is_taken = true;
            let message = p.id;
            if let Some(open) = &mut self.open {
                open.message.get_or_insert(message);
            }
            self.tell(Event::Taken { message });
        }
    }

    fn piece(&mut self, piece: Piece) {
        if let Piece::Notice(_) = piece {
            return self.tell(Event::Piece(piece));
        }
        self.begin();
        let open = self.open.get_or_insert_default();
        match &piece {
            Piece::Text(_) => open.is_mid_text = true,
            Piece::Said { entry, .. } => {
                open.is_mid_text = false;
                open.last = Some(entry.clone());
            }
            Piece::Called { entry, .. } | Piece::Returned { entry, .. } => {
                open.last = Some(entry.clone());
            }
            Piece::Notice(_) => {}
        }
        self.tell(Event::Piece(piece));
    }

    /// Takes the request at `at` from those that wait.
    fn withdraw(&mut self, at: usize) {
        let ask = self.asks.remove(at).id;
        self.tell(Event::NoLongerAsks { ask });
    }

    fn withdraw_all(&mut self) {
        while !self.asks.is_empty() {
            self.withdraw(0);
        }
    }

    /// The turn that runs has ended, and what is to be stored of it.
    fn end_turn(&mut self, how: TurnEnd) -> Option<ToStore> {
        self.withdraw_all();
        if self.pending.as_ref().is_some_and(|p| p.is_taken) {
            self.pending = None;
        }
        let open = self.open.take()?;
        self.turn_ended_at = Some(Instant::now());
        self.tell(Event::TurnEnded {
            turn: self.turn,
            how,
        });
        Some(ToStore {
            turn: self.turn,
            session: self.session.clone(),
            last: open.last.or(open.message.map(|m| m.to_string())),
            is_mid_text: open.is_mid_text,
        })
    }

    /// Notes since when it has nothing to do, or that it has.
    fn settle_idle(&mut self) {
        match self.status().state {
            State::Idle if self.background.is_empty() => {
                _ = self.idle_since.get_or_insert_with(Instant::now)
            }
            _ => self.idle_since = None,
        }
    }

    /// Since when it has nothing to do, while that is so and it takes messages.
    pub fn idle_since(&self) -> Option<Instant> {
        self.idle_since.filter(|_| self.closing.is_none())
    }

    pub fn is_starting(&self) -> bool {
        !self.is_ready && self.end.is_none()
    }

    pub fn trouble(&mut self, what: String) {
        self.tell(Event::Trouble(what));
    }

    pub fn stored(&mut self, turn: u64, stored: Result<(), String>) {
        self.tell(match stored {
            Ok(()) => Event::Stored { turn },
            Err(why) => Event::NotStored { turn, why },
        });
    }

    /// The conversation has ended, and its process is gone, with `said` on its error output: for the
    /// reason its input was closed, if ai closed it, else for `why`. `forced` is why a signal ended it,
    /// if one did. What is to be stored of a turn that was cut.
    pub fn over(&mut self, why: Why, forced: Option<Why>, said: String) -> Option<ToStore> {
        if self.end.is_some() {
            return None;
        }
        self.to = None;
        let is_cut = self.open.is_some();
        let why = match (self.closing.take(), forced) {
            _ if !self.is_ready => Why::NotStarted,
            (Some(Why::PipeClosed), _) => Why::PipeClosed,
            (_, Some(forced)) => forced,
            // Closing the input cuts no turn short, so one that was cut had another reason.
            (Some(ours), None) if !is_cut => ours,
            _ => why,
        };
        let to_store = self.end_turn(TurnEnd::Cut);
        self.idle_since = None;
        let end = End { why, is_cut, said };
        self.end = Some(end.clone());
        self.tell(Event::Ended(end));
        to_store
    }

    pub fn finished(&mut self) {
        self.is_finished = true;
    }
}
