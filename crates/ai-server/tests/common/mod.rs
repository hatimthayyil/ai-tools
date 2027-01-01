//! A server that reads the sessions of a made-up harness.

#![allow(dead_code, reason = "each file of tests uses a part of it")]

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread::sleep,
    time::Duration,
};

use ai_server::{
    Snapshots,
    api::{
        BranchId, HarnessFile, Ingested, OnThread, Operation, OperationId, ProjectId, Says,
        SegmentId, SessionId, Span, ThreadId, ThreadOperation,
    },
    client::{Client, Compared, Error},
    conversations,
    ingest::{Entry, EntryId, Ingests, Of, OwnFile, Part, Readers, SessionRead, Setup},
    server::{self, Harnesses, Server},
    summaries,
};
use jiff::Timestamp;
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;

pub const LIMIT: Duration = Duration::from_secs(60);

/// Reads lines of `<id> <parts>`, and what comes behind another space says nothing. An id that starts with
/// `#` is one that other sessions have too, and `-` is none. Of the parts, `U` opens a turn, and `t` and `p`
/// do not. `>` says that the entry is a copy. What a part says is its number and its line, and of `p`, a
/// picture, its number alone. Its time is where the line starts. What begins with `/` behind the parts is the
/// folder that the session was in.
#[derive(Default)]
struct Reader {
    /// Whether it gives two parts of an entry one mark, which the store cannot take.
    errs: Arc<AtomicBool>,
    /// Whether it waits before it reads a session.
    holds: Arc<AtomicBool>,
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
            let line = str::from_utf8(line)?.trim_end_matches('\n');
            let (id, parts) = line.split_once(' ').unwrap();
            let parts = parts.split(' ').next().unwrap();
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
                time: Some(time(offset)),
                parts: parts
                    .trim_start_matches('>')
                    .chars()
                    .enumerate()
                    .map(|(nth, part)| Part {
                        mark: (nth > 0 && !errs).then(|| nth.to_string()),
                        opens: part == 'U',
                        says: says(line, nth, part),
                    })
                    .collect(),
                notes: Vec::new(),
            };
            offset += line.len() as u64 + 1;
            Ok(entry)
        };
        lines.map(entry).collect()
    }

    fn began_in(&self, _: &str, lines: &[u8]) -> Option<PathBuf> {
        let lines = str::from_utf8(lines).unwrap().split_terminator('\n');
        let folder = lines.filter_map(|line| line.split(' ').nth(2));
        folder
            .map(PathBuf::from)
            .find(|folder| folder.is_absolute())
    }

    fn read_session(
        &self,
        into: &dyn Ingests,
        harness: &str,
        key: &str,
        directory: &Path,
    ) -> anyhow::Result<Option<SessionRead>> {
        let path = directory.join(key);
        if !path.exists() {
            return Ok(None);
        }
        let file = HarnessFile {
            harness: harness.to_owned(),
            key: key.to_owned(),
            path: path.to_str().unwrap().to_owned(),
        };
        while self.holds.load(SeqCst) {
            sleep(Duration::from_millis(5));
        }
        let length = fs::metadata(&path)?.len();
        let read = into.ingest(&file, Some(length), Compared::End);
        Ok(Some(SessionRead {
            problems: read
                .as_ref()
                .err()
                .iter()
                .map(ToString::to_string)
                .collect(),
            own: read.ok().map(|ingested| OwnFile {
                unfinished: length - ingested.to,
                ingested,
            }),
        }))
    }
}

/// The time of a line that starts at the byte `offset`.
pub fn time(offset: u64) -> Timestamp {
    Timestamp::from_second(offset.try_into().unwrap()).unwrap()
}

/// What the part of a line says, whose number is `nth`.
pub fn says(line: &str, nth: usize, part: char) -> Says {
    let text = format!("{nth} {line}");
    match part {
        'U' => Says::User { text },
        'p' => Says::Assistant {
            text: nth.to_string(),
        },
        _ => Says::Assistant { text },
    }
}

/// A server on a folder of its own, and the files of sessions. The harness that it converses with is the
/// shell program `harness` in the folder.
pub struct Place {
    /// It goes before its folder.
    pub server: Option<Server>,
    pub client: Client,
    pub errs: Arc<AtomicBool>,
    pub holds: Arc<AtomicBool>,
    pub folder: TempDir,
}

impl Place {
    pub fn new() -> Place {
        let folder = TempDir::new().unwrap();
        let mut place = Place {
            server: None,
            client: Client::new(folder.path()).unwrap(),
            errs: Arc::default(),
            holds: Arc::default(),
            folder,
        };
        place.restart();
        place
    }

    pub fn restart(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop().unwrap();
        }
        let (errs, holds) = (self.errs.clone(), self.holds.clone());
        let program = self.folder.path().join("harness");
        let harness = conversations::Harnesses::new(move |name| {
            anyhow::ensure!(name == "fake", "There is no harness {name}.");
            let mut command = Command::new("/bin/sh");
            command.arg(&program);
            Ok(command)
        });
        let server = server::start_with(
            self.folder.path(),
            "1.0.0",
            Snapshots {
                folder: self.folder.path().join("export"),
                every: Duration::from_secs(24 * 60 * 60),
            },
            summaries::Setup::none(),
            Harnesses {
                conversations: harness,
                ingest: Setup::Reads(Box::new(Reader { errs, holds })),
            },
        );
        self.server = Some(server.unwrap());
    }

    pub fn path(&self, session: &str) -> PathBuf {
        self.folder.path().join(session)
    }

    /// Adds to the file of a session, which starts with a line that says nothing.
    pub fn write(&self, session: &str, text: &str) {
        let path = self.path(session);
        let start = if path.exists() { "" } else { "- \n" };
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        write!(file, "{start}{text}").unwrap();
    }

    pub fn ingest_to(&self, session: &str, end: Option<u64>) -> Result<Ingested, Error> {
        self.compare(session, end, Compared::End)
    }

    pub fn compare(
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

    pub fn ingest(&self, session: &str) -> Ingested {
        self.ingest_to(session, None).unwrap()
    }

    /// The kind and the body of every record but those of devices and of blocks. A file that is read in
    /// several pieces has more blocks.
    pub fn records(&self) -> Vec<(String, String)> {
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
    pub fn counts(&self) -> BTreeMap<(String, String), usize> {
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
    pub fn archived(&self, session: &str) -> Vec<u8> {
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

    /// The id of a session that was read.
    pub fn id_of(&self, session: &str) -> SessionId {
        let sessions = self.client.archived_sessions(LIMIT).unwrap();
        let its = sessions.into_iter().find(|its| its.key == session).unwrap();
        its.files[0].file.session
    }

    pub fn new_thread(&self) -> ThreadId {
        let thread = ThreadId::new();
        let new = OnThread::NewThread {
            name: "main".to_owned(),
            project: ProjectId::new(),
        };
        self.client.operate(vec![on(thread, new)], LIMIT).unwrap();
        thread
    }

    /// Opens a session on a new branch of a thread.
    pub fn open(&self, thread: ThreadId, session: SessionId) -> BranchId {
        let branch = BranchId::new();
        let operations = vec![
            on(
                thread,
                OnThread::StartBranch {
                    branch,
                    name: String::new(),
                },
            ),
            on(
                thread,
                OnThread::OpenSegment {
                    branch,
                    session,
                    segment: SegmentId::new(),
                },
            ),
        ];
        self.client.operate(operations, LIMIT).unwrap();
        branch
    }

    /// Makes a thread, whose branch has the session open. It was read before.
    pub fn attach(&self, session: &str) -> ThreadId {
        let thread = self.new_thread();
        self.open(thread, self.id_of(session));
        thread
    }

    /// Makes a thread, with a branch that has nothing.
    pub fn new_branch(&self) -> (ThreadId, BranchId) {
        let (thread, branch) = (self.new_thread(), BranchId::new());
        let name = String::new();
        let start = on(thread, OnThread::StartBranch { branch, name });
        self.client.operate(vec![start], LIMIT).unwrap();
        (thread, branch)
    }
}

pub fn on(thread: ThreadId, operation: OnThread) -> Operation {
    Operation::Thread(ThreadOperation {
        id: OperationId::new(),
        thread,
        operation,
    })
}
