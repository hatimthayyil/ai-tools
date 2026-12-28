use std::{fs, path::PathBuf};

use axum::{
    Router,
    body::Body,
    http::{Request, request::Builder},
};
use regex::Regex;
use serde_json::{Value, json};
use tempfile::TempDir;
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
        Pages {
            checkout,
            store,
            router: routes(homes),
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

/// Its place in the memory is for one that can be shown.
#[test]
fn a_thread_that_cannot_be_read_takes_no_place_of_one_that_can() {
    let pages = Pages::new();
    for name in ["two", "three", "broken"] {
        let create = Create {
            thread: name.into(),
        };
        create.apply(&pages.store).unwrap();
    }
    let homes = Homes::at(&pages.checkout.with_file_name("home"));
    let kept = Kept::new(homes);
    let read = |name: &str| {
        let project = "kiln".into();
        let name = name.into();
        kept.read(&ThreadId { project, name })
    };
    let broken = pages.store.dir().join("threads/broken/items.jsonl");
    fs::write(broken, "{}\n").unwrap();
    let first = read("main").unwrap().unwrap();
    drop((read("two").unwrap(), read("three").unwrap()));
    assert!(read("broken").is_err());
    assert!(Arc::ptr_eq(&first.0, &read("main").unwrap().unwrap().0));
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
