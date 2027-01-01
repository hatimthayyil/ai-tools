//! Codex's sandbox, which lets no command in it connect to ai's server, and the rules that let Codex run
//! some commands of ai outside it. On Linux a system-call filter refuses every `connect` in the sandbox, so
//! no folder that the user makes writable there helps.
//!
//! Codex reads its rules from each `*.rules` file in the folder `rules` of its home, as a session starts. A
//! link there is passed over, and one file that does not parse takes the rules of all of them away.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use super::Codex;
use crate::{
    file::{AtPath, pretty},
    harness::{Adapter, Env},
    server,
};

/// The commands of ai that the rules name: the words that begin some of them, and the words that end each.
///
/// A rule leaves the arguments after these words free. So a command belongs here only while none of its
/// arguments can have it write outside ai's own store and cache, or start a program. All of them only read,
/// but `ai memory note`. In a session of Codex they also leave ai's server as they find it
/// ([`crate::server::client_as_found`]).
const COMMANDS: [(&[&str], &[&str]); 3] = [
    (&[], &["view", "page"]),
    (&["memory"], &["view", "grep", "zoom", "note"]),
    (&["thread"], &["view", "grep", "zoom"]),
];

/// The folder of a Codex home that holds its rules.
const FOLDER: &str = "rules";

/// The file of ai's rules there, and the only one that ai writes in Codex's home.
const FILE: &str = "ai.rules";

/// Whether this process runs in a session of Codex: `false` until [`take_session`] takes it, which only the
/// program does, so that a test is in none whatever it is run in.
static IN_SESSION: AtomicBool = AtomicBool::new(false);

/// Takes whether this process runs in a session of Codex from its variables, read through `var`.
pub(crate) fn take_session(var: Env) {
    IN_SESSION.store(Codex.present(var), Ordering::Relaxed);
}

/// Whether this process runs in a session of Codex, as [`take_session`] took it when the program started.
pub(crate) fn is_in_session() -> bool {
    IN_SESSION.load(Ordering::Relaxed)
}

/// The file of ai's rules in Codex's home, links to its folder followed. An error where there is no such
/// home, or where its folder of rules leads nowhere. That folder may be missing.
pub(crate) fn file() -> Result<PathBuf> {
    let folder = home()?.join(FOLDER);
    let is_link = match fs::symlink_metadata(&folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(folder.join(FILE)),
        found => found.at(&folder)?.is_symlink(),
    };
    if is_link && !folder.exists() {
        bail!("{} is a link that leads nowhere.", pretty(&folder));
    }
    let folder = fs::canonicalize(&folder).at(&folder)?;
    if !folder.is_dir() {
        bail!("{} is not a folder.", pretty(&folder));
    }
    Ok(folder.join(FILE))
}

/// Codex's home as Codex finds it, links followed: `CODEX_HOME`, which must be there, else `~/.codex`. A
/// relative `CODEX_HOME` is refused, as it names another folder in each directory that Codex starts in.
fn home() -> Result<PathBuf> {
    let home = match env::var("CODEX_HOME").ok().filter(|home| !home.is_empty()) {
        Some(home) if Path::new(&home).is_relative() => bail!(
            "CODEX_HOME is {home}, a relative path, so Codex's home is another folder in each directory."
        ),
        Some(home) => PathBuf::from(home),
        None => env::home_dir()
            .context("Codex's home cannot be told: HOME is not set.")?
            .join(".codex"),
    };
    let found = fs::canonicalize(&home)
        .at(&home)
        .context("Codex's home cannot be found")?;
    if !found.is_dir() {
        bail!("Codex's home, {}, is not a folder.", pretty(&home));
    }
    Ok(found)
}

/// The text of the file, for the `ai` at `program`, an absolute path of plain characters with no link in it.
///
/// The rules name that path, and not `ai`: a rule for a bare name also matches each full path to a program
/// of that name, and says nothing of which one a command finds. Codex compares the path letter for letter.
/// So what runs is the file that is at it then, whoever put it there.
pub(crate) fn text(program: &str) -> String {
    let mut text = "\
# Written by `ai init`. This file can be removed whole.
#
# These rules let Codex run these commands of ai outside its sandbox, without asking, with your full rights,
# where a command line names ai by this very path. After an update of ai that changes it, `ai init` renews
# them.

"
    .to_owned();
    for (start, ends) in COMMANDS {
        let start: String = start.iter().map(|word| format!("{word:?}, ")).collect();
        text +=
            &format!("prefix_rule(pattern=[{program:?}, {start}{ends:?}], decision=\"allow\")\n");
    }
    text
}

/// The path that `text`, the text of a file of ai's rules, names ai by.
fn program(text: &str) -> Option<String> {
    let pattern = text
        .lines()
        .find_map(|l| l.strip_prefix("prefix_rule(pattern="))?;
    // A list is written in the rules as in JSON.
    let pattern = serde_json::Deserializer::from_str(pattern)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    let program = pattern.get(0)?.as_str()?;
    Path::new(program).is_absolute().then(|| program.to_owned())
}

/// Why Codex's sandbox refused what failed with `cause`, a connection to ai's server or a write in ai's
/// folders; `None` where it did not, or where this is not `in_session`. The sandbox refuses a
/// connection with EPERM, where a socket of another user gives EACCES, and has the folders on a file system
/// that is read-only. None of Codex's variables tells of the sandbox in each of its modes, so any that marks
/// its session will do.
fn reason(cause: &io::Error, in_session: bool) -> Option<&'static str> {
    let reason = match cause.kind() {
        // An error of a temporary file has this kind too, but no number.
        io::ErrorKind::ReadOnlyFilesystem => "Read-only file system",
        _ if cause.raw_os_error() == Some(libc::EPERM) => "Operation not permitted",
        _ => return None,
    };
    in_session.then_some(reason)
}

/// What `write` gave, a write to `path`; where it failed, as [`refusal`] tells it, else as [`AtPath`] does.
pub(crate) fn written_at<T>(write: io::Result<T>, path: &Path) -> Result<T> {
    write.or_else(|e| match refusal("the write of", path, &e) {
        Some(refusal) => Err(refusal),
        None => Err(e).at(path),
    })
}

/// The error of ai where `cause`, of an access that `what` names to `path`, is a refusal by Codex's sandbox;
/// else `None`.
pub(crate) fn refusal(what: &str, path: &Path, cause: &io::Error) -> Option<anyhow::Error> {
    let reason = reason(cause, is_in_session())?;
    let blocked = format!("Codex's sandbox blocks {what} {}: {reason}.", pretty(path));
    let asked = "`ai init`, which the user runs on a terminal outside any session of a harness,";
    let covered = "They cover a command line only when every command in it is one of these in plain words, \
                   joined by &&, ||, ; or |: no assignment, redirection, here-document, expansion or \
                   substitution, and no unquoted character that means something to a shell, such as *, ?, ~, # or \\. Codex reads \
                   its rules as a session starts, and ignores them for some models.";
    Some(match written() {
        Some((file, program)) if server::is_this(Path::new(&program)) => anyhow!(
            "{blocked} The rules in {} let Codex run these commands outside it, with ai written as this \
             path: {}. {covered} The user can run any other command outside Codex.",
            pretty(&file),
            commands(&program),
        ),
        Some((file, program)) => anyhow!(
            "{blocked} The rules in {} are those of another ai, {program}, as an update of ai leaves them. \
             {asked} renews them if the user agrees. They are for these, with ai written as its full path: \
             {}. {covered}",
            pretty(&file),
            commands("ai"),
        ),
        None => anyhow!(
            "{blocked} The user can let Codex run some commands outside it, by rules. {asked} shows them and \
             writes them if the user agrees, or says why it cannot. They are for these, with ai written as its \
             full path: {}. {covered}",
            commands("ai"),
        ),
    })
}

/// The file of ai's rules, where there is one that Codex reads, and the path that it names ai by.
fn written() -> Option<(PathBuf, String)> {
    let file = file().ok().filter(|file| !file.is_symlink())?;
    let program = program(&fs::read_to_string(&file).ok()?)?;
    Some((file, program))
}

/// The commands that the rules name, with `program` for ai.
fn commands(program: &str) -> String {
    let each = COMMANDS.map(|(start, ends)| {
        let ends = ends.join("|");
        [&[program], start, &[&ends]].concat().join(" ")
    });
    each.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_name_ai_by_its_full_path_alone() {
        let text = text("/home/me/bin/ai");
        let rules: Vec<&str> = text
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        assert_eq!(rules.len(), COMMANDS.len(), "{text}");
        for rule in rules {
            let by_path = "prefix_rule(pattern=[\"/home/me/bin/ai\", ";
            assert!(rule.starts_with(by_path), "{rule}");
        }
    }

    #[test]
    fn a_refused_connection_is_codexs_sandbox_only_with_a_mark_of_codex() {
        let refused = io::Error::from_raw_os_error(libc::EPERM);
        let of = |name: &str, value: &str| {
            Codex.present(&|k: &str| (k == name).then(|| value.to_owned()))
        };
        assert!(reason(&refused, of("CODEX_THREAD_ID", "c-1")).is_some());
        assert!(reason(&refused, of("CODEX_SANDBOX_NETWORK_DISABLED", "1")).is_some());
        assert!(reason(&refused, of("CODEX_THREAD_ID", "")).is_none());
        assert!(reason(&refused, of("CLAUDE_CODE_SESSION_ID", "s-1")).is_none());
        let others = io::Error::from_raw_os_error(libc::EACCES);
        assert!(reason(&others, of("CODEX_THREAD_ID", "c-1")).is_none());
    }
}
