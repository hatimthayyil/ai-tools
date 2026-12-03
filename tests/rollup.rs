use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use ai_tools::progress::{Level, Progress};
use ai_tools::{
    project::Project,
    settings_file::Homes,
    summariser::{Backend, Block, Config, Conversation, JOBS, NODE, SCALE, Usage},
    thread::{
        Built, Id, Key, Line, LineKind, Mark, OnFail, Rollup, STREAK, Source, Store, Table, Thread,
        build, plan, preview, rebuild, rewrite, rollup, summarise, write,
    },
};
use anyhow::{Result, bail};
use regex::Regex;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A Claude Code transcript, entry by entry; each entry is one item, numbered in file order.
struct Script {
    lines: Vec<String>,
    last: Option<String>,
}

impl Script {
    fn new() -> Script {
        Script {
            lines: Vec::new(),
            last: None,
        }
    }

    /// Adds `v` after the last entry; returns its item's sequence number.
    fn entry(&mut self, mut v: Value) -> u64 {
        let n = self.lines.len() as u64;
        let uuid = format!("e{n}");
        v["uuid"] = uuid.clone().into();
        v["parentUuid"] = self.last.clone().into();
        v["timestamp"] = format!("2026-10-15T10:{:02}:{:02}.000Z", n / 60, n % 60).into();
        v["sessionId"] = "s1".into();
        self.lines.push(format!("{v}\n"));
        self.last = Some(uuid);
        n
    }

    fn user(&mut self, text: &str) -> u64 {
        self.entry(json!({"type": "user", "origin": {"kind": "human"},
            "message": {"role": "user", "content": text}}))
    }

    fn ai(&mut self, text: &str) -> u64 {
        self.entry(json!({"type": "assistant",
            "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}))
    }

    /// A text that ends the turn: its final reply.
    fn reply(&mut self, text: &str) -> u64 {
        self.entry(json!({"type": "assistant", "message": {"role": "assistant",
            "stop_reason": "end_turn", "content": [{"type": "text", "text": text}]}}))
    }

    fn call(&mut self, name: &str, input: Value) -> u64 {
        let id = format!("toolu_{}", self.lines.len());
        self.entry(json!({"type": "assistant", "message": {"role": "assistant",
            "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}))
    }

    /// The result of the call numbered `call`.
    fn result(&mut self, call: u64, output: &str) -> u64 {
        self.entry(json!({"type": "user", "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": format!("toolu_{call}"),
                "content": output}]}}))
    }

    /// The next entry hangs on entry `seq`: a rewind.
    fn at(&mut self, seq: u64) {
        self.last = Some(format!("e{seq}"));
    }

    /// A turn of a short prompt and a final reply too long to be its own line.
    fn turn(&mut self, k: usize) -> u64 {
        self.user(&format!("task {k}"));
        self.reply(&format!("done {k}: {}", "r".repeat(600)))
    }

    /// `n` steps of a text, a Read and a long output; returns the last.
    fn steps(&mut self, n: usize) -> u64 {
        let mut last = 0;
        for j in 0..n {
            self.ai(&format!("step {j}"));
            let c = self.call("Read", json!({"file_path": format!("/src/f{j}.rs")}));
            last = self.result(c, &"x".repeat(10_000));
        }
        last
    }
}

/// A project, not a git repository, in a temporary directory.
struct Repo {
    dir: TempDir,
}

impl Repo {
    fn new() -> Repo {
        let dir = TempDir::new().unwrap();
        let r = Repo { dir };
        fs::create_dir(r.path()).unwrap();
        Project::init_in(&r.path(), &r.homes()).unwrap();
        r
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn store(&self) -> Store {
        Store::find_in(&self.homes(), &self.path())
            .unwrap()
            .unwrap()
    }

    /// The user's homes, beside the project: never the real ones.
    fn homes(&self) -> Homes {
        Homes::at(&self.dir.path().join("home"))
    }

    /// The new thread `t`, with `s` attached as session `s1`.
    fn thread(&self, s: &Script) -> Thread {
        let p = self.dir.path().join("s1.jsonl");
        fs::write(&p, s.lines.concat()).unwrap();
        let store = self.store();
        let t = write::Create { thread: "t".into() }.apply(&store).unwrap();
        write::Attach {
            thread: "t".into(),
            harness: "claude".into(),
            session: "s1".into(),
            transcript: Some(p),
        }
        .apply(&store)
        .unwrap();
        t
    }
}

/// A model that answers each call with a 300-byte line naming its verb and the first and last
/// id in its input (`i|` items, `i+n|` work lines, `[i]` in lines), so lines show what they
/// cover and two never merge free.
struct Fake {
    delay: Duration,
    fail: Box<dyn Fn(&str) -> bool + Send + Sync>,
    tasks: Mutex<Vec<String>>,
    stopped: AtomicBool,
}

impl Fake {
    fn new() -> Arc<Fake> {
        Fake::with(Duration::from_millis(2), |_| false)
    }

    fn with(delay: Duration, fail: impl Fn(&str) -> bool + Send + Sync + 'static) -> Arc<Fake> {
        Arc::new(Fake {
            delay,
            fail: Box::new(fail),
            tasks: Mutex::default(),
            stopped: AtomicBool::new(false),
        })
    }

    fn backend(self: &Arc<Fake>) -> Arc<dyn Backend> {
        Arc::new(Model(self.clone()))
    }

    fn tasks(&self) -> Vec<String> {
        self.tasks.lock().unwrap().clone()
    }

    fn calls(&self) -> usize {
        self.tasks.lock().unwrap().len()
    }
}

fn reply(task: &str) -> String {
    let input = task.split_once("<input>\n").expect("an input").1;
    let verb = [
        ("Compress the work", "work"),
        ("Compress this part", "part"),
        ("Compress this turn", "turn"),
        ("Merge these", "merge"),
    ]
    .into_iter()
    .find(|v| task.contains(v.0))
    .expect("a known task")
    .1;
    let ids: Vec<&str> = Regex::new(r"(?m)^(\d+(?:\.\d+)?(?:\+\d+)?)\||\[(\d+(?:\.\d+)?)\]")
        .unwrap()
        .captures_iter(input)
        .map(|c| c.get(1).or(c.get(2)).unwrap().as_str())
        .collect();
    let line = format!("{verb} [{}]..[{}]", ids[0], ids[ids.len() - 1]);
    format!("{line:.<300}")
}

struct Model(Arc<Fake>);

impl Backend for Model {
    fn agent(&self) -> &str {
        "fake-harness"
    }

    fn model(&self) -> &str {
        "fake"
    }

    fn open(&self, system: &str) -> Result<Box<dyn Conversation>> {
        assert_eq!(system, rollup::PROMPT);
        Ok(Box::new(Conv(self.0.clone())))
    }

    fn stop(&self) {
        self.0.stopped.store(true, Ordering::SeqCst);
    }
}

struct Conv(Arc<Fake>);

impl Conversation for Conv {
    fn say(&mut self, message: &[Block]) -> Result<String> {
        let [b] = message else {
            panic!("one block: {message:?}")
        };
        assert!(b.text.contains(SCALE), "the ruler");
        self.0.tasks.lock().unwrap().push(b.text.clone());
        thread::sleep(self.0.delay);
        if (self.0.fail)(&b.text) {
            bail!("fake failure");
        }
        Ok(reply(&b.text))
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

fn lines(t: &Thread) -> BTreeMap<Key, Line> {
    t.snapshot().unwrap().all_lines().unwrap()
}

fn texts(t: &Thread) -> BTreeMap<String, String> {
    lines(t)
        .into_iter()
        .map(|(k, l)| (k.to_string(), l.text))
        .collect()
}

fn key(level: u32, last: u64) -> Key {
    Key { level, last }
}

fn summarised(r: &Repo, t: &Thread, fake: &Arc<Fake>) -> Built {
    summarise(
        &r.store(),
        t,
        &|| Ok(fake.backend()),
        OnFail::Continue,
        &Progress::quiet(),
    )
    .unwrap()
    .expect("the lock is free")
}

fn state(r: &Repo) -> Mark {
    let store = r.store();
    store.thread("t").unwrap().snapshot().unwrap().mark()
}

#[test]
fn short_turns_and_their_nodes_are_free_lines() {
    let r = Repo::new();
    let mut s = Script::new();
    s.user("hi");
    let a = s.reply("Hello.");
    s.user("thanks");
    let b = s.reply("Welcome.");
    s.user("bye");
    let t = r.thread(&s);
    let fake = Fake::new();
    let built = summarised(&r, &t, &fake);
    assert_eq!(fake.calls(), 0);
    assert_eq!((built.lines, built.calls), (3, 0));
    let l = lines(&t);
    assert_eq!(
        l.keys().copied().collect::<Vec<_>>(),
        [key(1, a), key(1, b), key(2, b)]
    );
    assert_eq!(l[&key(1, a)].text, "user: hi ai: Hello.");
    assert_eq!(l[&key(1, a)].kind, LineKind::Turn);
    assert_eq!(l[&key(1, a)].who.model, "");
    assert_eq!(
        l[&key(2, b)].text,
        "user: hi ai: Hello. user: thanks ai: Welcome."
    );
    assert_eq!(l[&key(2, b)].kind, LineKind::Node);
}

#[test]
fn every_level_is_built_and_only_once() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    let e1 = s.turn(1);
    let big = s.user("read every file");
    s.steps(14);
    let e2 = s.reply("read them all");
    let e3 = s.turn(3);
    let e4 = s.turn(4);
    s.user("next");
    let t = r.thread(&s);

    let tree = t.snapshot().unwrap().tree().unwrap();
    let roll = Rollup::new(&tree);
    let b = roll.branch(&tree, *tree.tips().last().unwrap());
    assert_eq!(b.parts.len(), 6);
    let chunks = b.chunk_keys(&b.parts[2]);
    assert_eq!(chunks.len(), 2, "14 steps of about 4.2 KB in 48 KB chunks");
    assert_eq!(chunks[1], key(0, e2 - 1), "the final reply is no work");
    assert_eq!(b.chunk_keys(&b.parts[0]), [], "a reply alone has no work");
    assert_eq!(
        b.lines(),
        [key(1, e0), key(1, e1), key(1, e2), key(1, e3), key(1, e4)]
    );
    assert!(b.line(&b.parts[5]).is_none(), "the open turn has no line");
    assert_eq!(
        roll.source(key(1, e2)),
        Some(&Source::Turn {
            message: Some(big),
            work: chunks.clone(),
            reply: Some(e2),
        })
    );

    let id = |seq: u64| Id::item(tree.place(seq as usize)).to_string();
    assert_eq!(
        (id(e1), id(big), id(e2), id(e4)),
        ("1.1".into(), "2.0".into(), "2.43".into(), "4.1".into())
    );
    let fake = Fake::new();
    let built = summarised(&r, &t, &fake);
    let local = |seq: u64| tree.place(seq as usize).item;
    let span = |kind: &str, a: u64, b: u64| format!("{kind} [{}]..[{}]", local(a), local(b));
    let want = [
        (chunks[0].to_string(), span("part", big + 1, chunks[0].last)),
        (
            chunks[1].to_string(),
            span("part", chunks[0].last + 1, e2 - 1),
        ),
        (format!("1@{e0}"), span("turn", 0, e0)),
        (format!("1@{e1}"), span("turn", e0 + 1, e1)),
        (format!("1@{e2}"), span("turn", big, e2)),
        (format!("1@{e3}"), span("turn", e2 + 1, e3)),
        (format!("1@{e4}"), span("turn", e3 + 1, e4)),
        (format!("2@{e1}"), span("merge", 0, e1)),
        (format!("2@{e3}"), span("merge", big, e3)),
        (format!("3@{e3}"), span("merge", 0, e3)),
    ];
    let got = texts(&t);
    assert_eq!(got.len(), want.len(), "{got:#?}");
    for (k, prefix) in &want {
        assert!(got[k].starts_with(&format!("{prefix}.")), "{k}: {}", got[k]);
    }
    assert_eq!((built.lines, built.calls), (10, 10));
    assert_eq!(fake.calls(), 10, "each line once");
    let s = built.spent;
    assert_eq!((s.requests, s.retries, s.all.tokens()), (10, 0, 1100));
    assert!((s.all.cost - 0.1).abs() < 1e-9, "{s:?}");
    assert_eq!(s.retried, Usage::default());
    let l = lines(&t);
    assert_eq!(l[&chunks[0]].kind, LineKind::Chunk);
    assert_eq!(l[&key(1, e2)].kind, LineKind::Turn);
    assert_eq!(l[&key(3, e3)].kind, LineKind::Node);
    assert_eq!(
        (
            l[&key(1, e0)].who.agent.as_str(),
            l[&key(1, e0)].who.model.as_str()
        ),
        ("fake-harness", "fake")
    );
    assert!(l.values().all(|l| l.text.len() <= NODE));

    let tasks = fake.tasks();
    let chunk_tasks: Vec<&String> = tasks
        .iter()
        .filter(|t| t.contains("part of the work of a long turn"))
        .collect();
    assert_eq!(chunk_tasks.len(), 2);
    let context = "<context>\n0|user: read every file\n</context>";
    assert!(chunk_tasks.iter().all(|t| t.contains(context)));
    assert!(
        chunk_tasks
            .iter()
            .any(|t| t.contains("\n2|tool Read: file_path=/src/f0.rs"))
    );
    let whole = tasks
        .iter()
        .find(|t| t.contains("|user: read every file") && t.contains("lines of its work"))
        .unwrap();
    let n = chunks[0].last - big;
    assert!(
        whole.contains(&format!(
            "<input>\n0|user: read every file\n1+{n}|part [1]..[{n}]"
        )),
        "{whole}"
    );
    assert!(
        whole.ends_with("\n43|ai: read them all\n</input>"),
        "the final reply whole: {whole}"
    );
    assert!(tasks.iter().all(|t| t.ends_with("</input>")));
}

#[test]
fn a_line_is_asked_for_more_words_as_the_ai_s_words_and_calls_grow() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    s.user("task 1");
    s.ai(&"word ".repeat(1200));
    for j in 0..10 {
        let c = s.call("Read", json!({"file_path": format!("/src/f{j}.rs")}));
        s.result(c, &"out ".repeat(500));
    }
    let e1 = s.reply("done");
    s.user("task 2");
    let e2 = s.reply(&"word ".repeat(3000));
    let e3 = s.turn(3);
    s.user("next");
    let t = r.thread(&s);

    let tree = t.snapshot().unwrap().tree().unwrap();
    let roll = Rollup::new(&tree);
    assert_eq!(
        [e0, e1, e2, e3].map(|e| roll.words(key(1, e))),
        [50, 140, 200, 50],
        "a tenth of the AI's words, a call as 20, from 50 up to 200; tool output adds nothing"
    );
    assert_eq!(
        [key(2, e1), key(2, e3), key(3, e3)].map(|k| roll.words(k)),
        [140, 200, 200],
        "a merged line scales with what it covers"
    );

    let work = key(0, e1 - 1);
    assert_eq!(roll.words(work), 140, "the work holds the turn's calls");

    let fake = Fake::new();
    let built = summarised(&r, &t, &fake);
    assert_eq!(
        built.calls, 4,
        "turn 1's line fits its work line and reply, and each merge its larger line, so join free"
    );
    let tasks = fake.tasks();
    for (k, n, verb) in [
        (0, 50, "Compress this turn"),
        (1, 140, "Compress the work"),
        (2, 200, "Compress this turn"),
        (3, 50, "Compress this turn"),
    ] {
        let task = tasks
            .iter()
            .find(|t| t.contains(&format!("|user: task {k}\n")))
            .unwrap();
        let ruler = format!("For scale only, this meaningless filler is exactly {n} words:\n");
        assert!(task.starts_with(&ruler), "{task}");
        assert!(task.contains(verb), "{task}");
        assert!(task.contains(&format!(" into one line of at most {n} words.")));
    }
    let l = lines(&t);
    assert_eq!(
        l[&key(1, e1)].text,
        format!("user: task 1 {} ai: done", l[&work].text)
    );
    assert_eq!(
        l[&key(2, e1)].text,
        format!("{} {}", l[&key(1, e0)].text, l[&key(1, e1)].text)
    );
}

#[test]
fn a_second_summariser_finds_nothing_to_build() {
    let r = Repo::new();
    let mut s = Script::new();
    for k in 0..5 {
        s.turn(k);
    }
    s.user("open");
    let t = r.thread(&s);
    let fake = Fake::new();
    assert_eq!(summarised(&r, &t, &fake).calls, 5 + 2 + 1);
    let (before, at) = (texts(&t), state(&r));
    let again = Fake::new();
    assert_eq!(summarised(&r, &t, &again), Built::default());
    assert_eq!(again.calls(), 0);
    assert_eq!((texts(&t), state(&r)), (before, at), "no write");
    let keys: Vec<Key> = lines(&t).into_keys().collect();
    let b = build(
        &r.store(),
        &t,
        &|| Ok(again.backend()),
        &keys,
        &Progress::quiet(),
    )
    .unwrap();
    assert_eq!((b, again.calls()), (Built::default(), 0));
}

#[test]
fn branches_share_the_lines_of_their_common_prefix() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    let e1 = s.turn(1);
    let a2 = s.turn(2);
    let a3 = s.turn(3);
    s.user("open a");
    s.at(e1);
    let b2 = s.turn(12);
    let b3 = s.turn(13);
    s.user("open b");
    let t = r.thread(&s);
    let tree = t.snapshot().unwrap().tree().unwrap();
    let roll = Rollup::new(&tree);
    let tips = tree.tips();
    assert_eq!(tips.len(), 2);
    let a = roll.branch(&tree, tips[0]).lines();
    let b = roll.branch(&tree, tips[1]).lines();
    assert_eq!(a, [key(1, e0), key(1, e1), key(1, a2), key(1, a3)]);
    assert_eq!(b, [key(1, e0), key(1, e1), key(1, b2), key(1, b3)]);

    let fake = Fake::new();
    summarised(&r, &t, &fake);
    let got: Vec<Key> = lines(&t).into_keys().collect();
    let mut want = vec![
        key(1, e0),
        key(1, e1),
        key(2, e1),
        key(1, a2),
        key(1, a3),
        key(2, a3),
        key(3, a3),
        key(1, b2),
        key(1, b3),
        key(2, b3),
        key(3, b3),
    ];
    want.sort();
    assert_eq!(got, want);
    assert_eq!(fake.calls(), want.len(), "the shared prefix once");
    let l = texts(&t);
    assert!(l[&format!("3@{b3}")].starts_with("merge [0]..[1]."));
}

#[test]
fn an_open_turn_gets_its_finished_chunks() {
    let r = Repo::new();
    let mut s = Script::new();
    s.user("survey the code");
    let last = s.steps(30);
    let t = r.thread(&s);
    let tree = t.snapshot().unwrap().tree().unwrap();
    let roll = Rollup::new(&tree);
    let b = roll.branch(&tree, *tree.tips().last().unwrap());
    let keys = b.chunk_keys(&b.parts[0]);
    assert_eq!(keys.len(), 2, "two full chunks; the third may grow");
    assert!(keys[1].last < last);
    let fake = Fake::new();
    assert_eq!(summarised(&r, &t, &fake).calls, 2);
    assert_eq!(lines(&t).into_keys().collect::<Vec<_>>(), keys);
}

#[test]
fn build_makes_the_lines_asked_and_what_they_need() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    let e1 = s.turn(1);
    s.user("read every file");
    let e2 = s.steps(14);
    s.turn(3);
    s.user("open");
    let t = r.thread(&s);
    let fake = Fake::new();
    let b = build(
        &r.store(),
        &t,
        &|| Ok(fake.backend()),
        &[key(2, e1), key(1, e2)],
        &Progress::quiet(),
    )
    .unwrap();
    assert_eq!((b.lines, b.calls), (6, 6));
    let got: Vec<String> = texts(&t).into_keys().collect();
    assert_eq!(got.len(), 6, "{got:?}");
    for k in [key(1, e0), key(1, e1), key(2, e1), key(1, e2)] {
        assert!(got.contains(&k.to_string()), "{k}");
    }
    let err = build(
        &r.store(),
        &t,
        &|| Ok(fake.backend()),
        &[key(1, e0 + 1)],
        &Progress::quiet(),
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("1@{} is not a line of thread t.", e0 + 1)
    );
}

#[test]
fn build_waits_for_its_slow_calls() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    s.user("hi");
    let e1 = s.reply("hello");
    s.user("open");
    let t = r.thread(&s);
    let slow = Fake::with(Duration::from_millis(500), |_| false);
    let at = Instant::now();
    let b = build(
        &r.store(),
        &t,
        &|| Ok(slow.backend()),
        &[key(1, e0), key(1, e1)],
        &Progress::quiet(),
    )
    .unwrap();
    assert!(
        at.elapsed() >= Duration::from_millis(500),
        "{:?}",
        at.elapsed()
    );
    assert_eq!((b.lines, b.calls), (2, 1), "the free line and the slow one");
    assert!(!slow.stopped.load(Ordering::SeqCst), "no call is stopped");
    assert_eq!(
        lines(&t).into_keys().collect::<Vec<_>>(),
        [key(1, e0), key(1, e1)]
    );
}

#[test]
fn a_held_lock_makes_a_second_summariser_exit_at_once() {
    let r = Repo::new();
    let mut s = Script::new();
    s.turn(0);
    s.user("open");
    let t = r.thread(&s);
    let fake = Fake::new();
    let lock = t.try_lock().unwrap().expect("free");
    assert_eq!(
        summarise(
            &r.store(),
            &t,
            &|| Ok(fake.backend()),
            OnFail::Continue,
            &Progress::quiet()
        )
        .unwrap(),
        None
    );
    assert_eq!(fake.calls(), 0);
    let other = r.store().thread("t").unwrap();
    assert!(other.try_lock().unwrap().is_none());
    drop(lock);
    assert_eq!(summarised(&r, &t, &fake).calls, 1);
    let log = fs::read_to_string(t.log_path()).unwrap();
    assert!(
        log.contains("busy") && log.contains("built") && log.contains(" end"),
        "{log}"
    );
}

#[test]
fn build_waits_for_a_running_summariser_and_calls_for_nothing_it_built() {
    let r = Repo::new();
    let mut s = Script::new();
    for k in 0..3 {
        s.turn(k);
    }
    s.user("open");
    let t = r.thread(&s);
    let tree = t.snapshot().unwrap().tree().unwrap();
    let keys = Rollup::new(&tree)
        .branch(&tree, *tree.tips().last().unwrap())
        .lines();
    let slow = Fake::with(Duration::from_millis(300), |_| false);
    let summarising = {
        let (path, slow, homes) = (r.path(), slow.clone(), r.homes());
        thread::spawn(move || {
            let store = Store::find_in(&homes, &path).unwrap().unwrap();
            let t = store.thread("t").unwrap();
            summarise(
                &store,
                &t,
                &|| Ok(slow.backend()),
                OnFail::Continue,
                &Progress::quiet(),
            )
            .unwrap()
        })
    };
    while slow.calls() == 0 {
        thread::sleep(Duration::from_millis(5));
    }
    let fast = Fake::new();
    let at = Instant::now();
    let b = build(
        &r.store(),
        &t,
        &|| Ok(fast.backend()),
        &keys,
        &Progress::quiet(),
    )
    .unwrap();
    assert!(
        at.elapsed() >= Duration::from_millis(200),
        "{:?}",
        at.elapsed()
    );
    assert_eq!((b, fast.calls()), (Built::default(), 0));
    let summarised = summarising
        .join()
        .unwrap()
        .expect("the summariser held the lock");
    assert_eq!(summarised.calls as usize, slow.calls(), "one call per line");
    let built = lines(&t);
    assert!(keys.iter().all(|k| built.contains_key(k)), "{built:?}");
}

#[test]
fn build_waits_for_a_held_lock_however_long() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    s.user("open");
    let t = r.thread(&s);
    let held = r
        .store()
        .thread("t")
        .unwrap()
        .try_lock()
        .unwrap()
        .expect("free");
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_secs(2));
        drop(held);
    });
    let fake = Fake::new();
    let at = Instant::now();
    let b = build(
        &r.store(),
        &t,
        &|| Ok(fake.backend()),
        &[key(1, e0)],
        &Progress::quiet(),
    )
    .unwrap();
    assert!(at.elapsed() >= Duration::from_secs(2), "{:?}", at.elapsed());
    assert_eq!((b.lines, b.calls, fake.calls()), (1, 1, 1));
    assert_eq!(lines(&t).into_keys().collect::<Vec<_>>(), [key(1, e0)]);
    let log = fs::read_to_string(t.log_path()).unwrap();
    assert!(log.contains("waiting"), "{log}");
    release.join().unwrap();
}

#[test]
fn a_preview_builds_in_memory_and_stores_nothing() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    let e1 = s.turn(1);
    s.user("open");
    let t = r.thread(&s);
    let old = Fake::new();
    assert_eq!(summarised(&r, &t, &old).calls, 3);
    let (before, at) = (texts(&t), state(&r));

    let fake = Fake::new();
    let d = preview(&t, fake.backend(), false, None).unwrap();
    assert_eq!(
        (d.built, d.lines.len(), fake.calls()),
        (Built::default(), 0, 0)
    );

    let d = preview(&t, fake.backend(), true, None).unwrap();
    assert_eq!((d.built.lines, d.built.calls, fake.calls()), (3, 3, 3));
    let got: Vec<(u64, Key, bool)> = d
        .lines
        .iter()
        .map(|l| {
            (
                l.first,
                l.key,
                l.was.as_deref() == Some(&before[&l.key.to_string()]),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (0, key(1, e0), true),
            (2, key(1, e1), true),
            (0, key(2, e1), true)
        ]
    );
    assert!(
        d.lines
            .iter()
            .all(|l| l.text.starts_with("turn ") || l.text.starts_with("merge "))
    );
    assert_eq!((texts(&t), state(&r)), (before, at), "nothing stored");
}

#[test]
fn rewrite_drops_the_line_and_those_above_it() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    let e1 = s.turn(1);
    s.turn(2);
    let e3 = s.turn(3);
    s.user("open");
    let t = r.thread(&s);
    assert_eq!(summarised(&r, &t, &Fake::new()).calls, 4 + 2 + 1);
    let before = texts(&t);

    let fake = Fake::with(Duration::from_millis(2), |_| false);
    let d = preview(&t, fake.backend(), true, Some(key(2, e1))).unwrap();
    assert_eq!(
        d.lines
            .iter()
            .map(|l| (l.key, l.was.clone()))
            .collect::<Vec<_>>(),
        [(key(2, e1), Some(before[&format!("2@{e1}")].clone()))],
        "a previewed rewrite writes that line alone"
    );
    let d = preview(&t, fake.backend(), false, Some(key(1, e0))).unwrap();
    assert!(d.lines.is_empty(), "a written line has nothing to write");
    assert_eq!(texts(&t), before, "nothing stored");

    let w = rewrite(
        &r.store(),
        &t,
        &|| Ok(fake.backend()),
        key(1, e0),
        Instant::now() + Duration::from_secs(5),
        &Progress::quiet(),
    )
    .unwrap()
    .expect("the lock is free");
    assert_eq!(
        (w.dropped, w.above, w.built.lines, w.built.calls),
        (3, 2, 1, 1)
    );
    let got: Vec<Key> = lines(&t).into_keys().collect();
    assert!(got.contains(&key(1, e0)) && !got.contains(&key(2, e1)) && !got.contains(&key(3, e3)));
    assert_eq!(got.len(), 5);
    assert_eq!(summarised(&r, &t, &fake).calls, 2, "the lines above, again");
    assert_eq!(lines(&t).len(), 7);

    let err = rewrite(
        &r.store(),
        &t,
        &|| Ok(fake.backend()),
        key(1, e0 + 1),
        Instant::now(),
        &Progress::quiet(),
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("1@{} is not a line of thread t.", e0 + 1)
    );
}

#[test]
fn the_plan_counts_what_each_run_writes_and_calls_no_model() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    s.turn(1);
    s.turn(2);
    s.turn(3);
    s.user("open");
    let t = r.thread(&s);
    let at = state(&r);
    let level = |lines, written, left| Level {
        lines,
        written,
        left,
    };
    let all = [
        level(0, 0, 0),
        level(4, 0, 4),
        level(2, 0, 2),
        level(1, 0, 1),
    ];
    let fresh = plan(&t, false, None).unwrap();
    assert_eq!(fresh, all);
    assert_eq!(state(&r), at, "a plan stores nothing");
    let fake = Fake::new();
    let b = summarised(&r, &t, &fake);
    let left: u64 = fresh.iter().map(|l| l.left).sum();
    assert_eq!(b.lines, left, "the run writes what its plan said");

    let done = [
        level(0, 0, 0),
        level(4, 4, 0),
        level(2, 2, 0),
        level(1, 1, 0),
    ];
    assert_eq!(plan(&t, false, None).unwrap(), done);
    assert_eq!(
        plan(&t, true, None).unwrap(),
        all,
        "a rebuild writes every line"
    );
    assert_eq!(
        plan(&t, false, Some(key(1, e0))).unwrap(),
        done,
        "a written line has nothing to write"
    );
    assert_eq!(
        plan(&t, true, Some(key(1, e0))).unwrap(),
        [
            level(0, 0, 0),
            level(4, 3, 1),
            level(2, 1, 0),
            level(1, 0, 0)
        ],
        "a rewrite writes its line, and drops the lines above it for the next run"
    );
    let calls = fake.calls();
    let w = rewrite(
        &r.store(),
        &t,
        &|| Ok(fake.backend()),
        key(1, e0),
        Instant::now() + Duration::from_secs(5),
        &Progress::quiet(),
    )
    .unwrap()
    .expect("the lock is free");
    assert_eq!((w.built.lines, fake.calls() - calls), (1, 1));
    assert_eq!(
        plan(&t, false, None).unwrap(),
        [
            level(0, 0, 0),
            level(4, 4, 0),
            level(2, 1, 1),
            level(1, 0, 1)
        ],
        "the plan after a rewrite matches what the rewrite left"
    );

    let err = plan(&t, true, Some(key(1, e0 + 1))).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("1@{} is not a line of thread t.", e0 + 1)
    );
}

#[test]
fn a_preview_names_its_lines_by_id() {
    let r = Repo::new();
    let mut s = Script::new();
    s.turn(0);
    s.turn(1);
    let big = s.user("read every file");
    s.steps(14);
    s.ai("read them all");
    s.turn(3);
    s.user("next");
    let t = r.thread(&s);
    let tree = t.snapshot().unwrap().tree().unwrap();
    let d = preview(&t, Fake::new().backend(), false, None).unwrap();
    let place = |seq: u64| tree.place(seq as usize);
    let ids: Vec<String> = d
        .lines
        .iter()
        .map(|l| Id::line(l.key.level, place(l.first), place(l.key.last)).to_string())
        .collect();
    let chunks: Vec<&String> = ids.iter().filter(|i| i.starts_with("2.")).collect();
    assert_eq!(chunks.len(), 2, "{ids:?}");
    let n = chunks[0]
        .strip_prefix("2.1+")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert_eq!(*chunks[1], format!("2.{}+{}", n + 1, 43 - n));
    let mut rest: Vec<&String> = ids.iter().filter(|i| !i.starts_with("2.")).collect();
    rest.sort();
    assert_eq!(rest, ["0", "0+2", "0+4", "1", "2", "2+2", "3"]);
    assert_eq!(place(big).turn, 2);
}

#[test]
fn rebuild_drops_every_line_and_writes_them_again() {
    let r = Repo::new();
    let mut s = Script::new();
    for k in 0..3 {
        s.turn(k);
    }
    s.user("open");
    let t = r.thread(&s);
    let fake = Fake::new();
    let first = summarised(&r, &t, &fake).calls;
    let before = texts(&t);
    let again = Fake::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let (dropped, b) = rebuild(
        &r.store(),
        &t,
        &|| Ok(again.backend()),
        deadline,
        &Progress::quiet(),
    )
    .unwrap()
    .expect("the lock is free");
    assert_eq!(dropped, before.len());
    assert_eq!((b.calls, again.calls() as u64), (first, first));
    assert_eq!(
        texts(&t).into_keys().collect::<Vec<_>>(),
        before.into_keys().collect::<Vec<_>>()
    );

    let held = t.try_lock().unwrap().expect("free");
    let at = Instant::now();
    assert_eq!(
        rebuild(
            &r.store(),
            &t,
            &|| Ok(again.backend()),
            at + Duration::from_millis(200),
            &Progress::quiet()
        )
        .unwrap(),
        None
    );
    assert!(at.elapsed() >= Duration::from_millis(200));
    assert_eq!(
        texts(&t).len(),
        dropped,
        "nothing dropped while the lock is held"
    );
    drop(held);
}

#[test]
fn a_run_that_stops_at_a_failure_starts_no_call_after_it() {
    let r = Repo::new();
    let mut s = Script::new();
    s.user("poison");
    s.ai(&"p".repeat(600));
    for k in 1..2 * JOBS {
        s.turn(k);
    }
    s.user("open");
    let t = r.thread(&s);
    let fake = Fake::with(Duration::ZERO, |t| {
        let poison = t.contains("poison");
        if !poison {
            thread::sleep(Duration::from_millis(300));
        }
        poison
    });
    let b = summarise(
        &r.store(),
        &t,
        &|| Ok(fake.backend()),
        OnFail::Stop,
        &Progress::quiet(),
    )
    .unwrap()
    .expect("the lock is free");
    assert_eq!(b.failed.len(), 1);
    assert_eq!(fake.calls(), JOBS, "only the calls running at the failure");
    assert_eq!(b.calls as usize, JOBS - 1, "their lines are kept");
    assert_eq!(lines(&t).len(), JOBS - 1);
}

#[test]
fn failed_lines_stay_unbuilt_and_a_failing_model_stops_the_summariser() {
    let r = Repo::new();
    let mut s = Script::new();
    let e0 = s.turn(0);
    s.user("poison");
    let e1 = s.reply(&"p".repeat(600));
    let e2 = s.turn(2);
    s.user("open");
    let t = r.thread(&s);
    let fake = Fake::with(Duration::from_millis(2), |t| t.contains("poison"));
    let b = summarised(&r, &t, &fake);
    assert_eq!(b.failed.len(), 1);
    assert_eq!(b.failed[0].0, key(1, e1));
    assert!(b.failed[0].1.contains("fake failure"));
    assert_eq!(
        lines(&t).into_keys().collect::<Vec<_>>(),
        [key(1, e0), key(1, e2)],
        "the node over the failed line waits"
    );

    let r = Repo::new();
    let mut s = Script::new();
    for k in 0..5 * JOBS {
        s.turn(k);
    }
    s.user("open");
    let t = r.thread(&s);
    let dead = Fake::with(Duration::from_millis(2), |_| true);
    let b = summarised(&r, &t, &dead);
    assert_eq!((b.lines, b.failed.len()), (0, dead.calls()));
    assert!(
        (STREAK..STREAK + JOBS).contains(&dead.calls()),
        "a wave of failures stops it: {} calls",
        dead.calls()
    );
}

#[test]
fn ai_toml_sets_the_model_and_switches_the_summariser_off() {
    let r = Repo::new();
    let toml = r.path().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(
        &toml,
        format!("{project}\n[thread]\nsummarise-in-background = false\n\n[summariser]\nmodel = \"haiku\"\n"),
    )
    .unwrap();
    let sub = r.path().join("src");
    fs::create_dir(&sub).unwrap();
    let store = Store::find_in(&r.homes(), &sub).unwrap().unwrap();
    let s = store.settings();
    assert_eq!(
        (
            Config::read(&s).unwrap().model().as_str(),
            Table::read(&s).unwrap().summarise_in_background()
        ),
        ("haiku", false)
    );
    let mut s = Script::new();
    s.user("hi");
    let t = r.thread(&s);
    assert!(
        !store.spawn_summariser(&t).unwrap(),
        "switched off: nothing starts"
    );
    fs::write(
        &toml,
        format!("{project}\n[thread]\nsummarise-in-background = \"maybe\"\n"),
    )
    .unwrap();
    let err = ai_tools::error::line(&Table::read(&store.settings()).unwrap_err());
    assert_eq!(
        err,
        format!(
            "{}:5: thread.summarise-in-background: invalid type: string \"maybe\", expected a boolean",
            toml.display()
        )
    );
}
