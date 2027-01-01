//! Codex's sandbox, which lets no command in it connect to ai's server, and the rules that let Codex run
//! some commands of ai outside it. On Linux a system-call filter refuses every `connect` in the sandbox, so
//! no folder that the user makes writable there helps.
//!
//! Codex reads its rules from each `*.rules` file in the folder `rules` of its home, as a session starts. A
//! link there is passed over, and one file that does not parse takes the rules of all of them away.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::file::{AtPath, pretty};

/// The commands of ai that the rules name: the words that begin some of them, and the words that end each.
///
/// A rule leaves the arguments after these words free. So a command belongs here only while none of its
/// arguments can have it write outside ai's own store and cache, or start a program. All of them only read,
/// but `ai memory note`.
const COMMANDS: [(&[&str], &[&str]); 3] = [
    (&[], &["view", "page"]),
    (&["memory"], &["view", "grep", "zoom", "note"]),
    (&["thread"], &["view", "grep", "zoom"]),
];

/// The folder of a Codex home that holds its rules.
const FOLDER: &str = "rules";

/// The file of ai's rules there, and the only one that ai writes in Codex's home.
const FILE: &str = "ai.rules";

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
}
