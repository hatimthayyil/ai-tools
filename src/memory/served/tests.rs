//! That the commands print the same from the server as from the files. This goes with the files.

use std::{
    fmt::Write as _,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::Duration,
};

use ai_server::{
    api::{self, NewNote, NoteId, Writer},
    client::Client,
    server::Server,
    summaries::{Retry, Setup},
};
use anyhow::{Result, anyhow};
use clap::{Parser, Subcommand};
use tempfile::TempDir;

use super::Memory;
use crate::{
    error, file,
    index::Asked,
    memory::{
        Append, Build, Cli, Config, Init, Kind, Message, Place, Runtime, Site, Store, View,
        WithBackend, grep::Grep, meta::Meta, stats::Stats,
    },
    repo, server,
    settings_file::Homes,
    summariser::{Backend, Block, Conversation, Who},
    tell,
};

#[derive(Parser)]
enum Asks {
    View {
        #[arg(long)]
        tree: Option<u64>,
        #[command(flatten)]
        meta: Meta,
    },
    Zoom {
        id: String,
        #[arg(long)]
        tree: Option<u64>,
        #[command(flatten)]
        meta: Meta,
    },
    Show {
        id: String,
    },
    Grep(Grep),
    Index(Asked),
    Stats(Stats),
    Build,
    Tree {
        #[command(subcommand)]
        change: Option<Change>,
    },
}

#[derive(Subcommand)]
enum Change {
    Reroll { id: String },
    Use { n: u64 },
    Drop { n: u64 },
    Diff { a: u64, b: u64 },
}

impl Asks {
    fn ask(self, memory: &Memory, lines: u64, dir: &Path, views: &Path) -> Out {
        let mut out = Vec::new();
        let result = match self {
            Asks::View { tree, meta } => memory.view(&mut out, lines, tree, &meta, false, views),
            Asks::Zoom { id, tree, meta } => memory.zoom(&mut out, &id, tree, &meta, false, views),
            Asks::Show { id } => memory.show(&mut out, &id),
            Asks::Grep(grep) => memory.grep(&mut out, &grep, false, views),
            Asks::Index(asked) => memory.index(&mut out, &asked, false, views),
            Asks::Stats(stats) => memory.stats(dir, &mut out, &stats),
            Asks::Build => {
                let build = Build {
                    model: "fake".to_owned(),
                    jobs: 1,
                    dir,
                    is_dry_run: false,
                    bars: false,
                };
                memory.build(&mut out, &build)
            }
            Asks::Tree { change } => match change {
                None => memory.tree_list(&mut out),
                Some(Change::Reroll { id }) => memory.tree_reroll(&mut out, &id),
                Some(Change::Use { n }) => memory.tree_use(&mut out, n),
                Some(Change::Drop { n }) => memory.tree_drop(&mut out, n),
                Some(Change::Diff { a, b }) => memory.tree_diff(&mut out, a, b),
            },
        };
        told(result, out)
    }
}

/// What a command printed, and how it ended.
type Out = (String, String);

/// How one ended that did what it was to.
const OK: &str = "ExitCode(unix_exit_status(0))";

fn told(result: Result<ExitCode>, out: Vec<u8>) -> Out {
    let end = match result {
        Ok(code) => format!("{code:?}"),
        Err(e) => error::line(&e),
    };
    (String::from_utf8(out).unwrap(), end)
}

/// Notes of several agents, places and days, of lengths such that some pairs and fours of them fit on a
/// line, and some notes do not.
fn notes() -> Vec<Message> {
    (0..150)
        .map(|k| {
            let words = [3, 40, 9, 5, 130, 2, 14, 60, 4][k * k % 9];
            let mut text = format!("Note {k} on quilts");
            for w in 0..words {
                write!(
                    text,
                    " {}",
                    ["patch", "stitched", "é", "seam"][(w * 7 + k) % 4]
                )
                .unwrap();
            }
            let part = |of: [&str; 3]| of[k % 7 % 3].to_owned();
            Message {
                ts: format!("202601{:02}T{:02}0000Z", 1 + k / 6, k % 6 * 3),
                place: Place {
                    repo: part(["acme/widget", "a folder", ""]),
                    branch: part(["main", "", "x"]),
                    ..Place::default()
                },
                who: Who {
                    agent: part(["claude-code", "codex", ""]),
                    model: part(["opus", "", ""]),
                    session: format!("s{}", k / 10),
                },
                ..Message::new(Kind::Note, &text)
            }
        })
        .collect()
}

fn new_note(m: &Message) -> NewNote {
    let (place, who) = (m.place.clone(), m.who.clone());
    let ts = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", &m.ts).unwrap();
    NewNote {
        id: NoteId::new(),
        text: m.text.clone(),
        writer: Writer {
            agent: who.agent,
            model: who.model,
            session: who.session,
        },
        place: api::Place {
            repo: place.repo,
            project: place.project,
            head: place.head,
            branch: place.branch,
        },
        time: Some(ts.to_zoned(jiff::tz::TimeZone::UTC).unwrap().timestamp()),
        origin: None,
    }
}

/// A model whose summary is a mark of all that it was told, so that two are alike only if they were made
/// from the same. `renewed` changes what it answers from then on.
#[derive(Default)]
struct Fake {
    renewed: AtomicBool,
}

struct Call(bool);

impl Backend for Fake {
    fn jobs(&self) -> usize {
        1
    }

    fn agent(&self) -> &str {
        "fake-harness"
    }

    fn model(&self) -> &str {
        "fake"
    }

    fn open(&self, _: &str) -> Result<Box<dyn Conversation>> {
        Ok(Box::new(Call(self.renewed.load(Ordering::SeqCst))))
    }
}

impl Conversation for Call {
    fn say(&mut self, message: &[Block]) -> Result<String> {
        let mut told = DefaultHasher::new();
        for block in message {
            block.text.hash(&mut told);
        }
        let kind = if self.0 { "Renewed" } else { "Made" };
        let mark = format!("{kind} {:x} of quilts ", told.finish());
        Ok(format!("<summary>{mark:s<300}</summary>"))
    }

    fn session(&self) -> String {
        "fake-session".to_owned()
    }
}

/// A memory in files, and one on a server.
struct Both {
    site: Site,
    store: Store,
    client: Client,
    fake: Arc<Fake>,
    views: PathBuf,
    _server: Server,
    _committer: file::Lock,
    _tmp: TempDir,
}

impl Both {
    fn new() -> Both {
        let tmp = TempDir::new().unwrap();
        let homes = Homes::at(tmp.path());
        let site = Site(homes.clone());
        repo::ensure(&homes.repo).unwrap();
        // Held, so that no program is started to commit the notes.
        let committer = repo::git_dir(&homes.repo).join("ai-committer.lock");
        let committer = file::lock(&committer).unwrap();
        let (store, _) = Init.apply(&site).unwrap();
        let fake = Arc::new(Fake::default());
        let (its, dir) = (fake.clone(), store.dir().to_owned());
        let summaries = Setup {
            is_automatic: Box::new(|| Ok(false)),
            make: Box::new(move || Ok(Arc::new(WithBackend::new(its.clone(), 4, &dir)))),
            retry: Retry::default(),
        };
        Both {
            site,
            store,
            client: Client::new(&homes.machine).unwrap(),
            fake,
            views: tmp.path().join("views"),
            _server: server::start_with(&homes, summaries).unwrap(),
            _committer: committer,
            _tmp: tmp,
        }
    }

    /// What `args` print of the files and of the server.
    fn run(&self, args: &[&str], lines: u64) -> [Out; 2] {
        let (views, fake) = (self.views.clone(), self.fake.clone());
        let rt = Runtime {
            backend: Box::new(move |_| Ok(fake.clone())),
            config: Box::new(move || {
                Ok(Config {
                    view: View { lines: Some(lines) },
                    ..Config::default()
                })
            }),
            views: Box::new(move || Ok(views.clone())),
            who: Box::new(Default::default),
            ..Runtime::default()
        };
        let args = || ["memory"].into_iter().chain(args.iter().copied());
        let mut out = Vec::new();
        let cli = Cli::try_parse_from(args()).unwrap();
        let result = cli.run_with(&self.site, &mut out, &rt);
        let asks = Asks::try_parse_from(args()).unwrap();
        let memory = Memory::of(&self.client);
        let served = asks.ask(&memory, lines, self.store.dir(), &self.views);
        [told(result, out), served]
    }

    fn same(&self, args: &[&str], lines: u64) {
        let device = self.client.status(super::LIMIT).unwrap().store.device;
        // Summaries of the two are written at different times, and a line without one has the time of its
        // last note on the server, and in the files that of its making.
        let comparable = |(text, end): Out| {
            let is_line = args[0] == "show" && text.contains('+');
            let lines = text.split_inclusive('\n');
            let kept = lines.filter(|l| !(is_line && l.starts_with("ts ")));
            // Each view that is saved has a number of its own.
            let kept = kept.map(|l| match l.split_once("ai page ") {
                Some((before, _)) => format!("{before}\n"),
                None => l.replace(&super::short(&device), self.store.origin()),
            });
            (kept.collect::<String>(), end)
        };
        let [files, served] = self.run(args, lines);
        assert_eq!(
            comparable(served),
            comparable(files),
            "{args:?}, {lines} lines"
        );
    }

    fn reads_the_same(&self) {
        for lines in [1, 7, 20, 96, 200] {
            self.same(&["view"], lines);
            let fields = "origin,repo,agent,session,kind";
            self.same(&["view", "--time", "--fields", fields], lines);
        }
        for id in [
            "0", "149", "150", "5+1", "0+2", "6+2", "4+4", "8+8", "0+16", "0+64", "0+128",
            "128+16", "144+8", "1+2", "0+3", "x", "",
        ] {
            self.same(&["zoom", id], 96);
            self.same(&["zoom", id, "--time", "--fields", "branch,model"], 96);
            self.same(&["show", id], 96);
        }
        for grep in [
            &["note 1", "-i"][..],
            &["stitched", "-m", "3", "-C", "2", "--time"],
            &["patch", "-c", "--agent", "CODEX"],
            &["patch", "--repo", "a_folder", "--fields", "project,head"],
            &["quilts", "--since", "2026-01-20", "--kind", "note"],
            &["seam", "-t", "--fields", "repo", "--session", "s3"],
            &["quilts", "-t", "--agent", "fake-harness"],
            &["Note .* Note", "-t"],
            &["Note .* Note", "-t", "--agent", "codex"],
            &["nothing of the kind"],
        ] {
            self.same(&[&["grep"], grep].concat(), 96);
        }
        for asked in ["quilt", "patch", "stitch", "32+16", "7", "nothing", "quilf"] {
            self.same(&["index", asked], 96);
        }
        for by in ["day", "agent", "repo", "session"] {
            self.same(&["stats", "--since", "2026-01-02", "--by", by], 96);
        }
    }
}

#[test]
fn the_commands_print_the_same_from_the_server_as_from_the_files() {
    let both = Both::new();
    both.same(&["view"], 96);
    let notes = notes();
    let new = notes.iter().map(new_note).collect();
    both.client.add_notes(new, super::LIMIT).unwrap();
    let add = Append {
        msg: "notes".to_owned(),
        items: notes,
    };
    add.apply(&both.store).unwrap();
    let usage = |cmd: &str| {
        format!(
            r#"{{"ts":"20260103T000000Z","cmd":"{cmd}","args":[],"ok":true,"lines":1,"bytes":9,"agent":"codex","model":"m","session":"s1","repo":"acme/widget","branch":"main"}}"#
        ) + "\n"
    };
    let log = both.store.dir().join("usage.jsonl");
    fs::write(log, usage("view") + &usage("zoom")).unwrap();
    both.reads_the_same();

    let [files, served] = both.run(&["build"], 96);
    assert_eq!((&*files.1, &*served.1), (OK, OK), "{}", served.0);
    assert!(
        served.0.contains(" by the model, 0 joined."),
        "{}",
        served.0
    );
    both.reads_the_same();
    both.same(&["build"], 96);

    both.fake.renewed.store(true, Ordering::SeqCst);
    for args in [
        &["tree"][..],
        &["tree", "reroll", "0+32"],
        &["tree", "reroll", "7"],
        &["tree"],
        &["view", "--tree", "2"],
    ] {
        both.same(args, 5);
    }
    let [files, served] = both.run(&["build"], 96);
    let built = "Tree 2 is built: `ai memory tree use 2` makes it current.\n";
    assert!(
        files.0.ends_with(built) && served.0.ends_with(built),
        "{}",
        served.0
    );
    for args in [
        &["view"][..],
        &["view", "--tree", "2"],
        &["zoom", "0+128", "--tree", "2"],
        &["tree", "diff", "1", "2"],
        &["tree", "use", "2"],
        &["tree", "use", "2"],
        &["tree", "drop", "1"],
        &["tree"],
        &["view"],
    ] {
        both.same(args, 5);
    }
}

/// Else nobody sees that no summary is written.
#[test]
fn a_note_tells_that_the_summariser_failed() {
    let tmp = TempDir::new().unwrap();
    let homes = Homes::at(tmp.path());
    let broken = Setup {
        is_automatic: Box::new(|| Ok(true)),
        make: Box::new(|| Err(anyhow!("no such model"))),
        retry: Retry::default(),
    };
    let _server = server::start_with(&homes, broken).unwrap();
    let client = Client::new(&homes.machine).unwrap();
    let memory = Memory::of(&client);
    let text = "long ".repeat(60);
    let (place, who) = (Place::default(), Who::default());
    let note = || memory.note(&mut Vec::new(), &text, 280, &place, &who);
    let told = (0..500).find_map(|_| {
        let (noted, told) = tell::gather(note);
        assert_eq!(noted.unwrap(), ExitCode::SUCCESS);
        sleep(Duration::from_millis(5));
        told.into_iter().next()
    });
    let told = told.expect("a note after the failure tells");
    assert!(told.starts_with("Summaries are out of date."), "{told}");
    assert!(told.contains("no such model"), "{told}");

    let status = crate::memory::told(&client.summarising(None, super::LIMIT).unwrap());
    assert!(status.contains(" to write\n"), "{status}");
    assert!(status.contains("no such model"), "{status}");
    let again = "It is tried again after the next note, or by `ai memory build`.\n";
    assert!(status.ends_with(again), "{status}");
}
