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
    pub(super) fn part(self, newest: &Newest) -> (u64, &str) {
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
    /// go on from what the archive has of it, as far as that is `compared`, and where that was damaged. It
    /// is safe to ask again where no answer came, and for several to ask at once. `limit` is for each
    /// request, of which a long file takes several.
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
    let mut from = |start: u64| {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(start))?;
        file.read_to_end(&mut bytes)?;
        Ok::<_, io::Error>(bytes)
    };
    let mut next = 0;
    if let Some(newest) = newest {
        let Newest {
            version, damage, ..
        } = newest;
        next = version.number + 1;
        let (start, hash) = compared.part(newest);
        if damage.is_none() {
            let mut bytes = from(start)?;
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
        bytes: from(0)?,
    })
}

/// The path of `what` of a session's archive, with a query.
fn at(session: SessionId, what: &str, query: &impl Serialize) -> String {
    let query = serde_urlencoded::to_string(query).expect("it is names and numbers");
    format!("{}/{session}/{what}?{query}", api::ARCHIVE)
}
