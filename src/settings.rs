//! What `ai.toml` sets where `ai` runs: which settings files apply there (the user's, the nearest
//! project's and that project's private settings) and each part of them, layered.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::Result;
use schematic::{
    ConfigLoader,
    merge::{append_vec, merge_partials},
};
use serde::{Deserialize, Deserializer, de::Error as _, de::IgnoredAny};
use toml::Spanned;

use crate::{
    error::Located,
    file::pretty,
    project::{self, Project},
    settings_file::{FILE, Homes, Layer, Source, check_link, located, nearest},
};

/// `[threads.<name>]`: what a thread runs with. A relative `instructions` is from the folder of the
/// file that sets it, or for the private settings from the project's [`home`](project::home), where
/// their [link](crate::settings_file::LOCAL) sits; a relative `worktree` is from the home, so every
/// checkout of the project names the same directory. A child thread's table quotes its name,
/// `[threads."coding.pair"]` ([`header`]).
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[serde(expecting = "a table")]
pub struct Thread {
    /// The Markdown files of the thread's instructions, one from each file that names one: the
    /// user's, then the project's, then the local one.
    #[setting(merge = append_vec, partial(serde(deserialize_with = "one_path", default)))]
    pub instructions: Vec<PathBuf>,
    /// The directory the thread's sessions run in.
    #[setting(partial(serde(deserialize_with = "path", default)))]
    pub worktree: Option<PathBuf>,
    /// One line on what the thread is for, shown beside it where the project's threads are
    /// listed.
    #[setting(partial(serde(deserialize_with = "line", default)))]
    pub description: Option<String>,
}

/// An `ai.toml` as `[threads]` reads it: that table, the others left to the parts that read them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested, merge = merge_partials)]
    threads: BTreeMap<String, Thread>,
}

fn path<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
    match String::deserialize(d)?.trim() {
        "" => Err(D::Error::custom(
            "is empty: name a path, or leave the key out",
        )),
        p => Ok(Some(p.into())),
    }
}

fn one_path<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<PathBuf>>, D::Error> {
    Ok(path(d)?.map(|p| vec![p]))
}

fn line<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    if s.contains(['\n', '\r']) {
        return Err(D::Error::custom("holds a line break: write one line"));
    }
    match s.trim() {
        "" => Err(D::Error::custom(
            "is empty: write one line, or leave the key out",
        )),
        l => Ok(Some(l.into())),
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
    /// The private settings read in place of those `cwd` finds, by
    /// [`Settings::without_checkout`].
    private: Option<PathBuf>,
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
            private: None,
        }
    }

    /// The user's `ai.toml` in `homes`, under the private settings in `folder`, a project's
    /// folder of `homes.repo`: what applies to the project that can be read without a checkout
    /// of it, which alone holds the project's own `ai.toml`. With no checkout there is no home
    /// either, so a relative path the private settings set is read from `folder`.
    pub fn without_checkout(homes: &Homes, folder: &Path) -> Settings {
        Settings {
            private: Some(folder.join(FILE)),
            ..Settings::find(homes, folder)
        }
    }

    /// The user's own `ai.toml`, as a message names it.
    pub(crate) fn user_file(&self) -> String {
        self.user
            .as_deref()
            .map_or_else(|| format!("~/.ai/{FILE}"), pretty)
    }

    /// `[threads.<name>]`, its paths absolute, except a relative `worktree` outside a project;
    /// `None` when no file has the table. Every thread's table is checked, so a mistake in any
    /// stops this.
    pub fn thread(&self, name: &str) -> Result<Option<Thread>> {
        Ok(self.threads()?.remove(name))
    }

    /// Every `[threads.<name>]` table, by thread name, as [`Settings::thread`] reads each.
    pub fn threads(&self) -> Result<BTreeMap<String, Thread>> {
        let (sources, home) = self.sources()?;
        sources.iter().try_for_each(unquoted_child)?;
        let threads = layer::<File>(sources, |s, own| {
            for t in own.threads.iter_mut().flat_map(BTreeMap::values_mut) {
                for p in t.instructions.iter_mut().flatten() {
                    *p = s.dir().join(&*p);
                }
            }
        })?
        .config
        .threads;
        Ok(threads
            .into_iter()
            .map(|(name, t)| {
                let t = Thread {
                    worktree: match (t.worktree, &home) {
                        (Some(w), Some(h)) => Some(h.join(w)),
                        (w, _) => w,
                    },
                    ..t
                };
                (name, t)
            })
            .collect())
    }

    /// Each `[threads.<name>]` table a file holds for thread `name`, lowest file first. Only the
    /// threads' tables are read, and of them only that each is a table, so a bad key stops
    /// nothing.
    pub fn mentions(&self, name: &str) -> Result<Vec<Mention>> {
        /// The `[threads.<name>]` tables of a file, by their names where the file writes them.
        #[derive(Deserialize)]
        struct Headers {
            #[serde(default)]
            threads: BTreeMap<Spanned<String>, BTreeMap<String, IgnoredAny>>,
        }
        let (sources, _) = self.sources()?;
        let mut out = Vec::new();
        for s in &sources {
            let headers: Headers = toml::from_str(s.text())
                .map_err(|e| Located::new(s.path(), s.text(), e.span(), e.message()))?;
            out.extend(
                headers
                    .threads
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

    /// What `F`, a reading of one table of a whole file, reads from every file, each file's
    /// keys over those beneath it as `F`'s merge rules say, with each file's own reading. Each
    /// file is read on its own, so a bad key or value is refused in the file that holds it, even
    /// where a file above sets the key again. Only the files as a whole and `F`'s table are
    /// checked.
    pub(crate) fn layered<F: schematic::Config>(&self) -> Result<Layered<F>> {
        layer(self.sources()?.0, |_, _| {})
    }

    /// The files that exist, lowest first: the user's, the nearest project's, its private one;
    /// and the project's [`home`](project::home), if in one. [`Settings::without_checkout`] has
    /// the user's and the private one it names, and no home.
    fn sources(&self) -> Result<(Vec<Source>, Option<PathBuf>)> {
        let user = self.user.as_deref();
        let beside = |p: &Path| p.parent().unwrap_or(Path::new("")).to_path_buf();
        let (project, private, home) = match &self.private {
            Some(p) => (None, Some((p.clone(), beside(p), Layer::Local)), None),
            None => {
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
                (
                    project.map(|p| {
                        let dir = beside(&p);
                        (p, dir, Layer::Project)
                    }),
                    private.zip(home.clone()).map(|(p, h)| (p, h, Layer::Local)),
                    home,
                )
            }
        };
        let sources = [
            user.map(|p| (p.to_path_buf(), beside(p), Layer::User)),
            project,
            private,
        ]
        .into_iter()
        .flatten()
        .filter_map(|(p, dir, layer)| Source::read(&p, dir, layer).transpose())
        .collect::<Result<Vec<_>>>()?;
        Ok((sources, home))
    }
}

/// Thread `name`'s table as a file writes its header: `[threads.<name>]`, the name quoted when it
/// holds a dot, as a child thread's does: `[threads."coding.pair"]`.
pub fn header(name: &str) -> String {
    match name.contains('.') {
        true => format!("[threads.\"{name}\"]"),
        false => format!("[threads.{name}]"),
    }
}

/// The keys of a thread's table, [`Thread`]'s fields.
const THREAD_KEYS: [&str; 3] = ["instructions", "worktree", "description"];

/// Refuses a table inside a thread's table of `s`, under a key a thread's table has not, at its
/// line: what `[threads.coding.pair]` makes, which TOML reads as table `pair` in thread `coding`'s,
/// where child thread `coding.pair`'s table needs its name quoted ([`header`]). A file this
/// cannot read is left to the reading that follows, which tells its mistake.
fn unquoted_child(s: &Source) -> Result<()> {
    #[derive(Deserialize)]
    struct Tables {
        #[serde(default)]
        threads: BTreeMap<String, BTreeMap<Spanned<String>, toml::Value>>,
    }
    let Ok(tables) = toml::from_str::<Tables>(s.text()) else {
        return Ok(());
    };
    for (parent, keys) in tables.threads {
        for (key, value) in keys {
            if value.is_table() && !THREAD_KEYS.contains(&key.get_ref().as_str()) {
                let name = format!("{parent}.{}", key.get_ref());
                let message = format!(
                    "threads.{name}: a table inside thread {parent}'s. For child thread {name}, \
                     quote its name: {}",
                    header(&name)
                );
                return Err(Located::new(s.path(), s.text(), Some(key.span()), &message).into());
            }
        }
    }
    Ok(())
}

/// What [`Settings::layered`] reads.
pub(crate) struct Layered<F: schematic::Config> {
    /// Every file's keys, each file's over those beneath it.
    pub config: F,
    /// Each file and its own reading, lowest first.
    pub files: Vec<(Source, F::Partial)>,
}

/// [`Settings::layered`] over `sources`, each file's own reading changed by `resolve` before the
/// files are layered: schematic's merge never sees which file a value came from, so what depends
/// on the file, such as a path from its folder, is settled here.
fn layer<F: schematic::Config>(
    sources: Vec<Source>,
    resolve: impl Fn(&Source, &mut F::Partial),
) -> Result<Layered<F>> {
    let mut loader = ConfigLoader::<F>::new();
    let mut files = Vec::new();
    for s in sources {
        let mut own = ConfigLoader::<F>::new()
            .code(s.text(), s.path())
            .map_err(located)?
            .load_partial(&Default::default())
            .map_err(located)?;
        resolve(&s, &mut own);
        loader.partial(pretty(s.path()), own.clone());
        files.push((s, own));
    }
    Ok(Layered {
        config: loader.load().map_err(located)?.config,
        files,
    })
}

/// A thread's table in a settings file, as [`Settings::mentions`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub path: PathBuf,
    /// Its line, from 1.
    pub line: usize,
}
