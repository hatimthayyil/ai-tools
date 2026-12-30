//! A file of text in gzip that grows at its end alone. What is added makes gzip members of its own, and
//! `gzip` reads all of them as one text.
//!
//! A member that [`Writer`] makes tells its length in its header, so that the last one is found without
//! decompressing those before it.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::unix::fs::FileExt,
};

use flate2::{Compression, GzBuilder, bufread::GzDecoder};

/// How much text a member holds before the next begins. A piece this long compresses about as well as
/// the whole, and is all that is lost where writing it is cut off.
const PIECE: usize = 1 << 20;

/// How each member's header begins, up to its length: that of gzip with the one extra field `ai`, which
/// holds four bytes. The four before the field are the time, which is not set.
const HEADER: [u8; 16] = [0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 255, 8, 0, b'a', b'i', 4, 0];
/// The bytes of the length that follows it.
const LENGTH: usize = 4;

/// `text` as one member.
pub fn member(text: &[u8]) -> io::Result<Vec<u8>> {
    let field = [&HEADER[12..], &[0; LENGTH]].concat();
    let mut member = GzBuilder::new()
        .extra(field)
        .write(Vec::new(), Compression::default());
    member.write_all(text)?;
    let mut member = member.finish()?;
    debug_assert!(member.starts_with(&HEADER));
    let length = u32::try_from(member.len()).map_err(io::Error::other)?;
    member[HEADER.len()..][..LENGTH].copy_from_slice(&length.to_le_bytes());
    Ok(member)
}

/// Adds text to the end of a file.
pub struct Writer<W> {
    file: W,
    text: Vec<u8>,
}

impl<W: Write> Writer<W> {
    pub fn new(file: W) -> Writer<W> {
        let text = Vec::new();
        Writer { file, text }
    }

    /// Adds `line`, which ends in its line break. No line is split between two members.
    pub fn add(&mut self, line: &[u8]) -> io::Result<()> {
        self.text.extend_from_slice(line);
        if self.text.len() >= PIECE {
            self.file.write_all(&member(&self.text)?)?;
            self.text.clear();
        }
        Ok(())
    }

    /// Writes what is left. Without it, the last lines are not in the file.
    pub fn finish(mut self) -> io::Result<()> {
        if !self.text.is_empty() {
            self.file.write_all(&member(&self.text)?)?;
        }
        Ok(())
    }
}

/// A place in a file, as it is and as its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub in_file: u64,
    /// From where the reader began.
    pub in_text: u64,
}

/// Reads the text of a file, also of a member that was cut off at the file's end, as far as it goes. Other
/// damage is an error.
pub struct Reader<'a> {
    member: Option<GzDecoder<BufReader<&'a File>>>,
    whole: Position,
    in_text: u64,
    is_cut_off: bool,
}

impl<'a> Reader<'a> {
    /// Reads from the member that begins at `from` on.
    pub fn new(mut file: &'a File, from: u64) -> io::Result<Reader<'a>> {
        file.seek(SeekFrom::Start(from))?;
        Ok(Reader {
            member: next_member(BufReader::new(file))?,
            whole: Position {
                in_file: from,
                in_text: 0,
            },
            in_text: 0,
            is_cut_off: false,
        })
    }

    /// The end of the last whole member, of those that were read past their end.
    pub fn whole(&self) -> Position {
        self.whole
    }

    /// Whether the text ended in a member that was cut off.
    pub fn is_cut_off(&self) -> bool {
        self.is_cut_off
    }
}

/// `None` at the end of the file.
fn next_member(mut file: BufReader<&File>) -> io::Result<Option<GzDecoder<BufReader<&File>>>> {
    Ok(match file.fill_buf()?.is_empty() {
        true => None,
        false => Some(GzDecoder::new(file)),
    })
}

impl Read for Reader<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if into.is_empty() {
            return Ok(0);
        }
        while let Some(member) = &mut self.member {
            match member.read(into) {
                Ok(0) => {}
                Ok(length) => {
                    self.in_text += length as u64;
                    return Ok(length);
                }
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.is_cut_off = true;
                    self.member = None;
                    break;
                }
                Err(e) => return Err(e),
            }
            self.whole = Position {
                in_file: member.get_mut().stream_position()?,
                in_text: self.in_text,
            };
            self.member = match self.member.take() {
                Some(member) => next_member(member.into_inner())?,
                None => None,
            };
        }
        Ok(0)
    }
}

/// Where the last whole member of `file` begins; 0 where it has none.
pub fn last_member(file: &File) -> io::Result<u64> {
    let end = file.metadata()?.len();
    let (mut last, mut at) = (0, 0);
    while at < end {
        let Some(length) = length(file, at)?.filter(|length| at + length <= end) else {
            break;
        };
        (last, at) = (at, at + length);
    }
    Ok(last)
}

/// How long the member at `at` is; `None` where it was cut off.
fn length(file: &File, at: u64) -> io::Result<Option<u64>> {
    let mut start = [0; HEADER.len() + LENGTH];
    match file.read_exact_at(&mut start, at) {
        Ok(()) => {
            if let Some(length) = start.strip_prefix(&HEADER)
                && let Ok(length) = length.try_into()
            {
                let length = u32::from_le_bytes(length);
                if (length as usize) < start.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a member of the gzip file says that it is shorter than its header",
                    ));
                }
                return Ok(Some(length.into()));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
        Err(e) => return Err(e),
    }
    // Of another program, as after a repair by hand.
    let mut from = file;
    from.seek(SeekFrom::Start(at))?;
    let mut member = GzDecoder::new(BufReader::new(from));
    match io::copy(&mut member, &mut io::sink()) {
        Ok(_) => Ok(Some(member.get_mut().stream_position()? - at)),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}
