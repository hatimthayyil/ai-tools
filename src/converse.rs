//! Conversing with a thread: a message goes to a session of it, and what the session does comes back
//! as it does it. This is the part of `ai app` that a page will stand on; it knows of no page.
//!
//! [`Conversations`] holds one process for each thread that is conversing. [`Conversations::open`]
//! gives the thread's [`Conversation`], and starts its process if there is none: `ai thread resume`,
//! which ends by becoming the harness, so that the session is attached, named and given its
//! instructions as in a terminal. What the harness is told and what it says goes through its
//! [`Wire`](crate::harness::wire::Wire).
//!
//! - **A message is data.** It is written to the process's input, and is on no command line.
//! - **The thread stays the record.** After each turn, however it ended, `ai thread sync` copies the
//!   session into the thread, and [`Event::Stored`] says that the thread has it. Until then what
//!   came is in this memory alone.
//! - **A process is ended by closing its input**, and it then finishes its turn. That is also what
//!   happens when this program ends, in whatever way, as the system closes the input then. None stays
//!   for ever: one that has nothing left to do, or whose turn goes on too long after that, is ended by
//!   a signal ([`Limits::stay`], [`Limits::turn`]), by [`guard`] when this program is gone.
//! - **One process has a session.** `ai thread resume` has it hold the session, so a second one is
//!   refused, also by another server or by this one started again.
//! - **The user's own login pays.** No key and no other provider is passed on from this program, and a
//!   session that would use one all the same is ended before it is sent anything.
//!
//! One message is taken at a time: while a turn runs, another is refused ([`Refused::Busy`]).

mod guard;
mod place;
mod process;
mod state;

use std::{
    collections::HashMap,
    fmt,
    process::Command,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::{Result, anyhow};
use tokio::{sync::watch, time::timeout};
use uuid::Uuid;

pub use self::guard::guard;
use self::state::Inner;
pub use crate::harness::wire::{Answer, Ask, Piece, TurnEnd};
use crate::settings_file::Homes;

/// The most processes there are at once. An idle one takes about 180 MB.
pub const MOST: usize = 3;

/// How long a process is kept that has nothing to do: no turn, no request that waits, and nothing that
/// the assistant left running in the background.
pub const IDLE: Duration = Duration::from_secs(15 * 60);

/// How long a process may stay whose input is closed and whose turn has ended. It can wait there for a
/// command that Claude left in the background, such as a server.
pub const STAY: Duration = Duration::from_secs(30);

/// How long a turn may go on once nobody listens: after the input was closed.
pub const TURN: Duration = Duration::from_secs(10 * 60);

/// How long [`Conversations::open`] waits for the process that is ending to be gone.
const ENDING: Duration = Duration::from_secs(10);

/// How many processes there may be, and for how long.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub most: usize,
    /// How long an idle one is kept.
    pub idle: Duration,
    /// How long one may stay that was told to end and has nothing left to do. After as long again it
    /// is killed, if the signal to end did not end it.
    pub stay: Duration,
    /// How long the turn of one that was told to end may go on.
    pub turn: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            most: MOST,
            idle: IDLE,
            stay: STAY,
            turn: TURN,
        }
    }
}

/// The conversations of a user's threads.
pub struct Conversations {
    homes: Homes,
    ai: Arc<dyn Fn() -> Command + Send + Sync>,
    limits: Limits,
    all: Mutex<All>,
}

#[derive(Default)]
struct All {
    /// By the project's folder and the thread's name; one that has ended stays until the next.
    by_thread: HashMap<(String, String), Conversation>,
    is_closed: bool,
}

impl Conversations {
    /// The conversations of the threads in `homes`. `ai` gives a run of this program, to which the
    /// arguments are added; it must find the same homes.
    pub fn new(homes: Homes, ai: impl Fn() -> Command + Send + Sync + 'static) -> Conversations {
        Conversations::within(Limits::default(), homes, ai)
    }

    /// [`Conversations::new`] within other limits.
    pub fn within(
        limits: Limits,
        homes: Homes,
        ai: impl Fn() -> Command + Send + Sync + 'static,
    ) -> Conversations {
        Conversations {
            homes,
            ai: Arc::new(ai),
            limits,
            all: Mutex::default(),
        }
    }

    /// The conversation with thread `thread` of the project in folder `project` of `~/ai/projects`:
    /// the one that goes on, else one with the thread's newest session, once its process listens. An
    /// error, with nothing left running, when there are as many as there may be ([`Refused::Full`]);
    /// when the thread has no session to continue, or one that runs elsewhere or may; and when the
    /// harness does not start, with its own words.
    ///
    /// It must be called within a tokio runtime, which then runs the conversation.
    pub async fn open(&self, project: &str, thread: &str) -> Result<Conversation> {
        loop {
            let (it, is_new) = self.reserve(project, thread)?;
            if is_new {
                tokio::spawn(process::run(
                    it.0.clone(),
                    process::Of {
                        homes: self.homes.clone(),
                        ai: self.ai.clone(),
                        limits: self.limits,
                        project: project.into(),
                        thread: thread.into(),
                    },
                ));
            }
            match it.0.ready().await {
                Ready::Listens => return Ok(it),
                Ready::Closing => {
                    let process = it.status().process;
                    timeout(ENDING, it.0.until(|s| s.is_over().then_some(())))
                        .await
                        .map_err(|_| {
                            anyhow!(
                                "The process {} had this conversation. It was told to end, and \
                                 finishes its work first. Try again when it has.",
                                process.unwrap_or_default()
                            )
                        })?;
                }
                Ready::Over(end) if is_new || end.why == Why::NotStarted => {
                    return Err(anyhow!("{end}"));
                }
                // It ended just now, so there is room for a new one.
                Ready::Over(_) => {}
            }
        }
    }

    /// The thread's conversation if it has not ended, else a new one in its place, and whether it is
    /// new.
    fn reserve(&self, project: &str, thread: &str) -> Result<(Conversation, bool), Refused> {
        let mut all = self.all();
        if all.is_closed {
            return Err(Refused::AllClosed);
        }
        let all = &mut all.by_thread;
        let key = (project.to_string(), thread.to_string());
        if let Some(it) = all.get(&key).filter(|c| !c.0.inner().is_over()) {
            return Ok((it.clone(), false));
        }
        if all.values().filter(|c| !c.0.inner().is_over()).count() >= self.limits.most {
            return Err(Refused::Full(self.limits.most));
        }
        let it = Conversation(Arc::new(Shared::default()));
        all.insert(key, it.clone());
        Ok((it, true))
    }

    /// The conversation last opened with the thread, if any was, also when it has ended.
    pub fn get(&self, project: &str, thread: &str) -> Option<Conversation> {
        self.all()
            .by_thread
            .get(&(project.to_string(), thread.to_string()))
            .cloned()
    }

    /// Closes every conversation ([`Conversation::close`]), for a server that stops, and opens no more.
    /// It need not wait: each process finishes by itself.
    pub fn close(&self) {
        let mut all = self.all();
        all.is_closed = true;
        for it in all.by_thread.values() {
            it.close();
        }
    }

    fn all(&self) -> MutexGuard<'_, All> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// None goes on without what holds them.
impl Drop for Conversations {
    fn drop(&mut self) {
        self.close();
    }
}

/// A conversation with a session, by one process of its harness. A clone is the same one.
#[derive(Clone)]
pub struct Conversation(Arc<Shared>);

impl Conversation {
    /// Sends `text` as the user's message `id`. One sent before is not sent again, whatever became
    /// of it, unless [`Event::Dropped`] said that it did not reach the conversation; nor is one that the
    /// thread has from an earlier session. In a new process the harness knows the messages that the
    /// earlier ones had of the same session, and says [`Event::KnownBefore`].
    ///
    /// No turn runs then, also when the message never got its answer, as its process died: to have it
    /// answered, it is sent as a new one.
    pub fn send(&self, id: Uuid, text: &str) -> Result<Sent, Refused> {
        self.0.change(|s| s.send(id, text))
    }

    /// Stops the turn that runs. That it has stopped is told as [`TurnEnd::Stopped`]; the process
    /// then takes the next message.
    pub fn stop(&self) -> Result<(), Refused> {
        self.0.change(Inner::stop)
    }

    /// Answers the request `ask` of this turn.
    pub fn answer(&self, ask: &str, answer: &Answer) -> Result<(), Refused> {
        self.0.change(|s| s.answer(ask, answer))
    }

    /// Ends the conversation by closing the process's input. A turn that runs is finished first, within
    /// [`Limits::turn`]; a request that waits is withdrawn, and the harness takes it as refused.
    pub fn close(&self) {
        self.0.change(|s| s.close(Why::Closed));
    }

    pub fn status(&self) -> Status {
        self.0.inner().status()
    }

    /// What happens from the beginning of the present turn, or of the last one while none runs.
    pub fn listen(&self) -> Listener {
        Listener {
            at: self.0.inner().turn_at(),
            news: self.0.news.subscribe(),
            shared: self.0.clone(),
        }
    }
}

/// What became of a message that was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Now,
    /// This conversation had it already, so it was not sent again.
    Before,
}

/// Why something was not done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// There are as many processes as there may be, this many.
    Full(usize),
    /// Every conversation was closed: the server stops.
    AllClosed,
    /// Its process does not listen yet.
    Starting,
    /// The harness would take it as a command, such as `/clear`. What such a one does to the session
    /// is not followed here yet.
    IsCommand,
    /// A turn runs, or waits for an answer.
    Busy,
    /// There is no turn to stop.
    NothingRuns,
    /// No request of that id waits: it was answered, or withdrawn.
    NoSuchAsk,
    /// It asks for the user's words, so to allow it answers nothing.
    IsQuestion,
    /// The process is ending.
    Closing,
    /// It has ended.
    Ended,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Refused::Full(most) => {
                return write!(
                    f,
                    "{most} threads are conversing, the most there may be at once. End one of them, \
                     or wait: one that is idle ends by itself."
                );
            }
            Refused::AllClosed => "ai app is ending.",
            Refused::Starting => "The session is still starting.",
            Refused::IsCommand => {
                "A message that begins with / is a command, and ai app sends none yet. Go on in a \
                 terminal, or begin it with another word."
            }
            Refused::Busy => "A turn is running. Send this when it has ended, or stop it.",
            Refused::NothingRuns => "There is no turn to stop.",
            Refused::NoSuchAsk => "This was answered already, or is no longer asked.",
            Refused::IsQuestion => "This is a question. Answer it with words.",
            Refused::Closing => "This conversation is ending.",
            Refused::Ended => "This conversation has ended.",
        })
    }
}

impl std::error::Error for Refused {}

/// What a conversation is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Its process has not said yet that it listens.
    Starting,
    /// It waits for a message.
    Idle,
    /// A turn runs, or a message waits for its turn.
    Running,
    /// A turn waits for an answer to one of [`Status::asks`].
    Asking,
    Ended(End),
}

/// How a conversation stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: State,
    /// The session, once the harness has named it. A command such as `/clear` changes it.
    pub session: Option<String>,
    /// The permission mode the harness says it is in, by its own name for it.
    pub mode: Option<String>,
    /// The harness's version.
    pub version: Option<String>,
    /// The id of its process, while that runs.
    pub process: Option<u32>,
    /// The number of the present turn, or of the last one. The process's first is 1, and before it
    /// this is 0.
    pub turn: u64,
    /// The requests that wait for an answer.
    pub asks: Vec<Ask>,
    /// What the assistant left running in the background, each in the harness's words, such as a build
    /// or a subagent. A process with any is not idle, though it takes messages in [`State::Idle`].
    pub background: Vec<String>,
    /// Whether it takes nothing more and ends once its turn does.
    pub is_closing: bool,
}

/// Something that happened in a conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A turn began. One can begin that no message did: Claude goes on when a command it left in the
    /// background ends.
    Began { turn: u64 },
    /// The message was taken into the conversation. When a conversation ends and has said neither this
    /// nor what else became of a message, it is not known: sent again to the next one, under the same
    /// id, it runs a turn only if the session does not have it.
    Taken { message: Uuid },
    /// The session had the message already, from an earlier process, and no turn runs for it.
    KnownBefore { message: Uuid },
    /// The message was dropped before it reached the conversation. It can be sent again.
    Dropped { message: Uuid },
    /// Something of the turn.
    Piece(Piece),
    /// The turn waits for an answer.
    Asks(Ask),
    /// The request waits no longer: it was answered, or the turn went on or ended without.
    NoLongerAsks { ask: String },
    /// The turn ended.
    TurnEnded { turn: u64, how: TurnEnd },
    /// The thread has what was said in the turn.
    Stored { turn: u64 },
    /// The thread does not have all of it, and why. A later sync may bring the rest.
    NotStored { turn: u64, why: String },
    /// What the assistant left running in the background has changed, to this.
    Background { running: Vec<String> },
    /// The harness said something ai cannot read, or refused something; or a warning came as it started.
    Trouble(String),
    /// The conversation ended. Only what became of its last turn in the thread can follow.
    Ended(End),
    /// Whoever listens fell behind by more than a turn, and what was between is no longer here. The
    /// thread has it.
    Missed,
}

/// How a conversation ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    pub why: Why,
    /// Whether that cut a turn short.
    pub is_cut: bool,
    /// The process's last words on its error output, or why it did not start; empty if there are
    /// none.
    pub said: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It never listened.
    NotStarted,
    /// It had nothing to do for as long as there may be.
    Idle,
    /// [`Conversation::close`].
    Closed,
    /// The process ended by itself, or was killed: how, as the system tells it.
    Died(String),
    /// The process took no input or gave no output any more, so it was ended.
    PipeClosed,
    /// It was told to end, its turn was over, and it was still there this long after. A signal ended it,
    /// and what it had left in the background with it, unless it had to be killed.
    Stayed(Duration),
    /// It was told to end, and its turn went on for longer than this. A signal ended it.
    TurnTooLong(Duration),
}

impl fmt::Display for End {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let turn = if self.is_cut {
            " before its turn did"
        } else {
            ""
        };
        match &self.why {
            Why::NotStarted if !self.said.is_empty() => return f.write_str(&self.said),
            Why::NotStarted => write!(f, "The session did not start.")?,
            Why::Idle => write!(f, "The session ended, as it had nothing to do.")?,
            Why::Closed => write!(f, "The session was ended.")?,
            Why::Died(how) => write!(f, "The session's process ended{turn}: {how}.")?,
            Why::PipeClosed => write!(
                f,
                "The session's process closed its input or its output{turn}, so it was ended."
            )?,
            Why::Stayed(stay) => write!(
                f,
                "The session's process had nothing left to do, but was still there {} seconds after \
                 it was told to end, so it was stopped.",
                stay.as_secs()
            )?,
            Why::TurnTooLong(turn) => write!(
                f,
                "The session's turn went on for {} minutes after the session was told to end, so it \
                 was stopped.",
                turn.as_secs() / 60
            )?,
        }
        match self.said.as_str() {
            "" => Ok(()),
            said => write!(f, " It said: {said}"),
        }
    }
}

/// What happens in a conversation, for one who listens. Any number can.
pub struct Listener {
    /// The number of the next event.
    at: u64,
    news: watch::Receiver<()>,
    shared: Arc<Shared>,
}

impl Listener {
    /// The next event, once there is one; `None` when the conversation has ended and nothing more
    /// comes. Dropping the future loses nothing.
    pub async fn next(&mut self) -> Option<Arc<Event>> {
        loop {
            self.news.mark_unchanged();
            {
                let inner = self.shared.inner();
                match inner.event(self.at) {
                    Ok(Some(event)) => {
                        self.at += 1;
                        return Some(event);
                    }
                    Ok(None) if inner.is_finished() => return None,
                    Ok(None) => {}
                    Err(first) => {
                        self.at = first;
                        return Some(Arc::new(Event::Missed));
                    }
                }
            }
            // It fails only once no one can change the conversation, and `shared` holds that.
            self.news.changed().await.ok()?;
        }
    }
}

/// A conversation, as those who use it and the task that runs its process share it.
#[derive(Default)]
struct Shared {
    inner: Mutex<Inner>,
    /// Told of every change.
    news: watch::Sender<()>,
}

/// How the wait for a process to listen came out.
enum Ready {
    Listens,
    /// It listened, and is ending.
    Closing,
    Over(End),
}

impl Shared {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let done = change(&mut self.inner());
        self.news.send_replace(());
        done
    }

    /// Waits until `is` gives something.
    async fn until<T>(&self, is: impl Fn(&Inner) -> Option<T>) -> T {
        let mut news = self.news.subscribe();
        loop {
            news.mark_unchanged();
            if let Some(it) = is(&self.inner()) {
                return it;
            }
            news.changed().await.expect("self holds the sender");
        }
    }

    async fn ready(&self) -> Ready {
        self.until(|s| match s.status() {
            Status {
                state: State::Ended(end),
                ..
            } => Some(Ready::Over(end)),
            Status {
                state: State::Starting,
                ..
            } => None,
            Status {
                is_closing: true, ..
            } => Some(Ready::Closing),
            _ => Some(Ready::Listens),
        })
        .await
    }
}
