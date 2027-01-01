//! The agent harnesses ai works with, Claude Code, Codex and Pi. [`Harness`] is which one, and
//! [`Adapter`] is everything ai asks of one: the variables it sets in the sessions it runs, where
//! it keeps their transcripts and how to read them, which of its sessions run and what they are
//! named, through its [`Launcher`] if ai can run its sessions, how it starts and resumes one,
//! through its [`Wire`] if ai can converse with a session of it, what the two say to each other,
//! and through its [`Hook`] if ai answers its hooks, how their input is read and their answer
//! written ([`hook`]). Each harness answers in its own module.
//! [`detect`] tells which harness's session runs this process, from what each reads of the
//! environment.

mod claude;
pub(crate) mod codex;
pub mod hook;
mod notes;
mod pi;
pub mod wire;

use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    str::FromStr,
};

use anyhow::{Context, Result, bail, ensure};
use jiff::Timestamp;

use self::{claude::Claude, codex::Codex, hook::Hook, pi::Pi, wire::Wire};
use crate::thread::model::{Entry, Item, Reading, Transcript};
#[cfg(test)]
use crate::thread::model::{Says, What};

/// A harness ai knows. Bindings, source records and the command line name it by
/// [`Harness::name`], and a name parses back into it. What ai asks of it, its
/// [`Harness::adapter`] answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harness {
    /// Claude Code, `claude`.
    Claude,
    /// OpenAI's Codex CLI, `codex`.
    Codex,
    /// Pi, `pi`.
    Pi,
}

impl Harness {
    /// Every harness, in the order they are asked and listed.
    pub(crate) const ALL: [Harness; 3] = [Harness::Claude, Harness::Codex, Harness::Pi];

    /// Its name in the store and on the command line.
    pub const fn name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Pi => "pi",
        }
    }

    /// The name of every harness, as a sentence lists them: `claude, codex or pi`.
    pub fn names() -> String {
        let names = Harness::ALL.map(Harness::name);
        match names.split_last() {
            Some((last, [])) => last.to_string(),
            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
            None => String::new(),
        }
    }

    /// Every harness whose sessions ai can start and resume, in the order of [`Harness::ALL`].
    pub(crate) fn runnable() -> Vec<Harness> {
        Harness::ALL
            .into_iter()
            .filter(|h| h.adapter().launcher().is_some())
            .collect()
    }

    /// What answers for it: the one place a harness is matched to its module.
    pub fn adapter(self) -> &'static dyn Adapter {
        match self {
            Harness::Claude => &Claude,
            Harness::Codex => &Codex,
            Harness::Pi => &Pi,
        }
    }
}

/// A harness prints as its name.
impl fmt::Display for Harness {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The harness of that name; an error that lists the name of every harness otherwise.
impl FromStr for Harness {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> Result<Harness> {
        match Harness::ALL.into_iter().find(|h| h.name() == name) {
            Some(h) => Ok(h),
            None => bail!("'{name}' is not a harness ai knows: {}.", Harness::names()),
        }
    }
}

/// Everything ai asks of a harness. None of it has a default: a harness states every answer.
/// An answer learns of the process ai runs in only from its arguments: the environment through an
/// [`Env`], a folder as a path. A program an answer runs, or returns the [`Command`] of, is the
/// exception: it inherits the environment of ai itself, changed only where the answer says.
pub trait Adapter {
    /// Whether the environment, read through `var`, says this process runs under it.
    fn present(&self, var: Env) -> bool;

    /// The id of its session that runs this process, read through `var`.
    fn session(&self, var: Env) -> Option<String>;

    /// The variable [`Adapter::session`] reads the id from.
    fn session_var(&self) -> &'static str;

    /// The transcript of `session` under the folder `var` names for the harness, one started in
    /// `cwd` first; `None` when there is none.
    fn transcript(&self, var: Env, session: &str, cwd: &Path) -> Option<PathBuf>;

    /// Why `ai thread attach` refuses `session`, named by hand with `--session`, when
    /// [`Adapter::transcript`] finds no file of it: where it looked, and that `--transcript`
    /// names the file. `None` for a harness whose session is attached before it writes its
    /// transcript, as the Claude Code plugin attaches one at its start.
    fn unfound(&self, var: Env, session: &str, cwd: &Path) -> Option<String>;

    /// The model the session of the transcript at `path` last answered with; `None` when the
    /// transcript does not tell.
    fn model(&self, path: &Path) -> Option<String>;

    /// The configuration folder that holds the transcript at `transcript`, as the path names it;
    /// `None` when the path does not tell.
    fn config_of(&self, transcript: &Path) -> Option<PathBuf>;

    /// The session's transcript at `path` and the files that go with it, read into the neutral
    /// model; empty while neither is there. While the transcript is not there and files that go
    /// with it are, it holds those files and the subagents among them, and no item of the
    /// session's own. A last line without its newline is still being written, and is left for the
    /// next read.
    fn read(&self, session: &str, path: &Path) -> Result<Transcript>;

    /// The items of the session's own transcript file at `path`, and of no file that goes with
    /// it; an error while there is no file.
    fn items(&self, session: &str, path: &Path) -> Result<Vec<Item>>;

    /// Every entry of the session file at `path`, one of the harness's session or subagent files,
    /// that starts at byte `from` or after it: 0 for the whole file, and [`Reading::next`] of the
    /// read before for what was written since. A read from a later byte gives the same entries as
    /// one of the whole file gives from there on.
    ///
    /// Nothing the file holds is an error: what the reader does not know is handed over as unknown,
    /// and the file of any version of the harness is read. It is an error when there is no file,
    /// and when no line of it starts at `from`, as the file is then not the one read before.
    fn entries(&self, path: &Path, from: u64) -> Result<Reading>;

    /// The entries of `bytes`, whole lines of such a file from its byte `from` on, as [`Adapter::entries`]
    /// gives them. `first` is the first line of the file.
    fn entries_of(&self, first: &[u8], bytes: &[u8], from: u64) -> Vec<Entry>;

    /// An error unless `first`, the first line of the file at `path`, is that of a file of `session`, and of
    /// one that the harness only appends to from now on, as far as the harness can tell of any file that
    /// [`Adapter::entries`] reads.
    fn check(&self, session: &str, path: &Path, first: &[u8]) -> Result<()>;

    /// Whether the harness rewrites its session file at `path` in place by design, rather than
    /// only appending to it.
    fn rewrites(&self, path: &Path) -> bool;

    /// The sessions the one of the transcript at `path` went on in: the harness began each from
    /// the whole conversation, for the user to go on in. The end of the transcript says so, as the
    /// harness writes it just before the new session starts; the session itself may be resumed
    /// after, and go on too. None for a copy made beside the session, and when the end does not
    /// tell.
    fn went_on_in(&self, path: &Path) -> Vec<Onward>;

    /// How ai names its sessions; `None` for a harness whose sessions ai gives no name.
    fn naming(&self) -> Option<&dyn Naming>;

    /// Its sessions that run on this machine, by id, each with its name if the harness tells
    /// one. The harness is asked under ai's own environment, which `var` reads, and under each
    /// of `configs`, the configuration folders its sessions were started under.
    fn running(&self, var: Env, configs: &[PathBuf]) -> Result<BTreeMap<String, Option<String>>>;

    /// The folder the session of the transcript at `path` ran in, as the transcript records it;
    /// `None` when it records none.
    fn ran_in(&self, path: &Path) -> Result<Option<PathBuf>>;

    /// The folder a session began in, as `lines`, the first whole lines of its file, record it; `None`
    /// when they record none.
    fn began_in(&self, lines: &[u8]) -> Option<PathBuf>;

    /// How ai starts and resumes its sessions; `None` for a harness whose sessions ai can neither
    /// start nor resume, so that a command refuses one before it changes anything.
    fn launcher(&self) -> Option<&dyn Launcher>;

    /// What passes between ai and one process of it that ai converses with, from its start to its
    /// end; `None` for a harness ai cannot converse with.
    fn wire(&self) -> Option<Box<dyn Wire>>;

    /// How `ai thread hook` reads its hooks' input and answers them; `None` for a harness whose
    /// hooks ai does not answer.
    fn hook(&self) -> Option<&dyn Hook>;

    /// Tells the words of another agent from what the harness put around them in `message`, a message
    /// from an agent as the store keeps it. A reader wants the words; the rest is for the model.
    fn open(&self, message: &str) -> Framed;
}

/// A message from another agent, opened by the harness that brought it ([`Adapter::open`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Framed {
    /// What the harness says of it.
    pub notice: Option<String>,
    /// The agent's words.
    pub body: String,
}

impl Framed {
    /// A message that the harness put nothing around.
    pub fn bare(message: &str) -> Framed {
        Framed {
            notice: None,
            body: message.into(),
        }
    }
}

/// A session another one went on in ([`Adapter::went_on_in`]).
pub struct Onward {
    pub session: String,
    /// Where its transcript is, or will be.
    pub transcript: PathBuf,
    /// When the other one went on in it, when its transcript tells.
    pub at: Option<Timestamp>,
}

/// How a harness reads the environment: a variable's value by its name, `None` when it is unset.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The session that runs this process, as the environment tells it through `var`: the one
/// harness that names a session ([`Adapter::session`]), with the session's id; `None` when no
/// harness names one. When more than one does, as when a session of one harness is started
/// inside a session of another, nothing tells which of them runs this process, and that is the
/// error.
pub fn detect(var: Env) -> Result<Option<(Harness, String)>, Several> {
    let mut named: Vec<(Harness, String)> = Harness::ALL
        .into_iter()
        .filter_map(|h| Some((h, h.adapter().session(var)?)))
        .collect();
    match named.len() {
        0 | 1 => Ok(named.pop()),
        _ => Err(Several(named.into_iter().map(|(h, _)| h).collect())),
    }
}

/// Takes from the environment, through `var`, what is asked where no environment is at hand, as where an error
/// is made: whether this process runs in a session of Codex. For the start of the program, once.
pub fn start(var: Env) {
    codex::rules::take_session(var);
}

/// The harnesses whose sessions the environment names at once, more than one: why [`detect`]
/// tells no session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Several(Vec<Harness>);

impl Several {
    /// The harnesses, in the order of [`Harness::ALL`].
    pub fn harnesses(&self) -> &[Harness] {
        &self.0
    }
}

/// It prints as a sentence: the variables that are set, and what they leave untold.
impl fmt::Display for Several {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let vars: Vec<&str> = self.0.iter().map(|h| h.adapter().session_var()).collect();
        let (set, other) = match &vars[..] {
            [one, two] => (format!("Both {one} and {two} are"), "the other's"),
            [rest @ .., last] => (
                format!("{} and {last} are all", rest.join(", ")),
                "another's",
            ),
            [] => ("No variable is".into(), "another's"),
        };
        write!(
            f,
            "{set} set, as when one harness's session is started inside {other}, so ai cannot \
             tell which session runs this command."
        )
    }
}

impl std::error::Error for Several {}

/// How ai names the sessions of a harness whose sessions it names. A session goes by its thread's
/// address, the name other sessions send it messages by: one ai starts or resumes is given it
/// ([`Launch::name`]), and one that runs keeps the name it has until the user names it again.
pub trait Naming {
    /// `address` as the name of a session; an error if the harness would cut it.
    fn name<'a>(&self, address: &'a str) -> Result<&'a str>;

    /// What the user types in a running session of the harness to name it `address`.
    fn renaming(&self, address: &str) -> String;
}

/// How ai starts and resumes the sessions of a harness whose sessions it can run. Neither
/// answer changes anything: the command it returns does, once it runs.
pub trait Launcher {
    /// A new session as `launch` says, about to run, its transcript under the folder `var` names
    /// for the harness.
    fn start(&self, var: Env, launch: &Launch) -> Result<Start>;

    /// The command that runs `session` again, as `launch` says.
    fn resume(&self, session: &str, launch: &Launch) -> Result<Command>;
}

/// How a thread's session runs, new or resumed.
pub struct Launch<'a> {
    /// The folder it runs in.
    pub dir: &'a Path,
    /// Its name, as [`Naming::name`] gave it; `None` for a harness whose sessions ai gives no
    /// name.
    pub name: Option<&'a str>,
    /// The thread's instructions, added to the harness's own.
    pub instructions: Option<&'a str>,
    /// The user's arguments for the harness, last, so that theirs win.
    pub args: &'a [String],
    /// The folder for its temporary files; `None` leaves them where its environment says.
    pub tmp: Option<&'a Path>,
}

/// A session about to run: the command that runs it, and the session to attach before it does.
pub struct Start {
    pub command: Command,
    pub session: Started,
}

/// A new session as its harness makes it known: its id, and the transcript it is written to when
/// the harness tells the path before it writes the file; `None` for a harness that names it only
/// once the session has begun, whose hooks then name it ([`hook::Event::transcript`]).
pub struct Started {
    pub session: String,
    pub transcript: Option<PathBuf>,
}

/// Reads the file at `path` into `files`, by its path in `parent`; a folder, when
/// `allow_directory`, with every file under it. Nothing at `path` adds nothing, and neither does a
/// link that `link`, asked for each, answers it has read itself. Another link, or a folder where
/// it is not allowed, is an error: a session's files are its harness's own.
fn capture_at(
    path: &Path,
    parent: &Path,
    files: &mut BTreeMap<PathBuf, Vec<u8>>,
    allow_directory: bool,
    link: &mut dyn FnMut(&Path) -> Result<bool>,
) -> Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot inspect {}.", path.display()));
        }
    };
    if meta.is_symlink() {
        if link(path)? {
            return Ok(());
        }
        bail!(
            "A session's file must be a regular file, not a symbolic link: {}.",
            path.display()
        );
    }
    if meta.is_dir() {
        if !allow_directory {
            bail!("A transcript must be a regular file: {}.", path.display());
        }
        for entry in
            fs::read_dir(path).with_context(|| format!("Cannot read {}.", path.display()))?
        {
            capture_at(&entry?.path(), parent, files, true, link)?;
        }
    } else if meta.is_file() {
        let relative = path.strip_prefix(parent)?.to_path_buf();
        relative
            .to_str()
            .context("A source file name is not UTF-8.")?;
        let bytes = fs::read(path).with_context(|| format!("Cannot read {}.", path.display()))?;
        files.insert(relative, bytes);
    } else {
        bail!(
            "A session's file must be a regular file: {}.",
            path.display()
        );
    }
    Ok(())
}

/// `bytes` up to its last newline: a last line without one is still being written.
fn whole(bytes: &[u8]) -> &[u8] {
    &bytes[..crate::jsonl::complete(bytes)]
}

/// The entries of the session file at `path` from byte `from` on, as [`Adapter::entries`] gives
/// them. `parse` makes them: of the file's first line, empty while it is not whole, of the whole
/// lines from `from` on, and of `from`.
fn read_on(path: &Path, from: u64, parse: fn(&[u8], &[u8], u64) -> Vec<Entry>) -> Result<Reading> {
    let cannot = || format!("Cannot read {}.", path.display());
    let mut file = BufReader::new(File::open(path).with_context(cannot)?);
    let mut first = Vec::new();
    if from > 0 {
        file.read_until(b'\n', &mut first).with_context(cannot)?;
        file.seek(SeekFrom::Start(from - 1)).with_context(cannot)?;
        let mut before = Vec::new();
        file.by_ref()
            .take(1)
            .read_to_end(&mut before)
            .with_context(cannot)?;
        ensure!(
            before == b"\n",
            "No line of {} starts at byte {from}, so it is not the file that was read up to there.",
            path.display()
        );
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).with_context(cannot)?;
    bytes.truncate(whole(&bytes).len());
    if from == 0 {
        first = first_line(&bytes).to_vec();
    }
    Ok(Reading {
        entries: parse(&first, &bytes, from),
        next: from + bytes.len() as u64,
    })
}

/// The first line of `bytes`, whole lines, with its newline; empty when there is none.
fn first_line(bytes: &[u8]) -> &[u8] {
    &bytes[..memchr::memchr(b'\n', bytes).map_or(0, |i| i + 1)]
}

/// Each of the whole lines `bytes` without its newline, with the byte of the file it starts at:
/// `bytes` starts at `from`.
fn lines(bytes: &[u8], from: u64) -> impl Iterator<Item = (u64, &[u8])> {
    crate::jsonl::lines(bytes).scan(from, |at, line| {
        let offset = *at;
        *at += line.len() as u64 + 1;
        Some((offset, line))
    })
}

/// How far back from a transcript's end [`last_model`] looks first, and how much of it [`tail`]
/// reads.
const TAIL: u64 = 64 << 10;

/// The whole lines at the end of the transcript at `path`, at most [`TAIL`] bytes; `None` when it
/// cannot be read.
fn tail(path: &Path) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let start = f.metadata().ok()?.len().saturating_sub(TAIL);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    f.take(TAIL).read_to_end(&mut bytes).ok()?;
    bytes.truncate(whole(&bytes).len());
    if start > 0 {
        let first = memchr::memchr(b'\n', &bytes).map_or(bytes.len(), |i| i + 1);
        bytes.drain(..first);
    }
    Some(bytes)
}

/// The model of the last line of the transcript at `path` that holds `needle`, at `pointer` in
/// that line; lines without one are passed over. It reads the file from its end, further back
/// each time it finds none.
fn last_model(path: &Path, needle: &str, pointer: &str) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut size = TAIL;
    loop {
        let start = len.saturating_sub(size);
        f.seek(SeekFrom::Start(start)).ok()?;
        let mut buf = Vec::new();
        (&mut f).take(len - start).read_to_end(&mut buf).ok()?;
        let floor = if start == 0 {
            0
        } else {
            memchr::memchr(b'\n', &buf).map_or(buf.len(), |i| i + 1)
        };
        let mut end = buf.len();
        while let Some(i) = memchr::memmem::rfind(&buf[floor..end], needle.as_bytes()) {
            let i = floor + i;
            let from = memchr::memrchr(b'\n', &buf[..i]).map_or(0, |p| p + 1);
            let to = memchr::memchr(b'\n', &buf[i..]).map_or(buf.len(), |p| i + p);
            let model = serde_json::from_slice::<serde_json::Value>(&buf[from..to])
                .ok()
                .and_then(|v| v.pointer(pointer)?.as_str().map(str::to_owned))
                .filter(|m| !m.is_empty() && !m.starts_with('<'));
            if model.is_some() {
                return model;
            }
            end = from;
        }
        if start == 0 {
            return None;
        }
        size *= 16;
    }
}

/// Checks that the session file at `path` is handed over whole, byte for byte, and that a read from
/// any of its lines on gives the entries that a read of the whole file gives from there on. Gives
/// those of the whole file.
#[cfg(test)]
fn reads_on(harness: Harness, path: &Path) -> Vec<Entry> {
    let name = path.display();
    let bytes = fs::read(path).unwrap();
    let whole = whole(&bytes);
    let read = |from: u64| harness.adapter().entries(path, from).unwrap();
    let all = read(0);
    assert_eq!(all.next as usize, whole.len(), "{name}");
    let lines = all.entries.iter().flat_map(|e| [&e.line[..], b"\n"]);
    assert_eq!(lines.collect::<Vec<_>>().concat(), whole, "{name}");
    for (n, entry) in all.entries.iter().enumerate() {
        let on = read(entry.offset);
        assert_eq!(on.entries, all.entries[n..], "{name}, from entry {n}");
        assert_eq!(on.next, all.next);
        let is_unknown =
            entry.says == Says::Unknown || entry.parts().iter().any(|p| p.what == What::Unknown);
        assert!(
            !is_unknown || !entry.unknown.is_empty(),
            "{name}, entry {n}"
        );
    }
    assert_eq!(read(all.next).entries, []);
    all.entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_parse_back_into_their_harness() {
        for h in Harness::ALL {
            assert_eq!(h.name().parse::<Harness>().unwrap(), h);
            assert_eq!(h.to_string(), h.name());
        }
        assert_eq!(
            "gemini".parse::<Harness>().unwrap_err().to_string(),
            "'gemini' is not a harness ai knows: claude, codex or pi."
        );
    }

    #[test]
    fn the_session_is_the_one_the_environment_names_and_none_when_it_names_two() {
        let detect = |pairs: &[(&str, &str)]| {
            detect(&|k| {
                let found = pairs.iter().find(|(n, _)| *n == k);
                found.map(|(_, v)| v.to_string())
            })
        };
        let claude = ("CLAUDE_CODE_SESSION_ID", "s-1");
        let codex = ("CODEX_THREAD_ID", "c-1");
        let pi = ("PI_SESSION_ID", "p-1");
        assert_eq!(detect(&[]), Ok(None));
        assert_eq!(detect(&[("CLAUDECODE", "1")]), Ok(None), "no session");
        assert_eq!(
            detect(&[("PI_CODING_AGENT", "true")]),
            Ok(None),
            "no session"
        );
        assert_eq!(detect(&[claude]), Ok(Some((Harness::Claude, "s-1".into()))));
        assert_eq!(detect(&[codex]), Ok(Some((Harness::Codex, "c-1".into()))));
        assert_eq!(detect(&[pi]), Ok(Some((Harness::Pi, "p-1".into()))));
        assert_eq!(
            detect(&[claude, ("CODEX_THREAD_ID", "")]),
            Ok(Some((Harness::Claude, "s-1".into()))),
            "a variable set to nothing names no session"
        );
        assert_eq!(
            detect(&[claude, ("PI_CODING_AGENT", "true")]),
            Ok(Some((Harness::Claude, "s-1".into()))),
            "Claude Code started by a command the user ran in Pi"
        );
        let both = detect(&[codex, claude]).unwrap_err();
        assert_eq!(both.harnesses(), [Harness::Claude, Harness::Codex]);
        assert_eq!(
            both.to_string(),
            "Both CLAUDE_CODE_SESSION_ID and CODEX_THREAD_ID are set, as when one harness's \
             session is started inside the other's, so ai cannot tell which session runs this \
             command."
        );
        let both = detect(&[pi, claude]).unwrap_err();
        assert_eq!(both.harnesses(), [Harness::Claude, Harness::Pi]);
        assert_eq!(
            both.to_string(),
            "Both CLAUDE_CODE_SESSION_ID and PI_SESSION_ID are set, as when one harness's \
             session is started inside the other's, so ai cannot tell which session runs this \
             command."
        );
        let all = detect(&[pi, codex, claude]).unwrap_err();
        assert_eq!(all.harnesses(), Harness::ALL);
        assert_eq!(
            all.to_string(),
            "CLAUDE_CODE_SESSION_ID, CODEX_THREAD_ID and PI_SESSION_ID are all set, as when one \
             harness's session is started inside another's, so ai cannot tell which session runs \
             this command."
        );
    }

    #[test]
    fn a_read_goes_on_from_where_the_one_before_it_ended() {
        let dir = tempfile::tempdir().unwrap();
        for h in Harness::ALL {
            let path = dir.path().join(h.name());
            let missing = h.adapter().entries(&path, 0).unwrap_err();
            let kind = missing.downcast_ref::<io::Error>().map(io::Error::kind);
            assert_eq!(kind, Some(io::ErrorKind::NotFound));
            fs::write(&path, "").unwrap();
            let read = |from: u64| h.adapter().entries(&path, from);
            let begun = read(0).unwrap();
            assert_eq!((&*begun.entries, begun.next), (&[][..], 0), "an empty file");

            let (first, torn) = ("{\"type\":\"new\"}\n", "{\"type\":\"ne");
            fs::write(&path, format!("{first}{torn}")).unwrap();
            let one = read(0).unwrap();
            assert_eq!(one.entries.len(), 1, "the last line is still being written");
            assert_eq!(one.next as usize, first.len());
            assert_eq!(read(one.next).unwrap().entries, []);

            fs::write(&path, format!("{first}{torn}w\"}}\n")).unwrap();
            let on = read(one.next).unwrap();
            assert_eq!(on.entries.len(), 1);
            assert_eq!(on.entries[0].offset, one.next);
            assert_eq!(on.entries[0].line, b"{\"type\":\"new\"}");
            assert_eq!(read(on.next).unwrap().next, on.next, "nothing is new");

            for from in [3, on.next + 1] {
                assert_eq!(
                    read(from).unwrap_err().to_string(),
                    format!(
                        "No line of {} starts at byte {from}, so it is not the file that was \
                         read up to there.",
                        path.display()
                    )
                );
            }
        }
    }

    #[test]
    fn tails_grow() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let mut lines = vec![r#"{"type":"assistant","message":{"model":"first"}}"#.to_string()];
        let pad = format!(
            r#"{{"type":"user","message":{{"content":"{}"}}}}"#,
            "x".repeat(1000)
        );
        lines.extend(vec![pad; 2000]);
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        assert_eq!(
            last_model(&path, r#""type":"assistant""#, "/message/model").as_deref(),
            Some("first")
        );
    }
}
