//! What each command of `ai memory` does for its user, over a server that runs in the test's own process
//! with a made-up model.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use ai_server::{
    api::{NewNote, NoteId, Place, Writer},
    client::Client,
    server::Server,
    summaries::{Retry, Setup},
};
use ai_tools::{
    memory::{
        self, Cli, Config, LONG_PROMPT, PLACEHOLDER, REMIND_EVERY, REMINDER, Runtime, View,
        WithBackend,
    },
    server,
    settings_file::Homes,
    summariser::{Backend, Block, Conversation, Usage},
    tree::Coord,
};
use anyhow::{Result, bail};
use clap::Parser;
use regex::Regex;
use tempfile::TempDir;

mod common;

const AWAKE: &str = "You are awake.";
const LIMIT: Duration = Duration::from_secs(30);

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

/// What a build's end, after its plan and lines, says that the model built.
fn ended(out: &str) -> u64 {
    let end = Regex::new(
        r"(?m)^Built \d+ summar(?:y|ies) in [^:]+: (\d+) by the model, 0 joined\.\n\d+ calls? \(",
    );
    let c = end
        .unwrap()
        .captures(out)
        .unwrap_or_else(|| panic!("no end: {out}"));
    c[1].parse().unwrap()
}

/// A home with a server of its own, which writes summaries only when `build` asks, with the model that the
/// test gives it.
struct Home {
    _server: Server,
    model: Arc<Mutex<Arc<Fake>>>,
    /// How many levels the model is shown.
    levels: Arc<AtomicU64>,
    tmp: TempDir,
}

impl Home {
    fn new() -> Home {
        let tmp = TempDir::new().unwrap();
        let homes = Homes::at(tmp.path());
        let dir = memory::dir(&homes);
        fs::create_dir_all(&dir).unwrap();
        let model = Arc::new(Mutex::new(Arc::new(Fake::summaries())));
        let levels = Arc::new(AtomicU64::new(4));
        let (its, shown) = (model.clone(), levels.clone());
        let summaries = Setup {
            is_automatic: Box::new(|| Ok(false)),
            make: Box::new(move || {
                let backend = Arc::new(Model(its.lock().unwrap().clone()));
                let levels = shown.load(Ordering::SeqCst);
                Ok(Arc::new(WithBackend::new(backend, levels, &dir)))
            }),
            retry: Retry {
                after: Duration::from_millis(1),
                longest: Duration::from_millis(4),
                tries: 4,
            },
        };
        Home {
            _server: server::start_with(&homes, summaries).unwrap(),
            model,
            levels,
            tmp,
        }
    }

    /// A home whose memory has these notes, all of one day.
    fn with(notes: &[String]) -> Home {
        let home = Home::new();
        home.import(notes);
        home
    }

    fn homes(&self) -> Homes {
        Homes::at(self.tmp.path())
    }

    /// Where the summariser and the usage are logged.
    fn dir(&self) -> PathBuf {
        memory::dir(&self.homes())
    }

    fn import(&self, notes: &[String]) {
        let seed = self.tmp.path().join("seed.txt");
        let lines = notes.iter().map(|note| format!("2020-01-01 {note}\n"));
        fs::write(&seed, lines.collect::<String>()).unwrap();
        let r = self.run(&["import", seed.to_str().unwrap()]);
        assert_eq!(r.code, 0, "{}", r.stderr);
    }

    /// Has `fake` answer from now on.
    fn answers(&self, fake: Fake) -> Arc<Fake> {
        let fake = Arc::new(fake);
        *self.model.lock().unwrap() = fake.clone();
        fake
    }

    fn run(&self, args: &[&str]) -> Out {
        self.run_as(&runtime(Config::default()), args)
    }

    /// [`Home::run`] with the sizes `config` sets.
    fn run_sized(&self, config: Config, args: &[&str]) -> Out {
        self.run_as(&runtime(config), args)
    }

    /// [`Home::run`] on a terminal.
    fn shown(&self, args: &[&str]) -> String {
        let rt = Runtime {
            terminal: true,
            ..runtime(Config::default())
        };
        self.run_as(&rt, args).stdout
    }

    /// What the prompt hook answers to `input`.
    fn hook(&self, input: &str) -> Out {
        let input = input.to_string();
        let rt = Runtime {
            stdin: Box::new(move || Ok(input.clone())),
            ..runtime(Config::default())
        };
        self.run_as(&rt, &["prompt-hook"])
    }

    fn run_as(&self, rt: &Runtime, args: &[&str]) -> Out {
        let cli = Cli::try_parse_from(["memory"].iter().chain(args)).unwrap();
        let mut buf = Vec::new();
        let result = cli.run_with(&self.homes(), &mut buf, rt);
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

    /// `ai memory tree`'s listing.
    fn trees(&self) -> String {
        self.run(&["tree"]).stdout
    }

    /// The text that line `id` shows in tree `n`.
    fn text_in(&self, n: &str, id: &str) -> String {
        let line = |l: &str| Some(l.strip_prefix(&format!("{id}|"))?.to_owned());
        let view = |lines| {
            let config = Config {
                view: View { lines: Some(lines) },
                ..Config::default()
            };
            self.run_sized(config, &["view", "--tree", n]).stdout
        };
        let all = [view(1), view(2), view(96)];
        let found = all.iter().flat_map(|out| out.lines()).find_map(line);
        found.unwrap_or_else(|| panic!("no line {id} in tree {n}"))
    }
}

fn runtime(config: Config) -> Runtime {
    Runtime {
        terminal: false,
        bars: false,
        config: Box::new(move || Ok(config.clone())),
        stdin: Box::new(|| Ok(String::new())),
        views: Box::new(|| Ok(views())),
        who: Box::new(memory::prov::Told::default),
    }
}

fn long(i: u64) -> String {
    format!("message {i} {}", "x".repeat(600))
}

/// A model whose whole reply to each request is `reply(step block, attempt)`.
type Reply = dyn Fn(&str, usize) -> Result<String> + Send + Sync;

struct Fake {
    reply: Box<Reply>,
    calls: AtomicUsize,
    /// What each request after a call's first says.
    retries: Mutex<Vec<String>>,
}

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
            retries: Mutex::default(),
        }
    }

    /// A deterministic summary of 300 characters naming what it summarized: two never fit on a line.
    fn summaries() -> Fake {
        Fake::new(|step, _| Ok(format!("{:.<300}", tag(step))))
    }

    /// [`Fake::summaries`], each summary marked new.
    fn renewing() -> Fake {
        Fake::new(|step, _| Ok(renewed(step)))
    }
}

/// [`Fake::summaries`]'s summary of `step`, marked new.
fn renewed(step: &str) -> String {
    format!("{:.<300}", format!("new {}", tag(step)))
}

/// What a step summarizes: `m<i>` for message i, `join` otherwise.
fn tag(step: &str) -> String {
    let re = Regex::new(r"\nmessage (\d+) ").unwrap();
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

impl Backend for Model {
    fn jobs(&self) -> usize {
        1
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
        let [said] = message else {
            panic!("a call is the step alone, without context: {message:?}");
        };
        match self.attempt {
            0 => {
                assert!(!said.text.contains(PLACEHOLDER), "{}", said.text);
                self.step = said.text.clone();
            }
            _ => self.fake.retries.lock().unwrap().push(said.text.clone()),
        }
        self.attempt += 1;
        (self.fake.reply)(&self.step, self.attempt)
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

#[test]
fn memory_alone_prints_the_view() {
    let home = Home::new();
    assert_eq!(home.run(&["note", "the first note"]).code, 0);
    let view = home.run(&["view"]);
    assert_eq!(view.code, 0, "{}", view.stderr);
    assert!(view.stdout.contains("the first note"), "{}", view.stdout);
    assert_eq!(home.run(&[]).stdout, view.stdout);
}

#[test]
fn zoom_opens_two_levels() {
    let mut notes: Vec<String> = (0..16).map(|i| format!("w{i} m")).collect();
    notes.push(long(16));
    let home = Home::with(&notes);
    let day = "2020-01-01\n";
    let z = |id| {
        let r = home.run(&["zoom", id]);
        match r.code {
            0 => Ok(r.stdout.strip_prefix(day).unwrap().to_owned()),
            _ => Err(r.stderr),
        }
    };
    let pair = |i: u64| format!("w{i} m w{} m", i + 1);
    let four = |i: u64| format!("{} {}", pair(i), pair(i + 2));
    assert_eq!(z("1").unwrap(), "1|w1 m\n");
    assert_eq!(z("16").unwrap(), format!("16|{}\n", long(16)));
    assert_eq!(
        z("0+16").unwrap(),
        format!(
            "0+4|{}\n4+4|{}\n8+4|{}\n12+4|{}\n",
            four(0),
            four(4),
            four(8),
            four(12)
        ),
        "a deep line opens into its four grandchildren"
    );
    assert_eq!(
        z("4+4").unwrap(),
        "4|w4 m\n5|w5 m\n6|w6 m\n7|w7 m\n",
        "+4 opens into its messages"
    );
    assert_eq!(
        z("0+2").unwrap(),
        "0|w0 m\n1|w1 m\n",
        "+2 opens into its two"
    );
    for none in ["16+2", "3+2", "0+32", "17", "0+3"] {
        assert_eq!(z(none).unwrap_err(), format!("No line {none}."));
    }
    assert_eq!(
        home.run(&["zoom", "0+2", "--fields", "kind,agent"]).stdout,
        format!("{day}0|note|-|w0 m\n1|note|-|w1 m\n")
    );
}

/// What each call of a build is shown after its ruler, by the notes it covers, over `notes` notes
/// of which no two fit on a line, a power of two; `levels` is `source-levels`, a summary of notes 0
/// to 3 reads `s0-3`.
fn shown(notes: u64, levels: u64) -> BTreeMap<String, String> {
    let note = |i| format!("n{i} {}", "x".repeat(300));
    let home = Home::with(&(0..notes).map(note).collect::<Vec<_>>());
    home.levels.store(levels, Ordering::SeqCst);
    let steps = Arc::new(Mutex::new(BTreeMap::new()));
    let log = steps.clone();
    home.answers(Fake::new(move |step, _| {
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
    let r = home.run(&["build"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps.len() as u64, notes - 1, "{steps:?}");
    steps
}

const TWO: &str = "Here are two texts, the earlier one first. Combine them into one summary, in at most 50 words:\n";
const BELOW: &str = "\n\nBelow is what these two texts were made from, oldest first, with each text listed under the one it went into. Use it to check what the two texts mean, who decided each thing and whether it still stands, and to spell names as they were first written.\n\n";

#[test]
fn at_one_source_level_a_summary_s_writer_is_shown_only_the_two_texts_it_combines() {
    let steps = shown(8, 1);
    assert_eq!(steps["s0-1"], format!("{TWO}Earlier: n0\nLater: n1"));
    assert_eq!(steps["s0-7"], format!("{TWO}Earlier: s0-3\nLater: s4-7"));
}

/// Over 32 notes, so that a fifth level, the notes, is left to show.
#[test]
fn four_source_levels_show_a_summary_s_writer_the_texts_four_levels_deep() {
    let steps = shown(32, 4);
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
}

#[test]
fn source_levels_shows_a_summary_s_writer_the_texts_beneath_the_two_down_to_the_notes() {
    let steps = shown(8, 2);
    assert_eq!(
        steps["s0-7"],
        format!(
            "{TWO}Earlier: s0-3\nLater: s4-7{BELOW}\
             The earlier text was made from:\n- s0-1\n- s2-3\n\n\
             The later text was made from:\n- s4-5\n- s6-7"
        )
    );
    let steps = shown(8, 9);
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
    let home = Home::with(&[long(0)]);
    let said = AtomicUsize::new(0);
    let replies: Vec<String> = replies.iter().map(|r| r.to_string()).collect();
    let fake = home.answers(Fake::untagged(move |_, _| {
        let n = said.fetch_add(1, Ordering::SeqCst);
        Ok(replies[n % replies.len()].clone())
    }));
    let built = home.run(&["build"]);
    let retries = fake.retries.lock().unwrap().clone();
    (built, home.run(&["view"]).stdout, retries)
}

#[test]
fn only_what_is_between_the_tags_is_saved() {
    // The remarks alone would be over the limit.
    let remarks = "I left out much, as the text is long. ".repeat(20);
    let cases = [
        (
            format!("Here it is:\n<summary>keep replies\nshort</summary>\n{remarks}"),
            "keep replies short",
        ),
        (
            "<summary>a reply goes between <summary> and </summary> now</summary>".into(),
            "a reply goes between <summary> and </summary> now",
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
        built.stdout.replace("  ", " ").contains(
            "asked twice, the model's reply has no </summary> tag after <summary>; it starts \"<summary>Shall I?\""
        ),
        "{}",
        built.stdout
    );
    assert!(!view.contains("Shall I"), "{view}");
    assert_eq!(retries.len(), 4, "once in each of the 4 tries: {retries:?}");
}

/// A dead model must leave the memory readable and the build must say why it stopped.
#[test]
fn a_build_with_a_dead_model_gives_up_and_says_why_and_the_next_goes_on() {
    let home = Home::with(&[long(0), long(1)]);
    let dead = home.answers(Fake::new(|_, _| bail!("usage limit reached")));
    let r = home.run(&["build"]);
    assert_eq!(r.code, 1, "{}", r.stdout);
    for event in [
        r"\n\[0/3\]   retry [01]          try 2 of 9 in \d+s: usage limit reached\n",
        r"\n\[0/3\] gave up [01]          after 4 tries: usage limit reached\n",
        r"\nBuilt 0 summaries in \d+s: 0 by the model, 0 joined\.\n",
    ] {
        let is_there = Regex::new(event).unwrap().is_match(&r.stdout);
        assert!(is_there, "{event}: {}", r.stdout);
    }
    assert_eq!(r.stderr, "3 summaries left to write. usage limit reached");
    assert_eq!(dead.calls.load(Ordering::SeqCst), 4);
    home.answers(Fake::summaries());
    assert_eq!(ended(&home.run(&["build"]).stdout), 3);
}

#[test]
fn a_life_through_the_cli() {
    let home = Home::new();
    let r = home.run(&["note", &"x".repeat(507)]);
    assert!(r.code == 1 && r.stderr.contains("Too long"), "{}", r.stderr);
    let r = home.run(&["note", "two\nlines"]);
    assert!(r.code == 1 && r.stderr.contains("one line"));
    assert_eq!(home.run(&["note", "   "]).code, 1);
    let r = home.run(&["view"]);
    assert!(
        r.stdout.contains("The memory holds no notes yet")
            && r.stdout.ends_with("You are awake.\n")
    );
    assert_eq!(home.run(&["build"]).stdout, "Nothing to build.\n");

    let seed = home.tmp.path().join("seed.txt");
    let lines: String = (0..40)
        .map(|i| format!("2020-01-{:02} message {i} {}\n", 1 + i / 2, "n".repeat(300)))
        .collect();
    fs::write(&seed, lines).unwrap();
    let r = home.run(&["import", seed.to_str().unwrap()]);
    assert_eq!(r.stdout, "Imported 40 notes, 0 to 39.\n", "{}", r.stderr);
    let r = home.run(&["note", "a short one"]);
    assert_eq!(r.stdout, "Saved as 40.\n");
    let r = home.run(&["note", &format!("big {}", "b".repeat(270))]);
    assert_eq!(r.stdout, "Saved as 41.\n");

    let view = home.run(&["view"]).stdout;
    let of_40 = home.run(&["show", "40"]).stdout;
    let field = |k: &str| {
        let line = of_40.lines().find_map(|l| l.strip_prefix(k));
        line.unwrap().trim().to_owned()
    };
    let ts = field("ts ");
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
    let view = home
        .run(&["view", "--time", "--fields", "kind,repo"])
        .stdout;
    assert!(
        body(&view).starts_with("2020-01-01\n0|00:00|note|-|message 0 nnn"),
        "{view}"
    );
    assert!(
        view.contains(&format!("\n{today}\n40|{now}|note|")),
        "{view}"
    );
    assert!(view.ends_with(&format!("\n{AWAKE}\n")), "{view}");

    let r = home.run(&["build"]);
    assert!(ended(&r.stdout) > 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(home.run(&["build"]).stdout, "Nothing to build.\n");

    let eight = Config {
        view: View { lines: Some(8) },
        ..Config::default()
    };
    let view = home.run_sized(eight, &["view"]).stdout;
    let ids = line_ids(&view);
    assert_eq!(ids.len(), 8, "{view}");
    assert!(
        ids[0].0 == 0 && ids[0].1 > 1,
        "the oldest are summarized: {view}"
    );
    assert!(ids.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0), "{view}");
    assert_eq!(ids[7].0 + ids[7].1, 42, "{view}");

    let one = home.run(&["view"]).stdout;
    assert!(is_day(body(&one).lines().next().unwrap()), "{one}");
    assert!(
        one.ends_with(&format!("\n{AWAKE}\n")),
        "a short view is one part, with no footer: {one}"
    );
    home.run(&["note", "lands after the read"]);
    let whole = home.run(&["view", "--whole"]).stdout;
    assert!(whole.contains("\n42|lands after the read\n"), "{whole}");
    assert!(tiles(&line_ids(&whole), 0, 43), "{whole}");

    let z = home.run(&["zoom", "0+32"]).stdout;
    assert_eq!(z.lines().filter(|l| l.contains('|')).count(), 4, "{z}");
    assert!(
        z.starts_with("2020-01-01\n0+8|..01-04|") && z.contains("\n2020-01-13\n24+8|..01-16|"),
        "{z}"
    );
    assert!(
        home.run(&["zoom", "3"])
            .stdout
            .starts_with("2020-01-02\n3|message 3 n")
    );
    let leaves = home.run(&["zoom", "0+4"]).stdout;
    for l in leaves.lines().filter(|l| l.contains('|')) {
        let id = l.split_once('|').unwrap().0;
        assert!(!id.contains('+'), "one message prints a bare id: {l}");
        let z = home.run(&["zoom", id]).stdout;
        assert!(
            z.lines().nth(1).unwrap().starts_with(&format!("{id}|")),
            "{z}"
        );
    }
    let z = home.run(&["zoom", "32+8", "--fields", "repo"]).stdout;
    assert_eq!(z.lines().filter(|l| l.contains('|')).count(), 4, "{z}");
    assert!(z.starts_with("2020-01-17\n32+2|-|"), "{z}");
    assert!(z.contains("\n2020-01-20\n38+2|-|"), "{z}");
    assert_eq!(home.run(&["zoom", "0+64"]).stderr, "No line 0+64.");
    assert_eq!(home.run(&["zoom", "1+2"]).stderr, "No line 1+2.");
    assert!(home.run(&["zoom", "x"]).stderr.contains("not a line id"));

    let origin = field("origin ");
    let show = home.run(&["show", "40"]).stdout;
    assert!(show.starts_with("40\nts      "));
    assert!(show.contains("\nkind    note\n") && show.contains("\ntext    a short one\n"));
    assert!(show.contains(&format!("\nkind    note\norigin  {origin}\nrepo    ")));
    let show = home.run(&["show", "0+2"]).stdout;
    assert!(
        show.contains(&format!(
            "\norigin  {origin}\nagent   fake-harness\nmodel   fake\nsession fake-session\ntext    join."
        )),
        "{show}"
    );

    let g = home
        .run(&["grep", "message 3\\b", "--time", "--fields", "origin,repo"])
        .stdout;
    assert!(
        g.starts_with(&format!("2020-01-02\n3|00:00|{origin}|-|message 3 nnn")),
        "{g}"
    );
    let n = |args: &[&str]| home.run(args).stdout;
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
    let g = home.run(&["grep", "^join", "-t", "-c"]).stdout;
    assert!(
        Regex::new(r"^\d+ matches\.\n$").unwrap().is_match(&g),
        "{g}"
    );
    assert_eq!(
        home.run(&["grep", "join", "-t", "--kind", "note"]).stdout,
        "No match.\n"
    );
    let g = home.run(&["grep", "message", "-m", "5"]).stdout;
    let ids: Vec<&str> = g
        .lines()
        .filter_map(|l| l.split_once('|'))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, ["39", "38", "37", "36", "35"], "{g}");
    assert_eq!(g.lines().last().unwrap(), "Newest 5 of 40 matches.");
    let g = home
        .run(&["grep", "-E", "^message (3|4|9) ", "-C", "1"])
        .stdout;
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
    let g = home.run(&["grep", "big"]).stdout;
    assert!(g.starts_with(&format!("{today}\n41|big bbb")), "{g}");
    assert_eq!(home.run(&["grep", "^"]).code, 0);

    let bad = home.tmp.path().join("bad.txt");
    fs::write(&bad, "2019-01-01 too old\n").unwrap();
    assert!(
        home.run(&["import", bad.to_str().unwrap()])
            .stderr
            .contains("the log is in time order")
    );
    fs::write(&bad, "2099-01-02 later\n2099-01-01 back\n").unwrap();
    assert!(
        home.run(&["import", bad.to_str().unwrap()])
            .stderr
            .contains("line 2: date 2099-01-01 precedes")
    );
    fs::write(&bad, "2021-02-30 no such day\n").unwrap();
    assert!(
        home.run(&["import", bad.to_str().unwrap()])
            .stderr
            .contains("not a real date")
    );
}

#[test]
fn long_output_comes_in_parts_of_one_state_and_whole_on_a_terminal() {
    let home = Home::new();
    let seed = home.tmp.path().join("seed.txt");
    let big = format!("big {}", "y ".repeat(15_000))
        .trim_end()
        .to_string();
    let notes: String = (0..80)
        .map(|k| format!("2020-01-01 note {k} {}\n", "x".repeat(260)))
        .chain([format!("2020-01-02 {big}\n")])
        .collect();
    fs::write(&seed, notes).unwrap();
    assert_eq!(home.run(&["import", seed.to_str().unwrap()]).code, 0);

    let whole = home.run(&["view", "--whole", "--time"]).stdout;
    let first = home.run(&["view", "--time"]).stdout;
    let body = first
        .strip_prefix("ai memory view --time, part 1 of 2.\n")
        .expect(&first);
    let (body, next) = body.split_once("\nNext: ai page ").unwrap();
    let next = next.strip_suffix('\n').unwrap();
    assert!(Regex::new(r"^\d+:2$").unwrap().is_match(next), "{next}");
    home.run(&["note", "lands between two parts"]);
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

    let shown = home.shown(&["view"]);
    assert!(
        shown.contains("\n81|lands between two parts\n")
            && shown.ends_with(&format!("\n{AWAKE}\n")),
        "a terminal reads the latest whole: {shown}"
    );

    let first = home.run(&["zoom", "80"]).stdout;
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
        home.shown(&["zoom", "80"]),
        format!("2020-01-02\n80|{big}\n"),
        "a terminal reads a zoom whole"
    );

    let ids = |out: &str| -> Vec<String> {
        out.lines()
            .filter_map(|l| l.split_once('|'))
            .map(|(id, _)| id.to_string())
            .collect()
    };
    let first = home.run(&["grep", "^note", "--time"]).stdout;
    let (header, rest) = first.split_once('\n').unwrap();
    let parts = Regex::new(
        r"^ai memory grep '\^note' --time, part 1 of 2, newest first: (\d+) of 80 matches\.$",
    )
    .unwrap();
    let caps = parts.captures(header).expect(header);
    let shown: usize = caps[1].parse().unwrap();
    let (newer, next) = rest.split_once("Next: ai page ").unwrap();
    assert!(newer.len() < 20_000);
    home.run(&["note", "note lands between two parts"]);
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
    let whole = home.shown(&["grep", "^note"]);
    assert_eq!(
        ids(&whole),
        [vec!["82".into()], want].concat(),
        "a terminal reads the latest search whole, newest first"
    );
    assert!(whole.ends_with("\n81 matches.\n"), "{whole}");
}

#[test]
fn the_instructions_say_how_to_read_the_memory_and_what_to_note() {
    let text = memory::instructions(&Config::default());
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
fn the_note_limit_is_a_knob() {
    let home = Home::new();
    let ten = Config {
        note_chars: Some(10),
        ..Config::default()
    };
    assert_eq!(
        home.run_sized(ten.clone(), &["note", &"x".repeat(51)])
            .stderr,
        "Too long: 51 characters, limit 50. Aim for 10. Compress it, or split it into separate notes."
    );
    assert_eq!(
        home.run_sized(ten.clone(), &["note", &"x".repeat(50)]).code,
        0
    );
    assert!(memory::instructions(&ten).contains("at most 10 characters"));
    assert_eq!(
        home.run_sized(ten, &["config"]).stdout,
        "view.lines    96      how many lines view prints\n\
         note-chars    10      the length a note aims for, in characters; 40 more are accepted (default 280)\n\
         source-levels 4       how many levels beneath a summary its writer is shown; 1 is the two texts it combines\n"
    );
}

#[test]
fn a_note_may_run_past_the_target_but_not_past_a_node() {
    let home = Home::new();
    let at = |n| Config {
        note_chars: Some(n),
        ..Config::default()
    };
    assert_eq!(home.run_sized(at(280), &["note", &"x".repeat(320)]).code, 0);
    assert!(
        home.run_sized(at(280), &["note", &"x".repeat(321)])
            .stderr
            .starts_with("Too long: 321 characters, limit 320. Aim for 280.")
    );
    assert_eq!(home.run_sized(at(280), &["note", &"é".repeat(320)]).code, 0);
    assert!(
        home.run_sized(at(280), &["note", &"é".repeat(321)])
            .stderr
            .starts_with("Too long: 321 characters, limit 320.")
    );
    assert_eq!(home.run_sized(at(500), &["note", &"x".repeat(512)]).code, 0);
    assert!(
        home.run_sized(at(500), &["note", &"x".repeat(513)])
            .stderr
            .starts_with("Too long: 513 characters, limit 512.")
    );
}

#[test]
fn a_build_off_a_terminal_prints_its_plan_each_summary_and_its_end() {
    let home = Home::with(&[long(0), long(1)]);
    common::snapshot!(home.run(&["build"]).stdout);
}

#[test]
fn a_dry_run_prints_the_plan_with_past_costs_and_builds_nothing() {
    let home = Home::with(&[long(0), long(1)]);
    assert_eq!(ended(&home.run(&["build"]).stdout), 3);
    home.import(&[long(2), long(3)]);
    let fake = home.answers(Fake::summaries());
    common::snapshot!(home.run(&["build", "--dry-run"]).stdout);
    assert_eq!(
        fake.calls.load(Ordering::SeqCst),
        0,
        "a dry run calls no model"
    );
    assert_eq!(ended(&home.run(&["build"]).stdout), 4);
    assert_eq!(
        home.run(&["build", "--dry-run"]).stdout,
        "Nothing to build.\n"
    );
}
/// A memory of two messages too long to be their own lines, then two short ones, summarised:
/// the model wrote 0, 1 and 0+2, and the others are their own lines.
fn summarised() -> Home {
    let home = Home::with(&[long(0), long(1), "a".into(), "b".into()]);
    assert_eq!(ended(&home.run(&["build"]).stdout), 3);
    home
}

/// [`summarised`], every summary written again into tree 2.
fn rebuilt() -> Home {
    let home = summarised();
    assert_eq!(home.run(&["tree", "rebuild"]).code, 0);
    home.answers(Fake::renewing());
    let r = home.run(&["build"]);
    let built = "Tree 2 is built: `ai memory tree use 2` makes it current.\n";
    assert!(r.stdout.ends_with(built), "{}", r.stdout);
    home
}

#[test]
fn a_rebuild_marks_the_summaries_above_a_note_stale_and_builds_them_bottom_up() {
    let home = summarised();
    let r = home.run(&["tree", "rebuild", "0"]);
    assert_eq!(
        r.stdout,
        "Tree 2 is being built: 2 stale, 1 to build. Run `ai memory build`, then `ai memory tree use 2`.\n"
    );
    assert_eq!(
        home.trees(),
        "tree 1 current\ntree 2 building: 2 stale, 1 to build\n"
    );
    let old = home.text_in("1", "0+2");
    assert_eq!(
        home.text_in("2", "0+2"),
        old,
        "stale text stays until built"
    );
    home.answers(Fake::renewing());
    assert_eq!(home.run(&["build"]).code, 0);
    for id in ["0", "0+2"] {
        assert!(home.text_in("2", id).starts_with("new "), "{id}");
    }
    assert!(!home.text_in("2", "1").starts_with("new "));
    assert_eq!(
        home.text_in("1", "0+2"),
        old,
        "the current tree is untouched"
    );
}

#[test]
fn a_range_marks_its_long_notes_and_the_summaries_above_them() {
    let home = summarised();
    assert_eq!(home.run(&["tree", "rebuild", "1..3"]).code, 0);
    assert_eq!(
        home.trees(),
        "tree 1 current\ntree 2 building: 2 stale, 1 to build\n"
    );
}

#[test]
fn a_reroll_marks_one_summary_and_keeps_those_under_it() {
    let home = summarised();
    assert_eq!(home.run(&["tree", "reroll", "0+2"]).code, 0);
    assert_eq!(
        home.trees(),
        "tree 1 current\ntree 2 building: 1 stale, 1 to build\n"
    );
    home.answers(Fake::renewing());
    home.run(&["build"]);
    let diff = home.run(&["tree", "diff", "1", "2"]).stdout;
    let differ: Vec<&str> = diff.lines().filter(|l| !l.starts_with("  ")).collect();
    assert_eq!(
        differ,
        ["0+2", "0+4"],
        "and the line over it, which is of its text"
    );
}

#[test]
fn a_note_is_never_rerolled() {
    let home = summarised();
    let r = home.run(&["tree", "reroll", "2"]);
    assert_eq!(r.code, 1);
    assert!(
        r.stderr.contains("2 is a note, which is never rebuilt"),
        "{}",
        r.stderr
    );
    assert_eq!(home.trees(), "tree 1 current\n");
}

#[test]
fn a_stale_tree_can_be_made_current_and_is_built_in_place() {
    let home = summarised();
    assert_eq!(home.run(&["tree", "rebuild"]).code, 0);
    assert_eq!(
        home.run(&["tree", "use", "2"]).stdout,
        "Tree 2 is current.\nTree 2 is not built: 3 stale, 2 to build. Run `ai memory build`.\n"
    );
    assert_eq!(home.trees(), "tree 1 saved\ntree 2 current\n");
    assert!(home.text_in("2", "0+2").starts_with("join"));
    home.answers(Fake::renewing());
    assert_eq!(home.run(&["build"]).code, 0);
    assert!(home.text_in("2", "0+2").starts_with("new "));
    assert_eq!(home.trees(), "tree 1 saved\ntree 2 current\n");
}

#[test]
fn using_a_tree_leaves_the_tree_being_built_as_it_is() {
    let home = rebuilt();
    home.run(&["tree", "use", "2"]);
    home.run(&["tree", "rebuild"]);
    assert_eq!(
        home.trees(),
        "tree 1 saved\ntree 2 current\ntree 3 building: 3 stale, 2 to build\n"
    );
    assert_eq!(
        home.run(&["tree", "use", "1"]).stdout,
        "Tree 1 is current.\n"
    );
    assert_eq!(
        home.trees(),
        "tree 1 current\ntree 2 saved\ntree 3 building: 3 stale, 2 to build\n"
    );
}

#[test]
fn a_rebuild_resumes_where_an_interrupted_build_stopped() {
    let home = summarised();
    home.run(&["tree", "rebuild"]);
    home.answers(Fake::new(|step, _| match tag(step).as_str() {
        "join" => bail!("overloaded"),
        _ => Ok(renewed(step)),
    }));
    let r = home.run(&["build"]);
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert_eq!(
        home.trees(),
        "tree 1 current\ntree 2 building: 1 stale, 1 to build\n"
    );
    let rest = home.answers(Fake::renewing());
    assert_eq!(home.run(&["build"]).code, 0);
    assert_eq!(rest.calls.load(Ordering::SeqCst), 1);
    assert!(home.text_in("2", "0+2").starts_with("new "));
    assert_eq!(
        home.text_in("2", "2"),
        "a",
        "a note that fits is never rebuilt"
    );
}

#[test]
fn dropping_the_tree_being_built_cancels_it_and_the_current_tree_cannot_be_dropped() {
    let home = summarised();
    home.run(&["tree", "rebuild", "0"]);
    assert_eq!(
        home.run(&["tree", "drop", "2"]).stdout,
        "Cancelled the rebuild in tree 2.\n"
    );
    assert_eq!(home.trees(), "tree 1 current\n");
    let r = home.run(&["tree", "drop", "1"]);
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("Tree 1 is current"), "{}", r.stderr);
}

#[test]
fn an_old_tree_is_restored_by_making_it_current_without_a_copy() {
    let home = rebuilt();
    for n in ["2", "1"] {
        assert_eq!(
            home.run(&["tree", "use", n]).stdout,
            format!("Tree {n} is current.\n")
        );
    }
    assert_eq!(home.trees(), "tree 1 current\ntree 2 saved\n");
    assert!(home.text_in("1", "0+2").starts_with("join"));
    assert!(home.text_in("2", "0+2").starts_with("new "));
}

#[test]
fn notes_recorded_during_a_rebuild_join_both_trees() {
    let home = summarised();
    home.run(&["tree", "rebuild", "0"]);
    home.run(&["note", "late"]);
    for n in ["1", "2"] {
        assert_eq!(home.text_in(n, "4"), "late", "tree {n}");
    }
}

#[test]
fn view_reads_a_tree_by_number() {
    let home = rebuilt();
    assert!(home.text_in("2", "0+4").starts_with("new join"));
    let one = Config {
        view: View { lines: Some(1) },
        ..Config::default()
    };
    let v = home.run_sized(one, &["view"]).stdout;
    assert!(v.contains("0+4|") && !v.contains("new join"), "{v}");
    let r = home.run(&["view", "--tree", "9"]);
    assert_eq!((r.code, r.stderr.as_str()), (1, "No tree 9."));
}

#[test]
fn stats_count_notes_from_the_store_and_reads_from_the_usage_log() {
    let home = Home::new();
    let r = home.run(&["stats"]);
    assert!(
        Regex::new(r"^Since \d{4}-\d\d-\d\d, UTC\.\nNo calls\.\n$")
            .unwrap()
            .is_match(&r.stdout),
        "{}{}",
        r.stdout,
        r.stderr
    );
    let note = |time: &str, agent: &str, repo: &str, session: &str| NewNote {
        id: NoteId::new(),
        text: "noted".into(),
        writer: Writer {
            agent: agent.into(),
            model: "m".into(),
            session: session.into(),
        },
        place: Place {
            repo: repo.into(),
            ..Place::default()
        },
        time: Some(time.parse().unwrap()),
        origin: None,
    };
    let notes = vec![
        note("2020-02-28T10:00:00Z", "claude-code", "acme/a", "s0"),
        note("2020-03-01T09:00:00Z", "claude-code", "acme/a", "s1"),
        note("2020-03-01T09:10:00Z", "claude-code", "acme/a", "s1"),
        note("2020-03-02T10:00:00Z", "codex", "acme/b", "s2"),
        note("2020-03-02T11:00:00Z", "", "", ""),
    ];
    let client = Client::new(&home.homes().machine).unwrap();
    client.add_notes(notes, LIMIT).unwrap();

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
    fs::write(home.dir().join("usage.jsonl"), log.join("\n") + "\n").unwrap();

    let sessions = "\n\
         3 sessions, 3 woke.\n\
         Per woken session: 1.0 notes, 0.7 zooms, 0.0 greps, 0.3 indexes, 0.3 shows.\n\
         Of these, 67% noted, 33% zoomed, 0% grepped, 33% indexed, 33% showed.\n\
         2 prompts hooked, 1 reminded (1 periodic).\n\
         Failed: 1 note, 1 grep, 1 index.\n";
    let r = home.run(&["stats", "--since", "2020-03-01"]);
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
    let r = home.run(&["stats", "--since", "2020-03-01", "--by", "repo"]);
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
    let r = home.run(&["stats", "--since", "2020-02-01", "--by", "session"]);
    assert!(
        r.stdout
            .contains("\ns0          1     1     0     0     0     0\n")
            && r.stdout.contains("\n4 sessions, 4 woke.\n"),
        "{}",
        r.stdout
    );
    let r = home.run(&["stats", "--since", "2020-03-02", "--by", "agent"]);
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
    let home = Home::new();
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
    let r = home.hook(&input(short));
    assert_eq!((r.code, r.stdout.as_str()), (0, ""), "{}", r.stderr);
    let r = home.hook(&input(&long));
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
    let r = home.hook(&serde_json::json!({ "prompt": long }).to_string());
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains(REMINDER), "{}", r.stdout);
    for bad in ["", "not json", r#"{"session_id":"s"}"#, r#"{"prompt":7}"#] {
        let r = home.hook(bad);
        assert_eq!(
            (r.code, r.stdout.as_str(), r.stderr.as_str()),
            (0, "", ""),
            "{bad}"
        );
    }
    let log: Vec<serde_json::Value> = fs::read_to_string(home.dir().join("usage.jsonl"))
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
    let r = home.run(&["stats"]);
    assert!(r.stdout.ends_with("No calls.\n"), "{}", r.stdout);
}

#[test]
fn the_hook_reminds_every_few_short_prompts_per_session() {
    let home = Home::new();
    let say = |home: &Home, session: &str, prompt: &str| {
        let r =
            home.hook(&serde_json::json!({ "session_id": session, "prompt": prompt }).to_string());
        assert_eq!(r.code, 0, "{}", r.stderr);
        r.stdout.contains(REMINDER)
    };
    let long = "x".repeat(LONG_PROMPT);
    let shorts = |home: &Home, session: &str, n: usize| -> Vec<bool> {
        (0..n).map(|_| say(home, session, "hi")).collect()
    };
    let every = REMIND_EVERY;
    let mut due = vec![false; every - 1];
    due.push(true);
    assert_eq!(shorts(&home, "a", every), due);
    assert_eq!(shorts(&home, "a", every), due);
    assert!(say(&home, "a", &long));
    assert_eq!(shorts(&home, "b", 2), [false, false]);
    assert_eq!(shorts(&home, "a", every), due);
    assert_eq!(shorts(&home, "b", every - 2), due[2..]);
    let args: Vec<serde_json::Value> = fs::read_to_string(home.dir().join("usage.jsonl"))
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

    let home = Home::new();
    fs::create_dir(home.dir().join("usage.jsonl")).unwrap();
    assert_eq!(shorts(&home, "a", 2 * every), vec![false; 2 * every]);
    assert!(say(&home, "a", &long));
}
