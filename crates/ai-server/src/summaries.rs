//! The writing of the memory's summaries: the server finds out which are to be written, has a
//! [`Summariser`] write them, and records each. A thread of its own does it, from when a note is added, or a
//! client asks for it, until none is left. Nothing else begins it: a change of the trees can make hundreds
//! due, and each is a call to a model.
//!
//! What is to be written, and from what, is for the store to say. Here is when, how many at once, and what
//! happens after a failure.

use std::{
    collections::HashMap,
    fs::{self, File},
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use jiff::Timestamp;

use crate::{
    api::{Outcome, Request, Run, Spent, Summarising, SummaryEvent, SummaryFailure, Writer},
    store::{Due, Store},
};

/// The file in the data folder that says that the writing is paused.
const PAUSED: &str = "summaries-paused";

/// How many events the server keeps for clients that follow it.
const EVENTS: usize = 1000;

/// Something that writes summaries, such as a harness that is called for each.
pub trait Summariser: Send + Sync {
    /// How many it may write at once.
    fn jobs(&self) -> usize;

    /// How many levels of texts under a summary its writer is shown, from 1: the two that it combines.
    fn levels(&self) -> u32;

    /// Writes one, and tells who wrote it. What the requests for it took goes into `spent`, also if it
    /// fails.
    fn write(&self, task: &Task, spent: &mut Spent) -> Result<(String, Writer)>;

    /// Has every [`write`](Summariser::write) that still runs fail soon.
    fn stop(&self);
}

/// What a summary is to be written from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    /// The notes that it is to stand for.
    pub run: Run,
    /// Two texts to combine, the earlier first; or one, of a note that is too long for a line.
    pub texts: Vec<Text>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    /// What it stands over, the earlier first. None where the writer is shown no deeper, and at a note.
    pub from: Vec<Text>,
}

/// How a server has its summaries written.
pub struct Setup {
    /// Whether it writes them by itself after a note, and not only when a client asks. The server asks each time, as
    /// settings can change.
    pub is_automatic: Box<dyn Fn() -> Result<bool> + Send + Sync>,
    /// Makes the summariser. The server makes one each time that it begins to write.
    pub make: Box<dyn Fn() -> Result<Arc<dyn Summariser>> + Send + Sync>,
    pub retry: Retry,
}

/// When a summary that failed is tried again.
#[derive(Clone, Copy, Debug)]
pub struct Retry {
    /// How long after the first failure. The time doubles after each.
    pub after: Duration,
    pub longest: Duration,
    /// After how many failures in a row the server gives up, until a note is added or a client asks.
    pub tries: u32,
}

impl Default for Retry {
    fn default() -> Retry {
        Retry {
            after: Duration::from_secs(10),
            longest: Duration::from_secs(5 * 60),
            tries: 9,
        }
    }
}

impl Retry {
    fn wait(&self, tries: u32) -> Duration {
        let doubled = 2u32.saturating_pow(tries.saturating_sub(1));
        self.after.saturating_mul(doubled).min(self.longest)
    }
}

impl Setup {
    /// That of a server that writes no summary.
    pub fn none() -> Setup {
        Setup {
            is_automatic: Box::new(|| Ok(false)),
            make: Box::new(|| Err(anyhow!("This server was started without a summariser."))),
            retry: Retry::default(),
        }
    }
}

/// The thread that writes the summaries of a store. Dropped, it cuts off those being written, and waits
/// for the thread's end.
pub struct Summaries {
    store: Arc<Store>,
    desk: Arc<Desk>,
    /// `None` once its end has been waited for.
    thread: Option<JoinHandle<()>>,
}

/// What the thread, its calls and the routes share.
struct Desk {
    paused: PathBuf,
    state: Mutex<State>,
    /// Told when the state changes.
    changed: Condvar,
}

#[derive(Default)]
struct State {
    is_stopping: bool,
    is_paused: bool,
    /// A note was added.
    is_new: bool,
    /// A client asked to write all of them.
    is_asked: bool,
    is_working: bool,
    /// Until what the call gave is recorded.
    running: Vec<Run>,
    waiting: Vec<(Instant, Run)>,
    failure: Option<SummaryFailure>,
    done: Vec<Done>,
    events: Vec<SummaryEvent>,
    /// How many events were dropped before those.
    dropped: u64,
}

impl State {
    fn happened(&mut self, event: SummaryEvent) {
        self.events.push(event);
        if self.events.len() > EVENTS {
            self.events.remove(0);
            self.dropped += 1;
        }
    }
}

/// The end of a call to the summariser.
struct Done {
    due: Due,
    took: Duration,
    spent: Spent,
    result: Result<(String, Writer)>,
}

impl Summaries {
    pub(crate) fn start(setup: Setup, store: Arc<Store>, data_folder: &Path) -> io::Result<Self> {
        let paused = data_folder.join(PAUSED);
        let state = State {
            is_paused: paused.try_exists()?,
            ..State::default()
        };
        let desk = Arc::new(Desk {
            paused,
            state: Mutex::new(state),
            changed: Condvar::new(),
        });
        let worker = Worker {
            setup,
            store: store.clone(),
            desk: desk.clone(),
            failures: 0,
            tries: HashMap::new(),
            is_failing: false,
        };
        let thread = thread::Builder::new()
            .name("summaries".to_owned())
            .spawn(move || worker.work())?;
        Ok(Summaries {
            store,
            desk,
            thread: Some(thread),
        })
    }

    /// Tells that a note was added. While the writing is paused that begins nothing, now or later.
    pub fn tell(&self) {
        self.desk.change(|state| state.is_new = !state.is_paused);
    }

    /// Does what a client asks. It is refused if the writing is paused.
    pub fn ask(&self, request: Request) -> Result<Result<(), String>> {
        let mut state = self.desk.lock();
        match request {
            Request::Write if state.is_paused => {
                return Ok(Err("the writing of summaries is paused".to_owned()));
            }
            Request::Write => state.is_asked = true,
            Request::Pause => {
                File::create(&self.desk.paused)
                    .with_context(|| format!("Cannot write {}", self.desk.paused.display()))?;
                // Its end is to begin nothing: only a note or a request after it does.
                (state.is_paused, state.is_new, state.is_asked) = (true, false, false);
            }
            Request::Resume => {
                match fs::remove_file(&self.desk.paused) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => {
                        let cannot = format!("Cannot remove {}", self.desk.paused.display());
                        return Err(anyhow::Error::from(e).context(cannot));
                    }
                    _ => {}
                }
                state.is_paused = false;
            }
        }
        self.desk.changed.notify_all();
        Ok(Ok(()))
    }

    /// How it goes, with the events from number `from` on.
    pub fn status(&self, from: u64) -> Result<Summarising> {
        // Held while the store is read, so that a summary is written exactly when its event is told.
        let state = self.desk.lock();
        let progress = self.store.summaries()?;
        let first = usize::try_from(from.saturating_sub(state.dropped)).unwrap_or(usize::MAX);
        Ok(Summarising {
            is_paused: state.is_paused,
            is_working: state.is_working || !state.is_paused && (state.is_asked || state.is_new),
            tree: progress.tree,
            is_rebuilding: progress.is_building,
            levels: progress.levels,
            running: state.running.clone(),
            waiting: state.waiting.iter().map(|(_, run)| *run).collect(),
            failure: state.failure.clone(),
            events: state.events.get(first..).unwrap_or_default().to_vec(),
            next_event: state.dropped + state.events.len() as u64,
        })
    }
}

impl Drop for Summaries {
    fn drop(&mut self) {
        self.desk.change(|state| state.is_stopping = true);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            eprintln!("The thread that has summaries written had failed.");
        }
    }
}

impl Desk {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    /// Waits until `is_ready`, or for `time`.
    fn wait(&self, time: Duration, is_ready: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        let waited = self
            .changed
            .wait_timeout_while(self.lock(), time, |state| !is_ready(state));
        waited.unwrap_or_else(PoisonError::into_inner).0
    }
}

struct Worker {
    setup: Setup,
    store: Arc<Store>,
    desk: Arc<Desk>,
    /// How many tries failed since one succeeded, of whichever runs.
    failures: u32,
    /// How many times the summary of each run failed, of those that have none yet.
    tries: HashMap<Run, u32>,
    /// Whether the server gave up after the last failure. It then gives each new note one try, until one
    /// succeeds.
    is_failing: bool,
}

impl Worker {
    fn work(mut self) {
        loop {
            let is_ready = |state: &State| {
                state.is_stopping || !state.is_paused && (state.is_new || state.is_asked)
            };
            let is_asked = {
                let mut state = self.desk.wait(Duration::MAX, is_ready);
                if state.is_stopping {
                    return;
                }
                if !is_ready(&state) {
                    continue;
                }
                state.is_working = true;
                state.is_new = false;
                std::mem::take(&mut state.is_asked)
            };
            if is_asked {
                self.forget_failures();
            }
            let ended = catch_unwind(AssertUnwindSafe(|| self.round(is_asked)));
            let ended = ended.unwrap_or_else(|_| Err(anyhow!("The server failed at it.")));
            if let Err(e) = ended {
                self.note_failure(None, &e, 1, None);
            }
            self.desk.change(|state| state.is_working = false);
        }
    }

    /// Gives every summary all its tries again, as a client asks for them.
    fn forget_failures(&mut self) {
        self.failures = 0;
        self.tries.clear();
        self.is_failing = false;
    }

    /// Writes what is to be written, unless it was not asked for and the settings leave it to be asked for.
    fn round(&mut self, is_asked: bool) -> Result<()> {
        if self.store.summaries()?.due.is_empty() {
            self.desk.change(|state| state.failure = None);
            return Ok(());
        }
        if !is_asked && !(self.setup.is_automatic)()? {
            return Ok(());
        }
        let summariser = (self.setup.make)()?;
        let written = self.write_all(&summariser);
        let finished = self.finish(&*summariser, written.is_err());
        self.desk.change(|state| state.waiting.clear());
        written.and(finished)
    }

    /// Waits for the summaries that are being written, and records them. A stop of the server cuts them off,
    /// and so does `is_cut_off`.
    fn finish(&mut self, summariser: &dyn Summariser, mut is_cut_off: bool) -> Result<()> {
        if is_cut_off {
            summariser.stop();
        }
        let mut ended = Ok(());
        loop {
            let is_ready = |state: &State| {
                let is_told = state.is_stopping && !is_cut_off;
                state.running.is_empty() || !state.done.is_empty() || is_told
            };
            let mut state = self.desk.wait(Duration::MAX, is_ready);
            if state.is_stopping && !is_cut_off {
                is_cut_off = true;
                summariser.stop();
            }
            let done = std::mem::take(&mut state.done);
            if state.running.is_empty() {
                return ended;
            }
            drop(state);
            ended = ended.and(self.end(done).map(|_| ()));
        }
    }

    /// Begins summaries as they can be written, until none is left, one fails too often, or the writing is
    /// paused or stopped. Some that it began may still be being written then.
    fn write_all(&mut self, summariser: &Arc<dyn Summariser>) -> Result<()> {
        // Those that failed too often before. Each has one more try, once no other summary is left.
        let mut given_up: Vec<Run> = Vec::new();
        loop {
            let desk = self.desk.clone();
            let room = {
                let mut state = desk.lock();
                if state.is_stopping || state.is_paused {
                    return Ok(());
                }
                state.is_new = false;
                if std::mem::take(&mut state.is_asked) {
                    self.forget_failures();
                    given_up.clear();
                    state.waiting.clear();
                }
                let now = Instant::now();
                let is_over = |(until, _): &(Instant, Run)| *until <= now;
                // Once tries fail, one more is to tell whether they still do.
                let at_once = match self.failures {
                    0 => summariser.jobs().max(1),
                    _ => 1,
                };
                match self.failures > 0 && state.waiting.iter().any(is_over) {
                    true => state.waiting.clear(),
                    false => state.waiting.retain(|waiting| !is_over(waiting)),
                }
                at_once.saturating_sub(state.running.len() + state.waiting.len())
            };
            if room > 0
                && let Some(due) = self.next(summariser.levels(), &mut given_up)?
            {
                self.begin(summariser, due)?;
                continue;
            }
            let done = {
                let state = self.desk.lock();
                if state.running.is_empty() && state.waiting.is_empty() {
                    return Ok(());
                }
                let retry = state.waiting.iter().map(|(until, _)| *until).min();
                drop(state);
                let wait = retry.map_or(Duration::MAX, |until| {
                    until.saturating_duration_since(Instant::now())
                });
                let is_ready = |state: &State| {
                    let is_told = state.is_stopping || state.is_paused;
                    is_told || !state.done.is_empty() || state.is_new || state.is_asked
                };
                std::mem::take(&mut self.desk.wait(wait, is_ready).done)
            };
            if self.end(done)? {
                return Ok(());
            }
        }
    }

    /// The next summary to write, of those that are not being written: one that failed least, so that one
    /// which always fails keeps none from being written.
    fn next(&self, levels: u32, given_up: &mut Vec<Run>) -> Result<Option<Due>> {
        let store = &self.store;
        let progress = store.summaries()?;
        let busy: Vec<Run> = {
            let state = self.desk.lock();
            let waiting = state.waiting.iter().map(|(_, run)| *run);
            state.running.iter().copied().chain(waiting).collect()
        };
        let tries = |run: &Run| self.tries.get(run).copied().unwrap_or(0);
        let due = progress.due.into_iter();
        let due = due.filter(|run| !busy.contains(run) && !given_up.contains(run));
        let Some(run) = due.min_by_key(tries) else {
            return Ok(None);
        };
        if tries(&run) >= self.setup.retry.tries {
            given_up.push(run);
        }
        store.due_summary(progress.tree, run, levels)
    }

    fn begin(&self, summariser: &Arc<dyn Summariser>, due: Due) -> Result<()> {
        let run = due.task.run;
        {
            let mut state = self.desk.lock();
            if state.is_stopping || state.is_paused {
                return Ok(());
            }
            state.running.push(run);
        }
        let (desk, summariser) = (self.desk.clone(), summariser.clone());
        let call = move || {
            let start = Instant::now();
            let mut spent = Spent::default();
            let write = || summariser.write(&due.task, &mut spent);
            let result = catch_unwind(AssertUnwindSafe(write));
            let result = result.unwrap_or_else(|_| Err(anyhow!("The summariser failed at it.")));
            let took = start.elapsed();
            let done = Done {
                due,
                took,
                spent,
                result,
            };
            desk.change(|state| state.done.push(done));
        };
        let begun = thread::Builder::new()
            .name("summary".to_owned())
            .spawn(call);
        if let Err(e) = begun {
            self.desk
                .change(|state| state.running.retain(|running| *running != run));
            return Err(e).context("Cannot start a thread for a summary");
        }
        Ok(())
    }

    /// Records what each call gave, or that it failed. Tells whether the server gives up for now.
    fn end(&mut self, done: Vec<Done>) -> Result<bool> {
        let mut ended = Ok(false);
        for done in done {
            let run = done.due.task.run;
            let gave_up = self.record(run, done);
            self.desk
                .change(|state| state.running.retain(|running| *running != run));
            ended = match (ended, gave_up) {
                (Ok(before), Ok(gave_up)) => Ok(before || gave_up),
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
        }
        ended
    }

    fn record(&mut self, run: Run, done: Done) -> Result<bool> {
        let (text, writer) = match done.result {
            Ok(written) => written,
            Err(e) => {
                // A stop has it fail, and it is no failure of the summary.
                if self.desk.lock().is_stopping {
                    return Ok(false);
                }
                return Ok(self.failed(run, done.took, done.spent, &e));
            }
        };
        let characters = text.chars().count();
        // Held from before it is written until its event is there, as `Summaries::status` tells of both.
        let mut state = self.desk.lock();
        if let Err(why) = self.store.add_summary(done.due, text, writer)? {
            eprintln!("The summary of {run} is not kept: {why}.");
            return Ok(false);
        }
        self.failures = 0;
        self.tries.remove(&run);
        self.is_failing = false;
        state.failure = None;
        state.happened(SummaryEvent {
            run,
            seconds: done.took.as_secs_f64(),
            spent: done.spent,
            outcome: Outcome::Written { characters },
        });
        drop(state);
        self.desk.changed.notify_all();
        Ok(false)
    }

    fn failed(&mut self, run: Run, took: Duration, spent: Spent, e: &anyhow::Error) -> bool {
        *self.tries.entry(run).or_default() += 1;
        self.failures = self.failures.saturating_add(1);
        let tries = self.failures;
        let gives_up = self.is_failing || tries >= self.setup.retry.tries;
        self.is_failing = gives_up;
        let is_paused = self.desk.lock().is_paused;
        let wait = (!gives_up && !is_paused).then(|| self.setup.retry.wait(tries));
        if let Some(wait) = wait {
            let until = Instant::now() + wait;
            self.desk.change(|state| state.waiting.push((until, run)));
        }
        let event = SummaryEvent {
            run,
            seconds: took.as_secs_f64(),
            spent,
            outcome: Outcome::Failed {
                error: format!("{e:#}"),
                tries,
                next_try_after: wait.map(|wait| wait.as_secs_f64()),
            },
        };
        self.desk.change(|state| state.happened(event));
        self.note_failure(Some(run), e, tries, wait);
        gives_up
    }

    fn note_failure(
        &self,
        run: Option<Run>,
        e: &anyhow::Error,
        tries: u32,
        wait: Option<Duration>,
    ) {
        let time = Timestamp::now();
        let failure = SummaryFailure {
            time,
            run,
            error: format!("{e:#}"),
            tries,
            next_try: wait.and_then(|wait| time.checked_add(wait).ok()),
        };
        match run {
            Some(run) => eprintln!("The summary of {run} failed: {}", failure.error),
            None => eprintln!("No summary can be written: {}", failure.error),
        }
        self.desk.change(|state| state.failure = Some(failure));
    }
}
