//! The conversations that the server holds. Each has a harness of its own, driven through the Agent Client
//! Protocol ([`ai_acp`]), and a task that takes in what the harness tells, from its start to its end.
//!
//! An event is kept as the line that clients are sent, in memory and for as long as the server runs, also
//! after the conversation has ended. Of one that lands in a thread, the store has what was said too
//! ([`landing`]).

mod earlier;
mod landing;

use std::{
    collections::HashMap,
    convert::Infallible,
    pin::pin,
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ai_acp::{
    Agent, Permission, Session,
    schema::{ContentBlock, ContentChunk, Implementation, SessionNotification, SessionUpdate},
};
use anyhow::anyhow;
use axum::body::Bytes;
use futures_util::{Stream, stream};
use jiff::Timestamp;
use serde_json::Value;
use tokio::{
    join, select,
    sync::{mpsc, watch},
    time::{Instant, sleep, timeout, timeout_at},
};

use crate::{
    api::{
        ConversationId, MessageId, NewSession,
        conversation::{
            self as api, Answer, Choice, End, Message, Outcome, Piece, Question, Sent, Start, What,
        },
    },
    server::FINISHING,
};

pub(crate) use self::landing::Ground;
use self::landing::{GIVEN_UP, Progress};

/// How long a harness may take to start and to open its session.
const START: Duration = Duration::from_secs(60);

/// How long a server that stops waits for the harnesses to end: most of what it takes at all, so that
/// the readers of events have [`LAST`] after it.
const HARNESSES: Duration = FINISHING.saturating_sub(Duration::from_millis(1500));

/// How long a server that stops lets the sessions of its conversations be read. It leaves a read the time to
/// end after the piece that it is at, and its conversation the time to tell of it.
const READS: Duration = HARNESSES.saturating_sub(Duration::from_millis(1500));

/// How long a reader of events may take nothing once the conversation has ended.
const LAST: Duration = Duration::from_secs(1);

/// How many bytes of events a reader is given at once, and a line more.
const PIECE: usize = 64 << 10;

/// What makes the command that starts a harness, by the name of it: a program that speaks the protocol.
type Make = dyn Fn(&str) -> anyhow::Result<Command> + Send + Sync;

/// The harnesses that a server can converse with.
pub struct Harnesses(Box<Make>);

impl Harnesses {
    /// `make` gives the command that starts a harness, by the name of it: a program that speaks the
    /// protocol, run in the server's environment. The server adds the directory. The error says to the user
    /// why there is none. It is called each time, as what is installed can change.
    pub fn new(
        make: impl Fn(&str) -> anyhow::Result<Command> + Send + Sync + 'static,
    ) -> Harnesses {
        Harnesses(Box::new(make))
    }

    /// That of a server that holds no conversation.
    pub fn none() -> Harnesses {
        Harnesses::new(|_| Err(anyhow!("This server was started without harnesses.")))
    }
}

/// Why something that was asked of a conversation was not done.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error("The server holds no conversation {0}.")]
    Missing(ConversationId),
    /// It can never be done as it was asked.
    #[error("{0}")]
    Wrong(String),
    /// It cannot be done as things are.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Failed(String),
}

pub struct Conversations {
    harnesses: Arc<Harnesses>,
    ground: Arc<Ground>,
    /// What a harness is told of who starts it.
    client: Implementation,
    all: Mutex<All>,
    /// That the server waits for no reader of events any more.
    is_shut: Arc<watch::Sender<bool>>,
}

#[derive(Default)]
struct All {
    /// In the order of their starts.
    conversations: Vec<Arc<Conversation>>,
    /// The server stops, and starts no more.
    is_closed: bool,
}

impl Conversations {
    pub(crate) fn new(harnesses: Harnesses, ground: Ground, version: &str) -> Conversations {
        Conversations {
            harnesses: Arc::new(harnesses),
            ground: Arc::new(ground),
            client: Implementation::new("ai", version),
            all: Mutex::default(),
            is_shut: Arc::new(watch::Sender::new(false)),
        }
    }

    fn all(&self) -> MutexGuard<'_, All> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts one, and tells of it once its session is open. Once it has started, it goes on when the future is
    /// dropped.
    pub(crate) async fn start(&self, start: Start) -> Result<api::Conversation, Error> {
        if !start.directory.is_absolute() {
            let error = format!("{} is not an absolute path.", start.directory.display());
            return Err(Error::Wrong(error));
        }
        let open = match start.landing {
            Some(landing) if start.session.is_none() => self.ground.open_on(landing).await,
            _ => None,
        };
        let conversation = self.started(start, open)?;
        let opened = conversation.until(|inner| match &inner.phase {
            Phase::Starts => None,
            _ => Some(inner.session().and_then(|_| conversation.told(inner))),
        });
        opened.await
    }

    /// The conversation that `start` asks for, which may be one that it asked for before. If it has a new
    /// session, that is to take the place of the session `open`.
    fn started(&self, start: Start, open: Option<NewSession>) -> Result<Arc<Conversation>, Error> {
        let mut all = self.all();
        if all.is_closed {
            return Err(Error::Refused("The server is stopping.".into()));
        }
        // One that could not start leaves its id free.
        all.conversations
            .retain(|c| c.start.id != start.id || !matches!(c.inner().phase, Phase::Failed(_)));
        if let Some(known) = all.conversations.iter().find(|c| c.start.id == start.id) {
            return match known.start == start {
                true => Ok(known.clone()),
                false => Err(Error::Refused(format!(
                    "There is a conversation {} that was started otherwise.",
                    start.id
                ))),
            };
        }
        if let Some(session) = &start.session
            && let Some(other) = all
                .conversations
                .iter()
                .find(|c| c.holds(&start.harness, session))
        {
            return Err(Error::Refused(format!(
                "The conversation {} has the session {session} of {}, and has not ended.",
                other.start.id, start.harness
            )));
        }
        if let Some(landing) = &start.landing {
            for other in all.conversations.iter().filter(|c| c.is_on()) {
                let what = match &other.start.landing {
                    Some(its) if its.branch == landing.branch => {
                        format!("lands on the branch {}", its.branch)
                    }
                    Some(its) if its.segment == landing.segment => {
                        format!("lands in the segment {}", its.segment)
                    }
                    _ => continue,
                };
                let id = other.start.id;
                let error = format!("The conversation {id} {what}, and has not ended.");
                return Err(Error::Refused(error));
            }
            // That one may have been started without a landing.
            if let Some(NewSession { harness, key, .. }) = open
                && let Some(other) = all.conversations.iter().find(|c| c.holds(&harness, &key))
            {
                return Err(Error::Refused(format!(
                    "The conversation {} has the session {key} of {harness}, which is open on the branch {}, \
                     and has not ended.",
                    other.start.id, landing.branch
                )));
            }
        }
        let conversation = Arc::new(Conversation {
            inner: Mutex::new(Inner {
                progress: start.landing.map(Progress::new),
                ..Inner::default()
            }),
            start,
            changed: watch::Sender::new(()),
            gives_up: Arc::default(),
        });
        all.conversations.push(conversation.clone());
        let task = conversation.clone();
        tokio::spawn(task.run(
            self.harnesses.clone(),
            self.ground.clone(),
            self.client.clone(),
        ));
        Ok(conversation)
    }

    pub(crate) fn of(&self, id: ConversationId) -> Result<Arc<Conversation>, Error> {
        let all = self.all();
        let found = all.conversations.iter().find(|c| c.start.id == id);
        found.cloned().ok_or(Error::Missing(id))
    }

    /// Those that live, with those that are ending.
    pub(crate) fn live(&self) -> Vec<api::Conversation> {
        let all = self.all();
        let live = all.conversations.iter().filter_map(|c| {
            let inner = c.inner();
            matches!(inner.phase, Phase::Lives(_)).then(|| c.told(&inner).ok())?
        });
        live.collect()
    }

    /// Ends every one, all at once, and returns when all have ended; none starts after it. It takes no
    /// longer than [`HARNESSES`]: one whose harness has not ended by then is over all the same, and the
    /// harness is ended by what guards it once the server is gone. After [`READS`], what is being read of
    /// their sessions is given up. Who still reads events has [`LAST`] after all that.
    pub(crate) async fn end(&self) {
        let conversations = {
            let mut all = self.all();
            all.is_closed = true;
            all.conversations.clone()
        };
        for conversation in &conversations {
            conversation.close();
        }
        let now = Instant::now();
        for conversation in &conversations {
            let _ = timeout_at(now + READS, conversation.end()).await;
        }
        for conversation in &conversations {
            conversation.gives_up.store(true, Ordering::Relaxed);
        }
        for conversation in conversations {
            let ended = timeout_at(now + HARNESSES, conversation.end()).await;
            if ended.is_err() {
                conversation.cut_off();
            }
        }
        let is_shut = self.is_shut.clone();
        tokio::spawn(async move {
            sleep(LAST).await;
            is_shut.send_replace(true);
        });
    }

    /// The lines of the events of `conversation` after the number `after`, up to its end. Once it has
    /// ended, a reader that takes nothing for [`LAST`] is not waited for: `cut` runs then, which is to
    /// close the connection.
    pub(crate) fn events(
        &self,
        conversation: Arc<Conversation>,
        after: u64,
        cut: impl FnOnce() + Send + 'static,
    ) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
        let (asks, asked) = watch::channel(());
        let mut is_shut = self.is_shut.subscribe();
        tokio::spawn({
            let conversation = conversation.clone();
            async move {
                select! {
                    is_left = conversation.sees_out(asked) => if is_left { return },
                    _ = is_shut.wait_for(|is_shut| *is_shut) => {}
                }
                cut();
            }
        });
        conversation.lines(after, asks)
    }
}

pub(crate) struct Conversation {
    start: Start,
    inner: Mutex<Inner>,
    /// Told when `inner` has changed.
    changed: watch::Sender<()>,
    /// Set where nothing more of its session is to be read.
    gives_up: Arc<AtomicBool>,
}

#[derive(Default)]
struct Inner {
    phase: Phase,
    /// It was told to end, or its harness has ended by itself. It takes nothing more.
    is_ending: bool,
    /// The harness's own id of the session, from when it is open.
    session: Option<String>,
    /// The lines of the events, in their order.
    lines: Vec<Bytes>,
    /// The messages that were sent: the text of each, and the number of the last event before it.
    sent: HashMap<MessageId, (String, u64)>,
    turn: Option<Turn>,
    /// The questions that are open.
    questions: Vec<Permission>,
    /// The questions that were answered, and the option of each answer.
    answered: HashMap<String, String>,
    /// How its harness ended, from then on until all is told.
    ended: Option<End>,
    /// Of one that lands.
    progress: Option<Progress>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Starts,
    Lives(Session),
    /// It could not start.
    Failed(Error),
    Over(End),
}

/// A turn that runs.
struct Turn {
    message: MessageId,
    is_stopped: bool,
}

impl Conversation {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes it, and tells who waits for that.
    fn change<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let done = change(&mut self.inner());
        self.changed.send_replace(());
        done
    }

    /// Waits until `found` finds something.
    async fn until<T>(&self, found: impl Fn(&Inner) -> Option<T>) -> T {
        let mut changed = self.changed.subscribe();
        loop {
            changed.borrow_and_update();
            if let Some(found) = found(&self.inner()) {
                return found;
            }
            // It never fails, as `self` has the sender.
            let _ = changed.changed().await;
        }
    }

    /// Runs it, from the harness's start to its end.
    async fn run(
        self: Arc<Self>,
        harnesses: Arc<Harnesses>,
        ground: Arc<Ground>,
        client: Implementation,
    ) {
        let (agent, session, mut events) = match self.open(&harnesses, &ground, client).await {
            Ok(opened) => opened,
            Err(e) => {
                return self.change(|inner| match inner.is_ending {
                    true => inner.over(End {
                        is_asked: true,
                        how: "It was ended before its session had opened.".into(),
                    }),
                    false => inner.phase = Phase::Failed(e),
                });
            }
        };
        self.change(|inner| {
            inner.session = Some(session.id().to_string());
            inner.phase = Phase::Lives(session);
        });
        let (asks, asked) = mpsc::unbounded_channel();
        let life = async {
            // Dropped once the harness has ended, which asks for the last read.
            let asks = asks;
            {
                let mut closed = pin!(self.closed());
                loop {
                    select! {
                        event = events.next() => match event {
                            Some(event) => {
                                if self.take(event) {
                                    // It fails where the conversation does not land.
                                    let _ = asks.send(());
                                }
                            }
                            None => break,
                        },
                        () = &mut closed => break,
                    }
                }
            }
            self.close();
            let rest = async {
                while let Some(event) = events.next().await {
                    self.take(event);
                }
            };
            let (ended, ()) = join!(agent.stop(), rest);
            let end = End {
                is_asked: matches!(ended, Ok(_) | Err(ai_acp::Error::Stopped)),
                how: match ended {
                    Ok(status) => status.to_string(),
                    Err(e) => in_full(e),
                },
            };
            self.change(|inner| {
                inner.end_turn(Outcome::Error(end.how.clone()));
                inner.ended = Some(end);
            });
        };
        join!(life, self.reads(&ground, asked));
        self.change(|inner| {
            if let Some(end) = inner.ended.take() {
                inner.over(end);
            }
        });
    }

    /// Reads the session of a conversation that lands, one read after another: at the start where it is
    /// continued, each time that it is asked to, and once more when nobody can ask any more. What is asked
    /// for while a read runs is one read after it.
    ///
    /// A read holds up neither the events of the conversation nor the end of its harness. The conversation
    /// itself is over only after the last one: until then nobody else may go on from the session, or land
    /// where it lands.
    async fn reads(&self, ground: &Arc<Ground>, mut asked: mpsc::UnboundedReceiver<()>) {
        if self.start.landing.is_none() {
            return;
        }
        if self.start.session.is_some() {
            self.read(ground, true).await;
        }
        while asked.recv().await.is_some() {
            while asked.try_recv().is_ok() {}
            if asked.is_closed() {
                break;
            }
            self.read(ground, false).await;
        }
        self.read(ground, true).await;
    }

    /// Brings what the harness wrote so far into the thread, and tells of the turns that had ended which are
    /// kept, and of all that the session has if that is asked for.
    async fn read(&self, ground: &Arc<Ground>, tells_of_all: bool) {
        let wanted = {
            let inner = self.inner();
            let (Some(progress), Some(session)) = (&inner.progress, &inner.session) else {
                return;
            };
            progress.wants(&self.start, session.clone(), self.gives_up.clone())
        };
        let ended = wanted.ended();
        let brought = match self.gives_up.load(Ordering::Relaxed) {
            true => Err(GIVEN_UP.to_owned()),
            false => ground.bring(wanted).await.map_err(|e| format!("{e:#}")),
        };
        self.change(|inner| {
            if let Some(progress) = &mut inner.progress {
                for what in progress.take_in(brought, ended, tells_of_all) {
                    inner.tell(what);
                }
            }
        });
    }

    /// Starts the harness and opens its session, which is given up after [`START`], and when the
    /// conversation is to end. An error is told once the harness has ended. Before the start of one that
    /// lands, it is seen that it can, and the session that it continues or comes after is read. A new one is
    /// told the turns before it.
    async fn open(
        &self,
        Harnesses(make): &Harnesses,
        ground: &Arc<Ground>,
        client: Implementation,
    ) -> Result<(Agent, Session, ai_acp::Events), Error> {
        let directory = &self.start.directory;
        let mut command = make(&self.start.harness).map_err(|e| Error::Failed(format!("{e:#}")))?;
        command.current_dir(directory);
        let mut told = None;
        if let Some(landing) = self.start.landing {
            // Seen here too, so that a start that is refused for it has nothing read.
            if !directory.is_dir() {
                let e = ai_acp::Error::Directory(directory.clone());
                return Err(Error::Wrong(e.to_string()));
            }
            let gives_up = self.gives_up.clone();
            select! {
                ready = ground.make_ready(self.start.clone(), landing, gives_up) => {
                    let ready = ready?;
                    if let Some(progress) = &mut self.inner().progress {
                        progress.goes_on_from(&ready);
                    }
                    told = ready.earlier;
                }
                () = self.closed() => {
                    self.gives_up.store(true, Ordering::Relaxed);
                    return Err(self.inner().why());
                }
            }
        }
        let is_late = AtomicBool::new(false);
        let mut given_up = pin!(async {
            select! {
                () = self.closed() => {}
                () = sleep(START) => is_late.store(true, Ordering::Relaxed),
            }
        });
        let opened = async {
            let agent = Agent::start_unless(command, client, None, given_up.as_mut()).await?;
            let session = async {
                match &self.start.session {
                    None => agent.new_session(directory, told).await,
                    Some(id) => agent.resume_session(id.clone(), directory).await,
                }
            };
            let opened = select! {
                opened = session => opened,
                () = given_up => Err(ai_acp::Error::Stopped),
            };
            match opened {
                Ok((session, events)) => Ok((agent, session, events)),
                Err(e) => {
                    let _ = agent.stop().await;
                    Err(e)
                }
            }
        };
        opened.await.map_err(|e| match e {
            _ if is_late.load(Ordering::Relaxed) => Error::Failed(format!(
                "The start took too long: {} opened no session within {} s.",
                self.start.harness,
                START.as_secs()
            )),
            ai_acp::Error::Directory(_) => Error::Wrong(e.to_string()),
            e => Error::Failed(in_full(e)),
        })
    }

    /// Has it end, and take nothing more from now on.
    fn close(&self) {
        self.change(|inner| {
            if !inner.is_ending {
                // The harness's session is to have the turn's end too.
                inner.stop_turn();
                inner.is_ending = true;
            }
        });
    }

    /// Has it be over, as the server waits no longer.
    fn cut_off(&self) {
        self.change(|inner| {
            let (end, unread) = match inner.ended.take() {
                Some(end) => (end, GIVEN_UP),
                None => {
                    let Start { id, harness, .. } = &self.start;
                    eprintln!(
                        "The harness {harness} of {id} has not ended, and is left to its guard."
                    );
                    let end = End {
                        is_asked: true,
                        how: "It had not ended yet when the server did.".into(),
                    };
                    (end, "The server stopped before the harness had ended.")
                }
            };
            inner.end_turn(Outcome::Error(end.how.clone()));
            if let (Some(progress), Some(_)) = (&mut inner.progress, &inner.session) {
                let ended = progress.ended();
                for what in progress.take_in(Err(unread.into()), ended, true) {
                    inner.tell(what);
                }
            }
            inner.over(end);
        });
    }

    /// Waits until it is to end.
    async fn closed(&self) {
        self.until(|inner| inner.is_ending.then_some(())).await;
    }

    /// Whether it holds the session that `harness` calls `session`: until it is over.
    fn holds(&self, harness: &str, session: &str) -> bool {
        let inner = self.inner();
        let its = [&self.start.session, &inner.session];
        self.start.harness == harness
            && its.into_iter().flatten().any(|its| its == session)
            && inner.is_on()
    }

    /// Whether it starts, lives or is ending.
    fn is_on(&self) -> bool {
        self.inner().is_on()
    }

    /// Takes in what the harness tells. True when that ends a turn.
    fn take(&self, event: ai_acp::Event) -> bool {
        let ends_turn = matches!(event, ai_acp::Event::TurnEnded(_));
        self.change(|inner| match event {
            ai_acp::Event::Update(told) => {
                let what = update(&told);
                if let (What::Reply(piece), Some(_), Some(progress)) =
                    (&what, &inner.turn, &mut inner.progress)
                    && !piece.text.trim().is_empty()
                {
                    progress.is_replied();
                }
                inner.tell(what);
            }
            ai_acp::Event::Other(message) => inner.tell(What::Update {
                method: message.method,
                params: message.params,
            }),
            ai_acp::Event::Permission(question) => inner.ask(question),
            ai_acp::Event::Withdrawn(id) => inner.withdraw(|q| *q.id() == id),
            ai_acp::Event::TurnEnded(answer) => inner.end_turn(match answer {
                Ok(answer) => Outcome::Reason(word(&answer.stop_reason)),
                Err(e) => Outcome::Error(in_full(e)),
            }),
        });
        ends_turn
    }

    /// What is told of it, `inner` being its own. It is an error where no session has opened.
    fn told(&self, inner: &Inner) -> Result<api::Conversation, Error> {
        let Some(session) = &inner.session else {
            return Err(inner.why());
        };
        Ok(api::Conversation {
            id: self.start.id,
            harness: self.start.harness.clone(),
            directory: self.start.directory.clone(),
            session: session.clone(),
            landing: self.start.landing,
            state: match &inner.phase {
                Phase::Over(_) => api::State::Ended,
                _ if inner.is_ending => api::State::Ending,
                _ if !inner.questions.is_empty() => api::State::Waiting,
                _ if inner.turn.is_some() => api::State::InTurn,
                _ => api::State::Idle,
            },
        })
    }

    pub(crate) fn send(&self, message: Message) -> Result<Sent, Error> {
        self.change(|inner| {
            if let Some((text, after)) = inner.sent.get(&message.id) {
                return match *text == message.text {
                    true => Ok(Sent { after: *after }),
                    false => Err(Error::Refused(format!(
                        "The message {} was sent with another text.",
                        message.id
                    ))),
                };
            }
            let session = inner.session()?;
            if !inner.questions.is_empty() {
                let error = "The harness waits for the answer to a question, and takes no message.";
                return Err(Error::Refused(error.into()));
            }
            if inner.turn.is_some() {
                let error = "A turn runs, and the harness takes one message at a time.";
                return Err(Error::Refused(error.into()));
            }
            session
                .prompt(message.text.clone())
                .map_err(|e| Error::Refused(in_full(e)))?;
            inner.turn = Some(Turn {
                message: message.id,
                is_stopped: false,
            });
            if let Some(progress) = &mut inner.progress {
                progress.begins(&message);
            }
            let after = inner.lines.len() as u64;
            inner.sent.insert(message.id, (message.text.clone(), after));
            // What comes of it waits for `inner`, and so is told after it.
            inner.tell(What::Message(message));
            Ok(Sent { after })
        })
    }

    pub(crate) fn answer(&self, answer: Answer) -> Result<api::Conversation, Error> {
        self.change(|inner| {
            let mut open = inner.questions.iter();
            let at = open.position(|q| q.id().to_string() == answer.question);
            if at.is_none() && inner.answered.get(&answer.question) == Some(&answer.option) {
                // It was sent again.
                return self.told(inner);
            }
            inner.session()?;
            let Some(at) = at else {
                let error = format!("No question {} is open.", answer.question);
                return Err(Error::Refused(error));
            };
            let mut options = inner.questions[at].request.options.iter();
            let option = options.find(|option| *option.option_id.0 == *answer.option);
            let Some(option) = option.map(|option| option.option_id.clone()) else {
                return Err(Error::Wrong(format!(
                    "The question {} has no option {}.",
                    answer.question, answer.option
                )));
            };
            if let Err(e) = inner.questions.remove(at).choose(option) {
                let question = answer.question;
                inner.tell(What::Withdrawn { question });
                return Err(Error::Refused(in_full(e)));
            }
            let Answer { question, option } = answer.clone();
            inner.answered.insert(question, option);
            inner.tell(What::Answered(answer));
            self.told(inner)
        })
    }

    /// Stops the turn that runs, if one does, and withdraws the open questions.
    pub(crate) fn stop_turn(&self) -> Result<api::Conversation, Error> {
        self.change(|inner| {
            inner.stop_turn();
            self.told(inner)
        })
    }

    /// Has the harness end, and tells how it did. That it has ended before is no error.
    pub(crate) async fn end(&self) -> Result<End, Error> {
        self.close();
        self.until(|inner| match &inner.phase {
            Phase::Starts | Phase::Lives(_) => None,
            Phase::Failed(e) => Some(Err(e.clone())),
            Phase::Over(end) => Some(Ok(end.clone())),
        })
        .await
    }

    /// The lines of the events after the number `after`, in pieces that hold whole ones, up to the
    /// conversation's end. `asks` is told each time that the reader has room for another.
    fn lines(
        self: Arc<Self>,
        after: u64,
        asks: watch::Sender<()>,
    ) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
        let after = usize::try_from(after).unwrap_or(usize::MAX);
        let from = (self, after, asks);
        stream::unfold(from, async |(conversation, after, asks)| {
            asks.send_replace(());
            let piece = conversation.until(|inner| {
                let lines = inner.lines.get(after..).unwrap_or_default();
                if lines.is_empty() {
                    return inner.is_over().then_some(None);
                }
                let (mut piece, mut count) = (Vec::new(), 0);
                for line in lines {
                    piece.extend_from_slice(line);
                    count += 1;
                    if piece.len() >= PIECE {
                        break;
                    }
                }
                Some(Some((Bytes::from(piece), count)))
            });
            let (piece, count) = piece.await?;
            Some((Ok(piece), (conversation, after + count, asks)))
        })
    }

    /// Waits until the conversation has ended and its reader, who is heard by `asked`, has taken the rest
    /// of the events, or has taken nothing for [`LAST`]. True when the reader has left before.
    async fn sees_out(&self, mut asked: watch::Receiver<()>) -> bool {
        let leaves = async { while asked.changed().await.is_ok() {} };
        select! {
            () = self.until(|inner| inner.is_over().then_some(())) => {}
            () = leaves => return true,
        }
        while let Ok(asked) = timeout(LAST, asked.changed()).await {
            if asked.is_err() {
                // It was given all, of which the last may be on its way still.
                sleep(LAST).await;
                break;
            }
        }
        false
    }
}

impl Inner {
    /// The session while the conversation takes something, which shares its state with the one here.
    fn session(&self) -> Result<Session, Error> {
        match &self.phase {
            Phase::Lives(session) if !self.is_ending => Ok(session.clone()),
            _ => Err(self.why()),
        }
    }

    /// Why it takes nothing.
    fn why(&self) -> Error {
        Error::Refused(match &self.phase {
            Phase::Failed(e) => return e.clone(),
            Phase::Over(end) => format!("The conversation has ended: {}", end.how),
            _ if self.is_ending => "The conversation is ending.".into(),
            Phase::Starts | Phase::Lives(_) => "The conversation is starting.".into(),
        })
    }

    fn is_on(&self) -> bool {
        matches!(self.phase, Phase::Starts | Phase::Lives(_))
    }

    fn is_over(&self) -> bool {
        !self.is_on()
    }

    fn stop_turn(&mut self) {
        if let (Phase::Lives(session), Some(turn)) = (&self.phase, &mut self.turn) {
            // It fails when the harness has ended, which ends the turn too.
            let _ = session.cancel();
            turn.is_stopped = true;
        }
        self.withdraw(|_| true);
    }

    /// Ends it, unless it has ended.
    fn over(&mut self, end: End) {
        if self.is_over() {
            return;
        }
        self.end_turn(Outcome::Error(end.how.clone()));
        self.tell(What::Ended(end.clone()));
        self.phase = Phase::Over(end);
    }

    /// Ends the turn, if one runs, and withdraws the open questions.
    fn end_turn(&mut self, outcome: Outcome) {
        self.withdraw(|_| true);
        if let Some(Turn { message, .. }) = self.turn.take() {
            if let Some(progress) = &mut self.progress {
                progress.ends();
            }
            self.tell(What::TurnEnded { message, outcome });
        }
    }

    fn tell(&mut self, what: What) {
        if self.is_over() {
            // Its harness still told something after the server had given up waiting for its end.
            return;
        }
        let event = api::Event {
            number: self.lines.len() as u64 + 1,
            at: Timestamp::now(),
            what,
        };
        let mut line = serde_json::to_vec(&event).expect("an event is JSON");
        line.push(b'\n');
        self.lines.push(line.into());
    }

    fn ask(&mut self, question: Permission) {
        if self.is_ending || self.turn.as_ref().is_some_and(|turn| turn.is_stopped) {
            // It was on its way when the turn was stopped. Dropped, it is answered with "cancelled".
            return;
        }
        let id = question.id().to_string();
        self.answered.remove(&id);
        let options = question.request.options.iter().map(|option| Choice {
            id: option.option_id.to_string(),
            name: option.name.clone(),
            means: word(&option.kind),
        });
        self.tell(What::Question(Question {
            id,
            call: json(&question.request.tool_call),
            options: options.collect(),
        }));
        self.questions.push(question);
    }

    /// Lets go of the open questions that `is` holds of.
    fn withdraw(&mut self, is: impl Fn(&Permission) -> bool) {
        let gone: Vec<_> = self.questions.extract_if(.., |q| is(q)).collect();
        for question in gone {
            self.tell(What::Withdrawn {
                question: question.id().to_string(),
            });
        }
    }
}

fn update(told: &SessionNotification) -> What {
    let piece = |chunk: &ContentChunk| match &chunk.content {
        ContentBlock::Text(text) => Some(Piece {
            text: text.text.clone(),
            of: chunk.message_id.as_ref().map(|id| id.to_string()),
        }),
        _ => None,
    };
    let known = match &told.update {
        SessionUpdate::AgentMessageChunk(chunk) => piece(chunk).map(What::Reply),
        SessionUpdate::AgentThoughtChunk(chunk) => piece(chunk).map(What::Thought),
        SessionUpdate::ToolCall(call) => Some(What::ToolCall { call: json(call) }),
        SessionUpdate::ToolCallUpdate(call) => Some(What::ToolCallChanged { call: json(call) }),
        _ => None,
    };
    known.unwrap_or_else(|| What::Update {
        method: "session/update".into(),
        params: json(told),
    })
}

fn json(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("what the protocol has is JSON")
}

/// The word that the protocol has for `value`.
fn word(value: &impl serde::Serialize) -> String {
    json(value).as_str().unwrap_or("unknown").to_owned()
}

/// `e` with its causes.
fn in_full(e: ai_acp::Error) -> String {
    format!("{:#}", anyhow::Error::from(e))
}
