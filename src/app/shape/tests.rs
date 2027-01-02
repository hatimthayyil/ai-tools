use std::{fs, path::PathBuf, time::Duration};

use axum::{
    Router,
    body::{Body, BodyDataStream},
    http::{Request, request::Builder},
};
use regex::Regex;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{runtime::Runtime, time::timeout};
use tokio_stream::StreamExt;
use tower::ServiceExt;

use super::*;
use crate::{
    project::Project,
    thread::{
        self,
        write::{Attach, Create, Sync},
    },
};

/// The pages of a home that holds the project `kiln` with the thread `main`.
struct Pages {
    checkout: PathBuf,
    store: thread::Store,
    server: Arc<Server>,
    router: Router,
    _dir: TempDir,
}

impl Pages {
    fn new() -> Pages {
        let dir = TempDir::new().unwrap();
        let (homes, checkout) = (Homes::at(&dir.path().join("home")), dir.path().join("kiln"));
        fs::create_dir_all(&homes.home).unwrap();
        fs::create_dir(&checkout).unwrap();
        Project::init_in(&checkout, &homes).unwrap();
        let store = thread::Store::open_in(&homes, &checkout).unwrap();
        let create = Create {
            thread: "main".into(),
        };
        create.apply(&store).unwrap();
        let server = Arc::new(Server::new(homes));
        Pages {
            checkout,
            store,
            router: served(server.clone()),
            server,
            _dir: dir,
        }
    }

    fn write(&self, name: &str, lines: &[Value]) -> PathBuf {
        let path = self.checkout.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines: String = lines.iter().map(|line| format!("{line}\n")).collect();
        fs::write(&path, lines).unwrap();
        path
    }

    fn attach(&self, lines: &[Value]) {
        let attach = Attach {
            thread: "main".into(),
            harness: "claude".into(),
            session: "s".into(),
            transcript: Some(self.write("s.jsonl", lines)),
        };
        attach.apply(&self.store).unwrap();
    }

    /// The session goes on: `lines` is all of it.
    fn grow(&self, lines: &[Value]) {
        let sync = Sync {
            harness: "claude".into(),
            session: "s".into(),
            transcript: Some(self.write("s.jsonl", lines)),
        };
        sync.apply(&self.store).unwrap();
    }

    /// The page at `url`, which has to have the element that the url names.
    fn open(&self, url: &str) -> String {
        self.ask(url, Request::get(url))
    }

    /// What the script puts on the page from `url`.
    fn fetch(&self, url: &str) -> String {
        self.ask(url, Request::get(url).header("Datastar-Request", "true"))
    }

    fn ask(&self, url: &str, request: Builder) -> String {
        let (_, id) = url.split_once('#').unwrap_or((url, ""));
        let request = request.body(Body::empty()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let body = runtime.block_on(async {
            let answer = self.router.clone().oneshot(request).await.unwrap();
            assert_eq!(answer.status(), StatusCode::OK, "{url}");
            let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
            String::from_utf8(body.unwrap().into()).unwrap()
        });
        assert!(
            id.is_empty() || body.contains(&format!(" id=\"{id}\"")),
            "{url}: {body}"
        );
        body
    }
}

/// The marks in some HTML.
fn marks(html: &str) -> Vec<String> {
    let mark = Regex::new("data-mark=\"([0-9a-f]+-[0-9a-f]+)\"").unwrap();
    mark.captures_iter(html).map(|c| c[1].to_owned()).collect()
}

/// An open page: the marks that it has, and its stream.
struct Open {
    marks: Vec<String>,
    stream: BodyDataStream,
}

impl Open {
    async fn new(pages: &Pages, url: &str, page: &str) -> Open {
        let marks = marks(page);
        let has = json!({"marks": marks.join(" ")}).to_string();
        let url = format!("{url}?datastar={}", encoded(&has));
        let request = Request::get(url).header("Datastar-Request", "true");
        let request = request.body(Body::empty()).unwrap();
        let answer = pages.router.clone().oneshot(request).await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        Open {
            marks,
            stream: answer.into_body().into_data_stream(),
        }
    }

    /// Waits for the next drawing and does to the marks what it does to the page. Returns what was sent.
    async fn drawn(&mut self) -> String {
        let mut sent = String::new();
        while !sent.contains("datastar-patch-signals") {
            let next = timeout(Duration::from_secs(20), self.stream.next()).await;
            sent += str::from_utf8(&next.expect("a drawing").unwrap().unwrap()).unwrap();
        }
        for event in sent.split("\n\n") {
            let of_event = marks(event);
            let is = |mode: &str| event.contains(&format!("\ndata: mode {mode}"));
            if is("remove") {
                self.marks.retain(|mark| !of_event.contains(mark));
            } else if is("append") || is("before") {
                let end = self.marks.len() - 1;
                self.marks.splice(end..end, of_event);
            } else {
                for mark in of_event {
                    let part = |mark: &str| mark.split_once('-').unwrap().0.to_owned();
                    let old = self.marks.iter_mut().find(|old| part(old) == part(&mark));
                    *old.expect("a part that the page has") = mark;
                }
            }
        }
        sent
    }
}

/// Where the links with these `words` lead.
fn links(page: &str, words: &str) -> Vec<String> {
    let link = Regex::new(&format!("href=\"([^\"]*)\">{words}</a>")).unwrap();
    link.captures_iter(page).map(|c| c[1].to_owned()).collect()
}

fn line(id: &str, parent: &str, role: &str, content: Value) -> Value {
    json!({
        "type": role, "uuid": id, "parentUuid": (!parent.is_empty()).then_some(parent),
        "timestamp": "2026-01-01T00:00:00Z", "origin": {"kind": "human"},
        "message": {"role": role, "model": "claude", "content": content},
    })
}

fn tool_use(id: &str, input: Value) -> Value {
    json!([{"type": "tool_use", "id": id, "name": "Bash", "input": input}])
}

fn tool_result(id: &str, says: &str) -> Value {
    json!([{"type": "tool_result", "tool_use_id": id, "content": says}])
}

/// The addresses of the calls on a page.
fn calls(page: &str) -> Vec<String> {
    let call = Regex::new("class=\"ask\" href=\"([^\"]*)\"").unwrap();
    call.captures_iter(page).map(|c| c[1].to_owned()).collect()
}

const BRANCH: &str = "/shape/kiln/main/branch/main";

#[test]
fn a_sidethread_is_reached_from_its_call_and_leads_back_to_it() {
    let pages = Pages::new();
    let call =
        json!([{"type": "tool_use", "id": "call", "name": "Agent", "input": {"prompt": "Look."}}]);
    let output = json!([{"type": "tool_result", "tool_use_id": "call", "content": "Started."}]);
    let mut brief = line("b1", "", "user", json!("Look."));
    brief["isSidechain"] = json!(true);
    pages.write("s/subagents/agent-a1.jsonl", &[brief]);
    let meta = json!({"agentType": "x", "description": "Look <b>", "toolUseId": "call"});
    pages.write("s/subagents/agent-a1.meta.json", &[meta]);
    pages.attach(&[
        line("u1", "", "user", json!("one")),
        line("k1", "u1", "assistant", call),
        line("o1", "k1", "user", output),
    ]);

    let segment = pages.open(&links(&pages.open(BRANCH), "Segment 0")[0]);
    assert!(segment.contains("Look &lt;b&gt;"), "{segment}");
    let way_in = "Sidethread <b dir=\"auto\">[^<]*</b> s0\\.0\\.0";
    let [there] = &links(&segment, way_in)[..] else {
        panic!("{segment}")
    };
    let sidethread = pages.open(there);
    let back = links(&sidethread, "b0\\.0\\.1");
    assert_eq!(back.len(), 2, "above, and at the item: {sidethread}");
    back.iter().for_each(|back| drop(pages.open(back)));
}

#[test]
fn the_parts_of_a_long_segment_hold_each_item_once() {
    let pages = Pages::new();
    let mut lines = vec![line("u0", "", "user", json!("<script>alert(1)</script>"))];
    for n in 1..600 {
        let (id, parent) = (format!("u{n}"), format!("u{}", n - 1));
        lines.push(line(&id, &parent, "user", json!("again")));
    }
    pages.attach(&lines);
    let mut page = pages.open(&format!("{BRANCH}/0/1"));
    assert!(!page.contains("<script>"), "{page}");
    let block = Regex::new("<article class=\"block user\" id=\"([^\"]*)\"").unwrap();
    let mut held: Vec<String> = Vec::new();
    loop {
        let here = block.captures_iter(&page).map(|c| c[1].to_owned());
        let before = held.len();
        held.extend(here);
        assert!(held.len() - before <= 250);
        match links(&page, "Later").first() {
            Some(later) => page = pages.open(later),
            None => break,
        }
    }
    let all: Vec<String> = (0..600).map(|n| format!("b0.{n}.0")).collect();
    assert_eq!(held, all);
}

#[test]
fn a_call_is_one_line_and_opens_to_what_it_was_given_and_put_out() {
    let pages = Pages::new();
    let use_ = |id: &str| {
        let command = format!("cat {id} <b>\necho second");
        tool_use(id, json!({"timeout": 5, "command": command}))
    };
    let long: Vec<String> = (1..=100).map(|n| format!("<img onerror=x> {n}.")).collect();
    let mut lines = vec![
        line("u1", "", "user", json!("one")),
        line("k1", "u1", "assistant", use_("a")),
        line("k2", "k1", "assistant", use_("b")),
        // The outputs come in the other order.
        line("o2", "k2", "user", tool_result("b", "short")),
        line("o1", "o2", "user", tool_result("a", &long.join("\n"))),
    ];
    pages.attach(&lines);
    let page = pages.open(&format!("{BRANCH}/0/1#b0.0.4"));
    let calls = calls(&page);
    assert_eq!(calls.len(), 2, "{page}");
    assert!(page.contains("cat a &lt;b&gt; …"), "{page}");
    assert!(
        !page.contains("second") && !page.contains("onerror"),
        "{page}"
    );

    // Its thread has grown since the page was made.
    lines.push(line("u2", "o1", "user", json!("two")));
    pages.grow(&lines);
    let start = pages.fetch(&calls[0]);
    assert!(start.starts_with("<div class=\"inside\""), "{start}");
    assert!(
        start.contains("&lt;img onerror=x&gt; 40.") && !start.contains(" 41."),
        "{start}"
    );
    assert!(
        start.contains("second") && !start.contains("short"),
        "{start}"
    );
    let whole = &links(&start, "Show all 100 lines")[0];
    for whole in [pages.fetch(whole), pages.open(whole)] {
        assert!(
            whole.contains(" 100.") && !whole.contains("<img"),
            "{whole}"
        );
    }
    pages.open(&links(&pages.open(&calls[1]), "Back to b0\\.0\\.2")[0]);
}

/// The page was made while the tool ran. Its output is as long as is shown at once, and a letter more, each of
/// four bytes.
#[test]
fn an_output_that_came_since_the_page_was_made_is_shown() {
    let pages = Pages::new();
    let mut lines = vec![
        line("u1", "", "user", json!("one")),
        line("k1", "u1", "assistant", tool_use("a", json!({}))),
    ];
    pages.attach(&lines);
    let call = &calls(&pages.open(&format!("{BRANCH}/0/1")))[0];
    assert!(pages.fetch(call).contains("The store has no output of it."));
    let says = tool_result("a", &"𝄞".repeat(4001));
    lines.push(line("o1", "k1", "user", says));
    pages.grow(&lines);
    let start = pages.fetch(call);
    assert_eq!(start.matches('𝄞').count(), 4000);
    let whole = &links(&start, "Show all 4001 letters")[0];
    assert_eq!(pages.fetch(whole).matches('𝄞').count(), 4001);
}

#[test]
fn what_stands_in_the_place_of_a_call_is_not_taken_for_it() {
    let pages = Pages::new();
    pages.attach(&[
        line("u1", "", "user", json!("one")),
        line(
            "k1",
            "u1",
            "assistant",
            tool_use("a", json!({"command": "ls"})),
        ),
        line("o1", "k1", "user", tool_result("a", "files")),
    ]);
    let call = &calls(&pages.open(&format!("{BRANCH}/0/1")))[0];
    let items = pages.store.dir().join("threads/main/items.jsonl");
    let stored = fs::read_to_string(&items).unwrap();
    let other = stored.replace("\"k1", "\"x1");
    assert_ne!(stored, other);
    fs::write(&items, other).unwrap();
    let answer = pages.fetch(call);
    assert!(answer.contains("no longer has this call"), "{answer}");
}

/// Its place in the memory is for one that can be shown, and first for one that a page follows.
#[test]
fn a_thread_that_is_followed_or_cannot_be_read_leaves_others_their_place() {
    let pages = Pages::new();
    for name in ["two", "three", "four", "five", "broken"] {
        let create = Create {
            thread: name.into(),
        };
        create.apply(&pages.store).unwrap();
    }
    let homes = Homes::at(&pages.checkout.with_file_name("home"));
    let watched = Arc::<Watched>::default();
    let kept = Kept::new(homes, watched.clone());
    let id = |name: &str| ThreadId {
        project: "kiln".into(),
        name: name.into(),
    };
    let read = |name: &str| kept.read(&id(name));
    let broken = pages.store.dir().join("threads/broken/items.jsonl");
    fs::write(broken, "{}\n").unwrap();
    let first = read("main").unwrap().unwrap();
    drop((read("two").unwrap(), read("three").unwrap()));
    assert!(read("broken").is_err());
    let is_held = |name: &str, was: &kept::Shared| {
        let now = read(name).unwrap().unwrap();
        Arc::ptr_eq(&was.0, &now.0)
    };
    assert!(is_held("main", &first));

    let runtime = Runtime::new().unwrap();
    let _inside = runtime.enter();
    let five = ["main", "two", "three", "four", "five"];
    let follow = |name| watched.watch(&id(name), kept.dir(&id(name)).unwrap());
    let pages = five.map(follow);
    let threads = five.map(|name| read(name).unwrap().unwrap());
    assert!(
        five.iter()
            .zip(&threads)
            .all(|(name, was)| is_held(name, was))
    );
    drop(pages);
    kept.make_room();
    assert!(!is_held("main", &threads[0]) && is_held("five", &threads[4]));
}

#[test]
fn what_was_left_out_is_marked_at_its_place_once_it_is_stored() {
    let pages = Pages::new();
    let mut lines = vec![
        line("u1", "", "user", json!("one")),
        line("u2", "u1", "user", json!("gone")),
    ];
    pages.attach(&lines);
    let page = format!("{BRANCH}/0/1");
    assert!(pages.open(&page).contains("gone"));
    lines.push(line("u3", "u1", "user", json!("instead")));
    let sync = Sync {
        harness: "claude".into(),
        session: "s".into(),
        transcript: Some(pages.write("s.jsonl", &lines)),
    };
    sync.apply(&pages.store).unwrap();
    let after = pages.open(&page);
    let at = |words: &str| after.find(words);
    assert_eq!(at("gone"), None);
    assert!(at("one") < at("1 item left out here"), "{after}");
    assert!(at("1 item left out here") < at("instead"), "{after}");
    let list = pages.open(&links(&pages.open(BRANCH), "Each of them")[0]);
    pages.open(&links(&list, "Its place")[0]);
}

#[test]
fn an_open_page_becomes_what_a_new_one_is_by_what_is_new_alone() {
    let pages = Pages::new();
    let url = format!("{BRANCH}/0/1");
    let mut lines = vec![
        line("u1", "", "user", json!("one")),
        line(
            "k1",
            "u1",
            "assistant",
            tool_use("a", json!({"command": "ls"})),
        ),
    ];
    pages.attach(&lines);
    let page = pages.open(&url);
    let runtime = Runtime::new().unwrap();
    let mut open = runtime.block_on(Open::new(&pages, &url, &page));
    let first = runtime.block_on(open.drawn());
    assert_eq!(marks(&first), [""; 0], "it has all there is: {first}");

    // The output, another call beside the first, and a turn.
    lines.push(line("o1", "k1", "user", tool_result("a", "files")));
    lines.push(line(
        "k2",
        "o1",
        "assistant",
        tool_use("b", json!({"command": "<b>"})),
    ));
    lines.push(line("u2", "k2", "user", json!("<script>two</script>")));
    // It follows the first message, as what is said after a rewind.
    let rewound = line("u3", "u1", "user", json!("three"));
    for (more, news, old) in [
        (None, vec!["b0.0.2", "&lt;b&gt;", "b0.1.0"], "id=\"b0.0.0\""),
        (
            Some(rewound),
            vec!["three", "left out here"],
            "id=\"b0.0.0\"",
        ),
    ] {
        lines.extend(more);
        pages.grow(&lines);
        let page = pages.open(&url);
        let mut sent = String::new();
        // The files can have been looked at between two of the writes.
        while open.marks != marks(&page) {
            sent += &runtime.block_on(open.drawn());
        }
        assert!(news.iter().all(|new| sent.contains(new)), "{sent}");
        assert!(!sent.contains(old) && !sent.contains("<script>"), "{sent}");
    }

    assert_eq!(pages.server.watched.count(), 1);
    drop(open);
    let ends = async {
        while pages.server.watched.count() > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let ended = runtime.block_on(async { timeout(Duration::from_secs(20), ends).await });
    ended.expect("no page is open, so no file is looked at");
}

/// Codex's envelope is its own, and not the agent's words.
#[test]
fn a_message_of_a_codex_agent_has_its_words_as_text_and_its_envelope_as_the_harnesss() {
    let pages = Pages::new();
    let file =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex/envelopes.jsonl");
    let attach = Attach {
        thread: "main".into(),
        harness: "codex".into(),
        session: "0199c0de-0001-7000-8000-00000000c0de".into(),
        transcript: Some(file),
    };
    attach.apply(&pages.store).unwrap();

    let page = pages.open(&format!("{BRANCH}/0/1"));
    let message = Regex::new(
        "(?s)Agent: <span dir=\"auto\">/root/kiln</span></p>(?:<details[^>]*><summary>From the harness</summary>\
         <p dir=\"auto\">([^<]*)</p></details>)?</div><div class=\"text\">(.*?)</div>",
    )
    .unwrap();
    let of = |kind: &str, sender: &str| {
        format!("Message Type: {kind}\nTask name: /root\nSender: {sender}\nPayload:")
    };
    let shown: Vec<(&str, &str)> = message
        .captures_iter(&page)
        .map(|c| (c.get(1), c.get(2).unwrap().as_str()))
        .map(|(notice, text)| (notice.map_or("", |notice| notice.as_str()), text))
        .collect();
    let of_kiln = |kind: &str| of(kind, "/root/kiln");
    let sealed = "<p dir=\"ltr\">[encrypted]</p>";
    // It names another sender than its author.
    let envelope = of("FINAL_ANSWER", "/root/glaze");
    let whole = format!("<p dir=\"ltr\">{envelope}\nThe kiln is hot.</p>");
    let answer = "<p dir=\"ltr\">The kiln is cold.</p><p dir=\"ltr\">Payload:\nNone.</p>";
    let expected = [
        (&*of_kiln("FINAL_ANSWER"), answer),
        (&*of_kiln("MESSAGE"), sealed),
        (&*of_kiln("NEW_TASK"), sealed),
        ("", &*whole),
    ];
    assert_eq!(shown, expected);
}
