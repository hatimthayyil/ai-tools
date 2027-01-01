use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};

use axum::http::{Method, StatusCode};
use ring::digest::{Context, SHA256};
use serde::Serialize;

use super::{Client, Compared, Error, read};
use crate::api::{self, HarnessFile, Ingested, NewBytes, Newest, hex};

/// How many bytes of a file are sent at once, and the rest of the line that they end in.
const PIECE: u64 = 16 << 20;

impl Client {
    /// Has the server read what `file`, the file of a session, gained since it was last read, up to its
    /// last whole line, and no further than the byte `end`. Of a file that did not grow nothing is read,
    /// unless all of it is to be `compared`. What is read before the last piece of a long file is
    /// recorded, whatever comes of the rest, and it is safe to ask again. `limit` is for each request.
    pub fn ingest(
        &self,
        file: &HarnessFile,
        end: Option<u64>,
        compared: Compared,
        limit: Duration,
    ) -> Result<Ingested, Error> {
        let path = Path::new(&file.path);
        let unreadable = |cause| Error::FileUnreadable {
            file: path.to_owned(),
            cause,
        };
        let mut done = Ingested::default();
        loop {
            // The file is read after this, so what it lacks of what was read its harness took away.
            let api::Read { newest } = self.get(&at(file), limit)?;
            let unread = Unread::open(path, newest.as_ref(), compared).map_err(unreadable)?;
            let Some(mut unread) = unread else {
                return Err(Error::OtherFile(path.to_owned()));
            };
            loop {
                done.to = unread.at;
                let (bytes, completes) = unread.piece(end).map_err(unreadable)?;
                if bytes.is_empty() {
                    return Ok(done);
                }
                let new = NewBytes {
                    harness: file.harness.clone(),
                    key: file.key.clone(),
                    path: file.path.clone(),
                    from: done.to,
                    completes,
                };
                let content_type = "application/octet-stream";
                let (status, body) =
                    self.exchange_as(content_type, Method::POST, &at(&new), bytes, limit)?;
                if status == StatusCode::CONFLICT {
                    // Another client had it read on meanwhile.
                    break;
                }
                done = done.and(read(status, &body)?);
                if completes {
                    return Ok(done);
                }
            }
        }
    }
}

/// The path of ingest, with a query.
fn at(query: &impl Serialize) -> String {
    let query = serde_urlencoded::to_string(query).expect("it is names and numbers");
    format!("{}?{query}", api::INGEST)
}

/// The rest of a file, from the byte `at` on, where a line starts.
struct Unread {
    file: BufReader<File>,
    at: u64,
}

impl Unread {
    /// What the file at `path` has behind `newest`, which was read of it; `None` if it does not go on from
    /// that, as far as it is `compared`.
    fn open(
        path: &Path,
        newest: Option<&Newest>,
        compared: Compared,
    ) -> io::Result<Option<Unread>> {
        let mut file = BufReader::with_capacity(1 << 16, File::open(path)?);
        let Some(newest) = newest else {
            return Ok(Some(Unread { file, at: 0 }));
        };
        let at = newest.version.length;
        let is_as_long = file.get_ref().metadata()?.len() == at;
        if !is_as_long || compared == Compared::Whole {
            let (start, known) = compared.part(newest);
            file.seek(SeekFrom::Start(start))?;
            let mut its = Context::new(&SHA256);
            let mut before = file.by_ref().take(at - start);
            loop {
                let some = before.fill_buf()?;
                if some.is_empty() {
                    break;
                }
                its.update(some);
                let taken = some.len();
                before.consume(taken);
            }
            // A file that ends before `at` has another hash too.
            if hex(&its.finish()) != known {
                return Ok(None);
            }
        } else {
            file.seek(SeekFrom::Start(at))?;
        }
        Ok(Some(Unread { file, at }))
    }

    /// [`piece`] of it, which ends before `end`.
    fn piece(&mut self, end: Option<u64>) -> io::Result<(Vec<u8>, bool)> {
        let left = end.map_or(u64::MAX, |end| end.saturating_sub(self.at));
        let (bytes, is_last) = piece(&mut self.file.by_ref().take(left), PIECE)?;
        self.at += bytes.len() as u64;
        Ok((bytes, is_last))
    }
}

/// The next whole lines of `file`, `size` bytes and the rest of the line that those end in, and whether
/// they are the last that it has now. If so, `file` is not to be read on: it may be past the start of a
/// line that its harness was writing, which then is not among them.
fn piece(file: &mut impl BufRead, size: u64) -> io::Result<(Vec<u8>, bool)> {
    let ends_line = |bytes: &[u8]| bytes.last() == Some(&b'\n');
    let mut bytes = Vec::new();
    file.by_ref().take(size).read_to_end(&mut bytes)?;
    let mut is_last = (bytes.len() as u64) < size;
    if !is_last {
        if !ends_line(&bytes) {
            file.read_until(b'\n', &mut bytes)?;
        }
        is_last = !ends_line(&bytes) || file.fill_buf()?.is_empty();
    }
    let whole = bytes.iter().rposition(|byte| *byte == b'\n');
    bytes.truncate(whole.map_or(0, |at| at + 1));
    Ok((bytes, is_last))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file whose harness has written `text` up to the byte `written` when a reader first comes to its
    /// end, and all of it once the reader has met that end `ends` times.
    struct Growing<'a> {
        text: &'a [u8],
        at: usize,
        written: usize,
        ends: u32,
    }

    impl Read for Growing<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            if self.at == self.written && self.ends > 0 {
                self.ends -= 1;
                return Ok(0);
            }
            let end = match self.at < self.written {
                true => self.written,
                false => self.text.len(),
            };
            let count = (&self.text[self.at..end]).read(into)?;
            self.at += count;
            Ok(count)
        }
    }

    #[test]
    fn what_is_read_of_a_file_as_it_grows_is_its_lines_with_none_left_out() {
        let text = b"a\nbb\n\ncccccc\nd\neeee\nf\n";
        for (written, ends) in (0..=text.len()).flat_map(|at| (1..4).map(move |ends| (at, ends))) {
            for size in 1..8 {
                let mut file = BufReader::new(Growing {
                    text,
                    at: 0,
                    written,
                    ends,
                });
                let mut read = Vec::new();
                loop {
                    let (bytes, is_last) = piece(&mut file, size).unwrap();
                    read.extend(bytes);
                    assert!(text.starts_with(&read), "{written} {ends} {size}");
                    assert!(read.is_empty() || read.ends_with(b"\n"));
                    if is_last {
                        break;
                    }
                }
            }
        }
    }
}
