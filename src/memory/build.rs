//! `ai memory build`, `pause` and `resume`, and how the writing of the summaries goes, in words. The server
//! writes them; these ask it to, and follow it.

use std::{
    fmt::Write as _, io::Write, path::Path, process::ExitCode, thread::sleep, time::Duration,
};

use ai_server::{
    api::{self, Outcome, Request, Run, Spent, Summarising, SummaryEvent, SummaryFailure},
    summaries::Retry,
};
use anyhow::{Result, bail};

use super::{cli::ME, served::Memory};
use crate::{
    log,
    progress::{About, Level, Mode, Past, Progress},
    summariser::{self, Spend, Usage},
    text::plural,
    tree::Coord,
};

/// How often a build looks how far the server is.
const LOOK: Duration = Duration::from_millis(200);

/// What a build says of itself, beside what the server tells.
pub struct Build<'a> {
    /// The settings of the summariser, as the server reads them.
    pub summariser: summariser::Config,
    /// Where the summariser logs its calls.
    pub dir: &'a Path,
    /// Print the plan only.
    pub is_dry_run: bool,
    /// Whether bars can be drawn on stderr.
    pub bars: bool,
}

impl Memory<'_> {
    /// `ai memory build`: has the server write every summary that is missing or stale, shows the plan and
    /// the progress, and waits for the end. It is an error if some are left.
    pub fn build(&self, out: &mut dyn Write, build: &Build) -> Result<ExitCode> {
        let before = self.summarising(None)?;
        let mode = match build.bars && !build.is_dry_run {
            true => Mode::Bars,
            false => Mode::Plain,
        };
        let progress = Progress::new(&mut *out, mode, about(&before, build)?);
        if build.is_dry_run {
            progress.plan(&levels(&before))?;
            if !progress.planned() {
                drop(progress);
                writeln!(out, "Nothing to build.")?;
            }
            return Ok(ExitCode::SUCCESS);
        }
        // The first events count from here.
        progress.update(&levels(&before), &[], &[])?;
        self.ask(Request::Write)?;
        let (mut from, mut spent) = (before.next_event, Spend::default());
        let end = loop {
            let now = self.summarising(Some(from))?;
            from = now.next_event;
            for event in &now.events {
                show(&progress, event)?;
                spent += spend(event.spent);
            }
            progress.update(&levels(&now), &powers(&now.running), &powers(&now.waiting))?;
            if !now.is_working && now.running.is_empty() {
                break now;
            }
            sleep(LOOK);
        };
        match progress.planned() {
            true => progress.end(None, spent)?,
            false => {
                drop(progress);
                writeln!(out, "Nothing to build.")?;
            }
        }
        if left(&end) > 0 {
            let why = match (&end.failure, end.is_paused) {
                (_, true) => "The writing of summaries was paused.",
                (Some(failure), _) => &failure.error,
                (None, _) => "The server stopped at it.",
            };
            bail!("{} left to write. {why}", plural(left(&end), "summary"));
        }
        if end.is_rebuilding {
            let tree = end.tree;
            writeln!(
                out,
                "Tree {tree} is built: `{ME} tree use {tree}` makes it current."
            )?;
        }
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory pause`: has the server begin no summary until [`Memory::resume`].
    pub fn pause(&self, out: &mut dyn Write) -> Result<ExitCode> {
        let now = self.ask(Request::Pause)?;
        write!(out, "Paused: no summary is begun until `{ME} resume`.")?;
        if let Some(run) = now.running.first() {
            write!(out, " That of {run} is finished first.")?;
        }
        writeln!(out)?;
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory resume`.
    pub fn resume(&self, out: &mut dyn Write) -> Result<ExitCode> {
        let now = self.ask(Request::Resume)?;
        write!(out, "Resumed: {} to write.", plural(left(&now), "summary"))?;
        if left(&now) > 0 && !now.is_working {
            write!(out, " The next note starts it, or `{ME} build`.")?;
        }
        writeln!(out)?;
        Ok(ExitCode::SUCCESS)
    }
}

/// How the writing of summaries goes, in lines for `ai server status`.
pub fn told(now: &Summarising) -> String {
    let mut text = match left(now) {
        0 => "Summaries: all written".to_owned(),
        left => format!("Summaries: {left} to write"),
    };
    if now.is_rebuilding {
        let _ = write!(text, " in tree {}, which is being built", now.tree);
    }
    if !now.running.is_empty() {
        let runs: Vec<_> = now.running.iter().map(Run::to_string).collect();
        let _ = write!(text, ", now {}", runs.join(", "));
    }
    if now.is_paused {
        let _ = write!(text, ", paused until `{ME} resume`");
    }
    text.push('\n');
    if let Some(failure) = &now.failure {
        text += &told_failure(failure);
    }
    text
}

/// Why the last summary was not written, and when it is tried again, in lines.
pub(super) fn told_failure(failure: &SummaryFailure) -> String {
    let what = match failure.run {
        None => "No summary could be begun".to_owned(),
        Some(run) => {
            let times = plural(failure.tries.into(), "time");
            format!("The summary of {run} failed, {times} in a row")
        }
    };
    let mut text = format!("{what}, at {:.0}: {}\n", failure.time, failure.error);
    let _ = match failure.next_try {
        Some(time) => writeln!(text, "It is tried again at {time:.0}."),
        None => writeln!(
            text,
            "It is tried again after the next note, or by `{ME} build`."
        ),
    };
    text
}

/// How many lines have no text that holds. Each takes a summary, but for a few that are made of two texts
/// that turn out to fit on one line.
fn left(now: &Summarising) -> u64 {
    now.levels.iter().map(|l| l.lines - l.written).sum()
}

fn levels(now: &Summarising) -> Vec<Level> {
    let level = |level: &api::Level| Level {
        lines: level.lines,
        written: level.written,
        left: level.lines - level.written,
    };
    now.levels.iter().map(level).collect()
}

/// The level in the tree of the line that shows each run.
fn powers(runs: &[Run]) -> Vec<u32> {
    runs.iter().map(|run| run.count.trailing_zeros()).collect()
}

fn about(now: &Summarising, build: &Build) -> Result<About> {
    let log = build.dir.join(log::SUMMARISE_LOG);
    Ok(About {
        title: match now.is_rebuilding {
            true => format!("Rebuilding tree {}", now.tree),
            false => "Building memory".to_owned(),
        },
        unit: "summary",
        covers: |l| plural(1 << l, "message"),
        first_bar: 1,
        model: build.summariser.model(),
        jobs: build.summariser.jobs(),
        past: Past::read(&log, |id| Coord::parse(id).map(|(_, n)| n.trailing_zeros()))?,
        log,
    })
}

fn show(progress: &Progress, event: &SummaryEvent) -> Result<()> {
    let (run, cost) = (event.run, event.spent.cost);
    match &event.outcome {
        Outcome::Written { characters } => {
            let took = Duration::try_from_secs_f64(event.seconds)?;
            progress.built(run.count.trailing_zeros(), &run, took, *characters, cost)
        }
        Outcome::Failed {
            error,
            tries,
            next_try_after: None,
        } => progress.gave_up(&run, *tries as usize, error),
        Outcome::Failed {
            error,
            tries,
            next_try_after: Some(wait),
        } => {
            let wait = Duration::try_from_secs_f64(*wait)?;
            let of = Retry::default().tries as usize;
            progress.retry(&run, error, (*tries as usize + 1, of), wait, cost)
        }
    }
}

fn spend(spent: Spent) -> Spend {
    Spend {
        requests: spent.requests,
        retries: spent.retries,
        all: Usage {
            // Which tokens they were is in the log.
            input: spent.tokens,
            cost: spent.cost,
            ..Usage::default()
        },
        ..Spend::default()
    }
}
