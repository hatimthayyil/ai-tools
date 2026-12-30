//! Blocks in a folder: a folder for each session, and in it a file for each version of a file, to whose end
//! blocks are added. It goes on in another file where something that has no record is behind the last
//! block: a server was ended as it wrote, or the store is an older copy. A block being a gzip file, `gzip` reads all of them as one. `README.md` beside this
//! file says so to who finds the folder.

use std::{
    fmt,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::api::SessionFile;

const README: &str = include_str!("README.md");

/// How much of a file's own name the name of its blocks' file has.
const NAME: usize = 80;

const TIME: &str = "%Y%m%dT%H%M%S%.6fZ";

pub struct Folder {
    path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    /// From the folder of the archive.
    file: String,
    at: u64,
    length: u64,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Location { file, at, length } = self;
        write!(f, "the block of {length} bytes at {at} in {file}")
    }
}

impl Location {
    fn end(&self) -> u64 {
        self.at + self.length
    }
}

/// The end of a file of blocks, open to be written to.
pub struct End {
    name: String,
    file: File,
}

impl Folder {
    pub fn at(path: PathBuf) -> Folder {
        Folder { path }
    }

    /// Writes `blocks` to the end of `to`, and tells where each is. They are on the disk then. If this
    /// fails, none is.
    pub fn append(&self, to: End, blocks: &[Vec<u8>]) -> Result<Vec<Location>> {
        let End {
            name,
            file: mut out,
        } = to;
        let path = self.path.join(&name);
        let cannot = || format!("Cannot write to {}", path.display());
        let start = out.metadata().with_context(cannot)?.len();
        let written = out
            .write_all(&blocks.concat())
            .and_then(|()| out.sync_all())
            // Its folder has its name.
            .and_then(|()| match start {
                0 => self.sync_folders(&path),
                _ => Ok(()),
            });
        if let Err(e) = written {
            // As the disk may be full. What cannot be taken back is as if the server had been ended here.
            let _ = match start {
                0 => fs::remove_file(&path),
                _ => out.set_len(start),
            };
            return Err(e).with_context(cannot);
        }
        let mut at = start;
        let locations = blocks.iter().map(|block| {
            let location = Location {
                file: name.clone(),
                at,
                length: block.len() as u64,
            };
            at = location.end();
            location
        });
        Ok(locations.collect())
    }

    /// The bytes of the block at `location`, compressed.
    pub fn read(&self, location: &Location) -> io::Result<Vec<u8>> {
        let length = usize::try_from(location.length).map_err(io::Error::other)?;
        let mut block = vec![0; length];
        File::open(self.path.join(&location.file))?.read_exact_at(&mut block, location.at)?;
        Ok(block)
    }

    /// The place behind the block at `last`; `None` if something is there. That stays. It is an error of
    /// the kind `UnexpectedEof` if the file ends before the block does.
    pub fn behind(&self, last: &Location) -> io::Result<Option<End>> {
        let file = OpenOptions::new()
            .append(true)
            .open(self.path.join(&last.file))?;
        let length = file.metadata()?.len();
        if length < last.end() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok((length == last.end()).then(|| End {
            name: last.file.clone(),
            file,
        }))
    }

    /// The start of a new file for blocks of a version of `file`. Its name has the time, so that it is
    /// none that another file had, also one that is gone from here and still in a backup.
    pub fn new_file(&self, file: &SessionFile, version: u64) -> Result<End> {
        let session = file.session.to_string();
        let folder = self.path.join(&session);
        let cannot = || format!("Cannot make a file in {}", folder.display());
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder)
            .with_context(cannot)?;
        let readme = self.path.join("README.md");
        if !readme.try_exists().with_context(cannot)? {
            fs::write(readme, README).with_context(cannot)?;
        }
        let name = format!(
            "{session}/{}.v{version}.{}.gz",
            readable(file.beside.as_deref()),
            Timestamp::now().strftime(TIME)
        );
        let made = OpenOptions::new()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(self.path.join(&name))
            .with_context(cannot)?;
        Ok(End { name, file: made })
    }

    /// Has the disk hold that the new file at `path` is there, and the folders that may be new with it.
    fn sync_folders(&self, path: &Path) -> io::Result<()> {
        let folders = path.ancestors().skip(1);
        // The session's, the archive's and the one that has that.
        for folder in folders.take(3) {
            File::open(folder)?.sync_all()?;
        }
        Ok(())
    }
}

/// What tells a person what a file is of: the end of its name, of characters that any file's name can have.
fn readable(name: Option<&str>) -> String {
    let Some(name) = name else {
        return "session".to_owned();
    };
    let last = name.rsplit('/').next().unwrap_or(name);
    let plain: Vec<char> = last
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .collect();
    plain[plain.len().saturating_sub(NAME)..].iter().collect()
}
