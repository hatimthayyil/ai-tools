use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use ai_tools::{
    file,
    memory::{
        Append, Cli, Compactor, Config, CopyTree, Event, Field, GaveUp, HIDDEN, Kind, LONG_PROMPT,
        Mem, Message, Meta, Options, PLACEHOLDER, Place, PutNode, REMIND_EVERY, REMINDER, RETRY,
        Runtime, Site, Store, VIEW, View, zoom,
    },
    repo,
    settings_file::Homes,
    summariser::{Backend, Block, CALLS, Conversation, JOBS, NODE, Usage, Who},
    tree::Coord,
};
use anyhow::{Result, bail};
use clap::Parser;
use regex::Regex;
use tempfile::TempDir;

mod common;

const AWAKE: &str = "You are awake.";

/// A memory view after its opening.
fn body(view: &str) -> &str {
    let head = include_str!("../src/memory/prompts/view.txt").replace("{memo}", "ai memory");
    view.strip_prefix(&format!("{head}\n"))
        .unwrap_or_else(|| panic!("the view opens with its header: {view}"))
}

/// The `(id, n)` of every line printed in `out`.
fn line_ids(out: &str) -> Vec<(u64, u64)> {
    out.lines()
        .filter_map(|l| Coord::parse(l.split_once('|')?.0))
        .collect()
}

/// Whether `ids` tile `[from, to)` in order.
fn tiles(ids: &[(u64, u64)], from: u64, to: u64) -> bool {
    ids.first().is_some_and(|f| f.0 == from)
        && ids.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0)
        && ids.last().is_some_and(|l| l.0 + l.1 == to)
}

fn is_day(l: &str) -> bool {
    l.len() == 10 && l.parse::<jiff::civil::Date>().is_ok()
}

struct Out {
    code: u8,
    stdout: String,
    stderr: String,
}

fn runtime(backend: Arc<dyn Backend>) -> Runtime {
    Runtime {
        backend: Box::new(move |_| Ok(backend.clone())),
        terminal: false,
        bars: false,
        opts: opts(VIEW),
        config: Box::new(|| Ok(quiet(Config::default()))),
        summariser: Box::new(|| Ok(Default::default())),
        before_release: Box::new(|| {}),
        stdin: Box::new(|| Ok(String::new())),
        views: Box::new(|| Ok(views())),
        who: Box::new(ai_tools::memory::prov::Told::default),
    }
}

/// Where the tests' paged output is saved.
fn views() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("views")
}

/// What `ai page <page>` prints.
fn page(page: &str) -> String {
    let mut out = Vec::new();
    ai_tools::page::show(&views(), page, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

fn run_rt(dir: &Path, rt: &Runtime, args: &[&str]) -> Out {
    let cli = match Cli::try_parse_from(std::iter::once("memory").chain(args.iter().copied())) {
        Ok(cli) => cli,
        Err(e) => {
            return Out {
                code: 2,
                stdout: String::new(),
                stderr: e.to_string(),
            };
        }
    };
    let mut buf = Vec::new();
    let result = cli.run_with(&site(dir), &mut buf, rt);
    let stdout = String::from_utf8(buf).unwrap();
    match result {
        Ok(c) => Out {
            code: u8::from(c != ExitCode::SUCCESS),
            stdout,
            stderr: String::new(),
        },
        Err(e) => Out {
            code: 1,
            stdout,
            stderr: ai_tools::error::line(&e),
        },
    }
}

fn run(dir: &Path, args: &[&str]) -> Out {
    run_rt(
        dir,
        &runtime(Arc::new(Model(Arc::new(Fake::summaries())))),
        args,
    )
}

/// What a build's end, after its plan and lines, says it built: in all, by the model and
/// joined, and how many it dropped first.
fn ended(out: &str) -> (u64, u64, u64, Option<u64>) {
    let end = Regex::new(
        r"(?m)^Built (\d+) summar(?:y|ies) in [^:]+: (\d+) by the model, (\d+) joined\.(?: Dropped (\d+) summar(?:y|ies) first\.)?\n\d+ calls? \(",
    )
    .unwrap();
    let c = end.captures(out).unwrap_or_else(|| panic!("no end: {out}"));
    let n = |i| c.get(i).map(|m| m.as_str().parse().unwrap());
    (n(1).unwrap(), n(2).unwrap(), n(3).unwrap(), n(4))
}

/// `config` with no summariser started in the background: a note would start this test
/// program.
fn quiet(config: Config) -> Config {
    Config {
        summarise_in_background: Some(false),
        ..config
    }
}

/// [`run`] with the sizes `config` sets.
fn run_sized(dir: &Path, config: Config, args: &[&str]) -> Out {
    let config = quiet(config);
    let rt = Runtime {
        config: Box::new(move || Ok(config.clone())),
        ..runtime(Arc::new(Model(Arc::new(Fake::summaries()))))
    };
    run_rt(dir, &rt, args)
}

fn hook(dir: &Path, input: &str) -> Out {
    let input = input.to_string();
    let rt = Runtime {
        stdin: Box::new(move || Ok(input.clone())),
        ..runtime(Arc::new(Model(Arc::new(Fake::summaries()))))
    };
    run_rt(dir, &rt, &["prompt-hook"])
}

/// A temporary home for the user's memory. It holds the committer's lock of its `~/ai`, so each
/// write there queues its commit and starts no committer, which in a test would run the test
/// binary.
struct Home {
    _committer: file::Lock,
    tmp: TempDir,
}

impl Home {
    fn new() -> Home {
        let tmp = TempDir::new().unwrap();
        let repo = Homes::at(tmp.path()).repo;
        repo::create(&repo).unwrap();
        let committer = file::lock(&repo::git_dir(&repo).join("ai-committer.lock")).unwrap();
        assert!(
            repo::committing(&repo).unwrap(),
            "the lock is the committer's"
        );
        Home {
            _committer: committer,
            tmp,
        }
    }

    fn path(&self) -> &Path {
        self.tmp.path()
    }
}

/// The user's memory in the home `dir`.
fn site(dir: &Path) -> Site {
    Site(Homes::at(dir))
}

/// A new memory in a [`Home`], and the home's path.
fn store() -> (Home, PathBuf) {
    let home = Home::new();
    let d = home.path().to_path_buf();
    ai_tools::memory::Init.apply(&site(&d)).unwrap();
    (home, d)
}

fn msg(kind: Kind, text: impl Into<String>) -> Message {
    Message::new(kind, &text.into())
}

fn long(i: u64) -> String {
    format!("message {i} {}", "x".repeat(600))
}

/// A model whose whole reply to each request is `reply(step block, attempt)`.
type Reply = dyn Fn(&str, usize) -> Result<String> + Send + Sync;

struct Fake {
    reply: Box<Reply>,
    calls: AtomicUsize,
    says: AtomicUsize,
    running: AtomicUsize,
    peak: AtomicUsize,
    log: Mutex<Vec<String>>,
    /// What each request after a call's first says.
    retries: Mutex<Vec<String>>,
    meet: Option<Meet>,
    /// Calls a build runs through it at once.
    jobs: usize,
}

/// Holds each call until two have run at once, or [`MEET`] has passed once: calls made in
/// parallel then overlap however late their threads start, and calls made one at a time leave
/// `peak` at 1, waiting out the first call only.
#[derive(Default)]
struct Meet {
    /// Whether a call has waited [`MEET`] in vain.
    lock: Mutex<bool>,
    met: Condvar,
}

/// How long a call waits for a second one to run beside it.
const MEET: Duration = Duration::from_secs(5);

impl Fake {
    /// A model that puts what `reply` gives between the tags it is asked for.
    fn new(reply: impl Fn(&str, usize) -> Result<String> + Send + Sync + 'static) -> Fake {
        Fake::untagged(move |step, attempt| {
            Ok(format!("<summary>{}</summary>", reply(step, attempt)?))
        })
    }

    fn untagged(reply: impl Fn(&str, usize) -> Result<String> + Send + Sync + 'static) -> Fake {
        Fake {
            reply: Box::new(reply),
            calls: AtomicUsize::new(0),
            says: AtomicUsize::new(0),
            running: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            log: Mutex::default(),
            retries: Mutex::default(),
            meet: None,
            jobs: JOBS,
        }
    }

    /// A deterministic summary of 300 characters naming what it summarized: two never merge free.
    fn summaries() -> Fake {
        Fake::new(|step, _| Ok(format!("{:.<300}", tag(step))))
    }

    /// This fake, its calls held until two run at once ([`Meet`]).
    fn meeting(self) -> Fake {
        Fake {
            meet: Some(Meet::default()),
            ..self
        }
    }

    /// This fake, running `jobs` calls at once.
    fn jobs(self, jobs: usize) -> Fake {
        Fake { jobs, ..self }
    }
}

/// What a step summarizes: `m<i>` for message i, `join` otherwise.
fn tag(step: &str) -> String {
    let re = Regex::new(r"\n\w+: message (\d+) ").unwrap();
    match re.captures(step) {
        Some(c) if step.contains("Here is one long text in place of two.") => format!("m{}", &c[1]),
        _ => "join".into(),
    }
}

struct FakeConv {
    fake: Arc<Fake>,
    step: String,
    attempt: usize,
}

struct Model(Arc<Fake>);

fn fake_who() -> Who {
    Who {
        agent: "fake-harness".into(),
        model: "fake".into(),
        session: "fake-session".into(),
    }
}

impl Backend for Model {
    fn jobs(&self) -> usize {
        self.0.jobs
    }

    fn agent(&self) -> &str {
        "fake-harness"
    }

    fn model(&self) -> &str {
        "fake"
    }

    fn open(&self, system: &str) -> Result<Box<dyn Conversation>> {
        assert!(
            system.starts_with("Salam. Your task is to combine two short texts into one summary.")
        );
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeConv {
            fake: self.0.clone(),
            step: String::new(),
            attempt: 0,
        }))
    }
}

impl Conversation for FakeConv {
    fn say(&mut self, message: &[Block]) -> Result<String> {
        let f = &self.fake;
        f.says.fetch_add(1, Ordering::SeqCst);
        if self.attempt == 0 {
            let [step] = message else {
                panic!("a call is the step alone, without context: {message:?}");
            };
            let ids = Regex::new(r"(?m)^\d+\+\d+\|").unwrap();
            assert!(
                !ids.is_match(&step.text) && !step.text.contains(PLACEHOLDER),
                "{}",
                step.text
            );
            self.step = step.text.clone();
            f.log.lock().unwrap().push(tag(&self.step));
        } else {
            assert_eq!(message.len(), 1);
            f.retries.lock().unwrap().push(message[0].text.clone());
        }
        self.attempt += 1;
        let now = f.running.fetch_add(1, Ordering::SeqCst) + 1;
        f.peak.fetch_max(now, Ordering::SeqCst);
        if let Some(m) = &f.meet {
            // `peak` rises before the lock is taken and is read under it, so no notice is lost.
            let held = m.lock.lock().unwrap();
            m.met.notify_all();
            if !*held {
                let (mut held, wait) = m
                    .met
                    .wait_timeout_while(held, MEET, |_| f.peak.load(Ordering::SeqCst) < 2)
                    .unwrap();
                *held = wait.timed_out();
            }
        }
        thread::sleep(Duration::from_millis(2));
        f.running.fetch_sub(1, Ordering::SeqCst);
        (f.reply)(&self.step, self.attempt)
    }

    fn session(&self) -> String {
        "fake-session".into()
    }

    /// Every request: 100 tokens in, 10 out, a cent.
    fn used(&self) -> Usage {
        Usage {
            input: 100,
            output: 10,
            cost: 0.01,
            ..Usage::default()
        }
    }
}

fn compactor<'s>(s: &'s Store, fake: &Arc<Fake>, opts: Options) -> Compactor<'s> {
    Compactor::new(s, Arc::new(Model(fake.clone())), opts)
        .unwrap()
        .expect("the lock is free")
}

fn opts(budget: u64) -> Options {
    Options {
        retry: Duration::from_millis(20),
        retries: 3,
        budget,
        ..Options::default()
    }
}

/// Every view part in order: tiles `[0, t)`.
fn check_tiles(m: &Mem) {
    let mut at = 0;
    for c in m.view() {
        assert_eq!(c.id(), at, "gap or overlap at {at}");
        at = c.end();
    }
    assert_eq!(at, m.t());
}

fn mergeable(m: &Mem) -> bool {
    m.view().windows(2).any(|w| {
        let (a, b) = (w[0], w[1]);
        a.l == b.l && a.i % 2 == 0 && b.i == a.i + 1 && m.built(a.parent())
    })
}

#[test]
fn memory_alone_prints_the_view() {
    let (_home, d) = store();
    assert_eq!(run(&d, &["note", "the first note"]).code, 0);
    let view = run(&d, &["view"]);
    assert_eq!(view.code, 0, "{}", view.stderr);
    assert!(view.stdout.contains("the first note"), "{}", view.stdout);
    assert_eq!(run(&d, &[]).stdout, view.stdout);
}

#[test]
fn the_view_folds_incrementally() {
    let mut m = Mem::new(6000);
    let mut seed = 12345u64;
    let mut rand = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed >> 33
    };
    let mut prev = BTreeSet::new();
    let mut merges = 0;
    for i in 0..1200u64 {
        m.add_message();
        let short = rand() % 10 < 3;
        loop {
            let due = m.due(|_| false, usize::MAX);
            if due.is_empty() {
                break;
            }
            for c in due {
                let n = if c.l == 0 && short {
                    40
                } else {
                    150 + (rand() % 60) as usize
                };
                m.add_node(c, "y".repeat(n));
            }
        }
        check_tiles(&m);
        assert!(m.all_built(), "after {i}");
        let size: u64 = m
            .view()
            .iter()
            .map(|&c| m.text(c).unwrap().len() as u64)
            .sum();
        assert_eq!(size, m.size());
        assert!(
            size <= m.budget() || !mergeable(&m),
            "over budget with a mergeable pair"
        );
        let bounds: BTreeSet<u64> = m.view().iter().map(|c| c.id()).collect();
        let split = bounds.iter().any(|b| *b < i && !prev.contains(b));
        assert!(!split, "a part was split after message {i}");
        if bounds.len() < prev.len() + 1 {
            merges += 1;
        }
        prev = bounds;
        if i % 100 == 99 {
            let mut copy = m.clone();
            copy.refold();
            assert_eq!(copy.view(), m.view(), "refold differs after {i}");
        }
    }
    assert!(merges > 100, "{merges} merges");
    assert!(m.view().len() < 80, "{} lines", m.view().len());
    assert!(
        m.size() > 6000 - 400,
        "the view stays near its budget: {}",
        m.size()
    );
}

#[test]
fn due_is_every_ready_node_oldest_level_first() {
    let mut m = Mem::new(VIEW);
    for _ in 0..6 {
        m.add_message();
    }
    let leaves = |is: &[u64]| is.iter().map(|&i| Coord::leaf(i)).collect::<Vec<_>>();
    assert_eq!(m.due(|_| false, 10), leaves(&[0, 1, 2, 3, 4, 5]));
    m.add_node(Coord::leaf(0), "a".into());
    m.add_node(Coord::leaf(1), "b".into());
    let mut want = leaves(&[2, 3, 4, 5]);
    want.push(Coord::new(1, 0));
    assert_eq!(m.due(|_| false, 10), want);
    assert_eq!(m.due(|c| c.l == 0, 10), [Coord::new(1, 0)]);
    assert_eq!(m.due(|_| false, 1), [Coord::leaf(2)]);
    m.add_node(Coord::leaf(3), "d".into());
    let mut want = leaves(&[2, 4, 5]);
    want.push(Coord::new(1, 0));
    assert_eq!(m.due(|_| false, 10), want);
    assert_eq!(m.lines()[2..4], [format!("2|{PLACEHOLDER}"), "3|d".into()]);
    assert!(m.render().starts_with("<chat>\n0|a\n1|b\n") && m.render().ends_with("\n</chat>"));
}

#[test]
fn short_messages_are_their_own_nodes() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let (first, built, snap) = Append {
        msg: "t".into(),
        items: vec![
            msg(Kind::User, "hi\nthere"),
            msg(Kind::Ai, "hello"),
            msg(Kind::Tool, "Bash {\"command\":\"ls\"}\nsrc"),
        ],
    }
    .apply(&s)
    .unwrap();
    assert_eq!(first, 0);
    let names: Vec<_> = built.iter().map(|(c, t)| format!("{c}={t}")).collect();
    assert_eq!(
        names,
        [
            "0=user: hi there",
            "1=ai: hello",
            "0+2=user: hi there ai: hello",
            "2="
        ],
        "a tool call's line is empty"
    );
    let free = snap.node(Coord::new(1, 0)).unwrap().unwrap();
    assert_eq!(free.who, Who::default());
    assert_eq!(free.origin, s.origin());
    let exact = "x".repeat(NODE);
    let line = exact.clone();
    let (_, built, snap) = Append {
        msg: "t".into(),
        items: vec![msg(Kind::Note, exact.clone())],
    }
    .apply(&s)
    .unwrap();
    let names: Vec<_> = built.iter().map(|(c, t)| format!("{c}={t}")).collect();
    assert_eq!(
        names,
        [format!("3={line}"), format!("2+2={line}")],
        "a merge with tool calls only is its other side"
    );
    assert!(
        snap.node(Coord::new(2, 0)).unwrap().is_none(),
        "the merge of a long line and a full one is not free"
    );
    assert_eq!(
        zoom(&snap, 2, 2, None).unwrap().unwrap(),
        format!("2|{HIDDEN}\n3|{line}")
    );
    let (built, _) = PutNode {
        node: Coord::new(2, 0),
        who: fake_who(),
        text: "merged".into(),
    }
    .apply(&s)
    .unwrap();
    assert_eq!(built.len(), 1);
    let (again, _) = PutNode {
        node: Coord::new(2, 0),
        who: fake_who(),
        text: "other".into(),
    }
    .apply(&s)
    .unwrap();
    assert!(again.is_empty(), "built nodes never change");
    assert_eq!(
        zoom(&s.snapshot().unwrap(), 0, 4, None).unwrap().unwrap(),
        format!("0|user: hi there\n1|ai: hello\n2|{HIDDEN}\n3|{line}"),
        "a line over a free half and a merged half opens into all four messages"
    );
    assert!(
        PutNode {
            node: Coord::new(3, 0),
            who: fake_who(),
            text: "x".into(),
        }
        .apply(&s)
        .is_err()
    );
    let m = Mem::load(&s.snapshot().unwrap(), VIEW).unwrap();
    assert_eq!(m.t(), 4);
    assert!((0..4).all(|i| m.built(Coord::leaf(i))));
    let view = run(&d, &["view"]).stdout;
    assert_eq!(
        line_ids(body(&view)),
        [(0, 1), (1, 1), (3, 1)],
        "the view leaves out tool calls: {view}"
    );
}

#[test]
fn zoom_opens_two_levels() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let items: Vec<_> = (0..16)
        .map(|i| msg(Kind::User, format!("w{i}\nm")))
        .collect();
    Append {
        msg: "t".into(),
        items,
    }
    .apply(&s)
    .unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::Ai, long(16))],
    }
    .apply(&s)
    .unwrap();
    let snap = s.snapshot().unwrap();
    let z = |id, n| zoom(&snap, id, n, None).unwrap();
    let pair = |i: u64| format!("user: w{i} m user: w{} m", i + 1);
    let four = |i: u64| format!("{} {}", pair(i), pair(i + 2));
    assert_eq!(z(1, 1).unwrap(), "1|user: w1\nm");
    assert_eq!(z(16, 1).unwrap(), format!("16|ai: {}", long(16)));
    assert_eq!(
        z(0, 16).unwrap(),
        format!(
            "0+4|{}\n4+4|{}\n8+4|{}\n12+4|{}",
            four(0),
            four(4),
            four(8),
            four(12)
        ),
        "a deep line opens into its four grandchildren"
    );
    assert_eq!(
        z(8, 8).unwrap(),
        format!(
            "8+2|{}\n10+2|{}\n12+2|{}\n14+2|{}",
            pair(8),
            pair(10),
            pair(12),
            pair(14)
        )
    );
    assert_eq!(
        z(4, 4).unwrap(),
        "4|user: w4 m\n5|user: w5 m\n6|user: w6 m\n7|user: w7 m",
        "+4 opens into its messages"
    );
    assert_eq!(
        z(0, 2).unwrap(),
        "0|user: w0 m\n1|user: w1 m",
        "+2 opens into its two messages"
    );
    assert_eq!(
        z(16, 2),
        None,
        "16+2 is not built: message 17 has no line yet"
    );
    assert_eq!(z(3, 2), None);
    assert_eq!(z(0, 32), None);
    assert_eq!(z(17, 1), None);
    assert_eq!(z(0, 3), None, "+3 is not a line");
    let meta = Meta {
        time: false,
        fields: vec![Field::Kind, Field::Agent],
    };
    let ts = snap.message(0).unwrap().ts;
    let day = format!("{}-{}-{}", &ts[..4], &ts[4..6], &ts[6..8]);
    assert_eq!(
        zoom(&snap, 0, 2, Some(&meta)).unwrap().unwrap(),
        format!("{day}\n0|user|-|user: w0 m\n1|user|-|user: w1 m")
    );
    assert_eq!(
        zoom(&snap, 16, 1, Some(&Meta::default())).unwrap().unwrap(),
        format!("{day}\n16|ai: {}", long(16))
    );
}

#[test]
fn the_compactor_builds_everything_and_settles() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let items: Vec<_> = (0..12).map(|i| msg(Kind::User, long(i))).collect();
    Append {
        msg: "t".into(),
        items,
    }
    .apply(&s)
    .unwrap();
    let fake = Arc::new(Fake::summaries().meeting().jobs(3));
    let mut c = compactor(&s, &fake, opts(VIEW));
    c.run(|_| Ok(())).unwrap();
    let log = fake.log.lock().unwrap().clone();
    let mut leaves: Vec<_> = log.iter().filter(|t| t.starts_with('m')).cloned().collect();
    leaves.sort_by_key(|t| t[1..].parse::<u64>().unwrap());
    assert_eq!(
        leaves,
        (0..12).map(|i| format!("m{i}")).collect::<Vec<_>>(),
        "every message once"
    );
    assert_eq!(log.len(), 12 + 6 + 3 + 1);
    let peak = fake.peak.load(Ordering::SeqCst);
    assert!(
        (2..=3).contains(&peak),
        "peak {peak}: with 1, no second call ran within {MEET:?} of the first"
    );
    assert_eq!(c.built(), 22);
    let snap = s.snapshot().unwrap();
    assert!(snap.node(Coord::new(3, 0)).unwrap().is_some());
    assert!(snap.node(Coord::new(4, 0)).unwrap().is_none());
    let leaf = snap.node(Coord::leaf(0)).unwrap().unwrap();
    assert_eq!((leaf.who, leaf.origin.as_str()), (fake_who(), s.origin()));
    let loaded = Mem::load(&snap, VIEW).unwrap();
    for l in 0..4 {
        for i in 0..12 >> l {
            let k = Coord::new(l, i);
            assert_eq!(loaded.text(k), c.mem().text(k), "{k}");
        }
    }
    assert!(
        Compactor::new(&s, Arc::new(Model(fake.clone())), Options::default())
            .unwrap()
            .is_none()
    );
    drop(c);
    assert!(
        Compactor::new(&s, Arc::new(Model(fake.clone())), Options::default())
            .unwrap()
            .is_some()
    );
}

#[test]
fn the_compactor_folds_the_view_under_its_budget() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let fake = Arc::new(Fake::summaries());
    let mut c = compactor(&s, &fake, opts(3000));
    for i in 0..100 {
        Append {
            msg: "t".into(),
            items: vec![msg(Kind::Ai, long(i))],
        }
        .apply(&s)
        .unwrap();
        c.run(|_| Ok(())).unwrap();
        check_tiles(c.mem());
        assert!(c.mem().size() <= 3000 || !mergeable(c.mem()));
    }
    assert!(c.mem().view().len() < 30);
}

#[test]
fn notes_added_one_at_a_time_are_each_summarised_once() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let fake = Arc::new(Fake::summaries());
    let mut c = compactor(&s, &fake, opts(VIEW));
    for i in 0..100 {
        Append {
            msg: "t".into(),
            items: vec![msg(Kind::Ai, long(i))],
        }
        .apply(&s)
        .unwrap();
        c.run(|_| Ok(())).unwrap();
        assert!(c.mem().built(Coord::leaf(i)), "note {i}");
    }
    let log = fake.log.lock().unwrap().clone();
    let notes: Vec<_> = log.iter().filter(|t| t.starts_with('m')).cloned().collect();
    assert_eq!(notes, (0..100).map(|i| format!("m{i}")).collect::<Vec<_>>());
    assert_eq!(log.len(), 100 + 50 + 25 + 12 + 6 + 3 + 1);
}

/// A note is added while two calls run. The first call to end takes it in, and its own call
/// starts beside the one still running.
#[test]
fn a_note_added_while_calls_run_is_summarised_once_and_beside_them() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let add = |s: &Store, i| {
        Append {
            msg: "t".into(),
            items: vec![msg(Kind::Ai, long(i))],
        }
        .apply(s)
        .unwrap();
    };
    add(&s, 0);
    add(&s, 1);
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    let late = Arc::new(AtomicUsize::new(0));
    let missed = late.clone();
    let fake = Arc::new(Fake::new(move |step, _| {
        let tag = tag(step);
        match tag.as_str() {
            // Runs until the added note's call does.
            "m0" if rx.lock().unwrap().recv_timeout(MEET).is_err() => {
                missed.fetch_add(1, Ordering::SeqCst);
            }
            "m1" => add(&Store::open(&site(&d)).unwrap(), 2),
            "m2" => tx.send(()).unwrap(),
            _ => {}
        }
        Ok(format!("{tag:.<300}"))
    }));
    let mut c = compactor(&s, &fake, opts(VIEW));
    c.run(|_| Ok(())).unwrap();
    let mut log = fake.log.lock().unwrap().clone();
    log.sort();
    assert_eq!(
        log,
        ["join", "m0", "m1", "m2"],
        "one call for each note, and one for the summary of the first two"
    );
    assert!((0..3).all(|i| c.mem().built(Coord::leaf(i))));
    assert_eq!(
        late.load(Ordering::SeqCst),
        0,
        "no call for the added note started within {MEET:?}, while the first note's ran"
    );
}

#[test]
fn notes_from_elsewhere_are_picked_up() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&s)
    .unwrap();
    let fake = Arc::new(Fake::summaries());
    let mut c = compactor(&s, &fake, opts(VIEW));
    let other = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::Note, long(1))],
    }
    .apply(&other)
    .unwrap();
    c.run(|_| Ok(())).unwrap();
    assert_eq!(c.mem().t(), 2);
    assert!(c.mem().built(Coord::new(1, 0)));
}

#[test]
fn overshoots_are_retried_in_the_same_conversation() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&s)
    .unwrap();
    let fake = Arc::new(Fake::new(|_, attempt| {
        Ok(format!("  {}  ", "z".repeat(600 - 40 * attempt)))
    }));
    let mut c = compactor(&s, &fake, opts(VIEW));
    c.run(|_| Ok(())).unwrap();
    assert_eq!(
        (
            fake.calls.load(Ordering::SeqCst),
            fake.says.load(Ordering::SeqCst)
        ),
        (1, 3)
    );
    assert_eq!(c.mem().text(Coord::leaf(0)).unwrap().len(), 480);
    let retries = fake.retries.lock().unwrap().clone();
    assert!(
        retries.iter().all(
            |r| r.contains("too long to save. Write it again in at most ")
                && r.contains(", between the same tags. ")
        ),
        "{retries:?}"
    );

    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(1))],
    }
    .apply(&s)
    .unwrap();
    let stubborn = Arc::new(Fake::new(|_, attempt| Ok("w".repeat(700 - attempt))));
    drop(c);
    let mut c = compactor(&s, &stubborn, opts(VIEW));
    c.run(|_| Ok(())).unwrap();
    assert_eq!(
        stubborn.calls.load(Ordering::SeqCst),
        2,
        "message 1, then 0+2"
    );
    assert_eq!(stubborn.says.load(Ordering::SeqCst), 10, "TRIES each");
    assert_eq!(
        c.mem().text(Coord::leaf(1)).unwrap().len(),
        695,
        "the shortest try"
    );
}

/// What each call of a build is shown after its ruler, by the notes it covers, over `notes` notes
/// that are never joined free, a power of two; `levels` is `source-levels`, a summary of notes 0
/// to 3 reads `s0-3`.
fn shown(notes: u64, levels: Option<u64>) -> std::collections::BTreeMap<String, String> {
    let (_home, d) = store();
    let note = |i| msg(Kind::Note, format!("n{i} {}", "x".repeat(300)));
    Append {
        msg: "t".into(),
        items: (0..notes).map(note).collect(),
    }
    .apply(&Store::open(&site(&d)).unwrap())
    .unwrap();
    let steps = Arc::new(Mutex::new(std::collections::BTreeMap::new()));
    let log = steps.clone();
    let fake = Arc::new(Fake::new(move |step, _| {
        let (_, step) = step.split_once("\n\n").unwrap();
        let step = step.replace(&format!(" {}", "x".repeat(300)), "");
        // The two texts to combine alone say what the summary covers.
        let texts = step.split("\n\n").next().unwrap();
        let notes: Vec<u64> = Regex::new(r"\d+")
            .unwrap()
            .find_iter(texts.split_once('\n').unwrap().1)
            .map(|m| m.as_str().parse().unwrap())
            .collect();
        let name = format!("s{}-{}", notes[0], notes[notes.len() - 1]);
        log.lock().unwrap().insert(name.clone(), step.clone());
        Ok(format!("{name} {}", "x".repeat(300)))
    }));
    let config = quiet(Config {
        source_levels: levels,
        ..Config::default()
    });
    let rt = Runtime {
        config: Box::new(move || Ok(config.clone())),
        ..runtime(Arc::new(Model(fake)))
    };
    let r = run_rt(&d, &rt, &["build"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps.len() as u64, notes - 1, "{steps:?}");
    steps
}

const TWO: &str = "Here are two texts, the earlier one first. Combine them into one summary, in at most 50 words:\n";
const BELOW: &str = "\n\nBelow is what these two texts were made from, oldest first, with each text listed under the one it went into. Use it to check what the two texts mean, who decided each thing and whether it still stands, and to spell names as they were first written.\n\n";

#[test]
fn at_one_source_level_a_summary_s_writer_is_shown_only_the_two_texts_it_combines() {
    let steps = shown(8, Some(1));
    assert_eq!(steps["s0-1"], format!("{TWO}Earlier: n0\nLater: n1"));
    assert_eq!(steps["s0-7"], format!("{TWO}Earlier: s0-3\nLater: s4-7"));
}

/// Over 32 notes, so that a fifth level, the notes, is left to show.
#[test]
fn a_summary_s_writer_is_shown_four_levels_unless_source_levels_is_set() {
    let steps = shown(32, None);
    assert_eq!(
        steps["s0-31"],
        format!(
            "{TWO}Earlier: s0-15\nLater: s16-31{BELOW}\
             The earlier text was made from:\n\
             - s0-7\n  - s0-3\n    - s0-1\n    - s2-3\n  - s4-7\n    - s4-5\n    - s6-7\n\
             - s8-15\n  - s8-11\n    - s8-9\n    - s10-11\n  - s12-15\n    - s12-13\n    - s14-15\n\n\
             The later text was made from:\n\
             - s16-23\n  - s16-19\n    - s16-17\n    - s18-19\n  - s20-23\n    - s20-21\n    - s22-23\n\
             - s24-31\n  - s24-27\n    - s24-25\n    - s26-27\n  - s28-31\n    - s28-29\n    - s30-31"
        )
    );
    assert_eq!(steps, shown(32, Some(4)));
}

#[test]
fn source_levels_shows_a_summary_s_writer_the_texts_beneath_the_two_down_to_the_notes() {
    let steps = shown(8, Some(2));
    assert_eq!(
        steps["s0-7"],
        format!(
            "{TWO}Earlier: s0-3\nLater: s4-7{BELOW}\
             The earlier text was made from:\n- s0-1\n- s2-3\n\n\
             The later text was made from:\n- s4-5\n- s6-7"
        )
    );
    let steps = shown(8, Some(9));
    assert_eq!(
        steps["s0-1"],
        format!("{TWO}Earlier: n0\nLater: n1"),
        "nothing is beneath two notes"
    );
    assert_eq!(
        steps["s0-7"],
        format!(
            "{TWO}Earlier: s0-3\nLater: s4-7{BELOW}\
             The earlier text was made from:\n- s0-1\n  - n0\n  - n1\n- s2-3\n  - n2\n  - n3\n\n\
             The later text was made from:\n- s4-5\n  - n4\n  - n5\n- s6-7\n  - n6\n  - n7"
        )
    );
}

/// A memory of one long message, built by a model that gives `replies` in turn: what the build
/// printed, the memory's view, and the requests after the first.
fn built_from(replies: &[&str]) -> (Out, String, Vec<String>) {
    let (_home, d) = store();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&Store::open(&site(&d)).unwrap())
    .unwrap();
    let said = AtomicUsize::new(0);
    let replies: Vec<String> = replies.iter().map(|r| r.to_string()).collect();
    let fake = Arc::new(Fake::untagged(move |_, _| {
        let n = said.fetch_add(1, Ordering::SeqCst);
        Ok(replies[n % replies.len()].clone())
    }));
    let built = run_rt(&d, &runtime(Arc::new(Model(fake.clone()))), &["build"]);
    let retries = fake.retries.lock().unwrap().clone();
    (built, run(&d, &["view"]).stdout, retries)
}

#[test]
fn only_what_is_between_the_tags_is_saved() {
    // The remarks alone would be over the limit.
    let remarks = "I left out much, as the text is long. ".repeat(20);
    let cases = [
        (
            format!("Here it is:\n<summary>user: keep replies\nshort</summary>\n{remarks}"),
            "user: keep replies short",
        ),
        (
            "<summary>ai: a reply goes between <summary> and </summary> now</summary>".into(),
            "ai: a reply goes between <summary> and </summary> now",
        ),
    ];
    for (reply, saved) in cases {
        let (built, view, retries) = built_from(&[&reply]);
        assert_eq!(built.code, 0, "{}", built.stdout);
        assert!(view.contains(&format!("0|{saved}\n")), "{view}");
        assert_eq!(retries, [""; 0]);
    }
}

#[test]
fn a_reply_without_the_tags_is_asked_for_again_once_and_never_saved() {
    let (built, view, retries) =
        built_from(&["Shall I go on?", "<summary>ai: fixed the parser</summary>"]);
    assert_eq!(built.code, 0, "{}", built.stdout);
    assert!(view.contains("0|ai: fixed the parser\n"), "{view}");
    assert_eq!(
        retries,
        [
            "Your reply has no <summary> tag, so nothing was saved. Write the summary again, between <summary> and </summary>."
        ]
    );

    let (built, view, retries) = built_from(&["Shall I go on?", "<summary>Shall I?"]);
    assert_eq!(built.code, 1, "{}", built.stdout);
    assert!(
        built.stdout.contains(
            "asked twice, the model's reply has no </summary> tag after <summary>; it starts \"<summary>Shall I?\""
        ),
        "{}",
        built.stdout
    );
    assert!(!view.contains("Shall I"), "{view}");
    assert_eq!(retries.len(), 4, "once in each of the 4 tries: {retries:?}");
}

/// Each failure in `events`: its node, its error and the try after it.
fn failures(events: &[Event]) -> Vec<(Coord, &str, usize)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Failed {
                node, error, next, ..
            } => Some((*node, error.as_str(), *next)),
            _ => None,
        })
        .collect()
}

#[test]
fn failures_are_retried_and_each_reported() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&s)
    .unwrap();
    let left = Arc::new(Mutex::new(3));
    let l2 = left.clone();
    let fake = Arc::new(Fake::new(move |_, _| {
        let mut n = l2.lock().unwrap();
        if *n > 0 {
            *n -= 1;
            bail!("overloaded");
        }
        Ok("a summary".into())
    }));
    let mut c = compactor(&s, &fake, opts(VIEW));
    let mut events = Vec::new();
    c.run(|c| {
        events.extend(c.take_events());
        Ok(())
    })
    .unwrap();
    let leaf = Coord::leaf(0);
    assert_eq!(
        failures(&events),
        [
            (leaf, "overloaded", 2),
            (leaf, "overloaded", 3),
            (leaf, "overloaded", 4)
        ]
    );
    assert!(
        matches!(events.last(), Some(Event::Built { node, chars: 9, .. }) if *node == leaf),
        "{events:?}"
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 4);
    assert_eq!(c.mem().text(Coord::leaf(0)), Some("a summary"));
    let blanks = AtomicUsize::new(0);
    let empty = Arc::new(Fake::new(move |_, _| {
        let n = blanks.fetch_add(1, Ordering::SeqCst);
        Ok(if n < 2 { "  ".into() } else { "x".into() })
    }));
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(1))],
    }
    .apply(&s)
    .unwrap();
    drop(c);
    let mut c = compactor(&s, &empty, opts(VIEW));
    c.run(|_| Ok(())).unwrap();
    let events = c.take_events();
    let leaf = Coord::leaf(1);
    assert_eq!(
        failures(&events),
        [(
            leaf,
            "asked twice, the model's reply has nothing between <summary> and </summary>; \
             it starts \"<summary>  </summary>\"",
            2
        )]
    );
    assert!(
        events.contains(&Event::Joined(Coord::new(1, 0))),
        "{events:?}"
    );
}

#[test]
fn a_node_failing_past_its_retries_stops_the_compactor() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&s)
    .unwrap();
    let dead = Arc::new(Fake::new(|_, _| bail!("logged out")));
    let mut c = compactor(&s, &dead, opts(VIEW));
    let e = c.run(|_| Ok(())).unwrap_err();
    let g = e.downcast_ref::<GaveUp>().expect("gave up");
    assert_eq!(
        (g.node, g.tries, g.error.as_str()),
        (Coord::leaf(0), 4, "logged out")
    );
    assert_eq!(
        dead.calls.load(Ordering::SeqCst),
        4,
        "the first try and 3 retries"
    );
    drop(c);
    let fine = Arc::new(Fake::summaries());
    let mut c = compactor(&s, &fine, opts(VIEW));
    c.run(|_| Ok(())).unwrap();
    assert!(c.mem().built(Coord::leaf(0)));
}

#[test]
fn a_build_whose_store_folder_moves_away_ends_at_once() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&s)
    .unwrap();
    let dir = s.dir().to_path_buf();
    let moved = Arc::new(Fake::new(move |_, _| {
        fs::rename(&dir, dir.with_extension("moved"))?;
        Err(fs::create_dir(dir.join(CALLS)).unwrap_err().into())
    }));
    // A first wait of five minutes, the longest a retry waits: a build that waited for one
    // stands out from one that ended at once, however busy the machine.
    let retry = RETRY * 30;
    let rt = Runtime {
        opts: Options {
            retry,
            ..Options::default()
        },
        ..runtime(Arc::new(Model(moved.clone())))
    };
    let start = Instant::now();
    let r = run_rt(&d, &rt, &["build"]);
    assert!(
        start.elapsed() < retry / 2,
        "it waited to try again: {:?}",
        start.elapsed()
    );
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert!(
        Regex::new(r"^The memory's folder \S+ is gone\. No such file or directory")
            .unwrap()
            .is_match(&r.stderr),
        "{}",
        r.stderr
    );
    assert_eq!(moved.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_call_that_panics_fails_and_the_compactor_gives_up() {
    let (_home, d) = store();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&Store::open(&site(&d)).unwrap())
    .unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let s = Store::open(&site(&d)).unwrap();
        let boom = Arc::new(Fake::new(|_, _| panic!("boom")));
        let r = compactor(&s, &boom, opts(VIEW)).run(|_| Ok(()));
        let _ = tx.send(r.map_err(|e| e.to_string()));
    });
    let r = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("the run returned");
    let e = r.unwrap_err();
    assert!(
        e.ends_with("after 4 failures in a row: the call panicked"),
        "{e}"
    );
}

#[test]
fn a_summariser_on_a_dead_backend_gives_up_and_frees_the_lock() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0)), msg(Kind::User, long(1))],
    }
    .apply(&s)
    .unwrap();
    let dead = Fake::new(|_, _| bail!("usage limit reached"));
    let r = run_rt(&d, &runtime(Arc::new(Model(Arc::new(dead)))), &["build"]);
    assert_eq!(r.code, 1, "{}", r.stderr);
    for event in [
        r"\n\[0/3\]   retry [01]          try 2 of 4 in \d+s: usage limit reached\n",
        r"\n\[0/3\] gave up [01]          after 4 tries: usage limit reached\n",
        r"\nBuilt 0 summaries in \d+s: 0 by the model, 0 joined\.\n",
    ] {
        assert!(
            Regex::new(event).unwrap().is_match(&r.stdout),
            "{event}: {}",
            r.stdout
        );
    }
    assert!(
        Regex::new(r"\nGave up on [01] after 4 failures in a row: usage limit reached\. It stays pending; the summariser after the next note tries again\.\n$")
            .unwrap()
            .is_match(&r.stdout),
        "{}",
        r.stdout
    );
    let log = fs::read_to_string(site(&d).dir().join("summarise.log")).unwrap();
    let errors: Vec<&str> = log.lines().filter(|l| l.contains(" ERROR ")).collect();
    assert_eq!(errors.len(), 1, "{log}");
    assert!(
        Regex::new(r#": gave up node=[01] tries=4 error="usage limit reached" requests=\d+ retries=0 tokens=\d+ thinking=0 cost=[\d.]+ retry_tokens=0 retry_cost=0.0$"#)
            .unwrap()
            .is_match(errors[0]),
        "{log}"
    );
    assert!(!log.contains(" end "), "{log}");
    let m = Mem::load(&s.snapshot().unwrap(), VIEW).unwrap();
    assert!((0..2).all(|i| !m.built(Coord::leaf(i))));
    assert_eq!(ended(&run(&d, &["build"]).stdout), (3, 3, 0, None));
}

#[test]
fn a_life_through_the_cli() {
    let (_home, d) = store();
    let d = d.as_path();
    let r = run(d, &["note", &"x".repeat(507)]);
    assert!(r.code == 1 && r.stderr.contains("Too long"), "{}", r.stderr);
    let r = run(d, &["note", "two\nlines"]);
    assert!(r.code == 1 && r.stderr.contains("one line"));
    assert_eq!(run(d, &["note", "   "]).code, 1);
    let r = run(d, &["view"]);
    assert!(r.stdout.contains("No memories yet") && r.stdout.ends_with("You are awake.\n"));
    assert_eq!(run(d, &["build"]).stdout, "Nothing to build.\n");

    let seed = d.join("seed.txt");
    let lines: String = (0..40)
        .map(|i| format!("2020-01-{:02} message {i} {}\n", 1 + i / 2, "n".repeat(300)))
        .collect();
    fs::write(&seed, lines).unwrap();
    let r = run(d, &["import", seed.to_str().unwrap()]);
    assert_eq!(r.stdout, "Imported 40 notes, 0 to 39.\n", "{}", r.stderr);
    let r = run(d, &["note", "a short one"]);
    assert_eq!(r.stdout, "Saved as 40.\n");
    let r = run(d, &["note", &format!("big {}", "b".repeat(270))]);
    assert_eq!(r.stdout, "Saved as 41.\n");

    let view = run(d, &["view"]).stdout;
    let ts = Store::open(&site(d))
        .unwrap()
        .snapshot()
        .unwrap()
        .message(40)
        .unwrap()
        .ts;
    let (today, now) = (
        format!("{}-{}-{}", &ts[..4], &ts[4..6], &ts[6..8]),
        format!("{}:{}", &ts[9..11], &ts[11..13]),
    );
    assert!(
        body(&view).starts_with("2020-01-01\n0|message 0 nnn"),
        "{view}"
    );
    assert!(
        view.contains(&format!("\n{today}\n40|a short one\n")),
        "{view}"
    );
    let view = run(d, &["view", "--time", "--fields", "kind,repo"]).stdout;
    assert!(
        body(&view).starts_with("2020-01-01\n0|00:00|note|-|message 0 nnn"),
        "{view}"
    );
    assert!(
        view.contains(&format!("\n{today}\n40|{now}|note|")),
        "{view}"
    );
    assert!(view.ends_with(&format!("\n{AWAKE}\n")), "{view}");

    let rt = runtime(Arc::new(Model(Arc::new(Fake::summaries()))));
    let r = run_rt(d, &rt, &["build"]);
    assert!(ended(&r.stdout).1 > 0, "{}{}", r.stdout, r.stderr);
    let s = Store::open(&site(d)).unwrap();
    let snap = s.snapshot().unwrap();
    for l in 0..6 {
        for i in 0..42u64 >> l {
            assert!(
                snap.node(Coord::new(l, i)).unwrap().is_some(),
                "{}",
                Coord::new(l, i)
            );
        }
    }
    assert_eq!(run(d, &["build"]).stdout, "Nothing to build.\n");

    let eight = Config {
        view: View { lines: Some(8) },
        ..Config::default()
    };
    let view = run_sized(d, eight, &["view"]).stdout;
    let ids = line_ids(&view);
    assert_eq!(ids.len(), 8, "{view}");
    assert!(
        ids[0].0 == 0 && ids[0].1 > 1,
        "the oldest are summarized: {view}"
    );
    assert!(ids.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0), "{view}");
    assert_eq!(ids[7].0 + ids[7].1, 42, "{view}");

    let one = run(d, &["view"]).stdout;
    assert!(is_day(body(&one).lines().next().unwrap()), "{one}");
    assert!(
        one.ends_with(&format!("\n{AWAKE}\n")),
        "a short view is one part, with no footer: {one}"
    );
    run(d, &["note", "lands after the read"]);
    let whole = run(d, &["view", "--whole"]).stdout;
    assert!(whole.contains("\n42|lands after the read\n"), "{whole}");
    assert!(tiles(&line_ids(&whole), 0, 43), "{whole}");

    let z = run(d, &["zoom", "0+32"]).stdout;
    assert_eq!(z.lines().filter(|l| l.contains('|')).count(), 4, "{z}");
    assert!(
        z.starts_with("2020-01-01\n0+8|..01-04|") && z.contains("\n2020-01-13\n24+8|..01-16|"),
        "{z}"
    );
    assert!(
        run(d, &["zoom", "3"])
            .stdout
            .starts_with("2020-01-02\n3|message 3 n")
    );
    let leaves = run(d, &["zoom", "0+4"]).stdout;
    for l in leaves.lines().filter(|l| l.contains('|')) {
        let id = l.split_once('|').unwrap().0;
        assert!(!id.contains('+'), "one message prints a bare id: {l}");
        let z = run(d, &["zoom", id]).stdout;
        assert!(
            z.lines().nth(1).unwrap().starts_with(&format!("{id}|")),
            "{z}"
        );
    }
    let z = run(d, &["zoom", "32+8", "--fields", "repo"]).stdout;
    assert_eq!(z.lines().filter(|l| l.contains('|')).count(), 4, "{z}");
    assert!(z.starts_with("2020-01-17\n32+2|-|"), "{z}");
    assert!(z.contains("\n2020-01-20\n38+2|-|"), "{z}");
    assert_eq!(run(d, &["zoom", "0+64"]).stderr, "No line 0+64.");
    assert_eq!(run(d, &["zoom", "1+2"]).stderr, "No line 1+2.");
    assert!(run(d, &["zoom", "x"]).stderr.contains("not a line id"));

    let origin = Store::open(&site(d)).unwrap().origin().to_string();
    let show = run(d, &["show", "40"]).stdout;
    assert!(show.starts_with("40\nts      "));
    assert!(show.contains("\nkind    note\n") && show.contains("\ntext    a short one\n"));
    assert!(show.contains(&format!("\nkind    note\norigin  {origin}\nrepo    ")));
    let show = run(d, &["show", "0+2"]).stdout;
    assert!(
        show.contains(&format!(
            "\norigin  {origin}\nagent   fake-harness\nmodel   fake\nsession fake-session\ntext    join."
        )),
        "{show}"
    );

    let g = run(
        d,
        &["grep", "message 3\\b", "--time", "--fields", "origin,repo"],
    )
    .stdout;
    assert!(
        g.starts_with(&format!("2020-01-02\n3|00:00|{origin}|-|message 3 nnn")),
        "{g}"
    );
    let n = |args: &[&str]| run(d, args).stdout;
    assert_eq!(
        n(&["grep", "message 3\\b", "--origin", "NOPE"]),
        "No match.\n"
    );
    assert_eq!(
        n(&[
            "grep",
            "message 3\\b",
            "--origin",
            &origin.to_lowercase(),
            "-c"
        ]),
        "1 match.\n"
    );
    let all = n(&["grep", "^join", "-t", "-c"]);
    assert_eq!(
        n(&["grep", "^join", "-t", "-c", "--agent", "fake-harness"]),
        all
    );
    assert_eq!(
        n(&["grep", "^join", "-t", "-c", "--session", "fake-session"]),
        all
    );
    assert_eq!(n(&["grep", "^join", "-t", "-c", "--origin", &origin]), all);
    assert_eq!(
        n(&["grep", "^join", "-t", "--agent", "other"]),
        "No match.\n"
    );
    assert!(g.ends_with("\n1 match.\n"));
    let g = run(d, &["grep", "^join", "-t", "-c"]).stdout;
    assert!(
        Regex::new(r"^\d+ matches\.\n$").unwrap().is_match(&g),
        "{g}"
    );
    assert_eq!(
        run(d, &["grep", "join", "-t", "--kind", "note"]).stdout,
        "No match.\n"
    );
    let g = run(d, &["grep", "message", "-m", "5"]).stdout;
    let ids: Vec<&str> = g
        .lines()
        .filter_map(|l| l.split_once('|'))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, ["39", "38", "37", "36", "35"], "{g}");
    assert_eq!(g.lines().last().unwrap(), "Newest 5 of 40 matches.");
    let g = run(d, &["grep", "-E", "^message (3|4|9) ", "-C", "1"]).stdout;
    let ids: Vec<&str> = g
        .lines()
        .filter_map(|l| {
            l.split_once('|')
                .map(|(id, _)| id)
                .or((l == "--").then_some(l))
        })
        .collect();
    assert_eq!(
        ids,
        ["8", "9", "10", "--", "2", "3", "4", "5"],
        "passages newest first, each in order: {g}"
    );
    let g = run(d, &["grep", "big"]).stdout;
    assert!(g.starts_with(&format!("{today}\n41|big bbb")), "{g}");
    assert_eq!(run(d, &["grep", "^"]).code, 0);

    let bad = d.join("bad.txt");
    fs::write(&bad, "2019-01-01 too old\n").unwrap();
    assert!(
        run(d, &["import", bad.to_str().unwrap()])
            .stderr
            .contains("the log is in time order")
    );
    fs::write(&bad, "2099-01-02 later\n2099-01-01 back\n").unwrap();
    assert!(
        run(d, &["import", bad.to_str().unwrap()])
            .stderr
            .contains("line 2: date 2099-01-01 precedes")
    );
    fs::write(&bad, "2021-02-30 no such day\n").unwrap();
    assert!(
        run(d, &["import", bad.to_str().unwrap()])
            .stderr
            .contains("not a real date")
    );
}

#[test]
fn long_output_comes_in_parts_of_one_state_and_whole_on_a_terminal() {
    let (_home, d) = store();
    let d = &d;
    let seed = d.join("seed.txt");
    let big = format!("big {}", "y ".repeat(15_000))
        .trim_end()
        .to_string();
    let notes: String = (0..80)
        .map(|k| format!("2020-01-01 note {k} {}\n", "x".repeat(260)))
        .chain([format!("2020-01-02 {big}\n")])
        .collect();
    fs::write(&seed, notes).unwrap();
    assert_eq!(run(d, &["import", seed.to_str().unwrap()]).code, 0);

    let whole = run(d, &["view", "--whole", "--time"]).stdout;
    let first = run(d, &["view", "--time"]).stdout;
    let body = first
        .strip_prefix("ai memory view --time, part 1 of 2.\n")
        .expect(&first);
    let (body, next) = body.split_once("\nNext: ai page ").unwrap();
    let next = next.strip_suffix('\n').unwrap();
    assert!(Regex::new(r"^\d+:2$").unwrap().is_match(next), "{next}");
    run(d, &["note", "lands between two parts"]);
    let second = page(next);
    let rest = second
        .strip_prefix("ai memory view --time, part 2 of 2.\n")
        .expect(&second);
    assert_eq!(
        format!("{body}\n{rest}"),
        whole,
        "the parts come from one state"
    );
    assert!(!whole.contains("lands between"), "{whole}");
    assert!(whole.ends_with(&format!("\n{AWAKE}\n")), "{whole}");
    assert_eq!(page(next), second, "a part reads again as saved");

    let terminal = Runtime {
        terminal: true,
        ..runtime(Arc::new(Model(Arc::new(Fake::summaries()))))
    };
    let shown = run_rt(d, &terminal, &["view"]).stdout;
    assert!(
        shown.contains("\n81|lands between two parts\n")
            && shown.ends_with(&format!("\n{AWAKE}\n")),
        "a terminal reads the latest whole: {shown}"
    );

    let first = run(d, &["zoom", "80"]).stdout;
    let body = first
        .strip_prefix("ai memory zoom 80, part 1 of 2.\n")
        .expect(&first);
    let (body, next) = body.split_once("\nNext: ai page ").unwrap();
    let second = page(next.trim_end());
    let rest = second
        .strip_prefix("ai memory zoom 80, part 2 of 2.\n")
        .unwrap();
    assert_eq!(format!("{body}{rest}"), format!("2020-01-02\n80|{big}\n"));
    assert_eq!(
        run_rt(d, &terminal, &["zoom", "80"]).stdout,
        format!("2020-01-02\n80|{big}\n"),
        "a terminal reads a zoom whole"
    );

    let ids = |out: &str| -> Vec<String> {
        out.lines()
            .filter_map(|l| l.split_once('|'))
            .map(|(id, _)| id.to_string())
            .collect()
    };
    let first = run(d, &["grep", "^note", "--time"]).stdout;
    let (header, rest) = first.split_once('\n').unwrap();
    let parts = Regex::new(
        r"^ai memory grep '\^note' --time, part 1 of 2, newest first: (\d+) of 80 matches\.$",
    )
    .unwrap();
    let caps = parts.captures(header).expect(header);
    let shown: usize = caps[1].parse().unwrap();
    let (newer, next) = rest.split_once("Next: ai page ").unwrap();
    assert!(newer.len() < 20_000);
    run(d, &["note", "note lands between two parts"]);
    let second = page(next.trim_end());
    let (header, older) = second.split_once('\n').unwrap();
    assert_eq!(
        header,
        format!(
            "ai memory grep '^note' --time, part 2 of 2, newest first: {} of 80 matches.",
            80 - shown
        )
    );
    let want: Vec<String> = (0..80).rev().map(|k| k.to_string()).collect();
    assert_eq!(
        [ids(newer), ids(older)].concat(),
        want,
        "every match once, newest first, from one state"
    );
    let whole = run_rt(d, &terminal, &["grep", "^note"]).stdout;
    assert_eq!(
        ids(&whole),
        [vec!["82".into()], want].concat(),
        "a terminal reads the latest search whole, newest first"
    );
    assert!(whole.ends_with("\n81 matches.\n"), "{whole}");
}

#[test]
fn the_instructions_say_how_to_read_the_memory_and_what_to_note() {
    let text = ai_tools::memory::instructions(&Config::default());
    assert!(text.starts_with("## Memory\n"), "{text}");
    assert!(text.contains("ai memory note \"<one line, at most 280 characters>\""));
    assert!(text.contains("run\n`ai memory view` before you do anything else"));
    assert!(
        text.contains("Leave out today's date: it is recorded with the note, and\nshown above it.")
    );
    assert!(text.contains("Leave out the state of git branches too: git shows it."));
    assert!(!text.contains("ai memory build"));
}

#[test]
fn every_store_has_one_origin_stamped_on_what_it_writes() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let origin = s.origin().to_string();
    assert!(
        Regex::new("^[0-9A-HJKMNP-TV-Z]{6}$")
            .unwrap()
            .is_match(&origin)
    );
    assert_eq!(
        fs::read_to_string(site(&d).dir().join("origin")).unwrap(),
        format!("{origin}\n")
    );
    assert_eq!(Store::open(&site(&d)).unwrap().origin(), origin);

    let old = Message {
        ts: "20250102T030405Z".into(),
        origin: "OLD123".into(),
        place: Place {
            repo: "acme/widget".into(),
            head: "0123456789ab".into(),
            branch: "main".into(),
            ..Place::default()
        },
        who: Who {
            agent: "codex".into(),
            model: "gpt".into(),
            session: "s9".into(),
        },
        ..msg(Kind::Note, "kept as given")
    };
    Append {
        msg: "restore".into(),
        items: vec![old.clone(), msg(Kind::Note, "stamped")],
    }
    .apply(&s)
    .unwrap();
    let snap = s.snapshot().unwrap();
    assert_eq!(snap.message(0).unwrap(), old);
    assert_eq!(snap.message(1).unwrap().origin, origin);
    assert_eq!(snap.node(Coord::leaf(0)).unwrap().unwrap().origin, origin);

    fs::write(site(&d).dir().join("origin"), "NEW456\n").unwrap();
    let s = Store::open(&site(&d)).unwrap();
    assert_eq!(s.origin(), "NEW456");
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::Note, "after")],
    }
    .apply(&s)
    .unwrap();
    assert_eq!(s.snapshot().unwrap().message(2).unwrap().origin, "NEW456");

    for bad in ["two words\n", "\n"] {
        fs::write(site(&d).dir().join("origin"), bad).unwrap();
        assert!(
            Store::open(&site(&d))
                .err()
                .unwrap()
                .to_string()
                .ends_with("/origin is not an origin: one word.")
        );
    }
}

#[test]
fn the_log_is_in_time_order() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let at = |ts: &str| Message {
        ts: ts.into(),
        ..msg(Kind::Note, "dated")
    };
    assert!(msg(Kind::Note, "x").ts.is_empty(), "stamped by the store");
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::Note, "now")],
    }
    .apply(&s)
    .unwrap();
    let now = s.snapshot().unwrap().message(0).unwrap().ts;
    assert_eq!(now.len(), 16);
    let Err(e) = Append {
        msg: "t".into(),
        items: vec![at("20200101T000000Z")],
    }
    .apply(&s) else {
        panic!("an earlier ts was appended");
    };
    assert!(
        e.to_string().contains("2020-01-01 00:00 cannot follow"),
        "{e}"
    );
    Append {
        msg: "t".into(),
        items: vec![at("29990101T000000Z"), msg(Kind::Note, "late")],
    }
    .apply(&s)
    .unwrap();
    let snap = s.snapshot().unwrap();
    assert_eq!(snap.log_len().unwrap(), 3);
    assert_eq!(
        snap.message(2).unwrap().ts,
        "29990101T000000Z",
        "never stamped before the last message"
    );
}

#[test]
fn the_note_limit_is_a_knob() {
    let (_home, d) = store();
    let ten = Config {
        note_chars: Some(10),
        ..Config::default()
    };
    assert_eq!(
        run_sized(&d, ten.clone(), &["note", &"x".repeat(51)]).stderr,
        "Too long: 51 characters, limit 50. Aim for 10. Compress it, or split it into separate notes."
    );
    assert_eq!(
        run_sized(&d, ten.clone(), &["note", &"x".repeat(50)]).code,
        0
    );
    assert!(ai_tools::memory::instructions(&ten).contains("at most 10 characters"));
    assert_eq!(
        run_sized(&d, ten, &["config"]).stdout,
        "view.lines    96      how many lines view prints\n\
         note-chars    10      the length a note aims for, in characters; 40 more are accepted (default 280)\n\
         source-levels 4       how many levels beneath a summary its writer is shown; 1 is the two texts it combines\n"
    );
}

#[test]
fn a_note_may_run_past_the_target_but_not_past_a_node() {
    let (_home, d) = store();
    let at = |n| Config {
        note_chars: Some(n),
        ..Config::default()
    };
    assert_eq!(run_sized(&d, at(280), &["note", &"x".repeat(320)]).code, 0);
    assert!(
        run_sized(&d, at(280), &["note", &"x".repeat(321)])
            .stderr
            .starts_with("Too long: 321 characters, limit 320. Aim for 280.")
    );
    assert_eq!(run_sized(&d, at(280), &["note", &"é".repeat(320)]).code, 0);
    assert!(
        run_sized(&d, at(280), &["note", &"é".repeat(321)])
            .stderr
            .starts_with("Too long: 321 characters, limit 320.")
    );
    assert_eq!(run_sized(&d, at(500), &["note", &"x".repeat(512)]).code, 0);
    assert!(
        run_sized(&d, at(500), &["note", &"x".repeat(513)])
            .stderr
            .starts_with("Too long: 513 characters, limit 512.")
    );
}

#[test]
fn a_missing_memory_is_reported_not_created() {
    let tmp = TempDir::new().unwrap();
    let r = run(tmp.path(), &["view"]);
    assert!(r.code == 1 && r.stderr.contains("No memory at"));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn a_build_off_a_terminal_prints_its_plan_each_summary_and_its_end() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0)), msg(Kind::User, long(1))],
    }
    .apply(&s)
    .unwrap();
    let r = run(&d, &["build"]);
    // The two lines built by the model end in either order.
    let mut redactions = common::redactions();
    redactions.add_filter(r"built [01] ", "built [0 or 1] ");
    redactions.bind(|| insta::assert_snapshot!(r.stdout));
}

#[test]
fn a_dry_run_prints_the_plan_with_past_costs_and_builds_nothing() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0)), msg(Kind::User, long(1))],
    }
    .apply(&s)
    .unwrap();
    assert_eq!(ended(&run(&d, &["build"]).stdout), (3, 3, 0, None));
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(2)), msg(Kind::User, long(3))],
    }
    .apply(&s)
    .unwrap();
    let fake = Arc::new(Fake::summaries());
    let rt = runtime(Arc::new(Model(fake.clone())));
    let r = run_rt(&d, &rt, &["build", "--dry-run"]);
    common::snapshot!(r.stdout);
    assert_eq!(
        fake.calls.load(Ordering::SeqCst),
        0,
        "a dry run calls no model"
    );
    assert_eq!(ended(&run(&d, &["build"]).stdout), (4, 4, 0, None));
    assert_eq!(
        run(&d, &["build", "--dry-run"]).stdout,
        "Nothing to build.\n"
    );
}

#[test]
fn a_summariser_logs_timestamped_events_to_summarise_log() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0)), msg(Kind::User, long(1))],
    }
    .apply(&s)
    .unwrap();
    let r = run(&d, &["build"]);
    assert_eq!(ended(&r.stdout), (3, 3, 0, None), "{}", r.stderr);
    let line = |level: &str, event: &str| {
        Regex::new(&format!(
            r"(?m)^\d{{4}}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{{6}}Z  {level} summarise\{{pid={} model=\S+ dir=\S+\}}: ai_tools::(memory|summariser)::\w+: {event}$",
            std::process::id()
        ))
        .unwrap()
    };
    let log = fs::read_to_string(site(&d).dir().join("summarise.log")).unwrap();
    let one = "requests=1 retries=0 tokens=110 thinking=0 cost=0.01 retry_tokens=0 retry_cost=0.0";
    for event in [
        "start".to_string(),
        format!(r"built node=0 chars=300 secs=[\d.]+ {one}"),
        format!(r"built node=1 chars=300 secs=[\d.]+ {one}"),
        format!(r"built node=0\+2 chars=300 secs=[\d.]+ {one}"),
        r"end built=3 secs=[\d.]+ requests=3 retries=0 tokens=330 thinking=0 cost=0.03 retry_tokens=0 retry_cost=0.0".to_string(),
    ] {
        assert!(line("INFO", &event).is_match(&log), "{event}:\n{log}");
    }
    assert_eq!(log.lines().count(), 5, "{log}");

    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(2))],
    }
    .apply(&s)
    .unwrap();
    let failed = AtomicUsize::new(0);
    let flaky = Fake::new(move |_, attempt| {
        if failed.fetch_add(1, Ordering::SeqCst) == 0 {
            bail!("overloaded");
        }
        Ok("y".repeat(if attempt == 1 { 600 } else { 300 }))
    });
    let r = run_rt(&d, &runtime(Arc::new(Model(Arc::new(flaky)))), &["build"]);
    assert_eq!(ended(&r.stdout), (1, 1, 0, None));
    let log = fs::read_to_string(site(&d).dir().join("summarise.log")).unwrap();
    let warns = [
        format!(r#"failed node=2 error="overloaded" secs=[\d.]+ wait=[\d.]+ {one}"#),
        r"over limit node=2 chars=600 attempt=1 input=100 cache_write=0 cache_read=0 output=10 cost=0.01".to_string(),
    ];
    for event in warns {
        assert!(line("WARN", &event).is_match(&log), "{event}:\n{log}");
    }
    for event in [
        r"built node=2 chars=300 secs=[\d.]+ requests=2 retries=1 tokens=220 thinking=0 cost=0.02 retry_tokens=110 retry_cost=0.01",
        r"end built=1 secs=[\d.]+ requests=3 retries=1 tokens=330 thinking=0 cost=0.03 retry_tokens=110 retry_cost=0.01",
    ] {
        assert!(line("INFO", event).is_match(&log), "{event}:\n{log}");
    }
}

#[test]
fn a_note_whose_summariser_finds_the_lock_taken_still_gets_built() {
    let (_home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, long(0))],
    }
    .apply(&s)
    .unwrap();
    let model: Arc<dyn Backend> = Arc::new(Model(Arc::new(Fake::summaries())));
    let late = Arc::new(Mutex::new(None::<String>));
    let (dir, seen, m2) = (d.clone(), late.clone(), model.clone());
    let mut rt = runtime(model);
    rt.before_release = Box::new(move || {
        let mut seen = seen.lock().unwrap();
        if seen.is_some() {
            return;
        }
        Append {
            msg: "note".into(),
            items: vec![msg(Kind::Note, long(1))],
        }
        .apply(&Store::open(&site(&dir)).unwrap())
        .unwrap();
        *seen = Some(run_rt(&dir, &runtime(m2.clone()), &["build"]).stdout);
    });
    let r = run_rt(&d, &rt, &["build"]);
    assert_eq!(
        late.lock().unwrap().as_deref(),
        Some("A compactor is already running; it will build these too.\n"),
        "the late summariser must find the lock taken"
    );
    assert_eq!(ended(&r.stdout), (3, 3, 0, None), "{}", r.stderr);
    let m = Mem::load(&s.snapshot().unwrap(), VIEW).unwrap();
    assert!(m.built(Coord::leaf(1)) && m.built(Coord::new(1, 0)));
    assert_eq!(run(&d, &["build"]).stdout, "Nothing to build.\n");
}

/// A memory of two messages too long to be their own lines, then two short ones, summarised:
/// the model wrote 0, 1 and 0+2; 2, 3, 2+2 and 0+4 are free.
fn summarised() -> (Home, PathBuf) {
    let (home, d) = store();
    let s = Store::open(&site(&d)).unwrap();
    let short = |t: &str| msg(Kind::User, t);
    Append {
        msg: "t".into(),
        items: vec![
            msg(Kind::User, long(0)),
            msg(Kind::User, long(1)),
            short("a"),
            short("b"),
        ],
    }
    .apply(&s)
    .unwrap();
    assert_eq!(ended(&run(&d, &["build"]).stdout), (4, 3, 1, None));
    (home, d)
}

/// [`Fake::summaries`]'s summary of `step`, marked new.
fn renewed(step: &str) -> String {
    format!("{:.<300}", format!("new {}", tag(step)))
}

/// [`Fake::summaries`], each summary marked new.
fn renewing() -> Fake {
    Fake::new(|step, _| Ok(renewed(step)))
}

/// The text of node `c` in tree `n` of the memory at `d`, if built.
fn text_in(d: &Path, n: u64, c: Coord) -> Option<String> {
    let s = Store::open(&site(d)).unwrap();
    let snap = s.snapshot().unwrap().tree(n).unwrap();
    snap.node(c).unwrap().map(|n| n.text)
}

/// `ai memory tree`'s listing of the memory at `d`.
fn trees(d: &Path) -> String {
    run(d, &["tree"]).stdout
}

#[test]
fn a_rebuild_marks_the_summaries_above_a_note_stale_and_builds_them_bottom_up() {
    let (_home, d) = summarised();
    let r = run(&d, &["tree", "rebuild", "0"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "Tree 2 is being built: 3 stale, 1 to build. Run `ai memory build`, then `ai memory tree use 2`.\n"
    );
    assert_eq!(
        trees(&d),
        "tree 1 current\ntree 2 building: 3 stale, 1 to build\n"
    );
    let old = text_in(&d, 1, Coord::new(2, 0));
    assert_eq!(
        text_in(&d, 2, Coord::new(2, 0)),
        old,
        "stale text stays until built"
    );
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    let r = run_rt(&d, &rt, &["build"]);
    assert!(
        r.stdout
            .ends_with("Tree 2 is built: `ai memory tree use 2` makes it current.\n"),
        "{}",
        r.stdout
    );
    assert!(
        text_in(&d, 2, Coord::new(1, 0))
            .unwrap()
            .starts_with("new ")
    );
    assert!(
        text_in(&d, 2, Coord::new(2, 0))
            .unwrap()
            .starts_with("new ")
    );
    assert_eq!(
        text_in(&d, 1, Coord::new(2, 0)),
        old,
        "the current tree is untouched"
    );
    assert!(
        text_in(&d, 2, Coord::leaf(0)).unwrap().starts_with("new "),
        "a long note's summary is rebuilt"
    );
}

#[test]
fn a_range_marks_its_long_notes_and_the_summaries_above_them_across_an_unaligned_boundary() {
    let (_home, d) = summarised();
    assert_eq!(run(&d, &["tree", "rebuild", "1..3"]).code, 0);
    assert_eq!(
        trees(&d),
        "tree 1 current\ntree 2 building: 4 stale, 2 to build\n"
    );
}

#[test]
fn a_reroll_marks_one_summary_and_those_above_it() {
    let (_home, d) = summarised();
    assert_eq!(run(&d, &["tree", "reroll", "0+2"]).code, 0);
    assert_eq!(
        trees(&d),
        "tree 1 current\ntree 2 building: 2 stale, 1 to build\n"
    );
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    run_rt(&d, &rt, &["build"]);
    let differ: Vec<String> = run(&d, &["tree", "diff", "1", "2"])
        .stdout
        .lines()
        .filter(|l| !l.starts_with("  "))
        .map(String::from)
        .collect();
    assert_eq!(differ, ["0+2", "0+4"], "the children keep their text");
}

#[test]
fn a_note_is_never_rerolled() {
    let (_home, d) = summarised();
    let r = run(&d, &["tree", "reroll", "2"]);
    assert_eq!(r.code, 1);
    assert!(
        r.stderr.contains("2 is a note, which is never rebuilt"),
        "{}",
        r.stderr
    );
    assert_eq!(trees(&d), "tree 1 current\n");
}

#[test]
fn a_stale_tree_can_be_made_current_and_is_built_in_place() {
    let (_home, d) = summarised();
    assert_eq!(run(&d, &["tree", "rebuild"]).code, 0);
    let r = run(&d, &["tree", "use", "2"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "Tree 2 is current.\nTree 2 is not built: 5 stale, 3 to build. Run `ai memory build`.\n"
    );
    assert_eq!(trees(&d), "tree 1 saved\ntree 2 current\n");
    let old = text_in(&d, 2, Coord::new(1, 0)).unwrap();
    assert!(old.starts_with("join"), "{old}");
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    assert_eq!(run_rt(&d, &rt, &["build"]).code, 0);
    assert!(
        text_in(&d, 2, Coord::new(1, 0))
            .unwrap()
            .starts_with("new ")
    );
    assert_eq!(trees(&d), "tree 1 saved\ntree 2 current\n");
}

#[test]
fn using_a_tree_leaves_the_tree_being_built_as_it_is() {
    let (_home, d) = summarised();
    run(&d, &["tree", "rebuild"]);
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    run_rt(&d, &rt, &["build"]);
    run(&d, &["tree", "use", "2"]);
    run(&d, &["tree", "rebuild"]);
    assert_eq!(
        trees(&d),
        "tree 1 saved\ntree 2 current\ntree 3 building: 5 stale, 3 to build\n"
    );
    assert_eq!(
        run(&d, &["tree", "use", "1"]).stdout,
        "Tree 1 is current.\n"
    );
    assert_eq!(
        trees(&d),
        "tree 1 current\ntree 2 saved\ntree 3 building: 5 stale, 3 to build\n"
    );
}

#[test]
fn a_rebuild_resumes_where_an_interrupted_build_stopped() {
    let (_home, d) = summarised();
    run(&d, &["tree", "rebuild"]);
    let stuck = Fake::new(|step, _| match tag(step).as_str() {
        "join" => bail!("overloaded"),
        _ => Ok(renewed(step)),
    });
    let r = run_rt(&d, &runtime(Arc::new(Model(Arc::new(stuck)))), &["build"]);
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains("Gave up on ")
            && r.stdout.contains("after 4 failures in a row: overloaded."),
        "{}",
        r.stdout
    );
    assert_eq!(
        trees(&d),
        "tree 1 current\ntree 2 building: 3 stale, 2 to build\n"
    );
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    let r = run_rt(&d, &rt, &["build"]);
    assert!(
        r.stdout
            .ends_with("Tree 2 is built: `ai memory tree use 2` makes it current.\n"),
        "{}",
        r.stdout
    );
    assert_eq!(
        run(&d, &["tree", "use", "2"]).stdout,
        "Tree 2 is current.\n"
    );
    assert!(
        text_in(&d, 2, Coord::new(1, 0))
            .unwrap()
            .starts_with("new ")
    );
    assert!(
        text_in(&d, 2, Coord::new(2, 0))
            .unwrap()
            .starts_with("new ")
    );
    assert_eq!(
        text_in(&d, 2, Coord::leaf(2)),
        text_in(&d, 1, Coord::leaf(2)),
        "a note that fits is never rebuilt"
    );
}

#[test]
fn a_rebuild_re_summarises_a_long_message_and_keeps_the_notes_that_fit() {
    let (_home, d) = summarised();
    assert_eq!(run(&d, &["tree", "rebuild"]).code, 0);
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    assert_eq!(run_rt(&d, &rt, &["build"]).code, 0);
    assert!(
        text_in(&d, 2, Coord::leaf(0)).unwrap().starts_with("new "),
        "a long message is summarised again"
    );
    assert_eq!(
        text_in(&d, 2, Coord::leaf(2)),
        text_in(&d, 1, Coord::leaf(2)),
        "a note that fits is kept as it is"
    );
}

#[test]
fn a_copy_cut_short_by_a_crash_gets_its_missing_notes_on_the_next_rebuild() {
    let (_home, d) = summarised();
    run(&d, &["tree", "rebuild"]);
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    run_rt(&d, &rt, &["build"]);
    run(&d, &["tree", "use", "2"]);
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, "c")],
    }
    .apply(&Store::open(&site(&d)).unwrap())
    .unwrap();
    run(&d, &["tree", "use", "1"]);
    assert_eq!(text_in(&d, 1, Coord::leaf(4)), None);
    CopyTree { from: 1 }
        .apply(&Store::open(&site(&d)).unwrap())
        .unwrap();
    assert_eq!(
        text_in(&d, 3, Coord::leaf(4)),
        None,
        "the crash left the copy without its note"
    );
    assert_eq!(run(&d, &["tree", "rebuild"]).code, 0);
    assert_eq!(
        text_in(&d, 3, Coord::leaf(4)),
        text_in(&d, 2, Coord::leaf(4)),
        "the next rebuild writes the missing note"
    );
}

#[test]
fn dropping_the_tree_being_built_cancels_it_and_the_current_tree_cannot_be_dropped() {
    let (_home, d) = summarised();
    run(&d, &["tree", "rebuild", "0"]);
    assert_eq!(
        run(&d, &["tree", "drop", "2"]).stdout,
        "Cancelled the rebuild in tree 2.\n"
    );
    assert_eq!(trees(&d), "tree 1 current\n");
    let r = run(&d, &["tree", "drop", "1"]);
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("Tree 1 is current"), "{}", r.stderr);
}

#[test]
fn an_old_tree_is_restored_by_making_it_current_without_a_copy() {
    let (_home, d) = summarised();
    run(&d, &["tree", "rebuild"]);
    let rt = runtime(Arc::new(Model(Arc::new(renewing()))));
    run_rt(&d, &rt, &["build"]);
    assert_eq!(
        run(&d, &["tree", "use", "2"]).stdout,
        "Tree 2 is current.\n"
    );
    assert_eq!(
        run(&d, &["tree", "use", "1"]).stdout,
        "Tree 1 is current.\n"
    );
    assert_eq!(trees(&d), "tree 1 current\ntree 2 saved\n");
    let old = text_in(&d, 1, Coord::new(1, 0)).unwrap();
    assert!(old.starts_with("join"), "{old}");
    assert!(
        text_in(&d, 2, Coord::new(1, 0))
            .unwrap()
            .starts_with("new ")
    );
}

#[test]
fn notes_recorded_during_a_rebuild_join_both_trees() {
    let (_home, d) = summarised();
    run(&d, &["tree", "rebuild", "0"]);
    let s = Store::open(&site(&d)).unwrap();
    Append {
        msg: "t".into(),
        items: vec![msg(Kind::User, "late")],
    }
    .apply(&s)
    .unwrap();
    for n in [1, 2] {
        assert_eq!(
            text_in(&d, n, Coord::leaf(4)).as_deref(),
            Some("user: late"),
            "tree {n}"
        );
    }
}

#[test]
fn view_reads_a_tree_by_number() {
    let (_home, d) = summarised();
    run(&d, &["tree", "rebuild"]);
    run_rt(
        &d,
        &runtime(Arc::new(Model(Arc::new(renewing())))),
        &["build"],
    );
    let one = Config {
        view: View { lines: Some(1) },
        ..Config::default()
    };
    let v = run_sized(&d, one.clone(), &["view", "--tree", "2"]).stdout;
    assert!(v.contains("0+4|new join"), "{v}");
    let v = run_sized(&d, one, &["view"]).stdout;
    assert!(!v.contains("new join"), "{v}");
    let r = run(&d, &["view", "--tree", "9"]);
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("No tree 9."), "{}", r.stderr);
}

#[test]
fn stats_count_notes_from_the_store_and_reads_from_the_usage_log() {
    let (_home, d) = store();
    let r = run(&d, &["stats"]);
    assert!(
        Regex::new(r"^Since \d{4}-\d\d-\d\d, UTC\.\nNo calls\.\n$")
            .unwrap()
            .is_match(&r.stdout),
        "{}{}",
        r.stdout,
        r.stderr
    );
    let s = Store::open(&site(&d)).unwrap();
    let note = |ts: &str, agent: &str, repo: &str, session: &str| Message {
        ts: ts.into(),
        place: Place {
            repo: repo.into(),
            ..Place::default()
        },
        who: Who {
            agent: agent.into(),
            model: "m".into(),
            session: session.into(),
        },
        ..msg(Kind::Note, "noted")
    };
    Append {
        msg: "t".into(),
        items: vec![
            note("20200228T100000Z", "claude-code", "acme/a", "s0"),
            note("20200301T090000Z", "claude-code", "acme/a", "s1"),
            note("20200301T091000Z", "claude-code", "acme/a", "s1"),
            note("20200302T100000Z", "codex", "acme/b", "s2"),
            note("20200302T110000Z", "", "", ""),
        ],
    }
    .apply(&s)
    .unwrap();
    let call = |ts: &str, cmd: &str, ok: bool, agent: &str, repo: &str, session: &str| {
        format!(
            r#"{{"ts":"{ts}","cmd":"{cmd}","args":[],"ok":{ok},"lines":1,"bytes":9,"agent":"{agent}","model":"m","session":"{session}","repo":"{repo}","branch":"main"}}"#
        )
    };
    let (a, b) = (("claude-code", "acme/a"), ("codex", "acme/b"));
    let log = [
        call("20200228T090000Z", "view", true, a.0, a.1, "s0"),
        call("20200301T085900Z", "view", true, a.0, a.1, "s1"),
        call("20200301T092000Z", "zoom", true, a.0, a.1, "s1"),
        call("20200301T092100Z", "zoom", true, a.0, a.1, "s1"),
        call("20200301T092200Z", "grep", false, a.0, a.1, "s1"),
        call("20200301T092230Z", "index", true, a.0, a.1, "s1"),
        call("20200301T092300Z", "prompt-hook", true, a.0, a.1, "s1"),
        call("20200301T092400Z", "prompt-hook", true, a.0, a.1, "s1")
            .replace(r#""args":[]"#, r#""args":["reminded","periodic"]"#),
        call("20200301T092500Z", "prompt-hook", false, a.0, a.1, "s1"),
        "torn".into(),
        call("20200302T095900Z", "view", true, b.0, b.1, "s2"),
        call("20200302T100500Z", "show", true, b.0, b.1, "s2"),
        call("20200302T120000Z", "view", true, b.0, b.1, "s3"),
        call("20200302T120030Z", "index", false, b.0, b.1, "s3"),
        call("20200302T120100Z", "note", false, b.0, b.1, "s3"),
        call("20200302T120200Z", "note", true, b.0, b.1, "s3"),
        call("20200302T130000Z", "build", true, b.0, b.1, "s3"),
    ];
    fs::write(site(&d).dir().join("usage.jsonl"), log.join("\n") + "\n").unwrap();

    let sessions = "\n\
         3 sessions, 3 woke.\n\
         Per woken session: 1.0 notes, 0.7 zooms, 0.0 greps, 0.3 indexes, 0.3 shows.\n\
         Of these, 67% noted, 33% zoomed, 0% grepped, 33% indexed, 33% showed.\n\
         2 prompts hooked, 1 reminded (1 periodic).\n\
         Failed: 1 note, 1 grep, 1 index.\n";
    let r = run(&d, &["stats", "--since", "2020-03-01"]);
    assert_eq!(
        r.stdout,
        "Since 2020-03-01, UTC.\n\
         day         view  note  zoom  grep index  show\n\
         2020-03-01     1     2     2     0     1     0\n\
         2020-03-02     2     2     0     0     0     1\n\
         all            3     4     2     0     1     1\n"
            .to_string()
            + sessions,
        "{}",
        r.stderr
    );
    let r = run(&d, &["stats", "--since", "2020-03-01", "--by", "repo"]);
    assert_eq!(
        r.stdout,
        "Since 2020-03-01, UTC.\n\
         repo    view  note  zoom  grep index  show\n\
         acme/a     1     2     2     0     1     0\n\
         acme/b     2     1     0     0     0     1\n\
         -          0     1     0     0     0     0\n\
         all        3     4     2     0     1     1\n"
            .to_string()
            + sessions
    );
    let r = run(&d, &["stats", "--since", "2020-02-01", "--by", "session"]);
    assert!(
        r.stdout
            .contains("\ns0          1     1     0     0     0     0\n")
            && r.stdout.contains("\n4 sessions, 4 woke.\n"),
        "{}",
        r.stdout
    );
    let r = run(&d, &["stats", "--since", "2020-03-02", "--by", "agent"]);
    assert!(
        r.stdout.contains(
            "\ncodex     2     1     0     0     0     1\n-         0     1     0     0     0     0\n"
        ),
        "{}",
        r.stdout
    );
}

#[test]
fn the_hook_reminds_on_long_prompts_only_and_never_fails() {
    let (_home, d) = store();
    let long = "é".repeat(LONG_PROMPT);
    let short = &long[..long.len() - 2];
    let input = |prompt: &str| {
        serde_json::json!({
            "session_id": "s",
            "cwd": "/",
            "hook_event_name": "UserPromptSubmit",
            "prompt": prompt,
        })
        .to_string()
    };
    let r = hook(&d, &input(short));
    assert_eq!((r.code, r.stdout.as_str()), (0, ""), "{}", r.stderr);
    let r = hook(&d, &input(&long));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout.matches('\n').count(), 1, "{}", r.stdout);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&r.stdout).unwrap(),
        serde_json::json!({"hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "additionalContext": "ai memory: zoom or grep before you act.",
        }})
    );
    assert_eq!(REMINDER, "ai memory: zoom or grep before you act.");
    let r = hook(&d, &serde_json::json!({ "prompt": long }).to_string());
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains(REMINDER), "{}", r.stdout);
    for bad in ["", "not json", r#"{"session_id":"s"}"#, r#"{"prompt":7}"#] {
        let r = hook(&d, bad);
        assert_eq!(
            (r.code, r.stdout.as_str(), r.stderr.as_str()),
            (0, "", ""),
            "{bad}"
        );
    }
    let log: Vec<serde_json::Value> = fs::read_to_string(site(&d).dir().join("usage.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let seen: Vec<_> = log
        .iter()
        .map(|u| {
            (
                u["cmd"].as_str().unwrap(),
                u["args"].clone(),
                u["ok"].as_bool().unwrap(),
            )
        })
        .collect();
    let hook = |args: serde_json::Value, ok| ("prompt-hook", args, ok);
    assert_eq!(
        seen,
        [
            hook(serde_json::json!([]), true),
            hook(serde_json::json!(["reminded", "long"]), true),
            hook(serde_json::json!(["reminded", "long"]), true),
            hook(serde_json::json!([]), false),
            hook(serde_json::json!([]), false),
            hook(serde_json::json!([]), false),
            hook(serde_json::json!([]), false),
        ]
    );
    assert_eq!(
        log[3]["error"],
        "Not a hook input with a prompt. EOF while parsing a value at line 1 column 0"
    );
    assert_eq!(log[1]["lines"], 1);
    let r = run(&d, &["stats"]);
    assert!(r.stdout.ends_with("No calls.\n"), "{}", r.stdout);
}

#[test]
fn the_hook_reminds_every_few_short_prompts_per_session() {
    let (_home, d) = store();
    let say = |d: &Path, session: &str, prompt: &str| {
        let r = hook(
            d,
            &serde_json::json!({ "session_id": session, "prompt": prompt }).to_string(),
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
        r.stdout.contains(REMINDER)
    };
    let long = "x".repeat(LONG_PROMPT);
    let shorts = |d: &Path, session: &str, n: usize| -> Vec<bool> {
        (0..n).map(|_| say(d, session, "hi")).collect()
    };
    let every = REMIND_EVERY;
    let mut due = vec![false; every - 1];
    due.push(true);
    assert_eq!(shorts(&d, "a", every), due);
    assert_eq!(shorts(&d, "a", every), due);
    assert!(say(&d, "a", &long));
    assert_eq!(shorts(&d, "b", 2), [false, false]);
    assert_eq!(shorts(&d, "a", every), due);
    assert_eq!(shorts(&d, "b", every - 2), due[2..]);
    let args: Vec<serde_json::Value> = fs::read_to_string(site(&d).dir().join("usage.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["args"].clone())
        .filter(|a| a.as_array().is_some_and(|a| !a.is_empty()))
        .collect();
    let (p, l) = (
        serde_json::json!(["reminded", "periodic"]),
        serde_json::json!(["reminded", "long"]),
    );
    assert_eq!(args, [p.clone(), p.clone(), l, p.clone(), p]);

    let (_home, d) = store();
    fs::create_dir(site(&d).dir().join("usage.jsonl")).unwrap();
    assert_eq!(shorts(&d, "a", 2 * every), vec![false; 2 * every]);
    assert!(say(&d, "a", &long));
}

#[test]
fn a_note_cut_short_is_unread_and_the_next_note_takes_its_number() {
    let (_home, d) = store();
    assert_eq!(run(&d, &["note", "kept"]).stdout, "Saved as 0.\n");
    let notes = site(&d).root().join("notes.jsonl");
    let mut torn = fs::read(&notes).unwrap();
    torn.extend_from_slice(b"{\"n\":1,\"ts\":\"2026");
    fs::write(&notes, &torn).unwrap();
    assert!(run(&d, &["view"]).stdout.contains("0|kept"));
    assert_eq!(run(&d, &["note", "next"]).stdout, "Saved as 1.\n");
    let text = fs::read_to_string(&notes).unwrap();
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(
        text.lines().nth(1).unwrap().starts_with("{\"n\":1,"),
        "{text}"
    );

    let misnumbered = text.replacen("{\"n\":1,", "{\"n\":2,", 1);
    fs::write(&notes, misnumbered).unwrap();
    let r = run(&d, &["view"]);
    assert_eq!(
        (r.code, r.stderr.as_str()),
        (1, "Message 1 of the memory is corrupt: it is numbered 2.")
    );
}

/// Parallel first inits, before `~/ai` is a git repository: every one opens the memory, and the
/// record is one memory's, committed.
#[test]
fn parallel_first_inits_open_one_memory() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let homes = Homes::at(&root.join("home"));
    fs::create_dir_all(&homes.home).unwrap();
    let runs: Vec<_> = (0..8)
        .map(|_| {
            common::ai(&root)
                .args(["init"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for r in runs {
        let o = r.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", common::text(&o));
    }
    common::committed(&homes.repo);
    common::ended(&root);
    let site = Site(homes);
    let store = Store::open(&site).unwrap();
    assert_eq!(store.snapshot().unwrap().log_len().unwrap(), 0);
    let format = fs::read_to_string(site.root().join("format")).unwrap();
    assert_eq!(format, "4\n");
}

/// An init killed while it writes the record's format file, here by a limit of 0 bytes on the
/// files it writes, leaves no format file half written, which no init could take up: the next
/// init sets the memory up.
#[test]
fn an_init_killed_writing_the_format_file_leaves_a_memory_the_next_one_sets_up() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let homes = Homes::at(&root.join("home"));
    fs::create_dir_all(&homes.home).unwrap();
    repo::ensure(&homes.repo).unwrap();
    common::killed_writing(common::ai(&root).args(["init"]));

    let o = common::ai(&root).args(["init"]).output().unwrap();
    let said = common::text(&o);
    assert!(o.status.success(), "{said}");
    assert!(said.starts_with("Memory: created ~/ai/memory.\n"), "{said}");
    common::committed(&homes.repo);
    common::ended(&root);
}
