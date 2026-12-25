use std::{
    collections::HashMap,
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use backon::{BackoffBuilder, ExponentialBackoff, ExponentialBuilder};

use crate::{
    error,
    file::pretty,
    log,
    memory::{
        config::Knob,
        store::{PutNode, Store},
        view::{Mem, VIEW},
    },
    summariser::{self, Backend, Block, Done, Pool, Spend, WORDS, Who, ruler, write_line},
    text::flat,
    tree::Coord,
};

pub const COMPACT: &str = include_str!("prompts/compact.txt");
/// What a call is told of the lines beneath its two texts.
const BENEATH: &str = "Below is what these two texts were made from, oldest first, with each text listed under the one it went into. Use it to check what the two texts mean, who decided each thing and whether it still stands, and to spell names as they were first written.";
pub const RETRY: Duration = Duration::from_secs(10);
pub const RETRY_MAX: Duration = Duration::from_secs(300);
pub const RETRIES: usize = 8;

/// What one compactor call builds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// One message, as `kind: text`.
    Compress(String),
    /// Two adjacent lines.
    Merge(SourceText, SourceText),
}

/// A line a call reads, with the lines it was made from, as deep as the call is shown them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceText {
    pub text: String,
    /// Oldest first; none where the call is shown no deeper, or at a note.
    pub from: Vec<SourceText>,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub node: Coord,
    pub step: Step,
}

fn step_text(step: &Step) -> String {
    let scale = ruler(WORDS);
    match step {
        Step::Compress(m) => {
            format!(
                "{scale}Here is one long text in place of two. Shorten it into a summary in the same way, in at most {WORDS} words:\n{m}"
            )
        }
        Step::Merge(a, b) => format!(
            "{scale}Here are two texts, the earlier one first. Combine them into one summary, in at most {WORDS} words:\nEarlier: {}\nLater: {}{}",
            flat(&a.text),
            flat(&b.text),
            beneath(a, b)
        ),
    }
}

/// What two texts to combine were made from, each line indented under the one it went into;
/// nothing when neither is shown any deeper.
fn beneath(a: &SourceText, b: &SourceText) -> String {
    fn list(out: &mut String, from: &[SourceText], indent: usize) {
        for s in from {
            *out += &format!("\n{:indent$}- {}", "", flat(&s.text));
            list(out, &s.from, indent + 2);
        }
    }
    let mut out = String::new();
    for (name, s) in [("earlier", a), ("later", b)] {
        if !s.from.is_empty() {
            out += &format!("\n\nThe {name} text was made from:");
            list(&mut out, &s.from, 0);
        }
    }
    match out.is_empty() {
        true => out,
        false => format!("\n\n{BENEATH}{out}"),
    }
}

/// The user message of a call: the step alone, with no ids (the model would copy them).
pub fn message(job: &Job) -> Vec<Block> {
    vec![Block::new(step_text(&job.step))]
}

/// Builds one node with [`write_line`], adding what its requests took to `spent`. Returns who
/// wrote it, and the line.
pub fn summarize(backend: &dyn Backend, job: &Job, spent: &mut Spend) -> Result<(Who, String)> {
    write_line(backend, COMPACT, &message(job), WORDS, &job.node, spent)
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// The first wait after a node fails; each next one doubles, up to [`RETRY_MAX`], plus jitter.
    pub retry: Duration,
    /// Retries of a node failing in a row before the compactor gives up ([`GaveUp`]).
    pub retries: usize,
    pub budget: u64,
    /// How many levels beneath a node its call is shown, from 1: the two lines it combines.
    pub levels: u64,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            retry: RETRY,
            retries: RETRIES,
            budget: VIEW,
            levels: Knob::SourceLevels.default(),
        }
    }
}

impl Options {
    fn backoff(&self) -> ExponentialBackoff {
        ExponentialBuilder::new()
            .with_min_delay(self.retry)
            .with_max_delay(RETRY_MAX)
            .with_max_times(self.retries)
            .with_jitter()
            .build()
    }
}

/// A node failed `tries` times in a row: the compactor stops; the node stays unbuilt.
#[derive(Debug)]
pub struct GaveUp {
    pub node: Coord,
    pub tries: usize,
    pub error: String,
}

impl fmt::Display for GaveUp {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let GaveUp { node, tries, error } = self;
        write!(
            f,
            "Gave up on {node} after {tries} failures in a row: {error}"
        )
    }
}

impl std::error::Error for GaveUp {}

/// What happened to a node, for whoever shows the compactor's progress.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The model wrote it: `chars` characters, in `took`, at `cost`.
    Built {
        node: Coord,
        took: Duration,
        chars: usize,
        cost: f64,
    },
    /// Its halves fit in one line, so they were joined without a call.
    Joined(Coord),
    /// Its call failed with `error`, at `cost`; try `next` starts after `wait`.
    Failed {
        node: Coord,
        error: String,
        next: usize,
        wait: Duration,
        cost: f64,
    },
}

/// The pump: builds every node whose sources exist and whose context is all summaries,
/// up to [`Backend::jobs`] at once, each through `backend` in its [`Pool`]. One per memory.
pub struct Compactor<'s> {
    store: &'s Store,
    opts: Options,
    mem: Mem,
    /// Each failing node's backoff, and its failures in a row.
    failed: HashMap<Coord, (ExponentialBackoff, usize)>,
    waits: Vec<(Instant, Coord)>,
    events: Vec<Event>,
    built: u64,
    spent: Spend,
    /// The calls running; it stops the backend if dropped while they run, before the lock is
    /// released.
    pool: Pool<Coord, (Who, String)>,
    _lock: crate::file::Lock,
}

impl<'s> Compactor<'s> {
    /// Takes the memory's compactor lock; `None` if another compactor holds it.
    pub fn new(store: &'s Store, backend: Arc<dyn Backend>, opts: Options) -> Result<Option<Self>> {
        let Some(lock) = store.try_lock()? else {
            return Ok(None);
        };
        Compactor::locked(store, backend, opts, lock).map(Some)
    }

    /// Holds `lock`, the memory's compactor lock, taken already.
    pub fn locked(
        store: &'s Store,
        backend: Arc<dyn Backend>,
        opts: Options,
        lock: crate::file::Lock,
    ) -> Result<Self> {
        let mem = Mem::load(&store.working()?, opts.budget)?;
        Ok(Compactor {
            store,
            opts,
            mem,
            failed: HashMap::new(),
            waits: Vec::new(),
            events: Vec::new(),
            built: 0,
            spent: Spend::default(),
            pool: Pool::new(backend),
            _lock: lock,
        })
    }

    pub fn mem(&self) -> &Mem {
        &self.mem
    }

    /// Nodes built by the model so far.
    pub fn built(&self) -> u64 {
        self.built
    }

    /// What its requests to the model took so far.
    pub fn spent(&self) -> Spend {
        self.spent
    }

    /// What happened to nodes since last asked, in order.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// The nodes whose calls are running, then those waiting to be tried again.
    pub fn calls(&self) -> (Vec<Coord>, Vec<Coord>) {
        let waiting = self.waits.iter().map(|w| w.1).collect();
        (self.pool.running().iter().copied().collect(), waiting)
    }

    /// Whether no call runs and no failed node waits to be tried again.
    fn idle(&self) -> bool {
        self.pool.running().is_empty() && self.waits.is_empty()
    }

    /// When the earliest failed node may be tried again.
    pub fn next_retry(&self) -> Option<Instant> {
        self.waits.iter().map(|w| w.0).min()
    }

    /// Takes in what other processes wrote since, then pumps.
    pub fn refresh(&mut self) -> Result<()> {
        self.mem.absorb(&self.store.working()?)?;
        self.pump()
    }

    /// Line `c` as the first of `levels` levels, with those beneath it down to the notes. The
    /// empty line of a message of tool calls is left out of what another was made from.
    fn source(&self, c: Coord, levels: u64) -> SourceText {
        let from = match c.l > 0 && levels > 1 {
            true => c
                .children()
                .map(|k| self.source(k, levels - 1))
                .into_iter()
                .filter(|s| !s.text.is_empty())
                .collect(),
            false => Vec::new(),
        };
        SourceText {
            text: self.mem.text(c).unwrap_or_default().to_string(),
            from,
        }
    }

    fn job(&self, c: Coord) -> Result<Job> {
        let step = match c.l {
            0 => Step::Compress(self.store.snapshot()?.message(c.i)?.label()),
            _ => {
                let [a, b] = c.children().map(|k| self.source(k, self.opts.levels));
                Step::Merge(a, b)
            }
        };
        Ok(Job { node: c, step })
    }

    /// Starts every node that is due, up to [`Backend::jobs`] running. A failed node waiting to
    /// be tried again holds its place among them.
    pub fn pump(&mut self) -> Result<()> {
        let room = self.pool.room().saturating_sub(self.waits.len());
        let busy = |c| self.pool.running().contains(&c) || self.waits.iter().any(|w| w.1 == c);
        for c in self.mem.due(busy, room) {
            let job = self.job(c)?;
            self.pool
                .start(c, move |backend, spent| summarize(backend, &job, spent));
        }
        Ok(())
    }

    fn finish(&mut self, done: Done<Coord, (Who, String)>) -> Result<()> {
        let Done {
            key: c,
            took,
            spent,
            result,
        } = done;
        self.spent += spent;
        match result {
            Ok((who, text)) => {
                let chars = text.chars().count();
                summariser::spend!(info, spent, { node = %c, chars, secs = log::secs(took) }, "built");
                let (built, snap) = PutNode { node: c, who, text }.apply(self.store)?;
                self.events.push(Event::Built {
                    node: c,
                    took,
                    chars,
                    cost: spent.all.cost,
                });
                for (k, t) in built {
                    if k != c {
                        self.events.push(Event::Joined(k));
                    }
                    self.mem.set(k, t);
                }
                self.mem.absorb(&snap)?;
                self.mem.fit(self.mem.t());
                self.failed.remove(&c);
                self.built += 1;
            }
            Err(e) => {
                let dir = self.store.dir();
                if let Ok(false) = dir.try_exists() {
                    return Err(e.context(format!("The memory's folder {} is gone.", pretty(dir))));
                }
                let error = error::line(&e);
                let first = !self.failed.contains_key(&c);
                let (backoff, fails) = self
                    .failed
                    .entry(c)
                    .or_insert_with(|| (self.opts.backoff(), 0));
                *fails += 1;
                let next = *fails + 1;
                let Some(wait) = backoff.next() else {
                    let tries = self.opts.retries + 1;
                    return Err(GaveUp {
                        node: c,
                        tries,
                        error,
                    }
                    .into());
                };
                let (secs, wait_secs) = (log::secs(took), log::secs(wait));
                if first {
                    summariser::spend!(warn, spent, { node = %c, error, secs, wait = wait_secs }, "failed");
                } else {
                    summariser::spend!(debug, spent, { node = %c, error, secs, wait = wait_secs }, "failed again");
                }
                self.events.push(Event::Failed {
                    node: c,
                    error,
                    next,
                    wait,
                    cost: spent.all.cost,
                });
                self.waits.push((Instant::now() + wait, c));
            }
        }
        Ok(())
    }

    /// Waits up to `timeout` for a call to end or a failed node's wait to pass, takes in
    /// every call that ended, then pumps.
    pub fn step(&mut self, timeout: Duration) -> Result<()> {
        let wait = self.next_retry().map_or(timeout, |at| {
            at.saturating_duration_since(Instant::now()).min(timeout)
        });
        for done in self.pool.wait(wait) {
            self.finish(done)?;
        }
        let now = Instant::now();
        self.waits.retain(|w| w.0 > now);
        self.pump()
    }

    /// Runs until every line of the view is a summary.
    pub fn settle(&mut self) -> Result<()> {
        self.pump()?;
        while !self.mem.all_built() {
            if self.idle() {
                bail!("The view has an unbuilt line and nothing is due: rule 3 broken.");
            }
            self.step(Duration::from_secs(60))?;
        }
        Ok(())
    }

    /// Runs until no node can be built on the latest snapshot; `each` after every step.
    pub fn run(&mut self, mut each: impl FnMut(&mut Self) -> Result<()>) -> Result<()> {
        loop {
            self.refresh()?;
            if self.idle() {
                return Ok(());
            }
            while !self.idle() {
                self.step(Duration::from_secs(60))?;
                each(self)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::summariser::SCALE;

    #[test]
    fn prompts_are_the_spec_s() {
        assert!(
            COMPACT.starts_with("Salam. Your task is to combine two short texts into one summary.")
        );
        assert!(!COMPACT.contains("OptChat") && !COMPACT.contains("bytes"));
        assert!(
            COMPACT
                .trim_end()
                .ends_with("put no label or remarks of your own\nthere.")
        );
    }

    #[test]
    fn steps_carry_no_ids_and_no_context() {
        let alone = |text: &str| SourceText {
            text: text.into(),
            from: Vec::new(),
        };
        let job = Job {
            node: Coord::new(1, 0),
            step: Step::Merge(alone("user: hi"), alone("ai: a\nb")),
        };
        let m = message(&job);
        assert_eq!(m.len(), 1, "the step alone: no context");
        assert!(m[0].text.starts_with(&format!(
            "This is how long 50 words is. The text is filler and means nothing:\n{SCALE}\n\n"
        )));
        assert!(
            m[0].text.ends_with(
                "Here are two texts, the earlier one first. Combine them into one summary, in at most 50 words:\nEarlier: user: hi\nLater: ai: a b"
            )
        );
        let c = step_text(&Step::Compress("tool: x\ny".into()));
        assert!(c.ends_with(
            "Here is one long text in place of two. Shorten it into a summary in the same way, in at most 50 words:\ntool: x\ny"
        ));
        assert!(!c.contains("bytes"));
    }
}
