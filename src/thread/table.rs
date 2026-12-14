//! `[thread]` in `ai.toml`: what the thread commands read from the settings, and the counts the
//! view shows.

use std::{fmt, fs, io};

use anyhow::{Context, Result, anyhow, bail};
use serde::{
    Deserialize, Deserializer,
    de::{self, Error as _, Visitor},
};
use toml::Spanned;
use toml_edit::DocumentMut;

use crate::{
    error::Located,
    file::{self, AtPath, pretty},
    harness::{Harness, hook::Usage},
    settings::{Layered, Settings},
    settings_file::{self, Homes, Layer, positive},
    thread::record::check_name,
};

/// `[thread]` in `ai.toml`. Each file's keys go over those beneath it, key by key.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct Table {
    /// Whether a session's sync starts the thread's summariser in the background; default true.
    pub summarise_in_background: Option<bool>,
    /// The thread `ai thread resume` resumes when given none; default [`DEFAULT_THREAD`].
    #[setting(partial(serde(deserialize_with = "thread_name", default)))]
    pub default: Option<String>,
    /// The name of the harness a thread's first session starts in, which `ai init` writes into
    /// the user's file; no default. Any text is read here, and [`Table::first_harness`] tells
    /// whether ai knows a harness of that name: which names it knows depends on the ai that reads
    /// the file, so a name a later ai added stops only the command that would start a session in
    /// it.
    pub harness: Option<String>,
    /// Whether ai folds a session by itself once its context reaches `fold-at`; default true.
    pub auto_fold: Option<bool>,
    /// How full a session's context is when ai folds it by itself, in percent of the point where
    /// its harness compacts it, a whole number from 1 to 100; default [`FOLD_AT`].
    #[setting(partial(serde(deserialize_with = "percent", default)))]
    pub fold_at: Option<u8>,
    #[setting(nested)]
    pub view: View,
}

/// `[thread.view]` in `ai.toml`: how many entries the view shows at each level, as [`Counts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct View {
    #[setting(partial(serde(deserialize_with = "positive", default)))]
    pub entries: Option<usize>,
    #[setting(partial(serde(deserialize_with = "positive", default)))]
    pub itemised: Option<usize>,
    pub quoted: Option<usize>,
    pub one_line: Option<usize>,
}

/// An `ai.toml` as `[thread]` reads it: that table, the others left to the parts that read them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested)]
    thread: Table,
}

/// The default thread while `[thread] default` is unset.
pub const DEFAULT_THREAD: &str = "main";

/// How full a session's context is when ai folds it by itself, while `[thread] fold-at` is
/// unset: percent of the point where its harness compacts it.
pub const FOLD_AT: u8 = 80;

/// A percent of a point: a whole number from 1 to 100.
fn percent<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    d.deserialize_any(Percent).map(Some)
}

/// What a number or string that is no [`percent`] is told, after the value as the file has it.
const NO_PERCENT: &str = "is no percent of the point where the harness compacts: a whole number \
                          from 1 to 100";

/// A [`percent`]: a whole number from 1 to 100. Another number, or a string, is told as
/// [`NO_PERCENT`] says; a value of another type as serde tells it, expecting a percent.
struct Percent;

impl Visitor<'_> for Percent {
    type Value = u8;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(
            "a percent of the point where the harness compacts: a whole number from 1 to 100",
        )
    }

    fn visit_i64<E: de::Error>(self, n: i64) -> Result<u8, E> {
        match n {
            1..=100 => Ok(n as u8),
            n => Err(E::custom(format!("{n} {NO_PERCENT}"))),
        }
    }

    fn visit_u64<E: de::Error>(self, n: u64) -> Result<u8, E> {
        match n {
            1..=100 => Ok(n as u8),
            n => Err(E::custom(format!("{n} {NO_PERCENT}"))),
        }
    }

    fn visit_f64<E: de::Error>(self, n: f64) -> Result<u8, E> {
        Err(E::custom(format!("{n:?} {NO_PERCENT}")))
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<u8, E> {
        Err(E::custom(format!("{s:?} {NO_PERCENT}")))
    }
}

/// A [thread name](check_name).
fn thread_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let name = String::deserialize(d)?;
    check_name(&name).map_err(D::Error::custom)?;
    Ok(Some(name))
}

impl Table {
    /// `[thread]` as `settings` set it, each file's keys over those beneath it.
    pub fn read(settings: &Settings) -> Result<Table> {
        Ok(settings.layered::<File>()?.config.thread)
    }

    /// Whether a session's sync starts the thread's summariser in the background:
    /// `summarise-in-background`, else true.
    pub fn summarise_in_background(&self) -> bool {
        self.summarise_in_background.unwrap_or(true)
    }

    /// Whether ai folds a session by itself once its context reaches [`Table::fold_at`]:
    /// `auto-fold`, else true.
    pub fn auto_fold(&self) -> bool {
        self.auto_fold.unwrap_or(true)
    }

    /// How full a session's context is when ai folds it by itself, in percent of the point where
    /// its harness compacts it: `fold-at`, else [`FOLD_AT`].
    pub fn fold_at(&self) -> u8 {
        self.fold_at.unwrap_or(FOLD_AT)
    }

    /// Whether ai folds by itself a session whose context is as full as `usage` says: with
    /// `auto-fold` on, once it reaches `fold-at`.
    pub fn folds(&self, usage: Usage) -> bool {
        self.auto_fold() && usage.reached(self.fold_at())
    }

    /// The thread `ai thread resume` resumes when given none.
    pub fn default_thread(&self) -> &str {
        self.default.as_deref().unwrap_or(DEFAULT_THREAD)
    }

    /// The harness a thread's first session starts in when its command names none: the one
    /// `[thread] harness` names as `settings` set it; `None` while no file sets the key, as no
    /// harness is the default. A name ai knows no harness by is an error at the file and line
    /// that set it; a name a file beneath that one set is not looked at.
    pub fn first_harness(settings: &Settings) -> Result<Option<Harness>> {
        let loaded = settings.layered::<File>()?;
        let Some(name) = &loaded.config.thread.harness else {
            return Ok(None);
        };
        name.parse().map(Some).map_err(|unknown: anyhow::Error| {
            let sets = |own: &<File as schematic::Config>::Partial| {
                own.thread.as_ref().is_some_and(|t| t.harness.is_some())
            };
            match loaded.files.iter().rev().find(|(_, own)| sets(own)) {
                Some((s, _)) => {
                    let span = toml::from_str::<Spans>(s.text())
                        .ok()
                        .and_then(|f| Some(f.thread?.harness?.span()));
                    let message = format!("thread.harness: {unknown}");
                    Located::new(s.path(), s.text(), span, &message).into()
                }
                None => unknown,
            }
        })
    }
}

/// `[thread] harness` in the user's own `ai.toml` in `homes`, as written: `None` without the file
/// or the key.
pub fn user_harness(homes: &Homes) -> Result<Option<String>> {
    Ok(
        settings_file::file_config::<File>(&homes.settings(), Layer::User)?
            .thread
            .harness,
    )
}

/// Writes `harness` as `[thread] harness` into the user's own `ai.toml` in `homes`, keeping the
/// file's other keys and its comments, a comment beside the old value too, and the file's
/// permissions; makes the file if there is none. The file is written anew through
/// [`file::replace`], so its layout may change where TOML allows, as line ends of `\r\n`
/// becoming `\n`. A link is written through; a link to no file is replaced by the file.
pub fn write_user_harness(homes: &Homes, harness: Harness) -> Result<()> {
    let p = homes.settings();
    let p = fs::canonicalize(&p).unwrap_or(p);
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).at(&p),
    };
    let mut doc: DocumentMut = text.parse().map_err(|e| anyhow!("{}: {e}", pretty(&p)))?;
    let thread = doc
        .entry("thread")
        .or_insert(toml_edit::table())
        .as_table_like_mut()
        .with_context(|| format!("{}: [thread] is not a table.", pretty(&p)))?;
    match thread.get_mut("harness").and_then(|i| i.as_value_mut()) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = harness.name().into();
            *old.decor_mut() = decor;
        }
        None => {
            thread.insert("harness", toml_edit::value(harness.name()));
        }
    }
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir).at(dir)?;
    }
    file::replace(&p, doc.to_string().as_bytes())
}

/// Where a file writes the value of `[thread] harness`.
#[derive(Deserialize)]
struct Spans {
    thread: Option<SpansOfThread>,
}

/// [`Spans`] of the keys of `[thread]`.
#[derive(Deserialize)]
struct SpansOfThread {
    harness: Option<Spanned<String>>,
}

/// How many entries the view shows at each level. Each entry counts one: a turn shown item by
/// item, a turn line, or a line over several turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// Entries in the view.
    pub entries: usize,
    /// The newest turns, every item.
    pub itemised: usize,
    /// The turns before them, message and final reply word for word.
    pub quoted: usize,
    /// The fewest of the fold's newest turns kept on a line each.
    pub one_line: usize,
}

impl Default for Counts {
    fn default() -> Counts {
        Counts {
            entries: 64,
            itemised: 1,
            quoted: 3,
            one_line: 0,
        }
    }
}

impl Counts {
    /// `[thread.view]` as `settings` set it, defaults for the keys no file sets; an error naming
    /// the keys, and the files that set them, when `itemised`, `quoted` and `one-line` add up to
    /// more than `entries`.
    pub fn read(settings: &Settings) -> Result<Counts> {
        let loaded = settings.layered::<File>()?;
        let v = loaded.config.thread.view;
        let d = Counts::default();
        let c = Counts {
            entries: v.entries.unwrap_or(d.entries),
            itemised: v.itemised.unwrap_or(d.itemised),
            quoted: v.quoted.unwrap_or(d.quoted),
            one_line: v.one_line.unwrap_or(d.one_line),
        };
        let sum = c.itemised + c.quoted + c.one_line;
        if sum > c.entries {
            bail!(
                "[thread.view] in {}: itemised + quoted + one-line ({} + {} + {} = {sum}) is more \
                 than entries ({}).",
                setters(&loaded),
                c.itemised,
                c.quoted,
                c.one_line,
                c.entries
            );
        }
        Ok(c)
    }

    /// The entries left to the fold: `entries` less the itemised and quoted turns.
    pub(super) fn fold(&self) -> usize {
        self.entries.saturating_sub(self.itemised + self.quoted)
    }
}

/// The files that set a key of `[thread.view]`, lowest first, joined by "and".
fn setters(loaded: &Layered<File>) -> String {
    loaded
        .files
        .iter()
        .filter_map(|(s, own)| {
            let v = own.thread.as_ref()?.view.as_ref()?;
            let sets = v.entries.is_some()
                || v.itemised.is_some()
                || v.quoted.is_some()
                || v.one_line.is_some();
            sets.then(|| pretty(s.path()))
        })
        .collect::<Vec<_>>()
        .join(" and ")
}
