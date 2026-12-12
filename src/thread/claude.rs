//! The Claude Code adapter: tells where a session ran.

use std::{
    fs,
    io::{self, BufRead},
    path::{Path, PathBuf},
};

use serde_json::Value;

/// The name a binding gives Claude Code as its harness.
pub const HARNESS: &str = "claude";

/// The directory the session of the transcript at `path` ran in: the `cwd` of its first entry
/// that records one.
pub fn session_dir(path: &Path) -> Option<PathBuf> {
    let f = fs::File::open(path).ok()?;
    io::BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| {
            let v: Value = serde_json::from_str(&l).ok()?;
            v["cwd"]
                .as_str()
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
        })
}
