//! A session's files as a thread reads them, and what the thread records of them: each file's
//! versions, each the machine, the path, and the length and SHA-256 of the bytes read, which
//! find those bytes again in the file or in the machine's backup.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use ring::digest::{self, SHA256};

use crate::{
    backup::read::{Backup, Want},
    file::{self, AtPath, hex, human, pretty},
    harness::Harness,
    jsonl,
    settings_file::Homes,
    thread::{
        record::Pointer,
        store::{unknown, unreadable},
    },
};

/// `p` where it really sits: its folder's links resolved. While its folder doesn't exist, `p`
/// as given, made absolute.
pub fn real(p: &Path) -> PathBuf {
    let resolved = p
        .parent()
        .and_then(|d| fs::canonicalize(d).ok())
        .zip(p.file_name())
        .map(|(d, n)| d.join(n));
    resolved.unwrap_or_else(|| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()))
}

/// One version of a file a thread read: the bytes it read from the file's start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub harness: String,
    pub session: String,
    /// The machine, where the file really sits on it, and the bytes' length and SHA-256.
    pub read: Want,
}

/// The versions the records `pointers` of thread `thread` make, in the order each began: a
/// record from 0 begins one, and each later record of its file says what it grew to. A version
/// of no bytes holds nothing, and the one that begins next takes its place.
pub(super) fn versions(thread: &str, pointers: Vec<Pointer>) -> Result<Vec<Version>> {
    let mut out: Vec<Version> = Vec::new();
    let mut newest: HashMap<(String, String, PathBuf), usize> = HashMap::new();
    for (i, p) in pointers.into_iter().enumerate() {
        let file = (p.harness.clone(), p.host.clone(), p.path.clone());
        let before = newest.get(&file).copied();
        if p.from != 0 {
            let Some(v) = before.map(|at| &mut out[at]) else {
                bail!(
                    "Thread {thread}: source record {} goes on from byte {} of {}, which no \
                     record before it began.",
                    i + 1,
                    p.from,
                    pretty(&p.path)
                );
            };
            if p.from != v.read.len || p.session != v.session {
                bail!(
                    "Thread {thread}: source record {} goes on from byte {} of {}, which the \
                     record before it of session {} ends at {}.",
                    i + 1,
                    p.from,
                    pretty(&p.path),
                    v.session,
                    v.read.len
                );
            }
            v.read.len = p.len;
            v.read.sha256 = p.sha256;
            v.read.at = p.at;
            continue;
        }
        let version = Version {
            harness: p.harness,
            session: p.session,
            read: Want {
                host: p.host,
                path: p.path,
                len: p.len,
                sha256: p.sha256,
                at: p.at,
            },
        };
        match before.filter(|&at| out[at].read.len == 0) {
            Some(at) => out[at] = version,
            None => {
                newest.insert(file, out.len());
                out.push(version);
            }
        }
    }
    Ok(out)
}

/// The versions the source records `sources`, a `sources.jsonl`'s bytes, of thread `thread`
/// make.
pub(super) fn decode(thread: &str, sources: &[u8]) -> Result<Vec<Version>> {
    let mut pointers = Vec::new();
    for (i, l) in jsonl::lines(sources).enumerate() {
        pointers.push(
            jsonl::decode(l)
                .map_err(|e| unreadable(thread, &format!("source record {}", i + 1), e))?,
        );
    }
    versions(thread, pointers)
}

/// Whether `bytes`, a file from its start, begin with what `old` tells of, and the SHA-256 of
/// all of them, each byte hashed once.
pub(super) fn hashes(bytes: &[u8], old: Option<&Want>) -> (bool, String) {
    let mut all = digest::Context::new(&SHA256);
    let kept = old
        .and_then(|w| usize::try_from(w.len).ok())
        .filter(|&n| n <= bytes.len());
    let begins = match (old, kept) {
        (Some(w), Some(n)) => {
            all.update(&bytes[..n]);
            let begins = hex(all.clone().finish().as_ref()) == w.sha256;
            all.update(&bytes[n..]);
            begins
        }
        _ => {
            all.update(bytes);
            false
        }
    };
    (begins, hex(all.finish().as_ref()))
}

/// Whether the harness of `v`'s session rewrites its file in place by design rather than only
/// appending to it: such a file holds what the thread read of it while it is there. An error
/// naming the file for a harness ai does not know, whose files no thread reads.
pub fn rewritten(v: &Version) -> Result<bool> {
    let harness = v.harness.parse::<Harness>().map_err(|_| {
        unknown(
            &format!("The source record of {}", pretty(&v.read.path)),
            &format!("the harness '{}'", v.harness),
        )
    })?;
    Ok(harness.adapter().rewrites(&v.read.path))
}

/// Whether the file of `v`, the newest version of it, on this machine holds what the thread
/// read of it: one its harness rewrites ([`rewritten`]) while it is there, any other while it
/// begins with every byte the thread read.
pub fn holds(v: &Version) -> Result<bool> {
    match rewritten(v)? {
        true => v.read.path.try_exists().at(&v.read.path),
        false => v.read.live(),
    }
}

/// Of `versions`, one session's, the newest version of each file on the machine `host` that the
/// file no longer [`holds`]. A version that read nothing is held by any file.
pub fn damaged<'a>(versions: &[&'a Version], host: &str) -> Result<Vec<&'a Version>> {
    let mut newest: BTreeMap<&Path, &Version> = BTreeMap::new();
    for v in versions.iter().filter(|v| v.read.host == host) {
        newest.insert(&v.read.path, v);
    }
    let mut out = Vec::new();
    for v in newest.into_values() {
        if v.read.len > 0 && !holds(v)? {
            out.push(v);
        }
    }
    Ok(out)
}

/// Files read back from the backup.
pub struct Fetched<'a> {
    /// Each file's path, and its bytes, whole.
    pub files: Vec<(&'a Path, Vec<u8>)>,
    /// What to tell of the backup itself ([`Backup::passed`]).
    pub passed: Vec<String>,
}

/// What the thread read of each file of `damaged`, from the newest snapshot on the machine
/// `host` that begins with it, whole; an error saying why if the backup can't give one.
pub fn fetch<'a>(homes: &Homes, host: &str, damaged: &[&'a Version]) -> Result<Fetched<'a>> {
    let Some(mut backup) = Backup::open(homes, host)? else {
        bail!("there is no backup to bring it back from: `ai backup run` makes one");
    };
    let mut files = Vec::new();
    for v in damaged {
        match backup.fetch(&v.read)? {
            Some((bytes, _)) => files.push((v.read.path.as_path(), bytes)),
            None => bail!(
                "the backup does not hold the {} this thread read of {}",
                human(v.read.len),
                pretty(&v.read.path)
            ),
        }
    }
    Ok(Fetched {
        files,
        passed: backup.passed().to_vec(),
    })
}

/// What [`restore`] did.
pub struct Restored {
    /// Each file set aside, with where it went.
    pub aside: Vec<(PathBuf, PathBuf)>,
    /// How many files it put back.
    pub files: usize,
    /// What to tell of the backup itself ([`Backup::passed`]).
    pub passed: Vec<String>,
}

/// The files of `damaged`, versions [`damaged`] found on the machine `host`, put back from the
/// backup ([`fetch`]). Every file is fetched before any moves. One still there is first renamed
/// aside, its name with `.damaged` added, so nothing is overwritten.
pub fn restore(homes: &Homes, host: &str, damaged: &[&Version]) -> Result<Restored> {
    let Fetched { files, passed } = fetch(homes, host, damaged)?;
    let mut aside = Vec::new();
    for (path, _) in &files {
        if fs::symlink_metadata(path).is_ok() {
            let mut to = path.as_os_str().to_owned();
            to.push(".damaged");
            let to = PathBuf::from(to);
            file::rename_new(path, &to).at(path)?;
            aside.push((path.to_path_buf(), to));
        }
    }
    for (path, bytes) in &files {
        let dir = path.parent().context("A transcript needs a folder.")?;
        fs::create_dir_all(dir).at(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).at(dir)?;
        io::Write::write_all(&mut tmp, bytes).at(tmp.path())?;
        tmp.as_file().sync_all().at(tmp.path())?;
        let (_, at) = tmp.keep().map_err(|e| e.error).at(dir)?;
        if let Err(e) = file::rename_new(&at, path) {
            let _ = fs::remove_file(&at);
            return Err(e).at(path);
        }
    }
    Ok(Restored {
        aside,
        files: files.len(),
        passed,
    })
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::error;

    fn version(harness: &str, path: &str) -> Version {
        Version {
            harness: harness.into(),
            session: "s-1".into(),
            read: Want {
                host: "here".into(),
                path: path.into(),
                len: 0,
                sha256: String::new(),
                at: Timestamp::UNIX_EPOCH,
            },
        }
    }

    #[test]
    fn rewritten_names_the_file_of_a_record_whose_harness_ai_does_not_know() {
        let meta = "/c/projects/-p/s-1/subagents/agent-a.meta.json";
        assert!(rewritten(&version("claude", meta)).unwrap());
        assert!(!rewritten(&version("claude", "/c/projects/-p/s-1.jsonl")).unwrap());
        let e = rewritten(&version("gemini", "/out/p-1.jsonl")).unwrap_err();
        assert_eq!(
            error::line(&e),
            "The source record of /out/p-1.jsonl holds the harness 'gemini', which this ai does \
             not know: a newer ai may have written it, or the record is corrupt."
        );
    }
}
