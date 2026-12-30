use std::fs;

use tempfile::TempDir;

use super::{Archive, Refused, path};
use crate::{
    api::{
        HarnessOperation::BeginSession, NewSession, Operation, Passage, SessionFile, SessionId,
        Span, Version, sha256,
    },
    store::{Store, export::gzip},
};

/// A data folder with a store that has one session.
struct Place {
    folder: TempDir,
    store: Store,
    archive: Archive,
    file: SessionFile,
}

impl Place {
    fn new() -> Place {
        let folder = TempDir::new().unwrap();
        let store = Store::open(folder.path(), "here", &folder.path().join("export")).unwrap();
        let id = SessionId::new();
        let begun = BeginSession(NewSession {
            id,
            harness: "claude".to_owned(),
            key: "key".to_owned(),
        });
        store
            .operate(&[Operation::Harness(begun)])
            .unwrap()
            .unwrap();
        Place {
            archive: Archive::of(folder.path()),
            folder,
            store,
            file: SessionFile::of(id),
        }
    }

    /// What a server that starts again finds.
    fn restart(self) -> Place {
        let Place {
            folder,
            store,
            file,
            ..
        } = self;
        drop(store);
        Place {
            store: Store::open(folder.path(), "here", &folder.path().join("export")).unwrap(),
            archive: Archive::of(folder.path()),
            folder,
            file,
        }
    }

    fn add(
        &self,
        version: u64,
        from: u64,
        bytes: &[u8],
    ) -> anyhow::Result<Result<Version, Refused>> {
        let Place {
            archive,
            store,
            file,
            ..
        } = self;
        archive.add(store, file, (version, from), bytes, true)
    }

    fn read(&self, version: u64, from: usize, length: usize) -> Option<Vec<u8>> {
        let span = Span {
            file: self.file.clone(),
            version,
            from: from as u64,
            length: length as u64,
        };
        self.archive.read(&self.store, &span).unwrap()
    }

    fn newest(&self) -> Option<Version> {
        let newest = self.archive.newest(&self.store, &self.file).unwrap();
        newest.map(|newest| newest.version)
    }
}

/// Bytes that are no text, and that repeat nothing for long.
fn bytes(length: usize) -> Vec<u8> {
    let mut state = 1_u32;
    let next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    std::iter::repeat_with(next).take(length).collect()
}

#[test]
fn a_file_added_in_uneven_pieces_reads_back_the_same_whole_and_by_ranges() {
    let mut here = Place::new();
    let all = bytes(3_500_000);
    let mut at = 0;
    // One is longer than a block, one is exactly as long, and one is empty.
    for (nth, length) in [1, 0, 4096, 2_300_000, 7, 1 << 20, 13]
        .into_iter()
        .enumerate()
    {
        let added = here
            .add(0, at as u64, &all[at..at + length])
            .unwrap()
            .unwrap();
        at += length;
        let version = Version {
            number: 0,
            length: at as u64,
            sha256: sha256(&all[..at]),
            is_complete: true,
        };
        assert_eq!(added, version);
        if nth == 3 {
            // The next goes on from what the archive has on the disk.
            here = here.restart();
            assert_eq!(here.newest(), Some(version));
        }
    }
    assert_eq!(here.read(0, 0, at).unwrap(), all[..at]);
    let edges = [0, 1, 4096, 4097, 4097 + (1 << 20), at - 14, at - 13, at];
    for from in edges {
        for to in edges.into_iter().filter(|to| *to >= from) {
            assert_eq!(
                here.read(0, from, to - from).unwrap(),
                all[from..to],
                "{from}..{to}"
            );
        }
    }
    assert_eq!(here.read(0, at - 1, 2), None);
    assert_eq!(here.read(1, 0, 1), None);
    let passage = Passage::new(here.file.clone(), 0, 5000, &all[5000..6000]);
    assert!(passage.is(&here.read(0, 5000, 1000).unwrap()));
}

#[test]
fn blocks_whose_records_were_not_made_are_added_again() {
    let mut here = Place::new();
    here.add(0, 0, b"one\n").unwrap().unwrap();
    let whole = gzip::member(b"two\n").unwrap();
    for (ended, expected) in [(&whole[..], "one\ntwo\n"), (&whole[..9], "one\ntwo\ntwo\n")] {
        // The server was ended after it wrote these, all or a part.
        let last = here.store.last_block(&here.file).unwrap().unwrap();
        let super::Location::Folder(last) = last.location;
        let left = [ended.to_vec()];
        let end = here.archive.folder.behind(&last).unwrap().unwrap();
        here.archive.folder.append(end, &left).unwrap();
        here = here.restart();
        let newest = here.newest().unwrap();
        here.add(0, newest.length, b"two\n").unwrap().unwrap();
        here = here.restart();
        assert_eq!(
            here.read(0, 0, expected.len()).unwrap(),
            expected.as_bytes()
        );
    }
}

#[test]
fn a_block_that_cannot_be_written_has_no_record() {
    let here = Place::new();
    let folder = path(here.folder.path());
    fs::create_dir(&folder).unwrap();
    // Where the folder of the session would be.
    let in_the_way = folder.join(here.file.session.to_string());
    fs::write(&in_the_way, "").unwrap();
    here.add(0, 0, b"one\n").unwrap_err();
    assert_eq!(here.newest(), None);
    fs::remove_file(in_the_way).unwrap();
    let here = here.restart();
    here.add(0, 0, b"one\n").unwrap().unwrap();
    assert_eq!(here.read(0, 0, 4).unwrap(), b"one\n");
}

/// The first part of a long version came, and no more.
#[test]
fn a_version_is_complete_once_its_last_part_is_there() {
    let here = Place::new();
    let add = |from: u64, bytes: &[u8], completes: bool| {
        let added = here
            .archive
            .add(&here.store, &here.file, (0, from), bytes, completes);
        added.unwrap().unwrap().is_complete
    };
    assert!(!add(0, b"one\n", false));
    assert!(!here.newest().unwrap().is_complete);
    // As where the file ends just there.
    assert!(add(4, b"", true));
    let here = here.restart();
    assert!(here.newest().unwrap().is_complete);
    assert_eq!(here.read(0, 0, 4).unwrap(), b"one\n");
}
