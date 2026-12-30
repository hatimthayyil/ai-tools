//! The writing of the memory's summaries by the server, with a summariser that answers from a script.

use std::{
    path::Path,
    sync::{Arc, Condvar, Mutex},
    thread::sleep,
    time::{Duration, Instant},
};

use ai_server::{
    Snapshots,
    api::{
        Level, NewNote, NoteId, Outcome, Place, Request, Run, Spent, Summarising, TreeChange,
        Writer,
    },
    client::Client,
    server::{self, Server},
    summaries::{Retry, Setup, Summariser, Task, Text},
};
use anyhow::{Result, bail};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(30);

/// Answers each call with a text that no other joins on one line, unless it is told to fail or to wait.
#[derive(Default)]
struct Script {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// How many calls it takes at once. The server takes 0 for 1.
    jobs: usize,
    tasks: Vec<Task>,
    running: usize,
    /// The most that ran at once.
    peak: usize,
    fails: bool,
    /// Calls wait while it is set.
    holds: bool,
    is_stopped: bool,
}

struct Scripted(Arc<Script>);

impl Summariser for Scripted {
    fn jobs(&self) -> usize {
        self.0.state.lock().unwrap().jobs
    }

    fn levels(&self) -> u32 {
        2
    }

    fn write(&self, task: &Task, spent: &mut Spent) -> Result<(String, Writer)> {
        spent.requests = 1;
        let mut state = self.0.state.lock().unwrap();
        state.tasks.push(task.clone());
        let number = state.tasks.len();
        state.running += 1;
        state.peak = state.peak.max(state.running);
        self.0.changed.notify_all();
        let is_held = |state: &mut State| state.holds && !state.is_stopped;
        state = self.0.changed.wait_while(state, is_held).unwrap();
        state.running -= 1;
        if state.fails || state.is_stopped {
            bail!("the model is out");
        }
        let writer = Writer {
            agent: "script".to_owned(),
            ..Writer::default()
        };
        Ok((format!("{number}: {:.<300}", task.run.to_string()), writer))
    }

    fn stop(&self) {
        self.0.set(|state| state.is_stopped = true);
    }
}

impl Script {
    fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap());
        self.changed.notify_all();
    }

    fn calls(&self) -> usize {
        self.state.lock().unwrap().tasks.len()
    }

    /// Waits until so many calls run.
    fn wait_for_calls(&self, count: usize) {
        let state = self.state.lock().unwrap();
        let waited = self
            .changed
            .wait_timeout_while(state, LIMIT, |state| state.running < count);
        assert!(!waited.unwrap().1.timed_out(), "{count} calls did not come");
    }
}

struct Here {
    script: Arc<Script>,
    client: Client,
    server: Option<Server>,
    folder: TempDir,
}

impl Here {
    fn new() -> Here {
        let folder = TempDir::new().unwrap();
        let script = Arc::new(Script::default());
        Here {
            client: Client::new(folder.path()).unwrap(),
            server: Some(start(folder.path(), &script)),
            script,
            folder,
        }
    }

    fn restart(&mut self) {
        self.server.take().unwrap().stop().unwrap();
        self.server = Some(start(self.folder.path(), &self.script));
    }

    /// Adds notes of 300 characters, so that each two of them need a summary.
    fn add(&self, count: usize) {
        let note = |_| NewNote {
            id: NoteId::new(),
            text: "n".repeat(300),
            writer: Writer::default(),
            place: Place::default(),
            time: None,
            origin: None,
        };
        self.client
            .add_notes((0..count).map(note).collect(), LIMIT)
            .unwrap();
    }

    fn status(&self) -> Summarising {
        self.client.summarising(Some(0), LIMIT).unwrap()
    }

    fn ask(&self, request: Request) -> Summarising {
        self.client.ask_for_summaries(request, LIMIT).unwrap()
    }

    /// Waits until the server has nothing more to do.
    fn wait(&self) -> Summarising {
        let deadline = Instant::now() + LIMIT;
        loop {
            let status = self.status();
            if !status.is_working && status.running.is_empty() {
                return status;
            }
            assert!(Instant::now() < deadline, "it goes on: {status:?}");
            sleep(Duration::from_millis(5));
        }
    }

    fn text(&self, tree: Option<u64>, first: u64, count: u64) -> Option<String> {
        let line = self.client.lines(tree, vec![Run { first, count }], LIMIT);
        line.unwrap().remove(0).unwrap().text
    }
}

fn start(folder: &Path, script: &Arc<Script>) -> Server {
    let snapshots = Snapshots {
        folder: folder.join("export"),
        every: Duration::from_secs(60 * 60),
    };
    let script = script.clone();
    let summaries = Setup {
        is_automatic: Box::new(|| Ok(true)),
        make: Box::new(move || {
            script.set(|state| state.is_stopped = false);
            Ok(Arc::new(Scripted(script.clone())))
        }),
        retry: Retry {
            after: Duration::from_millis(1),
            longest: Duration::from_millis(4),
            tries: 4,
        },
    };
    server::start(folder, "1.0.0", snapshots, summaries).unwrap()
}

fn left(status: &Summarising) -> u64 {
    status
        .levels
        .iter()
        .map(|level| level.lines - level.written)
        .sum()
}

/// Each call spends the user's subscription, so one while the writing is paused is not what the user
/// allowed, nor is one that only the end of a pause begins.
#[test]
fn a_pause_and_its_end_begin_no_summary() {
    let mut here = Here::new();
    here.script.set(|state| state.holds = true);
    here.add(8);
    here.script.wait_for_calls(1);
    let paused = here.ask(Request::Pause);
    assert_eq!(paused.running, [Run { first: 0, count: 2 }]);
    here.script.set(|state| state.holds = false);
    let paused = here.wait();
    assert_eq!((here.script.calls(), left(&paused)), (1, 6), "{paused:?}");
    here.add(2);
    let refused = here.client.ask_for_summaries(Request::Write, LIMIT);
    refused.unwrap_err();
    here.ask(Request::Resume);
    assert_eq!((left(&here.wait()), here.script.calls()), (7, 1));

    here.ask(Request::Write);
    let done = here.wait();
    let level = |lines| Level {
        lines,
        written: lines,
    };
    assert_eq!(done.levels, [10, 5, 2, 1].map(level));
    {
        let state = here.script.state.lock().unwrap();
        assert_eq!((state.tasks.len(), state.peak), (8, 1));
        let alone = |text: String| Text {
            text,
            from: Vec::new(),
        };
        let half = |number, run: &str| Text {
            text: format!("{number}: {run:.<300}"),
            from: vec![alone("n".repeat(300)); 2],
        };
        assert_eq!(
            state.tasks[5],
            Task {
                run: Run { first: 0, count: 4 },
                texts: vec![half(1, "0+2"), half(2, "2+2")],
            }
        );
    }

    // A stop does not wait for the model. The pause outlives the server, and what was being written is
    // still to be written.
    here.script.set(|state| state.holds = true);
    here.add(2);
    here.script.wait_for_calls(1);
    here.ask(Request::Pause);
    let stopped = Instant::now();
    here.restart();
    assert!(stopped.elapsed() < Duration::from_secs(5));
    here.script.set(|state| state.holds = false);
    assert!(here.wait().is_paused);
    here.ask(Request::Resume);
    assert_eq!((left(&here.wait()), here.script.calls()), (2, 9));
    here.ask(Request::Write);
    assert_eq!((left(&here.wait()), here.script.calls()), (0, 11));
}

/// A summariser that cannot answer must not be asked without end, however many calls it takes at once.
#[test]
fn it_gives_up_after_some_failures_and_then_tries_once_for_each_new_note() {
    let mut here = Here::new();
    here.script
        .set(|state| (state.jobs, state.fails, state.holds) = (3, true, true));
    here.add(8);
    here.script.wait_for_calls(3);
    here.script.set(|state| state.holds = false);
    let failed = here.wait();
    assert_eq!(here.script.calls(), 4);
    let failure = failed.failure.unwrap();
    assert_eq!((failure.tries, failure.next_try), (4, None));
    assert_eq!(failure.error, "the model is out");
    assert_eq!(failed.events.len(), 4);
    let first_peak = {
        let mut state = here.script.state.lock().unwrap();
        std::mem::take(&mut state.peak)
    };

    for calls in [5, 6, 7] {
        here.add(1);
        here.wait();
        assert_eq!(here.script.calls(), calls);
    }
    assert_eq!((first_peak, here.script.state.lock().unwrap().peak), (3, 1));
    here.ask(Request::Write);
    here.wait();
    assert_eq!(here.script.calls(), 11, "a request has all its tries");

    here.script.set(|state| state.fails = false);
    here.add(1);
    let done = here.wait();
    assert_eq!((left(&done), done.failure), (0, None));
    let is_written = |outcome: &Outcome| matches!(outcome, Outcome::Written { .. });
    assert!(is_written(&done.events.last().unwrap().outcome));
    let calls = here.script.calls();
    here.restart();
    assert_eq!((left(&here.wait()), here.script.calls()), (0, calls));
}

/// A rebuild must not lose the old summaries, nor leave some that are made from replaced ones, nor call the
/// model before the user or a note asks for it.
#[test]
fn a_rebuild_writes_a_copy_of_the_tree_and_the_old_one_stays() {
    let mut here = Here::new();
    here.add(8);
    here.wait();
    let of = |here: &Here, tree| {
        let runs = [(0, 2), (2, 2), (4, 2), (6, 2), (0, 4), (4, 4), (0, 8)];
        runs.map(|(first, count)| here.text(tree, first, count).unwrap())
    };
    let first = of(&here, None);

    // One summary again, and those made from it.
    let change = |change| here.client.change_tree(change, LIMIT);
    let trees = change(TreeChange::RewriteSummary(Run { first: 4, count: 2 })).unwrap();
    let tree = &trees.trees[1];
    assert_eq!((trees.current, trees.building), (1, Some(2)));
    assert_eq!((tree.number, tree.stale, tree.due), (2, 3, 1));
    assert_eq!(
        of(&here, Some(2)),
        first,
        "they hold until others take their place"
    );
    here.wait();
    assert_eq!(here.script.calls(), 7, "a change of a tree calls no model");
    here.ask(Request::Write);
    here.wait();
    let second = of(&here, Some(2));
    let is_new: Vec<bool> = first.iter().zip(&second).map(|(a, b)| a != b).collect();
    assert_eq!(is_new, [false, false, true, false, false, true, true]);
    assert_eq!(of(&here, None), first);

    // Every summary over some notes, in the same tree.
    let calls = here.script.calls();
    change(TreeChange::RewriteOver(Run { first: 3, count: 2 })).unwrap();
    here.ask(Request::Write);
    here.wait();
    assert_eq!(here.script.calls() - calls, 5);
    change(TreeChange::Drop(1)).unwrap_err();
    let used = change(TreeChange::Use(2)).unwrap();
    assert_eq!((used.current, used.building), (2, None));
    let third = of(&here, None);

    // Another copy, given up. Its number is not given again.
    change(TreeChange::RewriteOver(Run { first: 0, count: 8 })).unwrap();
    change(TreeChange::Drop(3)).unwrap();
    here.wait();
    here.restart();
    let trees = here.client.trees(LIMIT).unwrap();
    let numbers: Vec<_> = trees
        .trees
        .iter()
        .map(|tree| (tree.number, tree.stale))
        .collect();
    assert_eq!(
        (trees.current, trees.building, numbers),
        (2, None, vec![(1, 0), (2, 0)])
    );
    assert_eq!((of(&here, Some(1)), of(&here, None)), (first, third));
    let again = here
        .client
        .change_tree(TreeChange::RewriteOver(Run { first: 0, count: 1 }), LIMIT);
    assert_eq!(again.unwrap().building, Some(4));
}
