//! That the commands print the same from the server as from the files. This goes with the files.

use std::{fmt::Write as _, fs, path::Path, process::ExitCode};

use ai_server::{
    api::{self, NewNote, NoteId, Writer},
    client::Client,
};
use anyhow::Result;
use clap::Parser;
use tempfile::TempDir;

use super::Memory;
use crate::{
    error, file,
    index::Asked,
    memory::{
        Append, Cli, Config, Init, Kind, Message, Place, Runtime, Site, View, grep::Grep,
        meta::Meta, stats::Stats,
    },
    repo, server,
    settings_file::Homes,
    summariser::Who,
};

#[derive(Parser)]
enum Asks {
    View {
        #[command(flatten)]
        meta: Meta,
    },
    Zoom {
        id: String,
        #[command(flatten)]
        meta: Meta,
    },
    Show {
        id: String,
    },
    Grep(Grep),
    Index(Asked),
    Stats(Stats),
}

impl Asks {
    fn ask(self, memory: &Memory, lines: u64, usage: &Path, whole: bool, views: &Path) -> Out {
        let mut out = Vec::new();
        let result = match self {
            Asks::View { meta } => memory.view(&mut out, lines, &meta, whole, views),
            Asks::Zoom { id, meta } => memory.zoom(&mut out, &id, &meta, whole, views),
            Asks::Show { id } => memory.show(&mut out, &id),
            Asks::Grep(grep) => memory.grep(&mut out, &grep, whole, views),
            Asks::Index(asked) => memory.index(&mut out, &asked, whole, views),
            Asks::Stats(stats) => memory.stats(usage, &mut out, &stats),
        };
        told(result, out)
    }
}

/// What a command printed, and how it ended.
type Out = (String, String);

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
    }
}

#[test]
fn the_commands_print_the_same_from_the_server_as_from_the_files() {
    let tmp = TempDir::new().unwrap();
    let homes = Homes::at(tmp.path());
    let site = Site(homes.clone());
    repo::ensure(&homes.repo).unwrap();
    // Held, so that no program is started to commit the notes.
    let committer = repo::git_dir(&homes.repo).join("ai-committer.lock");
    let _committer = file::lock(&committer).unwrap();
    let (store, _) = Init.apply(&site).unwrap();
    let _server = server::start(&homes).unwrap();
    let client = Client::new(&homes.machine).unwrap();
    let memory = Memory::of(&client);
    let views = tmp.path().join("views");

    let same = |args: &[&str], lines: u64| {
        // A device's id is longer than an origin of the files, so parts would be cut elsewhere.
        let whole = args.iter().any(|arg| arg.contains("origin"));
        let rt = Runtime {
            terminal: whole,
            config: Box::new(move || {
                Ok(Config {
                    view: View { lines: Some(lines) },
                    ..Config::default()
                })
            }),
            views: Box::new({
                let views = views.clone();
                move || Ok(views.clone())
            }),
            who: Box::new(Default::default),
            ..Runtime::default()
        };
        let args = || ["memory"].into_iter().chain(args.iter().copied());
        let mut out = Vec::new();
        let result = Cli::try_parse_from(args())
            .unwrap()
            .run_with(&site, &mut out, &rt);
        let files = told(result, out);
        let asks = Asks::try_parse_from(args()).unwrap();
        let (text, end) = asks.ask(&memory, lines, store.dir(), whole, &views);
        let device = client.status(super::LIMIT).unwrap().store.device;
        // The files tell a line's time by when it was made, and the server by its last note.
        let comparable = |(text, end): Out| {
            let is_line = args().any(|arg| arg == "show") && text.contains('+');
            let lines = text.split_inclusive('\n');
            let kept = lines.filter(|l| !(is_line && l.starts_with("ts ")));
            // Each view that is saved has a number of its own.
            let kept = kept.map(|l| match l.split_once("ai page ") {
                Some((before, _)) => format!("{before}\n"),
                None => l.to_owned(),
            });
            (kept.collect::<String>(), end)
        };
        assert_eq!(
            comparable((text.replace(&device, store.origin()), end)),
            comparable(files),
            "{:?}, {lines} lines",
            args().collect::<Vec<_>>()
        );
    };

    same(&["view"], 96);
    let notes = notes();
    client
        .add_notes(notes.iter().map(new_note).collect(), super::LIMIT)
        .unwrap();
    let add = Append {
        msg: "notes".to_owned(),
        items: notes,
    };
    add.apply(&store).unwrap();
    let usage = |cmd: &str| {
        format!(
            r#"{{"ts":"20260103T000000Z","cmd":"{cmd}","args":[],"ok":true,"lines":1,"bytes":9,"agent":"codex","model":"m","session":"s1","repo":"acme/widget","branch":"main"}}"#
        ) + "\n"
    };
    fs::write(
        store.dir().join("usage.jsonl"),
        usage("view") + &usage("zoom"),
    )
    .unwrap();

    for lines in [1, 7, 20, 96, 200] {
        same(&["view"], lines);
        same(
            &[
                "view",
                "--time",
                "--fields",
                "origin,repo,agent,session,kind",
            ],
            lines,
        );
    }
    for id in [
        "0", "149", "150", "5+1", "0+2", "6+2", "4+4", "8+8", "0+16", "0+64", "0+128", "128+16",
        "144+8", "1+2", "0+3", "x", "",
    ] {
        same(&["zoom", id], 96);
        same(&["zoom", id, "--time", "--fields", "branch,model"], 96);
        same(&["show", id], 96);
    }
    for grep in [
        &["note 1", "-i"][..],
        &["stitched", "-m", "3", "-C", "2", "--time"],
        &["patch", "-c", "--agent", "CODEX"],
        &["patch", "--repo", "a_folder", "--fields", "project,head"],
        &["quilts", "--since", "2026-01-20", "--kind", "note"],
        &["seam", "-t", "--fields", "repo", "--session", "s3"],
        &["Note .* Note", "-t"],
        &["Note .* Note", "-t", "--agent", "codex"],
        &["nothing of the kind"],
    ] {
        same(&[&["grep"], grep].concat(), 96);
    }
    for asked in ["quilt", "patch", "stitch", "32+16", "7", "nothing", "quilf"] {
        same(&["index", asked], 96);
    }
    for by in ["day", "agent", "repo", "session"] {
        same(&["stats", "--since", "2026-01-02", "--by", by], 96);
    }
}
