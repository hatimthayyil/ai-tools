//! `[backup]`, in the user's own `ai.toml` alone: its keys name where every harness's files go
//! and the commands that print passwords, which no project's settings may choose.
//!
//! ```toml
//! [backup]
//! repository = "~/.ai/backup"
//! password-command = "cat /run/secrets/ai-backup"
//! every = "5m"
//! on-session-end = true
//! extra-folders = ["~/.claude-work/projects"]
//!
//! [backup.remote]
//! repository = "s3:https://s3.example.com/bucket/ai"
//! password-command = "pass show backup/ai"
//! env-command = "pass show backup/ai-env"
//! ```

use std::{
    path::{Component, Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use jiff::SignedDuration;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use crate::settings_file::{self, Homes, Layer};

/// The local repository's folder under `~/.ai`, with `repository` unset.
pub const DIR: &str = "backup";
/// The time `ai backup watch` waits between two runs, with `every` unset.
pub const EVERY: Duration = Duration::from_secs(5 * 60);

/// `[backup]` as the file holds it.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct Table {
    repository: Option<HomePath>,
    #[setting(partial(serde(deserialize_with = "optional", default)))]
    password_command: Option<String>,
    #[setting(partial(serde(deserialize_with = "every", default)))]
    every: Option<Duration>,
    on_session_end: Option<bool>,
    extra_folders: Vec<HomePath>,
    remote: Option<Remote>,
}

/// The user's `ai.toml` as `[backup]` reads it: that table, the others left to the parts that
/// read them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested)]
    backup: Table,
}

/// `[backup.remote]`: a second repository, which gets a copy of every snapshot of the local one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Remote {
    /// The repository as restic names it, such as `s3:https://host/bucket/path`.
    #[serde(deserialize_with = "required")]
    pub repository: String,
    /// Prints the repository's password; `sh -c` runs it.
    #[serde(deserialize_with = "required")]
    pub password_command: String,
    /// Prints `NAME=value` lines, the variables restic reaches the repository with, such as
    /// `AWS_ACCESS_KEY_ID`; `sh -c` runs it.
    #[serde(default, deserialize_with = "optional")]
    pub env_command: Option<String>,
}

/// `[backup]` with its defaults in and its paths whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The local repository's folder.
    pub repository: PathBuf,
    /// Prints the local repository's password; unset, the password is the key file's.
    pub password_command: Option<String>,
    pub every: Duration,
    /// Whether a session's end starts a run.
    pub on_session_end: bool,
    /// Folders backed up besides the harnesses' own.
    pub extra_folders: Vec<PathBuf>,
    pub remote: Option<Remote>,
}

impl Config {
    /// `[backup]` of the user's `ai.toml` in `~/.ai`; a bad key or value is an error at its place
    /// in the file.
    pub fn load(homes: &Homes) -> Result<Config> {
        let file = settings_file::file_config::<File>(&homes.settings(), Layer::User)?;
        Ok(file.backup.resolve(homes))
    }
}

impl Table {
    fn resolve(self, homes: &Homes) -> Config {
        Config {
            repository: match &self.repository {
                Some(r) => r.under(&homes.home),
                None => homes.machine.join(DIR),
            },
            password_command: self.password_command,
            every: self.every.unwrap_or(EVERY),
            on_session_end: self.on_session_end.unwrap_or(true),
            extra_folders: self
                .extra_folders
                .iter()
                .map(|f| f.under(&homes.home))
                .collect(),
            remote: self.remote,
        }
    }
}

/// A path as `[backup]` takes one: absolute, or `~` and what follows it. `..` is refused, as it
/// means another folder once a link is followed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct HomePath(String);

impl<'de> Deserialize<'de> for HomePath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<HomePath, D::Error> {
        let v = required(d)?;
        if !(v == "~" || v.starts_with("~/") || Path::new(&v).is_absolute()) {
            return Err(D::Error::custom(format!(
                "'{v}' is neither an absolute path nor one under ~/."
            )));
        }
        if Path::new(&v)
            .components()
            .any(|c| c == Component::ParentDir)
        {
            return Err(D::Error::custom(format!(
                "'{v}' holds '..': name the folder without it."
            )));
        }
        Ok(HomePath(v))
    }
}

impl HomePath {
    /// The path, `~` under `home`, without its `.` steps.
    fn under(&self, home: &Path) -> PathBuf {
        let raw = match self.0.strip_prefix('~') {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(&self.0),
        };
        raw.components()
            .filter(|c| *c != Component::CurDir)
            .collect()
    }
}

fn required<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match String::deserialize(d)?.trim() {
        "" => Err(D::Error::custom("is empty")),
        s => Ok(s.into()),
    }
}

fn optional<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    required(d).map(Some)
}

/// A time of a second or more, as jiff reads one: `5m`, `1h 30m`, `90s`.
fn every<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
    let given = String::deserialize(d)?;
    let no = || {
        D::Error::custom(format!(
            "`{given}` is no time between runs: give a second or more, such as 5m or 1h"
        ))
    };
    let span: SignedDuration = given.trim().parse().map_err(|_| no())?;
    match Duration::try_from(span) {
        Ok(d) if d >= Duration::from_secs(1) => Ok(Some(d)),
        _ => Err(no()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn homes() -> Homes {
        Homes::at(Path::new("/home/u"))
    }

    fn config(text: &str) -> Result<Config> {
        let mut loader = schematic::ConfigLoader::<File>::new();
        loader.code(text, "/home/u/.ai/ai.toml")?;
        Ok(loader.load()?.config.backup.resolve(&homes()))
    }

    #[test]
    fn an_empty_table_is_the_defaults() {
        let c = config("").unwrap();
        assert_eq!(
            c,
            Config {
                repository: "/home/u/.ai/backup".into(),
                password_command: None,
                every: Duration::from_secs(300),
                on_session_end: true,
                extra_folders: vec![],
                remote: None,
            }
        );
        assert_eq!(config("[backup]\n").unwrap(), c);
    }

    #[test]
    fn every_key_is_read() {
        let c = config(
            r#"
            [backup]
            repository = "~/b"
            password-command = "cat /k"
            every = "1h 30m"
            on-session-end = false
            extra-folders = ["~/.claude-work/projects", "/srv/./x/"]
            [backup.remote]
            repository = "s3:https://h/b"
            password-command = "pass show r"
            env-command = "pass show e"
            "#,
        )
        .unwrap();
        assert_eq!(c.repository, PathBuf::from("/home/u/b"));
        assert_eq!(c.password_command.as_deref(), Some("cat /k"));
        assert_eq!(c.every, Duration::from_secs(5400));
        assert!(!c.on_session_end);
        assert_eq!(
            c.extra_folders,
            [
                PathBuf::from("/home/u/.claude-work/projects"),
                "/srv/x".into()
            ]
        );
        assert_eq!(
            c.remote,
            Some(Remote {
                repository: "s3:https://h/b".into(),
                password_command: "pass show r".into(),
                env_command: Some("pass show e".into()),
            })
        );
    }
}
