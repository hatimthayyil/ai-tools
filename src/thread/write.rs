//! Every write to a project's thread store: each kind of write is a value, applied to the
//! [`Store`] it writes.

use anyhow::{Result, bail};

use crate::thread::{
    record::{Key, Line, LineOp},
    store::{LINES, Store},
};

/// Writes the lines of thread `thread` that are not built yet, under its writer's lock. A key
/// beyond the thread's items is an error, and then nothing is written.
#[derive(Clone, Debug)]
pub struct PutLines {
    pub thread: String,
    pub lines: Vec<(Key, Line)>,
}

impl PutLines {
    /// Returns the line stored under each key, in the order given: the one written, or the one
    /// built before.
    pub fn apply(self, s: &Store) -> Result<Vec<Line>> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let snap = t.snapshot()?;
        let n = snap.len()?;
        let mut built = snap.all_lines()?;
        let mut ops = Vec::new();
        let mut stored = Vec::with_capacity(self.lines.len());
        for (key, line) in self.lines {
            if let Some(l) = built.get(&key) {
                stored.push(l.clone());
                continue;
            }
            if key.last >= n {
                bail!("Line {key} is beyond the thread: it holds {n} items.");
            }
            built.insert(key, line.clone());
            stored.push(line.clone());
            ops.push(LineOp::Put { key, line });
        }
        t.append(LINES, &ops)?;
        Ok(stored)
    }
}

/// Drops every line of thread `thread`.
#[derive(Clone, Debug)]
pub struct DropLines {
    pub thread: String,
}

impl DropLines {
    /// Returns how many lines it dropped.
    pub fn apply(self, s: &Store) -> Result<usize> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let n = t.snapshot()?.all_lines()?.len();
        if n > 0 {
            t.append(LINES, &[LineOp::Clear])?;
        }
        Ok(n)
    }
}

/// Drops the lines among `keys` of thread `thread` that are built.
#[derive(Clone, Debug)]
pub struct DropKeys {
    pub thread: String,
    pub keys: Vec<Key>,
}

impl DropKeys {
    /// Returns how many lines it dropped.
    pub fn apply(self, s: &Store) -> Result<usize> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let lines = t.snapshot()?.all_lines()?;
        let keys: Vec<Key> = self
            .keys
            .into_iter()
            .filter(|k| lines.contains_key(k))
            .collect();
        if !keys.is_empty() {
            t.append(LINES, &[LineOp::Drop { keys: keys.clone() }])?;
        }
        Ok(keys.len())
    }
}
