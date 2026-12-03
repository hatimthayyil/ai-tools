//! `[thread]` in `ai.toml`: what the thread commands read from the settings, and the counts the
//! view shows.

use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, de::Error as _};

use crate::{
    file::pretty,
    settings::{Layered, Settings},
    settings_file::positive,
    thread::record::check_name,
};

/// `[thread]` in `ai.toml`. Each file's keys go over those beneath it, key by key.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct Table {
    /// Whether `sync-session` starts the thread's summariser in the background; default true.
    pub summarise_in_background: Option<bool>,
    /// The thread `ai thread resume` resumes when given none; default [`DEFAULT_THREAD`].
    #[setting(partial(serde(deserialize_with = "thread_name", default)))]
    pub default: Option<String>,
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

    /// Whether `sync-session` starts the thread's summariser in the background:
    /// `summarise-in-background`, else true.
    pub fn summarise_in_background(&self) -> bool {
        self.summarise_in_background.unwrap_or(true)
    }

    /// The thread `ai thread resume` resumes when given none.
    pub fn default_thread(&self) -> &str {
        self.default.as_deref().unwrap_or(DEFAULT_THREAD)
    }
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
