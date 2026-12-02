//! `[thread]` in `ai.toml`: what the thread commands read from the settings, and the counts the
//! view shows.

use anyhow::{Result, bail};
use schematic::{ConfigLoadResult, Source};
use serde::{Deserialize, Deserializer, de::Error as _};

use crate::{
    file::pretty, settings::Settings, settings_file::positive, thread::record::check_name,
};

/// `[thread]` in `ai.toml`. Each file's keys go over those beneath it, key by key.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct Table {
    /// Whether `sync-session` starts the background summariser; default true.
    pub background: Option<bool>,
    /// The thread `ai thread resume` resumes when given none; default [`DEFAULT_THREAD`].
    #[setting(partial(serde(deserialize_with = "thread_name", default)))]
    pub default: Option<String>,
    #[setting(nested)]
    pub view: View,
    /// The MiB of loose objects written to `~/ai` since the last `git gc` before a commit starts the
    /// next.
    pub gc_after_mib: Option<u64>,
}

/// `[thread.view]` in `ai.toml`: how many entries the view shows at each level, as [`Counts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, schematic::Config)]
#[serde(expecting = "a table")]
pub struct View {
    #[setting(partial(serde(deserialize_with = "positive", default)))]
    pub total: Option<usize>,
    #[setting(partial(serde(deserialize_with = "positive", default)))]
    pub latest: Option<usize>,
    pub recent: Option<usize>,
    pub single: Option<usize>,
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

/// [`Table::gc_after_mib`] unset.
const GC_AFTER_MIB: u64 = 32;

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

    /// Whether `sync-session` starts the background summariser: `background`, else true.
    pub fn background(&self) -> bool {
        self.background.unwrap_or(true)
    }

    /// The thread `ai thread resume` resumes when given none.
    pub fn default_thread(&self) -> &str {
        self.default.as_deref().unwrap_or(DEFAULT_THREAD)
    }

    /// The bytes of loose objects `~/ai` holds before a commit starts `git gc` on it.
    pub fn gc_after(&self) -> u64 {
        self.gc_after_mib
            .unwrap_or(GC_AFTER_MIB)
            .saturating_mul(1 << 20)
    }
}

/// How many entries the view shows at each level. Each entry counts one: a turn shown item by
/// item, a turn line, or a line over several turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// Entries in the view.
    pub total: usize,
    /// The newest turns, every item.
    pub latest: usize,
    /// The turns before them, message and final reply word for word.
    pub recent: usize,
    /// The fewest of the fold's newest turns kept on a line each.
    pub single: usize,
}

impl Default for Counts {
    fn default() -> Counts {
        Counts {
            total: 64,
            latest: 1,
            recent: 3,
            single: 0,
        }
    }
}

impl Counts {
    /// `[thread.view]` as `settings` set it, defaults for the keys no file sets; an error naming
    /// the keys, and the files that set them, when `latest`, `recent` and `single` add up to more
    /// than `total`.
    pub fn read(settings: &Settings) -> Result<Counts> {
        let loaded = settings.layered::<File>()?;
        let v = loaded.config.thread.view;
        let d = Counts::default();
        let c = Counts {
            total: v.total.unwrap_or(d.total),
            latest: v.latest.unwrap_or(d.latest),
            recent: v.recent.unwrap_or(d.recent),
            single: v.single.unwrap_or(d.single),
        };
        let sum = c.latest + c.recent + c.single;
        if sum > c.total {
            bail!(
                "[thread.view] in {}: latest + recent + single ({} + {} + {} = {sum}) is more \
                 than total ({}).",
                setters(&loaded),
                c.latest,
                c.recent,
                c.single,
                c.total
            );
        }
        Ok(c)
    }

    /// The entries left to the fold: `total` less the turns shown item by item.
    pub(super) fn fold(&self) -> usize {
        self.total.saturating_sub(self.latest + self.recent)
    }
}

/// The files that set a key of `[thread.view]`, lowest first, joined by "and".
fn setters(loaded: &ConfigLoadResult<File>) -> String {
    loaded
        .layers
        .iter()
        .filter_map(|l| {
            let v = l.partial.thread.as_ref()?.view.as_ref()?;
            let sets =
                v.total.is_some() || v.latest.is_some() || v.recent.is_some() || v.single.is_some();
            match &l.source {
                Source::Code { path, .. } if sets => Some(pretty(path)),
                _ => None,
            }
        })
        .collect::<Vec<_>>()
        .join(" and ")
}
