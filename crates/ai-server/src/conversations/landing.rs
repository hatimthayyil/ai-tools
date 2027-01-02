//! How what is said in a conversation gets to its thread: the server reads the files of the harness's
//! session to their end, and has the session open on the branch that the [`Landing`] names. Ingest then
//! brings each turn into the thread. A turn is known to be kept once the store has the user's message and
//! the reply to it.
//!
//! A new session takes the place of the one that is open on the branch as the conversation starts, and of no
//! other. The files of that one are read to their end before it does, as what it says later reaches no thread.

use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, Result, anyhow, bail};

use super::{Error, earlier};
use crate::{
    api::{
        self, ItemId, MessageId, NewSession, Says, SessionId,
        conversation::{Landing, Start, What},
    },
    archive::Archive,
    ingest::{self, Here, OwnFile, SessionRead, Setup},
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
    /// The session that was open there as the conversation started, whose place a new one takes.
    before: Option<SessionId>,
    /// The items before a new session that there were as it was told of them.
    known: Arc<HashSet<ItemId>>,
    /// What is to be told of those before it with the next turn that is kept.
    of_before: Vec<String>,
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
    before: Option<SessionId>,
    known: Arc<HashSet<ItemId>>,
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
    /// Why not all that the session before it may have said is in the thread, and what is there that the session
    /// was not told, where this read took the place of that one.
    of_before: Vec<String>,
}

/// What a conversation that can land starts with.
#[derive(Default)]
pub struct Ready {
    /// How many items the turns of the session have that it continues.
    pub items: usize,
    /// The session whose place a new one is to take.
    pub before: Option<SessionId>,
    /// What a new session is told of the turns before it.
    pub earlier: Option<String>,
    /// The items of those turns.
    pub known: Arc<HashSet<ItemId>>,
}

/// The session whose place a new one takes, read to its end.
struct Before {
    session: SessionId,
    /// `fake session s1`.
    name: String,
    /// Why not all that it may have said is in the thread.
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
            before: None,
            known: Arc::default(),
            of_before: Vec::new(),
        }
    }

    /// Of a session that is continued, no item that it has is of this conversation.
    pub fn goes_on_from(&mut self, ready: &Ready) {
        self.items = ready.items;
        self.heard.next = ready.items;
        self.before = ready.before;
        self.known = ready.known.clone();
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
            before: self.before,
            known: self.known.clone(),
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
                self.of_before.extend(brought.of_before);
                (brought.session, brought.left_out)
            }
            // A harness may write nothing before the first message.
            Ok(None) if self.turns.is_empty() => return Vec::new(),
            Ok(None) => (Err("No file of the session is found.".into()), Vec::new()),
            Err(why) => (Err(why), Vec::new()),
        };
        let left_out = [left_out, self.of_before.clone()].concat();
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
        if told.iter().any(|what| matches!(what, What::Kept { .. })) {
            self.of_before.clear();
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
    /// The session that is open where a conversation is to land. Where that cannot be told there is none: what
    /// keeps it from being told is an error of [`Self::make_ready`] too.
    pub async fn open_on(self: &Arc<Self>, landing: Landing) -> Option<NewSession> {
        let open = self.with(move |ground| ground.store.open_on(&landing));
        open.await.ok().flatten()
    }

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

    /// Sees that the conversation `start` can land, and reads the session that it continues to its end, or the
    /// one whose place a new one is to take.
    pub async fn make_ready(
        self: &Arc<Self>,
        start: Start,
        landing: Landing,
        gives_up: Arc<AtomicBool>,
    ) -> Result<Ready, Error> {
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
    ) -> Result<Result<Ready, String>> {
        if let Err(why) = self.setup.readers() {
            return Ok(Err(why.to_owned()));
        }
        if let Err(damage) = self.store.takes_records() {
            return Ok(Err(damage.to_string()));
        }
        let (harness, session) = (&start.harness, start.session.as_deref());
        if let Err(why) = self.store.could_land(landing, harness, session)? {
            return Ok(Err(cannot_land(&why)));
        }
        let Some(session) = session else {
            let open = self.store.open_on(landing)?;
            if let Some(open) = &open
                && let Err(why) = self.read_before(start, open, gives_up)?
            {
                return Ok(Err(cannot_land(&why)));
            }
            let turns = self.store.items_before(landing)?;
            let turns = turns.context("The branch is gone")?;
            return Ok(Ok(Ready {
                before: open.map(|open| open.id),
                earlier: self.earlier(&turns, gives_up)?,
                known: Arc::new(turns.into_iter().flatten().collect()),
                ..Ready::default()
            }));
        };
        Ok(
            match self.read(harness, session, &start.directory, gives_up)? {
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
                    Ok(Ready {
                        items: turns.iter().map(Vec::len).sum(),
                        ..Ready::default()
                    })
                }
            },
        )
    }

    /// `turns`, those before a new session where it lands, as a text for its model; `None` if there are none.
    fn earlier(&self, turns: &[Vec<ItemId>], gives_up: &AtomicBool) -> Result<Option<String>> {
        let mut teller = Teller::new(&self.setup, &self.store, &self.archive)?;
        earlier::text(turns, |item| {
            if gives_up.load(Ordering::Relaxed) {
                bail!(GIVEN_UP);
            }
            teller.tell(item)?.context("An item of the thread is gone")
        })
    }

    /// What a new session, whose turns are `own`, is not told of what stands where it lands, as that came after
    /// it had started; `None` if nothing did.
    fn came_since(
        &self,
        wanted: &Wanted,
        own: &[Vec<ItemId>],
        before: Option<&Before>,
    ) -> Result<Option<String>> {
        // Where the branch is gone, the thread says so as it refuses the session.
        let now = self
            .store
            .items_before(&wanted.landing)?
            .unwrap_or_default();
        // They are there already where nobody heard of the read that had them land.
        let own: HashSet<_> = own.iter().flatten().collect();
        let is_new = |item: &ItemId| !wanted.known.contains(item) && !own.contains(item);
        let count = now.iter().flatten().filter(|item| is_new(item)).count();
        if count == 0 {
            return Ok(None);
        }
        let mut word = format!(
            "After this session was told what was said before it, {} more came there, of which it does not \
             know.",
            so_many(count as u64, "item")
        );
        if let Some(before) = before {
            let its = self.store.items_of(before.session)?;
            // What it said last is in its last turn.
            if its.last().is_some_and(|turn| turn.iter().any(&is_new)) {
                word.push_str(&format!(
                    " The {}, which was open there before, may have been at a turn still: what more it says \
                     does not get into the thread.",
                    before.name
                ));
            }
        }
        Ok(Some(word))
    }

    /// The session that is open where a conversation lands whose new session is `own`: read to its end, as `own`
    /// takes its place. `None` if no other is open there. The inner error says why its place
    /// is not taken.
    fn before(&self, wanted: &Wanted, own: SessionId) -> Result<Result<Option<Before>, String>> {
        let open = self.store.open_on(&wanted.landing)?;
        let Some(open) = open.filter(|open| open.id != own) else {
            return Ok(Ok(None));
        };
        if wanted.before != Some(open.id) {
            return Ok(Err(format!(
                "the {} session {} is open there, which was not when the conversation started",
                open.harness, open.key
            )));
        }
        let read = self.read_before(&wanted.start, &open, &wanted.gives_up)?;
        Ok(read.map(Some))
    }

    /// Reads the session `open`, which is open where the conversation `start` lands, to its end. The inner
    /// error says why it was not read.
    fn read_before(
        &self,
        start: &Start,
        open: &NewSession,
        gives_up: &AtomicBool,
    ) -> Result<Result<Before, String>> {
        let (harness, key) = (&open.harness, &open.key);
        let folder = ingest::began_in(&self.setup, &self.store, &self.archive, harness, open.id);
        let folder = folder.as_ref().unwrap_or(&start.directory);
        let left_out = match self.read(harness, key, folder, gives_up)? {
            Some(SessionRead {
                own: None,
                problems,
            }) => {
                return Ok(Err(format!(
                    "the {harness} session {key}, which is open there, cannot be read to its end: {}",
                    problems.join(" ").trim_end_matches('.')
                )));
            }
            // Its harness may have removed it, as Claude Code does with old ones.
            None => vec![format!(
                "No file of the {harness} session {key} is found, which was open there before. What it said \
                 after it was last read, if anything, is not in the thread."
            )],
            Some(SessionRead {
                own: Some(own),
                mut problems,
            }) => {
                if own.unfinished > 0 {
                    problems.push(format!(
                        "The file of the {harness} session {key}, which was open there before, ends in an \
                         unfinished line of {} bytes.",
                        own.unfinished
                    ));
                }
                problems
            }
        };
        Ok(Ok(Before {
            session: open.id,
            name: format!("{harness} session {key}"),
            left_out,
        }))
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
        let read = self.read(&start.harness, session, &start.directory, gives_up)?;
        let Some(SessionRead { own, problems }) = read else {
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
            of_before: Vec::new(),
        };
        if brought.items > 0 {
            let is_next = start.session.is_none() && !wanted.has_landed;
            let before = match is_next {
                true => self.before(wanted, id)?,
                false => Ok(None),
            };
            let landed = match before {
                Ok(before) => {
                    let since = match is_next {
                        true => self.came_since(wanted, &turns, before.as_ref())?,
                        false => None,
                    };
                    let landed =
                        self.store
                            .land(landing, id, before.as_ref().map(|b| b.session))?;
                    if landed.is_ok() {
                        brought.of_before = before.map(|its| its.left_out).unwrap_or_default();
                        brought.of_before.extend(since);
                    }
                    landed
                }
                Err(why) => Err(why),
            };
            match landed {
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

    /// Reads what the files of the session gained, which worked in `directory`.
    fn read(
        &self,
        harness: &str,
        session: &str,
        directory: &Path,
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
        readers.read_session(&here, harness, session, directory)
    }
}

fn cannot_land(why: &str) -> String {
    format!("The conversation cannot land there: {why}.")
}

/// `2 items`, or `1 item`.
pub fn so_many(count: u64, of: &str) -> String {
    match count {
        1 => format!("1 {of}"),
        _ => format!("{count} {of}s"),
    }
}
