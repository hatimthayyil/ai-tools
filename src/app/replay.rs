//! Repeats the sequences of `spec/app_replay.qnt` on a store in a temporary folder and on the
//! server's own router, and compares each index and each reply with the one the specification gives.
//!
//! A start is made of the calls that [`run`](super::run) makes, [`Index::read`], [`Guard::new`] and
//! [`router`], without a port. A request in the specification stands for several real ones, such as
//! each way to name another host, and each of them must get the reply.
//!
//! The order of the rows is left out: the core gives it, and `spec/app_core.qnt` is its
//! specification. So are the projects' lasting ids, which the index does not hold.
//!
//! Needs `quint` on the PATH.
//!
//! It does not run: the specification is of the list that `ai app` read from the folders under
//! `~/ai/projects`, and the list now comes from `ai`'s server. The store that [`Replay::lay_out`] makes is to
//! be made in the server once the specification is of that.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use anyhow::{Context, bail, ensure};
use app_core::ThreadKey;
use axum::{
    Router,
    body::Body,
    http::{
        Method, Request, StatusCode,
        header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN, SET_COOKIE},
    },
};
use quint_connect::{Config, Driver, Result, Step, quint_test, switch};
use regex::Regex;
use serde::Deserialize;
use serde_json::json;
use tempfile::TempDir;
use tokio_stream::StreamExt;
use tower::ServiceExt;

use super::{
    address,
    guard::{ENTER, Guard},
    page, router,
    tab::Tabs,
};
use crate::{
    error,
    project::{PROJECTS, Project as Checkout},
    settings_file::Homes,
    thread::{self, THREADS, write},
};

/// What `ai app` had read at its start.
#[derive(Debug)]
struct Index {
    projects: Vec<app_core::Project>,
}

impl Index {
    fn read(_: &Homes) -> Result<Index> {
        bail!("ai app no longer reads the folders under ~/ai/projects.")
    }
}

/// The port in the server's address. Nothing listens on it.
const PORT: u16 = 7424;

// The specification's types, as it writes them.

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Number {
    None,
    Some(usize),
}

#[derive(Clone, Debug, Deserialize)]
struct Known {
    turns: usize,
    newest: Number,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Kept {
    Whole(Known),
    NoSources(Known),
    Damaged,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    id: String,
    is_refused: bool,
    threads: BTreeMap<String, Kept>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Store {
    NoFolder,
    Folders(BTreeMap<String, Folder>),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    name: String,
    turns: Number,
    last_active: Number,
    has_error: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    folder: String,
    has_error: bool,
    threads: Vec<Thread>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Why {
    NoProjects,
    NoneReadable,
}

#[derive(Debug, Deserialize)]
struct Served {
    start: i64,
    index: Vec<Project>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Server {
    Off,
    Ended(Why),
    Serving(Served),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Value {
    SecretOf(i64),
    CookieOf(i64),
    Guess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Route {
    Page,
    Stream,
    Send,
    Asset,
    NoSuchPath,
    Enter(Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Host {
    ThisHost,
    OtherHost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
#[expect(clippy::enum_variant_names)] // These are the specification's names.
enum Origin {
    NoOrigin,
    ThisOrigin,
    OtherOrigin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum MadeBy {
    NotSaid,
    TheUser,
    OwnPage,
    OtherPage,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    route: Route,
    cookies: BTreeSet<Value>,
    host: Host,
    origin: Origin,
    made_by: MadeBy,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Reply {
    NotAsked,
    Refused,
    Cookie(i64),
    Blank,
    Index(Vec<Project>),
    File,
    NothingThere,
}

/// What a start gave out: the secret in its address, and the name and value of the cookie for it.
#[derive(Clone)]
struct Keys {
    secret: String,
    name: String,
    value: String,
}

/// The server of a start: its number and its router.
struct Running {
    start: i64,
    router: Router,
}

/// A run of a sequence.
struct Replay {
    /// The name of the sequence.
    name: String,
    dir: TempDir,
    running: Option<Running>,
    /// By the number of the start. Those of start 0 are of a server that no sequence starts.
    keys: BTreeMap<i64, Keys>,
    runtime: tokio::runtime::Runtime,
}

impl Replay {
    fn new(name: String) -> Result<Replay> {
        let mut replay = Replay {
            name,
            dir: TempDir::new()?,
            running: None,
            keys: BTreeMap::new(),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
        };
        let nothing = Index {
            projects: Vec::new(),
        };
        replay.serve(0, nothing)?;
        replay.running = None;
        Ok(replay)
    }

    fn homes(&self) -> Homes {
        Homes::at(&self.dir.path().join("home"))
    }

    /// Makes the user's home anew, with the projects and threads of `store`, as `ai` makes them, and
    /// then harms those that are harmed there.
    fn lay_out(&mut self, store: &Store) -> Result<()> {
        for e in fs::read_dir(self.dir.path())? {
            fs::remove_dir_all(e?.path())?;
        }
        let homes = self.homes();
        fs::create_dir(&homes.home)?;
        let Store::Folders(folders) = store else {
            return Ok(());
        };
        let projects = homes.repo.join(PROJECTS);
        // The id that `ai` gave the first folder with each of the specification's ids.
        let mut given: BTreeMap<&str, String> = BTreeMap::new();
        for (name, folder) in folders {
            if folder.id.is_empty() && folder.threads.is_empty() {
                continue;
            }
            let root = projects.join(name);
            let checkout = self.dir.path().join(name);
            fs::create_dir(&checkout)?;
            let project = Checkout::init_in(&checkout, &homes)?;
            let threads = thread::Store::open_in(&homes, &checkout)?;
            for (thread, kept) in &folder.threads {
                self.add(&threads, thread, kept)?;
                let file = match kept {
                    Kept::Whole(_) => continue,
                    Kept::NoSources(_) => "sources.jsonl",
                    Kept::Damaged => "items.jsonl",
                };
                fs::write(root.join(THREADS).join(thread).join(file), "{}\n")?;
            }
            if folder.is_refused {
                fs::write(root.join("format"), "8\n")?;
            }
            let id = root.join("id");
            if folder.id.is_empty() {
                fs::remove_file(id)?;
            } else if let Some(first) = given.get(folder.id.as_str()) {
                fs::write(id, first)?;
            } else {
                given.insert(&folder.id, project.id);
            }
        }
        // Last, since `ai` makes ~/ai only where there is nothing: the folders that are no project's.
        for name in folders.keys() {
            fs::create_dir_all(projects.join(name))?;
        }
        fs::create_dir_all(&projects)?;
        Ok(())
    }

    /// Adds `thread` to `threads`, with a session of as many messages as `kept` has turns.
    fn add(&self, threads: &thread::Store, thread: &str, kept: &Kept) -> Result<()> {
        write::Create {
            thread: thread.into(),
        }
        .apply(threads)?;
        let (Kept::Whole(known) | Kept::NoSources(known)) = kept else {
            return Ok(());
        };
        let Number::Some(newest) = known.newest else {
            ensure!(known.turns == 0, "{thread} has turns and no time.");
            return Ok(());
        };
        let message = |n: usize| {
            json!({
                "type": "user",
                "uuid": n.to_string(),
                "parentUuid": n.checked_sub(1).map(|p| p.to_string()),
                "timestamp": time(if n + 1 == known.turns { newest } else { 0 }),
                "origin": {"kind": "human"},
                "message": {"role": "user", "content": "Is the kiln cold?"},
            })
        };
        let lines: Vec<String> = (0..known.turns)
            .map(|n| format!("{}\n", message(n)))
            .collect();
        let transcript = threads.dir().join("transcript.jsonl");
        fs::write(&transcript, lines.concat())?;
        write::Attach {
            thread: thread.into(),
            harness: "claude".into(),
            session: format!("of-{thread}"),
            transcript: Some(transcript.clone()),
        }
        .apply(threads)?;
        fs::remove_file(transcript)?;
        Ok(())
    }

    /// Starts as [`run`](super::run) does. An error if the index is not that of `spec`, or if the
    /// start ends otherwise.
    fn start(&mut self, spec: &Server) -> Result<()> {
        match (Index::read(&self.homes()), spec) {
            (Ok(index), Server::Serving(spec)) => {
                let read = told(&index);
                ensure!(
                    read == by_name(&spec.index),
                    "In the sequence '{}', the specification has: {:#?}\nThe index has: {read:#?}",
                    self.name,
                    spec.index
                );
                self.serve(spec.start, index)
            }
            (Err(e), Server::Ended(why)) => {
                let says = error::line(&e);
                let begins = match why {
                    Why::NoProjects => "There is no ",
                    Why::NoneReadable => "None of the projects in ",
                };
                ensure!(says.starts_with(begins), "Not for {why:?}: {says}");
                Ok(())
            }
            (read, spec) => bail!(
                "In the sequence '{}', the specification has: {spec:#?}\nThe index is: {read:#?}",
                self.name
            ),
        }
    }

    /// Serves `index` as start `start`, and keeps what it gives out.
    fn serve(&mut self, start: i64, index: Index) -> Result<()> {
        let guard = Guard::new(PORT)?;
        let address = guard.address();
        let (_, secret) = address.split_once(ENTER).context("no secret")?;
        let router = router(Tabs::new(self.homes(), Ok(index.projects)).into(), guard);
        // A request from no sequence, which changes nothing in the server.
        let enter = Request::builder()
            .uri(format!("{ENTER}{secret}"))
            .header(HOST, format!("127.0.0.1:{PORT}"))
            .body(String::new())?;
        let (_, cookie, _) = self.answer(&router, enter)?;
        let cookie = cookie.context("no cookie")?;
        let (pair, _) = cookie.split_once(';').context("no attributes")?;
        let (name, value) = pair.split_once('=').context("no value")?;
        let keys = Keys {
            secret: secret.into(),
            name: name.into(),
            value: value.into(),
        };
        self.keys.insert(start, keys);
        self.running = Some(Running { start, router });
        Ok(())
    }

    /// The router's answer to `request`: its status, the cookie it sets, and its body. A stream's body
    /// is taken to the end of its first drawing.
    fn answer(
        &self,
        router: &Router,
        request: Request<String>,
    ) -> Result<(StatusCode, Option<String>, String)> {
        self.runtime.block_on(async {
            let answer = router.clone().oneshot(request.map(Body::from)).await?;
            let cookie = answer.headers().get(SET_COOKIE);
            let cookie = cookie.map(|c| c.to_str().map(str::to_owned)).transpose()?;
            let status = answer.status();
            let (mut body, mut parts) = (Vec::new(), answer.into_body().into_data_stream());
            while let Some(part) = parts.next().await {
                body.extend_from_slice(&part?);
                if body.starts_with(b"event: ") && body.ends_with(b"}\n\n") {
                    break;
                }
            }
            Ok((status, cookie, String::from_utf8(body)?))
        })
    }

    /// An error unless each real request that `request` stands for gets `spec`.
    fn compare(&self, request: &Asked, spec: &Reply) -> Result<()> {
        let Running { start, router } = self.running.as_ref().context("no server")?;
        for said in self.said(*start, request, spec) {
            let (shown, path) = (format!("{said:?}"), said.uri().path().to_owned());
            let (status, cookie, body) = self.answer(router, said)?;
            let sets = |n: &i64| {
                let Keys { name, value, .. } = &self.keys[n];
                let set = format!("{name}={value};");
                cookie.as_ref().is_some_and(|c| c.starts_with(&set))
            };
            let same = match spec {
                Reply::NotAsked => false,
                Reply::Refused => status == StatusCode::FORBIDDEN && cookie.is_none(),
                Reply::Cookie(n) => status == StatusCode::SEE_OTHER && sets(n),
                Reply::Blank => {
                    let blank = page::whole(None);
                    status == StatusCode::OK && body == blank.into_string()
                }
                Reply::Index(index) => status == StatusCode::OK && shows(&body, index),
                Reply::File => status == StatusCode::OK && body == file(&path),
                Reply::NothingThere => status == StatusCode::NOT_FOUND,
            };
            ensure!(
                same,
                "In the sequence '{}', the server was asked: {shown}\n\
                 The specification says: {spec:#?}\nThe server says: {status}, {cookie:?}\n{body}",
                self.name
            );
        }
        Ok(())
    }

    /// The real requests that `request` stands for while start `start` serves. Each header takes in
    /// turn every value that the specification makes one, beside the others' next.
    fn said(&self, start: i64, request: &Asked, spec: &Reply) -> Vec<Request<String>> {
        let own = format!("127.0.0.1:{PORT}");
        let host = |s: &str| (String::new(), vec![s.to_owned()]);
        // What comes before the path, and the `Host` headers.
        let hosts = match request.host {
            Host::ThisHost => vec![host(&own)],
            Host::OtherHost => vec![
                host(&format!("site.example:{PORT}")),
                host(&format!("localhost:{PORT}")),
                host(&format!("[::1]:{PORT}")),
                host(&format!("127.0.0.1.site.example:{PORT}")),
                host("127.0.0.1"),
                host("127.0.0.1:80"),
                host(""),
                (String::new(), vec![]),
                (String::new(), vec![own.clone(), "site.example".into()]),
                (format!("http://site.example:{PORT}"), vec![own.clone()]),
            ],
        };
        let origins = match request.origin {
            Origin::NoOrigin => vec![None],
            Origin::ThisOrigin => vec![Some(format!("http://{own}"))],
            Origin::OtherOrigin => vec![
                Some("https://site.example".into()),
                // The same site to a browser, and another origin.
                Some(format!("http://127.0.0.1:{}", PORT + 1)),
                Some("http://127.0.0.1".into()),
                Some(format!("https://{own}")),
                Some(format!("http://localhost:{PORT}")),
                Some("null".into()),
            ],
        };
        let sites = match request.made_by {
            MadeBy::NotSaid => vec![None],
            MadeBy::TheUser => vec![Some("none")],
            MadeBy::OwnPage => vec![Some("same-origin")],
            MadeBy::OtherPage => vec![Some("same-site"), Some("cross-site"), Some("anything")],
        };
        let at = |project: &str, name: &str| address::to(&ThreadKey(format!("{project}-{name}")));
        let paths = match request.route {
            Route::Page => vec!["/".into(), at("kiln", "main"), at("<b>", "no such")],
            // As Datastar asks for it: `{"tab": "", "address": "/", "shown": 0}`.
            Route::Stream => vec![format!(
                "/events?datastar={}",
                "%7B%22tab%22%3A%22%22%2C%22address%22%3A%22%2F%22%2C%22shown%22%3A0%7D"
            )],
            Route::Send => vec!["/events".into(), "/leave".into()],
            Route::Asset => ASSETS.map(|(path, _)| path.into()).into(),
            Route::NoSuchPath => vec![
                "/nothing".into(),
                "/enter".into(),
                ENTER.into(),
                "/threads/kiln".into(),
            ],
            Route::Enter(v) => {
                let secret = &self.keys[&start].secret;
                let values = self.values(v, secret).into_iter();
                values.map(|v| format!("{ENTER}{v}")).collect()
            }
        };
        let cookies = self.cookies(start, &request.cookies);
        // What is refused is asked with other methods too, but for the exchange: it answers GET alone,
        // and may tell another so (405) in place of a refusal.
        let methods = match (spec, request.route) {
            (Reply::Refused, r) if !matches!(r, Route::Enter(_)) => vec![
                Method::GET,
                Method::POST,
                Method::HEAD,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
            ],
            (_, Route::Send) => vec![Method::POST],
            _ => vec![Method::GET],
        };
        let most = [
            hosts.len(),
            origins.len(),
            sites.len(),
            paths.len(),
            cookies.len(),
        ];
        let most = most.into_iter().max().unwrap_or(0);
        let one = |i: usize, method: &Method| {
            let (before, names) = &hosts[i % hosts.len()];
            let mut said = Request::builder()
                .method(method)
                .uri(format!("{before}{}", paths[i % paths.len()]));
            for name in names {
                said = said.header(HOST, name);
            }
            if let Some(origin) = &origins[i % origins.len()] {
                said = said.header(ORIGIN, origin);
            }
            if let Some(site) = sites[i % sites.len()] {
                said = said.header("sec-fetch-site", site);
            }
            if let Some(cookie) = &cookies[i % cookies.len()] {
                said = said.header(COOKIE, cookie);
            }
            // An event of a page, or its goodbye, for a tab that there is not.
            let event = json!({"tab": "b", "number": 1, "open": at("kiln", "main")});
            said.header(CONTENT_TYPE, "application/json")
                .body(event.to_string())
                .expect("a request")
        };
        (0..most)
            .flat_map(|i| methods.iter().map(move |m| (i, m)))
            .map(|(i, m)| one(i, m))
            .collect()
    }

    /// The texts that `value` stands for where `right` would let in: a guess is near it.
    fn values(&self, value: Value, right: &str) -> Vec<String> {
        match value {
            Value::SecretOf(n) => vec![self.keys[&n].secret.clone()],
            Value::CookieOf(n) => vec![self.keys[&n].value.clone()],
            Value::Guess => {
                let (rest, last) = right.split_at(right.len() - 1);
                let other = if last == "0" { "1" } else { "0" };
                vec![
                    format!("{rest}{other}"),
                    rest.into(),
                    format!("{right}0"),
                    "0".repeat(right.len()),
                ]
            }
        }
    }

    /// The `Cookie` headers that bring `values` under the server's name: alone, and beside others
    /// that are none of the server's, though they hold what would let in.
    fn cookies(&self, start: i64, values: &BTreeSet<Value>) -> Vec<Option<String>> {
        let Keys { name, value, .. } = &self.keys[&start];
        let own: Vec<Vec<String>> = values.iter().map(|v| self.values(*v, value)).collect();
        let most = own.iter().map(Vec::len).max().unwrap_or(1);
        let beside = [
            vec![],
            vec![format!("other={value}")],
            vec![format!("other-{name}={value}"), value.clone()],
        ];
        (0..most * beside.len())
            .map(|i| {
                let own = own.iter().map(|v| format!("{name}={}", v[i % v.len()]));
                let all: Vec<String> = own.chain(beside[i / most].iter().cloned()).collect();
                (!all.is_empty()).then(|| all.join("; "))
            })
            .collect()
    }
}

/// The files that the page asks for.
const ASSETS: [(&str, &str); 3] = [
    ("/style.css", include_str!("style.css")),
    ("/page.js", include_str!("page.js")),
    ("/datastar.js", include_str!("datastar.js")),
];

fn file(path: &str) -> &'static str {
    let mut all = ASSETS.into_iter().filter(|(p, _)| *p == path);
    all.next().map(|(_, text)| text).expect("an asset")
}

/// The time that the specification writes `n`: `n` minutes into a day.
fn time(n: usize) -> String {
    format!("2026-01-01T00:{n:02}:00Z")
}

/// The `n` of [`time`], from a text that begins as it does.
fn minute(time: &str) -> usize {
    time[14..16].parse().unwrap()
}

/// The index in the specification's terms, by name.
fn told(index: &Index) -> Vec<Project> {
    let number = |n: Option<usize>| n.map_or(Number::None, Number::Some);
    let thread = |t: &app_core::Thread| Thread {
        name: t.name.clone(),
        turns: Number::None,
        last_active: number(t.last_active.map(|at| minute(&at.to_string()))),
        has_error: false,
    };
    let project = |p: &app_core::Project| Project {
        folder: p.name().to_owned(),
        has_error: false,
        threads: p.threads.iter().map(thread).collect(),
    };
    by_name(&index.projects.iter().map(project).collect::<Vec<_>>())
}

fn by_name(index: &[Project]) -> Vec<Project> {
    let mut index = index.to_vec();
    for p in &mut index {
        p.threads.sort_by(|a, b| a.name.cmp(&b.name));
    }
    index.sort_by(|a, b| a.folder.cmp(&b.folder));
    index
}

/// Whether `body`, the first drawing of a stream, has the sidebar of `index`: its projects, and under
/// each its threads, with their turns and their times, and an error with each that has one.
fn shows(body: &str, index: &[Project]) -> bool {
    let row = Regex::new(
        "<li><div class=\"row\"><a class=\"name\" href=\"/threads/[^\"/]+/([^\"/]+)\" dir=\"auto\">([^<]*)</a>\
         (?:<span class=\"turns\">([0-9]+) turns?</span>)?\
         (?:<time datetime=\"(2026-01-01T00:[0-9]{2}):00Z\">[^<]+</time>)?</div>\
         (<p class=\"error\"[^>]*>[^<]+</p>)?</li>",
    )
    .unwrap();
    let thread = |c: regex::Captures| {
        assert_eq!(c[1], c[2], "a link leads to its own thread");
        Thread {
            name: c[2].into(),
            last_active: match c.get(4) {
                None => Number::None,
                Some(at) => Number::Some(minute(at.as_str())),
            },
            turns: c
                .get(3)
                .map_or(Number::None, |n| Number::Some(n.as_str().parse().unwrap())),
            has_error: c.get(5).is_some(),
        }
    };
    let mut shown = Vec::new();
    for section in body.split("<section class=\"project\">").skip(1) {
        let section = section.split_once("</section>").map_or(section, |(s, _)| s);
        let heading = section.strip_prefix("<div class=\"row\"><h2 class=\"name\" dir=\"auto\">");
        let Some((folder, rest)) = heading.and_then(|h| h.split_once("</h2></div>")) else {
            return false;
        };
        shown.push(Project {
            folder: folder.into(),
            has_error: rest.starts_with("<p class=\"error\""),
            threads: row.captures_iter(rest).map(thread).collect(),
        });
    }
    by_name(&shown) == by_name(index)
}

impl Driver for Replay {
    /// An index or a reply is compared in the step that gives it, so that the error can say what was
    /// asked.
    type State = ();

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &["lastAction"],
        }
    }

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            Begun(name: String, store: Store) => {
                *self = Replay::new(name)?;
                self.lay_out(&store)?;
            },
            Started(server: Server) => self.start(&server)?,
            Asked(request: Asked, reply: Reply) => self.compare(&request, &reply)?,
            AskedAll(replies: BTreeMap<Asked, Reply>) => {
                for (request, reply) in &replies {
                    self.compare(request, reply)?;
                }
            },
            Changed(store: Store) => self.lay_out(&store)?,
            Stopped => self.running = None,
        })
    }
}

#[ignore = "the specification's store is the folders under ~/ai/projects, and the list comes from ai's server"]
#[quint_test(spec = "spec/app_replay.qnt", test = ".*Test", max_samples = 1)]
fn the_server_lists_and_answers_as_specified() -> impl Driver {
    Replay::new(String::new()).unwrap()
}
