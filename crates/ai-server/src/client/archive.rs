use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};

use axum::http::{Method, StatusCode};
use serde::Serialize;

use super::{Client, Error, read, refused};
use crate::api::{
    self, Addition, ArchivedFile, ArchivedFiles, ArchivedSession, ArchivedSessions,
    LONGEST_ADDITION, Newest, OfFile, Passage, Range, SessionFile, SessionId, Span, Version,
    sha256,
};

/// How often a file is read that changes as it is read.
const TRIES: u32 = 5;

/// How much of what the archive has of a file is compared with the file, to see whether it goes on from
/// that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compared {
    /// The last block. This reads only the end of the file, so that it can be asked for at each turn. It
    /// takes no notice of a file that was changed before that and kept its length up to there.
    End,
    /// All of it, which takes a while for a long file.
    Whole,
}

impl Compared {
    /// The byte that what is compared starts at, which goes on to the end of `newest`, and its hash.
    pub(crate) fn part(self, newest: &Newest) -> (u64, &str) {
        match self {
            // An empty block says nothing of what is before it.
            Compared::End if newest.last.span.length > 0 => {
                (newest.last.span.from, &newest.last.sha256)
            }
            _ => (0, &newest.version.sha256),
        }
    }
}

/// A file as the archive has it after an addition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archived {
    pub version: Version,
    /// How the version before it is damaged, if this one began because of that. To be told to the user.
    pub damage: Option<String>,
}

/// What a file has that the archive lacks.
struct Lacking {
    version: u64,
    from: u64,
    bytes: Vec<u8>,
}

impl Client {
    /// Archives what the file at `path`, which is `file` of its harness, holds and the archive does not
    /// have yet, and tells the version that then has all of it. A new version begins where the file does not
    /// go on from what the archive has of it, as far as that is `compared`, and where that was damaged. What
    /// is added was in the file at one moment; a file that changes each time that it is read is
    /// [`Error::FileUnreadable`]. It is safe to ask again where no answer came, and for several to ask at
    /// once. `limit` is for each request, of which a long file takes several.
    pub fn archive(
        &self,
        file: &SessionFile,
        path: &Path,
        compared: Compared,
        limit: Duration,
    ) -> Result<Archived, Error> {
        loop {
            // The file is read after this, so what it lacks of the archive's its harness took away. Read
            // before, it could lack what the harness and another client added meanwhile.
            let newest = self.newest_version(file, limit)?;
            let lacking = lacking(path, newest.as_ref(), compared).map_err(|cause| {
                let file = path.to_owned();
                Error::FileUnreadable { file, cause }
            })?;
            let mut damage = None;
            if let Some(newest) = newest {
                if lacking.version == newest.version.number
                    && lacking.bytes.is_empty()
                    && newest.version.is_complete
                {
                    let version = newest.version;
                    return Ok(Archived { version, damage });
                }
                damage = newest.damage;
            }
            match self.add_to_version(file, &lacking, limit) {
                // Another client added to it since this one asked, or it was found damaged, which the
                // server tells from now on.
                Err(Error::Refused {
                    status: StatusCode::CONFLICT | StatusCode::GONE,
                    ..
                }) => {}
                added => {
                    return added.map(|version| Archived { version, damage });
                }
            }
        }
    }

    fn add_to_version(
        &self,
        file: &SessionFile,
        lacking: &Lacking,
        limit: Duration,
    ) -> Result<Version, Error> {
        let mut from = lacking.from;
        let mut rest = &*lacking.bytes;
        loop {
            let part;
            (part, rest) = rest.split_at(rest.len().min(LONGEST_ADDITION));
            let to = Addition {
                beside: file.beside.clone(),
                version: lacking.version,
                from,
                completes: rest.is_empty(),
            };
            let path = at(file.session, "bytes", &to);
            let content_type = "application/octet-stream";
            let (status, body) =
                self.exchange_as(content_type, Method::POST, &path, part.to_vec(), limit)?;
            let added: Version = read(status, &body)?;
            if rest.is_empty() {
                return Ok(added);
            }
            from = added.length;
        }
    }

    /// The newest version of a file, if any of it is archived.
    pub fn newest_version(
        &self,
        file: &SessionFile,
        limit: Duration,
    ) -> Result<Option<Newest>, Error> {
        let beside = file.beside.clone();
        self.get(&at(file.session, "newest", &OfFile { beside }), limit)
    }

    /// Every session that has files in the archive.
    pub fn archived_sessions(&self, limit: Duration) -> Result<Vec<ArchivedSession>, Error> {
        let ArchivedSessions { sessions } = self.get(api::ARCHIVE, limit)?;
        Ok(sessions)
    }

    /// The archived files of a session, the session file first.
    pub fn archived(
        &self,
        session: SessionId,
        limit: Duration,
    ) -> Result<Vec<ArchivedFile>, Error> {
        let ArchivedFiles { files } = self.get(&format!("{}/{session}", api::ARCHIVE), limit)?;
        Ok(files)
    }

    /// The archived bytes of `span`.
    pub fn archived_bytes(&self, span: &Span, limit: Duration) -> Result<Vec<u8>, Error> {
        let range = Range {
            beside: span.file.beside.clone(),
            version: span.version,
            from: span.from,
            length: span.length,
        };
        let path = at(span.file.session, "bytes", &range);
        let (status, body) = self.exchange(Method::GET, &path, Vec::new(), limit)?;
        if !status.is_success() {
            return Err(refused(status, &body));
        }
        Ok(body.into())
    }

    /// The bytes that `passage` points to; an error if the archive has others there.
    pub fn passage(&self, passage: &Passage, limit: Duration) -> Result<Vec<u8>, Error> {
        let bytes = self.archived_bytes(&passage.span, limit)?;
        if !passage.is(&bytes) {
            return Err(Error::OtherBytes(passage.clone()));
        }
        Ok(bytes)
    }
}

fn lacking(path: &Path, newest: Option<&Newest>, compared: Compared) -> io::Result<Lacking> {
    let mut file = File::open(path)?;
    let mut next = 0;
    if let Some(newest) = newest {
        let Newest {
            version, damage, ..
        } = newest;
        next = version.number + 1;
        let (start, hash) = compared.part(newest);
        if damage.is_none() {
            let mut bytes = at_one_moment(&mut file, start)?;
            let known = (version.length - start) as usize;
            if bytes.get(..known).is_some_and(|its| sha256(its) == hash) {
                bytes.drain(..known);
                return Ok(Lacking {
                    version: version.number,
                    from: version.length,
                    bytes,
                });
            }
        }
    }
    Ok(Lacking {
        version: next,
        from: 0,
        bytes: at_one_moment(&mut file, 0)?,
    })
}

/// The bytes of `file` from `start` on, as they were at one moment. Its harness may write over it as it is
/// read, and what is read then has some bytes of before and some of after. So it is read a second time: where
/// both agree, all of it was there between the two. One that only grew meanwhile is read again too, but it
/// was so when its end was read, so that is taken in the end.
fn at_one_moment(file: &mut (impl Read + Seek), start: u64) -> io::Result<Vec<u8>> {
    let mut tries = 1;
    loop {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(start))?;
        file.read_to_end(&mut bytes)?;
        file.seek(SeekFrom::Start(start))?;
        match compare(file, &bytes)? {
            Now::Same => return Ok(bytes),
            Now::Grown if tries == TRIES => return Ok(bytes),
            Now::Other if tries == TRIES => {
                let why = format!("It changed as it was read, {TRIES} times in a row.");
                return Err(io::Error::other(why));
            }
            Now::Grown | Now::Other => tries += 1,
        }
    }
}

/// What a file has now where bytes were read before.
enum Now {
    Same,
    /// The same, and more behind them.
    Grown,
    Other,
}

fn compare(file: &mut impl Read, mut before: &[u8]) -> io::Result<Now> {
    let mut some = vec![0; 1 << 16];
    loop {
        let read = match file.read(&mut some) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            read => read?,
        };
        if read == 0 {
            return Ok(match before {
                [] => Now::Same,
                _ => Now::Other,
            });
        }
        let known = read.min(before.len());
        if some[..known] != before[..known] {
            return Ok(Now::Other);
        }
        if known < read {
            return Ok(Now::Grown);
        }
        before = &before[known..];
    }
}

/// The path of `what` of a session's archive, with a query.
fn at(session: SessionId, what: &str, query: &impl Serialize) -> String {
    let query = serde_urlencoded::to_string(query).expect("it is names and numbers");
    format!("{}/{session}/{what}?{query}", api::ARCHIVE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that is written over with the next of its `texts` at each of `changes`, which are counted in
    /// reads, each of a byte.
    struct Rewritten<'a> {
        texts: [&'a [u8]; 2],
        changes: Box<dyn Fn(usize) -> usize>,
        reads: usize,
        at: usize,
    }

    impl Read for Rewritten<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let text = self.texts[(self.changes)(self.reads) % 2];
            self.reads += 1;
            let count = text.get(self.at..self.at + 1).unwrap_or(b"").read(into)?;
            self.at += count;
            Ok(count)
        }
    }

    impl Seek for Rewritten<'_> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            let SeekFrom::Start(at) = to else {
                unreachable!("it is read from a byte on");
            };
            self.at = at as usize;
            Ok(at)
        }
    }

    /// Else the newest version of a file could be one that it never was, with nothing to tell of that.
    #[test]
    fn a_file_that_is_written_over_as_it_is_read_is_had_as_it_was_before_or_after() {
        let texts: [&[u8]; 2] = [b"{one: 1}", b"{two: 2, three: 3}"];
        for texts in [texts, [texts[1], texts[0]]] {
            let file = |changes| Rewritten {
                texts,
                changes,
                reads: 0,
                at: 0,
            };
            for change in 0..60 {
                let mut file = file(Box::new(move |reads| usize::from(reads >= change)));
                let bytes = at_one_moment(&mut file, 0).unwrap();
                assert!(texts.contains(&&*bytes), "{change}: {bytes:?}");
            }
            let mut always = file(Box::new(|reads| reads / 3));
            let why = at_one_moment(&mut always, 0).unwrap_err().to_string();
            assert!(why.contains("changed as it was read"), "{why}");
        }
    }
}
