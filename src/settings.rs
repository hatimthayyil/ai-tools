//! What `ai.toml` sets where `ai` runs: which settings files apply there (the user's, the nearest
//! project's and that project's private settings) and each part of them, layered.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::Result;
use schematic::{ConfigError, ConfigLoadResult, ConfigLoader};
use serde::{Deserialize, Deserializer, de::DeserializeOwned, de::Error as _, de::IgnoredAny};
use toml::Spanned;

use crate::{
    error::Located,
    file::pretty,
    project::{self, Project},
    settings_file::{FILE, Homes, Layer, Source, check_link, nearest},
};

/// `[threads.<name>]`: what a thread runs with. A relative `instructions` is from the folder of the
/// file that sets it, or for the private settings from the project's [`home`](project::home), where
/// their [link](crate::settings_file::LOCAL) sits; a relative `worktree` is from the home, so every
/// checkout of the project names the same directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thread {
    /// The Markdown files of the thread's instructions, one from each file that names one: the
    /// user's, then the project's, then the local one.
    pub instructions: Vec<PathBuf>,
    /// The directory the thread's sessions run in.
    pub worktree: Option<PathBuf>,
}

/// The keys of `[threads.<name>]`, as one file sets them.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Keys {
    #[serde(deserialize_with = "paths")]
    instructions: Vec<PathBuf>,
    #[serde(deserialize_with = "path")]
    worktree: Option<PathBuf>,
}

fn path<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
    match String::deserialize(d)?.trim() {
        "" => Err(D::Error::custom(
            "is empty: name a path, or leave the key out",
        )),
        p => Ok(Some(p.into())),
    }
}

fn paths<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
    Ok(path(d)?.into_iter().collect())
}

impl Thread {
    fn over(self, base: Thread) -> Thread {
        Thread {
            instructions: [base.instructions, self.instructions].concat(),
            worktree: self.worktree.or(base.worktree),
        }
    }

    fn under(self, root: &Path) -> Thread {
        Thread {
            worktree: self.worktree.map(|p| root.join(p)),
            ..self
        }
    }
}

/// What `ai.toml` sets: the project's private settings over its `ai.toml` over the user's, key by
/// key, except a thread's instructions, which add up; unset keys keep their defaults.
///
/// Each part is read when a command asks for it, from the files as they are then, so a bad key
/// or value stops only the commands that read its part. A file that is not TOML, or holds a table
/// no part has, stops every part read from it: what it was meant to set is unknown.
#[derive(Clone, Debug)]
pub struct Settings {
    user: Option<PathBuf>,
    homes: Option<Homes>,
    cwd: PathBuf,
}

impl Settings {
    /// The user's `ai.toml` in `homes`, under the nearest one at or above `cwd`, under that
    /// project's [private settings](Project::private) in `homes`.
    pub fn find(homes: &Homes, cwd: &Path) -> Settings {
        Settings::load(Some(&homes.settings()), Some(homes), cwd)
    }

    /// [`Settings::find`] with the user's file at `user` and the private settings under
    /// `homes`; without `homes`, no private settings.
    pub fn load(user: Option<&Path>, homes: Option<&Homes>, cwd: &Path) -> Settings {
        Settings {
            user: user.map(Path::to_path_buf),
            homes: homes.cloned(),
            cwd: cwd.to_path_buf(),
        }
    }

    /// The user's own `ai.toml`, as a message names it.
    pub(crate) fn user_file(&self) -> String {
        self.user
            .as_deref()
            .map_or_else(|| format!("~/.ai/{FILE}"), pretty)
    }

    /// `[threads.<name>]`, its paths absolute, except a relative `worktree` outside a project;
    /// `None` when no file has the table. Of the threads' tables, only this thread's are checked.
    pub fn thread(&self, name: &str) -> Result<Option<Thread>> {
        let (sources, home) = self.sources()?;
        let mut found: Option<Thread> = None;
        for s in &sources {
            if let Some(k) = s.entry::<Keys>("threads", name)? {
                let t = Thread {
                    instructions: k.instructions.iter().map(|p| s.dir().join(p)).collect(),
                    worktree: k.worktree,
                };
                found = Some(t.over(found.unwrap_or_default()));
            }
        }
        Ok(found.map(|t| match &home {
            Some(h) => t.under(h),
            None => t,
        }))
    }

    /// Each `[threads.<name>]` table a file holds for thread `name`, lowest file first. Only the
    /// threads' tables are read, and of them only that each is a table, so a bad key stops
    /// nothing.
    pub fn mentions(&self, name: &str) -> Result<Vec<Mention>> {
        let (sources, _) = self.sources()?;
        let mut out = Vec::new();
        for s in &sources {
            let threads: Option<BTreeMap<Spanned<String>, BTreeMap<String, IgnoredAny>>> =
                s.part("threads")?;
            out.extend(
                threads
                    .unwrap_or_default()
                    .into_keys()
                    .filter(|t| t.get_ref() == name)
                    .map(|t| Mention {
                        path: s.path().to_path_buf(),
                        line: s.line(t.span().start),
                    }),
            );
        }
        Ok(out)
    }

    /// Table `key` of every file, each over those beneath it by `over`; `T::default()` when no
    /// file has the table. Only the files as a whole and that table are checked.
    pub(crate) fn part<T: DeserializeOwned + Default>(
        &self,
        key: &str,
        over: fn(T, T) -> T,
    ) -> Result<T> {
        self.part_checked(key, over, |_, _, _| Ok(()))
    }

    /// [`Settings::part`], each file's table first passing `check`, which gets the file's path
    /// and layer.
    pub(crate) fn part_checked<T: DeserializeOwned + Default>(
        &self,
        key: &str,
        over: fn(T, T) -> T,
        check: impl Fn(&Path, Layer, &T) -> Result<()>,
    ) -> Result<T> {
        let (sources, _) = self.sources()?;
        sources.iter().try_fold(T::default(), |base, s| {
            Ok(match s.part(key)? {
                Some(t) => {
                    check(s.path(), s.layer(), &t)?;
                    over(t, base)
                }
                None => base,
            })
        })
    }

    /// What `F`, a reading of one table of a whole file, reads from every file, each file's
    /// keys over those beneath it as `F`'s merge rules say; the result's layers hold each file's
    /// own reading. Each file is read on its own, so a bad key or value is refused in the file
    /// that holds it, even where a file above sets the key again. Only the files as a whole and
    /// `F`'s table are checked.
    pub(crate) fn layered<F: schematic::Config>(&self) -> Result<ConfigLoadResult<F>> {
        let (sources, _) = self.sources()?;
        let mut loader = ConfigLoader::<F>::new();
        for s in &sources {
            loader.code(s.text(), s.path()).map_err(located)?;
        }
        loader.load().map_err(located)
    }

    /// The files that exist, lowest first: the user's, the nearest project's, its private one;
    /// and the project's [`home`](project::home), if in one.
    fn sources(&self) -> Result<(Vec<Source>, Option<PathBuf>)> {
        let user = self.user.as_deref();
        let project = nearest(user, &self.cwd);
        let home = match project.as_deref().and_then(Path::parent) {
            Some(dir) => Some(project::home(dir)?),
            None => None,
        };
        let private = match (project.as_deref(), &self.homes) {
            (Some(p), Some(homes)) => match Project::at(p)? {
                Some(project) => {
                    let private = project.private(homes)?;
                    if private.is_none() {
                        project.warn_unconverted(homes)?;
                    }
                    private
                }
                None => None,
            },
            _ => None,
        };
        if let (Some(h), Some(p)) = (&home, &private) {
            check_link(h, p)?;
        }
        let beside = |p: &Path| p.parent().unwrap_or(Path::new("")).to_path_buf();
        let sources = [
            user.map(|p| (p.to_path_buf(), beside(p), Layer::User)),
            project.map(|p| {
                let dir = beside(&p);
                (p, dir, Layer::Project)
            }),
            private.zip(home.clone()).map(|(p, h)| (p, h, Layer::Local)),
        ]
        .into_iter()
        .flatten()
        .filter_map(|(p, dir, layer)| Source::read(&p, dir, layer).transpose())
        .collect::<Result<Vec<_>>>()?;
        Ok((sources, home))
    }
}

/// `e` as `ai` tells it: a key or value schematic refused, at its place in the file that holds
/// it, under the key's path through the tables.
fn located(e: ConfigError) -> anyhow::Error {
    match e {
        ConfigError::Parser {
            location, error, ..
        } => {
            let message = match error.path.as_str() {
                "." => error.message,
                key => format!("{key}: {}", error.message),
            };
            let span = error.span.map(|s| s.offset()..s.offset() + s.len());
            Located::new(Path::new(&location), error.content.inner(), span, &message).into()
        }
        e => e.into(),
    }
}

/// A thread's table in a settings file, as [`Settings::mentions`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub path: PathBuf,
    /// Its line, from 1.
    pub line: usize,
}
