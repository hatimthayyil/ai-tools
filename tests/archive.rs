//! Clients that archive the files of a harness, over a real socket.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use ai_server::{
    api::{HarnessOperation, NewSession, Operation, Passage, SessionFile, SessionId, Span},
    client::{
        Client,
        Compared::{End, Whole},
        Error,
    },
    server::Server,
};
use ai_tools::{server, settings_file::Homes};
use common::ok;
use tempfile::TempDir;

mod common;

const LIMIT: Duration = Duration::from_secs(60);

/// A home with a server, and one session in its store.
struct Place {
    /// It goes before its home.
    server: Option<Server>,
    root: TempDir,
    client: Client,
    file: SessionFile,
}

impl Place {
    fn new() -> Place {
        Place::with("")
    }

    /// [`Place::new`], with these settings in `ai.toml`.
    fn with(settings: &str) -> Place {
        let root = TempDir::new().unwrap();
        let homes = Homes::at(&root.path().join("home"));
        fs::create_dir_all(&homes.machine).unwrap();
        fs::write(homes.machine.join("ai.toml"), settings).unwrap();
        let session = SessionId::new();
        let begun = HarnessOperation::BeginSession(NewSession {
            id: session,
            harness: "claude".to_owned(),
            key: "the/key".to_owned(),
        });
        let server = server::start(&homes).unwrap();
        let client = Client::new(&homes.machine).unwrap();
        let begun = vec![Operation::Harness(begun)];
        client.operate(begun, LIMIT).unwrap();
        Place {
            root,
            server: Some(server),
            client,
            file: SessionFile::of(session),
        }
    }

    fn homes(&self) -> Homes {
        Homes::at(&self.root.path().join("home"))
    }

    fn restart(&mut self) {
        self.server.take().unwrap().stop().unwrap();
        self.server = Some(server::start(&self.homes()).unwrap());
    }

    /// The file of the harness.
    fn path(&self) -> PathBuf {
        self.root.path().join("of-the-harness.jsonl")
    }

    /// The files of blocks in the archive, in order.
    fn blocks(&self) -> Vec<PathBuf> {
        let archive = ai_server::archive_path(&self.homes().machine);
        let Ok(files) = fs::read_dir(archive.join(self.file.session.to_string())) else {
            return Vec::new();
        };
        let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
        files.sort();
        files
    }

    fn whole(&self, file: &SessionFile, version: usize) -> Vec<u8> {
        let files = self.client.archived(file.session, LIMIT).unwrap();
        let archived = files.iter().find(|its| its.file == *file).unwrap();
        let version = &archived.versions[version];
        assert!(version.is_complete);
        let passage = Passage {
            span: Span {
                file: file.clone(),
                version: version.number,
                from: 0,
                length: version.length,
            },
            sha256: version.sha256.clone(),
        };
        self.client.passage(&passage, LIMIT).unwrap()
    }

    fn ai(&self, args: &[&str]) -> Command {
        let mut ai = common::ai(self.root.path());
        ai.args(args);
        ai
    }
}

fn append(path: &Path, text: &str) {
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// Waits until `ai server status` tells `what`, or no longer does.
fn status_tells(here: &Place, what: &str, is_told: bool) {
    let end = Instant::now() + LIMIT;
    loop {
        let said = ok(&here.ai(&["server", "status"]).output().unwrap());
        if said.contains(what) == is_told {
            return;
        }
        assert!(Instant::now() < end, "{said}");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_file_that_was_cut_off_or_rewritten_begins_a_new_version_and_the_old_stay() {
    let here = Place::new();
    let (client, file, path) = (&here.client, &here.file, here.path());
    let contents: [&[u8]; 6] = [
        b"one\ntwo\n",
        b"one\ntwo\nthree\n",
        b"one\ntwo\n",
        b"one\ntwo\nfour\n",
        b"ONE\ntwo\nfour\nfive\n",
        b"",
    ];
    let versions = [0, 0, 1, 1, 2, 3];
    for (content, version) in contents.into_iter().zip(versions) {
        fs::write(&path, content).unwrap();
        for compared in [Whole, End] {
            let archived = client.archive(file, &path, compared, LIMIT).unwrap();
            let expected = (version, content.len() as u64, None);
            let version = archived.version;
            assert_eq!((version.number, version.length, archived.damage), expected);
        }
    }
    for (version, nth) in [(0, 1), (1, 3), (2, 4), (3, 5)] {
        assert_eq!(here.whole(file, version), contents[nth]);
    }

    // Longer than one request takes, and with a name that no path of the archive could have.
    let beside = SessionFile {
        beside: Some("tool-results/../a b&c=é%2F.txt".to_owned()),
        ..file.clone()
    };
    let long = b"0123456789abcdef\n".repeat(1_200_000);
    fs::write(&path, &long).unwrap();
    client.archive(&beside, &path, End, LIMIT).unwrap();
    assert!(here.whole(&beside, 0) == long);

    let unknown = SessionFile::of(SessionId::new());
    let refused = client.archive(&unknown, &path, End, LIMIT).unwrap_err();
    assert!(
        matches!(&refused, Error::Refused { status, .. } if status.as_u16() == 404),
        "{refused}"
    );

    let text = here.root.path().join("text");
    let text = text.to_str().unwrap();
    let said = ok(&here
        .ai(&["export", "--text", text, "--all-versions"])
        .output()
        .unwrap());
    assert!(said.contains("holds 5 files of 1 sessions"), "{said}");
    let folder = Path::new(text).join("sessions/claude/the_key");
    let read = |name: &str| fs::read(folder.join(name)).unwrap();
    assert_eq!(read("session.jsonl"), contents[5]);
    assert_eq!(read("version-2/session.jsonl"), contents[4]);
    assert_eq!(read("version-0/session.jsonl"), contents[1]);
    assert!(read("beside/tool-results/_/a b&c=é%2F.txt") == long);
}

/// Each reads the file at another time, as its harness goes on writing it.
#[test]
fn clients_that_archive_one_file_at_once_double_nothing_and_begin_no_version() {
    let here = Place::new();
    let path = here.path();
    fs::write(&path, "").unwrap();
    thread::scope(|scope| {
        for compared in [Whole, End, Whole, End] {
            let (here, path) = (&here, &path);
            scope.spawn(move || {
                let client = Client::new(&here.homes().machine).unwrap();
                for _ in 0..40 {
                    client.archive(&here.file, path, compared, LIMIT).unwrap();
                }
            });
        }
        scope.spawn(|| {
            for line in 0..400 {
                append(&path, &format!("line {line}\n"));
                thread::sleep(Duration::from_micros(500));
            }
        });
    });
    here.client.archive(&here.file, &path, End, LIMIT).unwrap();
    let files = here.client.archived(here.file.session, LIMIT).unwrap();
    assert_eq!(files[0].versions.len(), 1);
    assert_eq!(here.whole(&here.file, 0), fs::read(&path).unwrap());
}

/// The harness still has all of the file, so that nothing is lost for good.
#[test]
fn a_file_whose_archive_was_damaged_is_archived_again_and_the_damage_told() {
    let mut here = Place::with("[snapshots]\nevery = \"1s\"\n");
    let path = here.path();
    fs::write(&path, "one\n").unwrap();
    let archive = |here: &Place| here.client.archive(&here.file, &path, End, LIMIT).unwrap();
    archive(&here);
    append(&path, "two\n");
    archive(&here);
    status_tells(&here, "Archive last checked: ", true);

    // Only a check comes across it.
    let block = here.blocks().pop().unwrap();
    let whole = fs::read(&block).unwrap();
    let mut bytes = whole.clone();
    bytes[25] ^= 1;
    fs::write(&block, &bytes).unwrap();
    let failure = "The check of the archive failed: 1 version of a file is damaged";
    status_tells(&here, failure, true);
    here.restart();
    status_tells(&here, failure, true);

    // Also a file that has nothing new is archived again.
    let archived = archive(&here);
    assert_eq!(archived.version.number, 1);
    let damage = archived.damage.unwrap();
    assert!(damage.contains("otherwise than it was added"), "{damage}");
    assert_eq!(here.whole(&here.file, 1), b"one\ntwo\n");
    append(&path, "three\n");
    let archived = archive(&here);
    assert_eq!((archived.version.number, archived.damage), (1, None));
    assert_eq!(here.whole(&here.file, 1), b"one\ntwo\nthree\n");
    fs::write(&block, &whole).unwrap();
    status_tells(&here, "The check of the archive failed", false);

    fs::remove_dir_all(ai_server::archive_path(&here.homes().machine)).unwrap();
    append(&path, "four\n");
    let archived = archive(&here);
    assert_eq!(archived.version.number, 2);
    assert!(archived.damage.unwrap().contains("The archive lost"));
    assert_eq!(here.whole(&here.file, 2), fs::read(&path).unwrap());
}
