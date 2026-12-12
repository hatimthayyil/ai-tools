//! The agent harnesses ai works with, Claude Code and Codex, and everything it knows of each:
//! the variables a harness sets in the sessions it runs, where it keeps their transcripts and how
//! to read them, which of its sessions run and what they are named, and how it starts and resumes
//! a session.

mod claude;
mod codex;

use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    str::FromStr,
};

use anyhow::{Context, Result, bail};

use crate::thread::model::{Item, Transcript};

/// A harness ai knows. Bindings, source records and the command line name it by
/// [`Harness::name`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harness {
    /// Claude Code, `claude`.
    Claude,
    /// OpenAI's Codex CLI, `codex`.
    Codex,
}

impl Harness {
    /// Every harness, in the order the environment is read when it names more than one.
    pub const ALL: [Harness; 2] = [Harness::Claude, Harness::Codex];

    /// Its name in the store and on the command line: `claude`, `codex`.
    pub const fn name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
        }
    }

    /// Whether the environment, read through `var`, says this process runs under it.
    pub fn present(self, var: impl Fn(&str) -> Option<String>) -> bool {
        let var = |k: &str| var(k).filter(|v| !v.is_empty());
        match self {
            Harness::Claude => claude::present(var),
            Harness::Codex => codex::present(var),
        }
    }

    /// The id of its session that runs this process, read through `var`.
    pub fn session(self, var: impl Fn(&str) -> Option<String>) -> Option<String> {
        let var = |k: &str| var(k).filter(|v| !v.is_empty());
        match self {
            Harness::Claude => claude::session(var),
            Harness::Codex => codex::session(var),
        }
    }

    /// The transcript of `session` under the folder `var` names for the harness, one started in
    /// `cwd` first; `None` when there is none.
    pub fn transcript(
        self,
        var: impl Fn(&str) -> Option<String>,
        session: &str,
        cwd: &Path,
    ) -> Option<PathBuf> {
        match self {
            Harness::Claude => claude::transcript(&claude::config_dir(var)?, session, cwd),
            Harness::Codex => codex::transcript(var, session),
        }
    }

    /// The model `session` last answered with, from its transcript; `None` when it cannot tell.
    pub fn model(self, var: impl Fn(&str) -> Option<String>, session: &str) -> Option<String> {
        match self {
            Harness::Claude => claude::model(var, session),
            Harness::Codex => codex::model(var, session),
        }
    }

    /// The session's transcript at `path` and the files that go with it, read into the neutral
    /// model; empty while neither is there. While the transcript is not there and files that go
    /// with it are, it holds those files and the subagents among them, and no item of the
    /// session's own. A last line without its newline is still being written, and is left for the
    /// next read.
    pub fn read(self, session: &str, path: &Path) -> Result<Transcript> {
        match self {
            Harness::Claude => claude::read::read(session, path),
            Harness::Codex => codex::read(path),
        }
    }

    /// The items of the session's own transcript file at `path`, and of no file that goes with
    /// it; an error while there is no file.
    pub fn items(self, session: &str, path: &Path) -> Result<Vec<Item>> {
        match self {
            Harness::Claude => claude::read::items(session, path),
            Harness::Codex => bail!("ai thread cannot read codex sessions."),
        }
    }

    /// Whether the harness rewrites its session file at `path` in place by design, rather than
    /// only appending to it.
    pub fn rewrites(self, path: &Path) -> bool {
        match self {
            Harness::Claude => claude::read::rewrites(path),
            Harness::Codex => false,
        }
    }

    /// `address` as the name of a session, the name other sessions send it messages by; an error
    /// if the harness would cut it. Codex sets no session's name, and cuts none.
    pub fn session_name(self, address: &str) -> Result<&str> {
        match self {
            Harness::Claude => claude::session_name(address),
            Harness::Codex => Ok(address),
        }
    }

    /// Its sessions that run on this machine, by id, each with its name if it has one. The
    /// harness is asked under ai's own environment, and under each of `configs`, the
    /// configuration folders its sessions were started under.
    pub fn running(
        self,
        configs: impl IntoIterator<Item = PathBuf>,
    ) -> Result<BTreeMap<String, Option<String>>> {
        match self {
            Harness::Claude => claude::running(configs),
            Harness::Codex => bail!("ai thread cannot tell which codex sessions run."),
        }
    }

    /// The folder the session of the transcript at `path` ran in, as the transcript records it;
    /// `None` when it records none.
    pub fn ran_in(self, path: &Path) -> Result<Option<PathBuf>> {
        match self {
            Harness::Claude => Ok(claude::ran_in(path)),
            Harness::Codex => bail!("ai thread cannot tell where codex sessions ran."),
        }
    }

    /// A new session as `launch` says, about to run.
    pub fn start(self, launch: &Launch) -> Result<Start> {
        match self {
            Harness::Claude => claude::start(launch),
            Harness::Codex => bail!("ai thread cannot start codex sessions."),
        }
    }

    /// The command that runs `session` again, as `launch` says.
    pub fn resume(self, session: &str, launch: &Launch) -> Result<Command> {
        match self {
            Harness::Claude => Ok(claude::resume(session, launch)),
            Harness::Codex => bail!("ai thread cannot resume codex sessions."),
        }
    }

    /// The configuration folder that holds the transcript at `transcript`, as the path names it;
    /// `None` when the path does not tell.
    pub fn config_of(self, transcript: &Path) -> Option<PathBuf> {
        match self {
            Harness::Claude => claude::config_of(transcript),
            Harness::Codex => None,
        }
    }
}

/// How a thread's session runs, new or resumed.
pub struct Launch<'a> {
    /// The folder it runs in.
    pub dir: &'a Path,
    /// Its name, as [`Harness::session_name`] gave it.
    pub name: &'a str,
    /// The thread's instructions, added to the harness's own.
    pub instructions: Option<&'a str>,
    /// The user's arguments for the harness, last, so that theirs win.
    pub args: &'a [String],
}

/// A session about to run: the command that runs it, and the session to attach before it does.
pub struct Start {
    pub command: Command,
    pub session: Started,
}

/// A new session as its harness makes it known: its id, and the transcript it is written to.
pub struct Started {
    pub session: String,
    pub transcript: PathBuf,
}

impl fmt::Display for Harness {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Harness {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Harness> {
        match Harness::ALL.into_iter().find(|h| h.name() == s) {
            Some(h) => Ok(h),
            None => bail!("'{s}' is not a harness ai knows: claude or codex."),
        }
    }
}

/// Reads the file at `path` into `files`, by its path in `parent`; a folder, when
/// `allow_directory`, with every file under it. Nothing at `path` adds nothing. A link, or a
/// folder where it is not allowed, is an error: a session's files are its harness's own.
fn capture_at(
    path: &Path,
    parent: &Path,
    files: &mut BTreeMap<PathBuf, Vec<u8>>,
    allow_directory: bool,
) -> Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot inspect {}.", path.display()));
        }
    };
    if meta.is_symlink() {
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
            capture_at(&entry?.path(), parent, files, true)?;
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

/// How far back from a transcript's end [`last_model`] looks first.
const TAIL: u64 = 64 << 10;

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
            "pi".parse::<Harness>().unwrap_err().to_string(),
            "'pi' is not a harness ai knows: claude or codex."
        );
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
