//! The files of a thread in the store, by which it is seen that the thread has changed, and how.

use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::Result;

use crate::{file::AtPath, thread::shape::FILES};

/// The files that a thread's shape is made from, each as it is at one moment.
#[derive(Clone, PartialEq)]
pub struct Files(Vec<File>);

#[derive(Clone, PartialEq)]
struct File {
    path: PathBuf,
    /// Another file in the place of this one has another number.
    inode: u64,
    length: u64,
    changed: SystemTime,
}

impl Files {
    /// The files of the thread in `dir`.
    pub fn of(dir: &Path) -> Result<Files> {
        let mut files = Vec::new();
        let mut todo: Vec<PathBuf> = FILES.iter().map(|name| dir.join(name)).collect();
        while let Some(path) = todo.pop() {
            match fs::metadata(&path) {
                Ok(about) if about.is_dir() => {
                    for entry in fs::read_dir(&path).at(&path)? {
                        todo.push(entry.at(&path)?.path());
                    }
                }
                Ok(about) => files.push(File {
                    inode: about.ino(),
                    length: about.len(),
                    changed: about.modified().at(&path)?,
                    path,
                }),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).at(&path)?,
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Files(files))
    }

    /// The files that are longer in `later`, if nothing else is different there: they are only added to. None
    /// if something else is.
    pub fn longer_in(&self, later: &Files) -> Option<Vec<PathBuf>> {
        let mut longer = Vec::new();
        if self.0.len() != later.0.len() {
            return None;
        }
        for (file, now) in self.0.iter().zip(&later.0) {
            let is_longer = now.length > file.length;
            if file.path != now.path
                || file.inode != now.inode
                || !is_longer && (file.length, file.changed) != (now.length, now.changed)
            {
                return None;
            }
            if is_longer {
                longer.push(now.path.clone());
            }
        }
        Some(longer)
    }
}
