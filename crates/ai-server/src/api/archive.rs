//! The archive: the files that harnesses keep for their sessions, byte for byte.
//!
//! A file grows at its end. If it changed in another way, a new version of it begins, and the earlier
//! ones stay.

use std::fmt::Write;

use ring::digest::{Digest, SHA256, digest};
use serde::{Deserialize, Serialize};

use super::SessionId;

/// `GET`: the [`ArchivedSessions`]. `GET` of `/<session>` under it: the [`ArchivedFiles`]. Under that:
/// - `GET` of `/newest`, with an [`OfFile`]: the [`Newest`] version, or null where there is none.
/// - `POST` of `/bytes`, with an [`Addition`]: adds the body, and answers with the [`Version`] as it is
///   then. It answers 409, and adds nothing, if the bytes are not the next. It answers 410 if the version
///   that they would go on from is damaged: a new one is to begin.
/// - `GET` of `/bytes`, with a [`Range`]: those bytes.
pub const ARCHIVE: &str = "/v1/archive";

/// How many bytes may be added at once.
pub const LONGEST_ADDITION: usize = 16 << 20;

/// A file that a harness keeps for a session.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFile {
    pub session: SessionId,
    /// Of a file beside the session file, such as a tool's result, the name by which the harness's own
    /// folder for the session has it. Absent for the session file itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<String>,
}

impl SessionFile {
    /// The session file itself.
    pub fn of(session: SessionId) -> SessionFile {
        SessionFile {
            session,
            beside: None,
        }
    }
}

/// A run of bytes of a file.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub file: SessionFile,
    /// The number of the version, from 0.
    pub version: u64,
    pub from: u64,
    pub length: u64,
}

/// What points into the archive: where bytes are, and what they are. It says nothing of how the archive
/// keeps them, so it holds wherever they are moved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passage {
    pub span: Span,
    /// Of the bytes, in lowercase hex.
    pub sha256: String,
}

impl Passage {
    /// Points to `bytes`, which are those from `from` on.
    pub fn new(file: SessionFile, version: u64, from: u64, bytes: &[u8]) -> Passage {
        Passage {
            span: Span {
                file,
                version,
                from,
                length: bytes.len() as u64,
            },
            sha256: sha256(bytes),
        }
    }

    /// Whether `bytes` are what it points to.
    pub fn is(&self, bytes: &[u8]) -> bool {
        self.span.length == bytes.len() as u64 && self.sha256 == sha256(bytes)
    }
}

/// A version of a file, as much of it as is archived.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    /// From 0, in the order in which they began.
    pub number: u64,
    pub length: u64,
    /// Of all its bytes, in lowercase hex.
    pub sha256: String,
    /// Whether it ends where the file did when it was read. Of a long addition that was broken off, only
    /// the first parts are there.
    pub is_complete: bool,
}

/// The newest version of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Newest {
    pub version: Version,
    /// Its last block, which is empty where that only says that the version is complete.
    pub last: Passage,
    /// What is wrong with it, if it was found damaged. Nothing is added to it then.
    pub damage: Option<String>,
}

/// Every session that has files in the archive.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchivedSessions {
    pub sessions: Vec<ArchivedSession>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchivedSession {
    pub harness: String,
    /// The harness's own id of the session.
    pub key: String,
    /// The session file first.
    pub files: Vec<ArchivedFile>,
}

/// The files of a session, the session file first.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchivedFiles {
    pub files: Vec<ArchivedFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivedFile {
    pub file: SessionFile,
    pub versions: Vec<Version>,
    /// What is wrong with the newest of them, if it was found damaged.
    pub damage: Option<String>,
}

/// The query that names a file of the session that the path names.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OfFile {
    pub beside: Option<String>,
}

/// The query that says where the bytes of the body go: at the end of the newest version, or at the start
/// of the one after it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Addition {
    pub beside: Option<String>,
    pub version: u64,
    pub from: u64,
    /// Whether they are the last that the file has.
    pub completes: bool,
}

/// The query that names a [`Span`] of the session that the path names.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Range {
    pub beside: Option<String>,
    pub version: u64,
    pub from: u64,
    pub length: u64,
}

/// The SHA-256 of `bytes`, in lowercase hex.
pub(crate) fn sha256(bytes: &[u8]) -> String {
    hex(&digest(&SHA256, bytes))
}

pub(crate) fn hex(digest: &Digest) -> String {
    digest.as_ref().iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}
