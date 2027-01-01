//! Sessions read into the store over a real socket, by a reader of a made-up harness: what the database
//! and the archive hold then, whatever came in between.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::Duration,
};

use ai_server::{
    Snapshots,
    api::{Content, HarnessFile, Ingested, SessionFile, SessionId, Span},
    client::{Client, Compared, Error},
    ingest::{Entry, EntryId, Of, Part, Readers, Setup},
    server::{self, Harnesses, Server},
    summaries,
};
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(60);

/// Reads lines of `<id> <parts>`. An id that starts with `#` is one that other sessions have too, and `-`
/// is none. Of the parts, `U` opens a turn and `t` does not. `>` says that the entry is a copy.
#[derive(Default)]
struct Reader {
    /// Whether it gives two parts of an entry one mark, which the store cannot take.
    errs: Arc<AtomicBool>,
}

impl Readers for Reader {
    fn rewrites(&self, _: &str, file: &Path) -> anyhow::Result<bool> {
        Ok(file.extension() == Some("json".as_ref()))
    }

    fn check(&self, _: &str, _: &str, _: &Path, _: &[u8]) -> anyhow::Result<()> {
        Ok(())
    }

    fn read(
        &self,
        _: &str,
        _: &str,
        first: &[u8],
        bytes: &[u8],
        from: u64,
    ) -> anyhow::Result<Vec<Entry>> {
        assert_eq!(first, b"- \n", "the first line comes with any other");
        let errs = self.errs.load(SeqCst);
        let mut offset = from;
        let lines = bytes.split_inclusive(|byte| *byte == b'\n');
        let entry = |line: &[u8]| {
            let (id, parts) = str::from_utf8(line)?
                .trim_end_matches('\n')
                .split_once(' ')
                .unwrap();
            let entry = Entry {
                offset,
                id: match id {
                    "-" => None,
                    _ if id.starts_with('#') => Some(EntryId::InSession(id.to_owned())),
                    _ => Some(EntryId::Anywhere(id.to_owned())),
                },
                of: match parts.starts_with('>') {
                    true => Of::Another,
                    false => Of::Session,
                },
                parts: parts
                    .trim_start_matches('>')
                    .chars()
                    .enumerate()
                    .map(|(nth, part)| Part {
                        mark: (nth > 0 && !errs).then(|| nth.to_string()),
                        opens: part == 'U',
                    })
                    .collect(),
            };
            offset += line.len() as u64;
            Ok(entry)
        };
        lines.map(entry).collect()
    }
}

/// A server on a folder of its own, and the files of sessions.
struct Place {
    /// It goes before its folder.
    server: Option<Server>,
    client: Client,
    errs: Arc<AtomicBool>,
    folder: TempDir,
}

impl Place {
    fn new() -> Place {
        let folder = TempDir::new().unwrap();
        let mut place = Place {
            server: None,
            client: Client::new(folder.path()).unwrap(),
            errs: Arc::default(),
            folder,
        };
        place.restart();
        place
    }

    fn restart(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop().unwrap();
        }
        let errs = self.errs.clone();
        let server = server::start_with(
            self.folder.path(),
            "1.0.0",
            Snapshots {
                folder: self.folder.path().join("export"),
                every: Duration::from_secs(24 * 60 * 60),
            },
            summaries::Setup::none(),
            Harnesses {
                ingest: Setup::Reads(Box::new(Reader { errs })),
                ..Harnesses::none()
            },
        );
        self.server = Some(server.unwrap());
    }

    fn path(&self, session: &str) -> PathBuf {
        self.folder.path().join(session)
    }

    /// Adds to the file of a session, which starts with a line that says nothing.
    fn write(&self, session: &str, text: &str) {
        let path = self.path(session);
        let start = if path.exists() { "" } else { "- \n" };
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        write!(file, "{start}{text}").unwrap();
    }

    fn ingest_to(&self, session: &str, end: Option<u64>) -> Result<Ingested, Error> {
        self.compare(session, end, Compared::End)
    }

    fn compare(
        &self,
        session: &str,
        end: Option<u64>,
        compared: Compared,
    ) -> Result<Ingested, Error> {
        let file = HarnessFile {
            harness: "made-up".to_owned(),
            key: session.to_owned(),
            path: self.path(session).to_str().unwrap().to_owned(),
        };
        self.client.ingest(&file, end, compared, LIMIT)
    }

    fn ingest(&self, session: &str) -> Ingested {
        self.ingest_to(session, None).unwrap()
    }

    /// The kind and the body of every record but those of devices and of blocks. A file that is read in
    /// several pieces has more blocks.
    fn records(&self) -> Vec<(String, String)> {
        let db = Connection::open(self.folder.path().join("store.db")).unwrap();
        db.prepare(
            "SELECT kind, body FROM record WHERE kind NOT IN ('device', 'block')
             ORDER BY device, sequence_number",
        )
        .unwrap()
        .query_map([], |row| row.try_into())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// How many records each session has of each kind.
    fn counts(&self) -> BTreeMap<(String, String), usize> {
        let mut keys = BTreeMap::new();
        let mut counts = BTreeMap::new();
        for (kind, body) in self.records() {
            let body: Value = serde_json::from_str(&body).unwrap();
            let wrote = body.get("wrote").unwrap_or(&body);
            let text = |name: &str| wrote[name].as_str().unwrap().to_owned();
            if kind == "session" {
                keys.insert(text("id"), text("key"));
                continue;
            }
            *counts
                .entry((keys[&text("session")].clone(), kind))
                .or_default() += 1;
        }
        counts
    }

    /// What the archive has of a session's file.
    fn archived(&self, session: &str) -> Vec<u8> {
        let sessions = self.client.archived_sessions(LIMIT).unwrap();
        let its = sessions.into_iter().find(|its| its.key == session).unwrap();
        let [file] = &its.files[..] else {
            panic!("a session has one file");
        };
        let [version] = &file.versions[..] else {
            panic!("a file that only grows has one version");
        };
        let span = Span {
            file: file.file.clone(),
            version: 0,
            from: 0,
            length: version.length,
        };
        self.client.archived_bytes(&span, LIMIT).unwrap()
    }
}

/// A session with an item before its first turn, one of two parts, an entry without an id, one of a name
/// that is not its own, and one that is a copy.
const SAID: &str = "a t\nb U\nc tt\n- t\nd \n- t\n#1 t\ne >U\nf UU\ng t\n";

#[test]
fn a_session_has_the_same_records_however_often_its_reading_was_cut_off() {
    let whole = Place::new();
    whole.write("s", SAID);
    let once = whole.ingest("s");
    assert_eq!(
        once,
        Ingested {
            to: 3 + SAID.len() as u64,
            lines: 11,
            silent: 2,
            copies: 1,
            items: 10,
            turns: 3,
            aside: 1,
        }
    );
    let records = whole.records();

    let mut parts = Place::new();
    parts.write("s", SAID);
    let mut failures = 0;
    for end in 0..=once.to {
        // It fails once the bytes are on the disk and some of what they say is recorded.
        parts.errs.store(true, SeqCst);
        let before = parts.records();
        let has_failed = parts.ingest_to("s", Some(end)).is_err();
        assert!(!has_failed || parts.records() == before, "up to {end}");
        failures += usize::from(has_failed);
        parts.errs.store(false, SeqCst);
        if end % 7 == 0 {
            parts.restart();
        }
        parts.ingest_to("s", Some(end)).unwrap();
    }
    assert!(failures > 0);
    for place in [&whole, &parts] {
        let again = Ingested {
            to: once.to,
            ..Ingested::default()
        };
        assert_eq!(place.ingest("s"), again);
        assert_eq!(place.records(), records);
        assert_eq!(place.archived("s"), fs::read(place.path("s")).unwrap());
    }
}

#[test]
fn clients_that_ask_at_once_while_the_file_grows_record_each_line_once() {
    let here = Place::new();
    here.write("s", "u U\n");
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                // A client is for one thread.
                let client = Client::new(here.folder.path()).unwrap();
                let file = HarnessFile {
                    harness: "made-up".to_owned(),
                    key: "s".to_owned(),
                    path: here.path("s").to_str().unwrap().to_owned(),
                };
                for _ in 0..25 {
                    client.ingest(&file, None, Compared::End, LIMIT).unwrap();
                }
            });
        }
        for nth in 0..200 {
            here.write("s", &format!("i{nth} "));
            here.write("s", "t\n");
        }
    });
    here.ingest("s");
    assert_eq!(here.counts()[&("s".to_owned(), "item".to_owned())], 200);
    assert_eq!(here.archived("s"), fs::read(here.path("s")).unwrap());
}

/// An id that sessions share tells of no copy.
#[test]
fn a_copy_is_recorded_once_and_what_follows_it_is_in_a_turn() {
    let mut here = Place::new();
    here.write("first", "before t\na U\nb tt\n#1 t\n");
    here.write("second", "before t\na U\nb tt\n#1 t\nc U\n#2 t\n");
    here.ingest("first");
    // The copies are read by themselves, by a server that stops then.
    let copies = here
        .ingest_to("second", Some("- \nbefore t\na U\nb tt\n".len() as u64))
        .unwrap();
    assert_eq!((copies.copies, copies.items), (3, 0));
    here.restart();
    let rest = here.ingest("second");
    assert_eq!((rest.copies, rest.items, rest.aside), (0, 3, 0));
    let of = |session: &str, kind: &str| {
        let counts = here.counts();
        let its = counts.get(&(session.to_owned(), kind.to_owned()));
        its.copied().unwrap_or_default()
    };
    for (kind, first, second) in [("turn", 1, 2), ("item", 3, 1), ("aside", 1, 0)] {
        assert_eq!(
            (of("first", kind), of("second", kind)),
            (first, second),
            "{kind}"
        );
    }
}

/// An entry with the id of another of its session is not taken for that one.
#[test]
fn an_id_that_a_session_has_twice_hides_nothing() {
    let here = Place::new();
    here.write("s", "a U\nb t\n");
    here.ingest("s");
    here.write("s", "b tt\n");
    assert_eq!(here.ingest("s").items, 2);
}

#[test]
fn an_item_before_the_first_turn_is_read_by_its_id_from_a_store_opened_again() {
    let mut here = Place::new();
    here.write("s", "a t\nb U\n");
    here.ingest("s");
    here.restart();
    let records = here.records();
    let (_, aside) = records.iter().find(|(kind, _)| kind == "aside").unwrap();
    let aside: Value = serde_json::from_str(aside).unwrap();
    assert_eq!(aside["why"], "before-the-first-turn");
    let id = aside["item"]["id"].as_str().unwrap().parse().unwrap();
    let Content::Archived(said) = here.client.item(id, LIMIT).unwrap().content else {
        panic!("its content is in the archive");
    };
    assert_eq!(here.client.passage(&said.line, LIMIT).unwrap(), b"a t");
}

#[test]
fn a_file_that_is_not_the_one_read_before_is_refused_and_nothing_is_recorded() {
    let here = Place::new();
    here.write("s", "a U\nb t\n");
    here.ingest("s");
    let (path, records) = (here.path("s"), here.records());
    for (other, compared) in [
        ("- \nA U\nb t\nc t\n", Compared::End),
        // As long as it was: its end is not looked at then.
        ("- \nA U\nb t\n", Compared::Whole),
        ("- \na U\n", Compared::End),
    ] {
        fs::write(&path, other).unwrap();
        let why = here.compare("s", None, compared).unwrap_err().to_string();
        assert!(why.contains("not"), "{why}");
        assert_eq!(here.records(), records, "{other:?}");
    }
    fs::write(&path, "- \na U\nb t\nc t\n").unwrap();
    assert_eq!(here.ingest("s").items, 1);
    // Another start, before the end that is looked at each time.
    fs::write(&path, "- \nA U\nb t\nc t\n").unwrap();
    assert!(here.compare("s", None, Compared::Whole).is_err());

    here.write("state.json", "a U\n");
    let why = here.ingest_to("state.json", None).unwrap_err().to_string();
    assert!(why.contains("rewrites it in place"), "{why}");
}

/// The bytes are there, and what they say is not recorded: to go on behind them would hide that.
#[test]
fn a_file_that_was_archived_without_being_read_is_refused() {
    let here = Place::new();
    here.write("s", "a U\n");
    here.ingest("s");
    here.write("s", "b t\n");
    let (_, session) = here.records().remove(0);
    let session: Value = serde_json::from_str(&session).unwrap();
    let id: SessionId = session["wrote"]["id"].as_str().unwrap().parse().unwrap();
    let file = SessionFile::of(id);
    let path = here.path("s");
    here.client
        .archive(&file, &path, Compared::End, LIMIT)
        .unwrap();
    here.write("s", "c t\n");
    let why = here.ingest_to("s", None).unwrap_err().to_string();
    assert!(why.contains("without being read"), "{why}");
}

/// The operations route takes operations also where ingest is refused, and does not ask whether the archive
/// has what a pointer names.
#[test]
fn a_pointer_into_the_archive_is_refused_from_a_client() {
    use std::{io::Read, os::unix::net::UnixStream};

    use ai_server::api::{ItemId, OPERATIONS};

    let here = Place::new();
    here.write("s", "a U\n");
    here.ingest("s");
    let records = here.records();
    let (_, turn) = records.iter().find(|(kind, _)| kind == "turn").unwrap();
    let turn: Value = serde_json::from_str(turn).unwrap();
    let (session, pointer) = (
        &turn["wrote"]["session"],
        &turn["wrote"]["first_item"]["content"],
    );
    assert!(pointer.is_object());
    let send = |content: &Value| {
        let item = serde_json::json!({ "id": ItemId::new(), "content": content });
        let add = serde_json::json!({ "add-item": { "session": session, "item": item } });
        let body = serde_json::json!({ "operations": [{ "harness": add }] }).to_string();
        let mut stream = UnixStream::connect(ai_server::socket_path(here.folder.path())).unwrap();
        write!(
            stream,
            "POST {OPERATIONS} HTTP/1.1\r\nhost: ai\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    };
    let refused = send(pointer);
    assert!(refused.starts_with("HTTP/1.1 400"), "{refused}");
    assert_eq!(here.records(), records);
    let taken = send(&"text".into());
    assert!(taken.starts_with("HTTP/1.1 200"), "{taken}");
}
