//! How what is said in a conversation gets to its thread: the server reads the files of the harness's
//! session to their end, and has the session open on the branch that the [`Landing`] names. Ingest then
//! brings each turn into the thread. A turn is known to be kept once the store has the user's message and
//! the reply to it.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, anyhow, bail};

use super::Error;
use crate::{
    api::{
        self, ItemId, MessageId, Says,
        conversation::{Landing, Start, What},
    },
    archive::Archive,
    ingest::{Here, OwnFile, SessionRead, Setup},
    items::Teller,
    store::{Store, ingest::session_of},
};

/// Why what was being read is not known to be kept, where the read was given up.
pub const GIVEN_UP: &str = "The server stopped while it was still reading the session.";

/// What the conversations land in.
pub struct Ground {
    pub setup: Arc<Setup>,
    pub store: Arc<Store>,
    pub archive: Arc<Archive>,
}

/// What is known of a conversation that lands: the turns that its messages began, and what the session has of
/// them as far as it was read.
pub struct Progress {
    landing: Landing,
    /// All that were begun, in the order of their messages.
    turns: Vec<Turn>,
    heard: Heard,
    /// How many items the turns of the session had when it was last read.
    items: usize,
    /// How many were put aside since the conversation began.
    aside: u64,
    /// Whether the session has been open where the conversation lands.
    has_landed: bool,
}

struct Turn {
    message: MessageId,
    text: String,
    /// What [`Progress::items`] and [`Progress::aside`] were when the message was sent.
    since: usize,
    aside_since: u64,
    /// Whether the harness told any text of a reply.
    has_reply: bool,
    has_ended: bool,
    is_kept: bool,
    /// The reason that was told last why it is not known to be kept.
    why: Option<String>,
}

/// The user's messages in a session, in their order.
#[derive(Clone, Default)]
struct Heard {
    messages: Vec<Message>,
    /// The place of the item that is to be looked at next.
    next: usize,
}

#[derive(Clone)]
struct Message {
    /// Among the items of the session.
    place: usize,
    text: String,
    /// Whether the assistant said something after it, and before the user's next.
    has_reply: bool,
}

/// What a read of a session is to bring into the thread.
pub struct Wanted {
    start: Start,
    landing: Landing,
    /// The harness's own id of it.
    session: String,
    heard: Heard,
    has_landed: bool,
    /// Set where the read is to be given up, which it is before its next piece.
    gives_up: Arc<AtomicBool>,
    /// How many turns had ended.
    ended: usize,
}

/// What came of a read.
pub struct Brought {
    heard: Heard,
    items: usize,
    /// How many items this read put aside.
    aside: u64,
    has_landed: bool,
    /// Why not all that the session's file has is in the thread.
    session: Result<(), String>,
    /// Why files that go with the session were not read.
    left_out: Vec<String>,
}

impl Progress {
    pub fn new(landing: Landing) -> Progress {
        Progress {
            landing,
            turns: Vec::new(),
            heard: Heard::default(),
            items: 0,
            aside: 0,
            has_landed: false,
        }
    }

    /// The session that is continued has so many items. None of them is of this conversation.
    pub fn goes_on_from(&mut self, items: usize) {
        self.items = items;
        self.heard.next = items;
    }

    /// A message was sent, which begins a turn.
    pub fn begins(&mut self, message: &api::conversation::Message) {
        self.turns.push(Turn {
            message: message.id,
            text: message.text.clone(),
            since: self.items,
            aside_since: self.aside,
            has_reply: false,
            has_ended: false,
            is_kept: false,
            why: None,
        });
    }

    /// The harness told text of a reply, in the last turn.
    pub fn is_replied(&mut self) {
        if let Some(turn) = self.turns.last_mut() {
            turn.has_reply = true;
        }
    }

    /// The last turn has ended.
    pub fn ends(&mut self) {
        if let Some(turn) = self.turns.last_mut() {
            turn.has_ended = true;
        }
    }

    /// How many turns have ended: all but the one that runs.
    pub fn ended(&self) -> usize {
        self.turns.iter().filter(|turn| turn.has_ended).count()
    }

    pub fn wants(&self, start: &Start, session: String, gives_up: Arc<AtomicBool>) -> Wanted {
        Wanted {
            start: start.clone(),
            landing: self.landing,
            session,
            heard: self.heard.clone(),
            has_landed: self.has_landed,
            gives_up,
            ended: self.ended(),
        }
    }

    /// Takes in what came of a read, and gives what is to be told of it: of each of the first `ended` turns
    /// that was not kept before, but where that is as it was told last, and of all that the session has if
    /// `tells_of_all`.
    ///
    /// The turns sent until now are counted, and not only those sent when the read began: the file may have
    /// the message of each.
    pub fn take_in(
        &mut self,
        brought: Result<Option<Brought>, String>,
        ended: usize,
        tells_of_all: bool,
    ) -> Vec<What> {
        let (session, left_out) = match brought {
            Ok(Some(brought)) => {
                self.heard = brought.heard;
                self.items = brought.items;
                self.aside += brought.aside;
                self.has_landed = brought.has_landed;
                (brought.session, brought.left_out)
            }
            // A harness may write nothing before the first message.
            Ok(None) if self.turns.is_empty() => return Vec::new(),
            Ok(None) => (Err("No file of the session is found.".into()), Vec::new()),
            Err(why) => (Err(why), Vec::new()),
        };
        let mut told = Vec::new();
        for nth in 0..ended {
            if self.turns[nth].is_kept {
                continue;
            }
            let kept = session.clone().and_then(|()| self.has(nth));
            let turn = &mut self.turns[nth];
            let message = Some(turn.message);
            match kept {
                Ok(()) => {
                    turn.is_kept = true;
                    let left_out = left_out.clone();
                    told.push(What::Kept { message, left_out });
                }
                Err(why) if turn.why.as_ref() == Some(&why) => {}
                Err(why) => {
                    turn.why = Some(why.clone());
                    told.push(What::NotKept { message, why });
                }
            }
        }
        if tells_of_all {
            let message = None;
            told.push(match session {
                Ok(()) => What::Kept { message, left_out },
                Err(why) => What::NotKept { message, why },
            });
        }
        told
    }

    /// Whether the session has the message of a turn and a reply to it, or why that is not known. The
    /// message is enough where no reply was told.
    ///
    /// The file does not say which message of the user is which that was sent. So those of one text are
    /// taken for the ones sent with it, in their order, only if there are as many.
    fn has(&self, nth: usize) -> Result<(), String> {
        let turn = &self.turns[nth];
        let is_its = |text: &str| text.split_whitespace().eq(turn.text.split_whitespace());
        let sent = self.turns.iter().filter(|its| is_its(&its.text)).count();
        let before = self.turns[..nth].iter().filter(|its| is_its(&its.text));
        let heard = self.heard.messages.iter().filter(|its| is_its(&its.text));
        let heard: Vec<&Message> = heard.collect();
        let why = match heard.get(before.count()) {
            _ if heard.is_empty() => match self.items - turn.since {
                0 => "The session's file has nothing of the turn.".to_owned(),
                gained => format!(
                    "The message is not in what the session's file gained after it was sent, {}.",
                    so_many(gained as u64, "item")
                ),
            },
            Some(its) if heard.len() == sent => {
                if its.place < turn.since {
                    "The session's file had the message of this text already before this one was sent."
                        .to_owned()
                } else if its.has_reply || !turn.has_reply {
                    return Ok(());
                } else {
                    "The session's file has the message, and no reply to it.".to_owned()
                }
            }
            _ => format!(
                "A message of this text was sent {}, and the session's file has it {}, so it is not known \
                 which of them it has.",
                so_many(sent as u64, "time"),
                so_many(heard.len() as u64, "time")
            ),
        };
        Err(match self.aside - turn.aside_since {
            0 => why,
            aside => format!(
                "{why} The reader put {} aside, as of no turn: what comes before the first turn of the \
                 session, or is of a subagent.",
                so_many(aside, "item")
            ),
        })
    }
}

impl Wanted {
    /// How many turns had ended when it was made, which are those to tell of.
    pub fn ended(&self) -> usize {
        self.ended
    }
}

impl Ground {
    /// Does `work` on a thread that may wait for the disk.
    async fn with<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Ground) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let ground = self.clone();
        tokio::task::spawn_blocking(move || work(&ground))
            .await
            .context("The server failed while it read a session")?
    }

    /// Sees that the conversation `start` can land, and reads the session that it continues to its end. It
    /// tells how many items the turns of that session have.
    pub async fn make_ready(
        self: &Arc<Self>,
        start: Start,
        landing: Landing,
        gives_up: Arc<AtomicBool>,
    ) -> Result<usize, Error> {
        let work = move |ground: &Ground| ground.ready(&start, &landing, &gives_up);
        let ready = self.with(work).await;
        ready
            .map_err(|e| Error::Failed(format!("{e:#}")))?
            .map_err(Error::Refused)
    }

    fn ready(
        &self,
        start: &Start,
        landing: &Landing,
        gives_up: &AtomicBool,
    ) -> Result<Result<usize, String>> {
        if let Err(why) = self.setup.readers() {
            return Ok(Err(why.to_owned()));
        }
        if let Err(damage) = self.store.takes_records() {
            return Ok(Err(damage.to_string()));
        }
        let (harness, session) = (&start.harness, start.session.as_deref());
        if let Err(why) = self.store.could_land(landing, harness, session)? {
            return Ok(Err(format!("The conversation cannot land there: {why}.")));
        }
        let Some(session) = session else {
            return Ok(Ok(0));
        };
        Ok(match self.read(start, session, gives_up)? {
            None => Err(format!(
                "No file of the {harness} session {session} is found, so what was said in it cannot be \
                 read before it goes on."
            )),
            Some(SessionRead {
                own: None,
                problems,
            }) => Err(problems.join("\n")),
            Some(_) => {
                let turns = self.store.items_of(session_of(harness, session))?;
                Ok(turns.iter().map(Vec::len).sum())
            }
        })
    }

    /// Reads the session to its end, has it open where the conversation lands, and looks for the messages
    /// and replies in what it gained. `None` if the session has no file; an error says why it was not read.
    pub async fn bring(self: &Arc<Self>, wanted: Wanted) -> Result<Option<Brought>> {
        self.with(move |ground| {
            let brought = ground.brought(&wanted);
            match wanted.gives_up.load(Ordering::Relaxed) && brought.is_err() {
                true => bail!(GIVEN_UP),
                false => brought,
            }
        })
        .await
    }

    fn brought(&self, wanted: &Wanted) -> Result<Option<Brought>> {
        let Wanted {
            start,
            landing,
            session,
            gives_up,
            ..
        } = wanted;
        let Some(SessionRead { own, problems }) = self.read(start, session, gives_up)? else {
            return Ok(None);
        };
        let Some(OwnFile {
            ingested,
            unfinished,
        }) = own
        else {
            bail!("{}", problems.join("\n"));
        };
        let id = session_of(&start.harness, session);
        let turns = self.store.items_of(id)?;
        let mut brought = Brought {
            heard: wanted.heard.clone(),
            items: turns.iter().map(Vec::len).sum(),
            aside: ingested.aside,
            has_landed: wanted.has_landed,
            session: Ok(()),
            left_out: problems,
        };
        if brought.items > 0 {
            match self.store.land(landing, id)? {
                Ok(()) => brought.has_landed = true,
                Err(_) if wanted.has_landed => {
                    brought.session = Err(format!(
                        "The segment {} is open no more, as after a fold of its branch. A conversation \
                         lands in one segment, so what is said from now on does not get into the thread.",
                        landing.segment
                    ));
                }
                Err(why) => {
                    brought.session = Err(format!("The thread does not take the session: {why}."));
                }
            }
        }
        if brought.session.is_ok() && unfinished > 0 {
            brought.session = Err(format!(
                "The session's file ends in an unfinished line of {unfinished} bytes."
            ));
        }
        if brought.session.is_ok() {
            self.hear(&turns, &mut brought.heard, gives_up)?;
        }
        Ok(Some(brought))
    }

    /// Looks for the messages and replies in the items of a session, which are given by their turns, from
    /// where the last look ended. A message of the user always begins a turn.
    fn hear(&self, turns: &[Vec<ItemId>], heard: &mut Heard, gives_up: &AtomicBool) -> Result<()> {
        let mut teller = Teller::new(&self.setup, &self.store, &self.archive)?;
        let mut first = 0;
        for turn in turns {
            let skips = heard.next.saturating_sub(first);
            for (nth, item) in turn.iter().enumerate().skip(skips) {
                let waits = heard.messages.last().is_some_and(|its| !its.has_reply);
                if nth > 0 && !waits {
                    break;
                }
                if gives_up.load(Ordering::Relaxed) {
                    bail!(GIVEN_UP);
                }
                let item = teller.tell(*item)?;
                match item.context("An item of the session is gone")?.says {
                    Says::User { text } => heard.messages.push(Message {
                        place: first + nth,
                        text,
                        has_reply: false,
                    }),
                    Says::Assistant { .. } => {
                        if let Some(last) = heard.messages.last_mut() {
                            last.has_reply = true;
                        }
                    }
                    _ => {}
                }
            }
            first += turn.len();
        }
        heard.next = first;
        Ok(())
    }

    fn read(
        &self,
        start: &Start,
        session: &str,
        gives_up: &AtomicBool,
    ) -> Result<Option<SessionRead>> {
        let Ground {
            setup,
            store,
            archive,
        } = self;
        let readers = setup.readers().map_err(|why| anyhow!("{why}"))?;
        let here = Here {
            setup,
            store,
            archive,
            gives_up,
        };
        readers.read_session(&here, &start.harness, session, &start.directory)
    }
}

/// `2 items`, or `1 item`.
fn so_many(count: u64, of: &str) -> String {
    match count {
        1 => format!("1 {of}"),
        _ => format!("{count} {of}s"),
    }
}
