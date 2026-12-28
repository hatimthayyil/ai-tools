use std::{fs, path::PathBuf};

use axum::{Router, body::Body, http::Request};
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

    /// The page at `url`, which has to have the element that the url names.
    fn open(&self, url: &str) -> String {
        let (path, id) = url.split_once('#').unwrap_or((url, ""));
        let request = Request::get(path).body(Body::empty()).unwrap();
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
    let [there] = &links(&segment, "claude a1 0\\.0")[..] else {
        panic!("{segment}")
    };
    let sidethread = pages.open(there);
    let back = links(&sidethread, "main 0\\.1");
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
    assert!(!page.contains("<script"), "{page}");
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
    let all: Vec<String> = (0..600).map(|n| format!("{n}.0")).collect();
    assert_eq!(held, all);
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
    assert!(Arc::ptr_eq(&first, &read("main").unwrap().unwrap()));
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
