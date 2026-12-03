//! `[thread]` in `ai.toml`: what the thread commands read from the settings, and the counts the
//! view shows.

use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, de::Error as _};

use crate::{settings::Settings, settings_file::positive, thread::record::check_name};

/// `[thread]` in `ai.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Table {
    /// Whether `sync-session` starts the background summariser; default true.
    pub background: Option<bool>,
    /// The thread `ai thread resume` resumes when given none; default [`DEFAULT_THREAD`].
    #[serde(deserialize_with = "thread_name")]
    pub default: Option<String>,
    pub view: View,
    /// The MiB of loose objects written to `~/ai` since the last `git gc` before a commit starts the
    /// next.
    pub gc_after_mib: Option<u64>,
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
        settings.part("thread", Table::over)
    }

    /// These settings, then `base`'s for those unset here.
    fn over(self, base: Table) -> Table {
        Table {
            background: self.background.or(base.background),
            default: self.default.or(base.default),
            view: self.view.over(base.view),
            gc_after_mib: self.gc_after_mib.or(base.gc_after_mib),
        }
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

/// `[thread.view]` in `ai.toml`: how many entries the view shows at each level, as [`Counts`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct View {
    #[serde(deserialize_with = "positive")]
    pub total: Option<usize>,
    #[serde(deserialize_with = "positive")]
    pub latest: Option<usize>,
    pub recent: Option<usize>,
    pub single: Option<usize>,
}

impl View {
    /// The counts, defaults for those unset; an error naming the keys when `latest`, `recent`
    /// and `single` add up to more than `total`.
    pub fn counts(&self) -> Result<Counts> {
        let d = Counts::default();
        let c = Counts {
            total: self.total.unwrap_or(d.total),
            latest: self.latest.unwrap_or(d.latest),
            recent: self.recent.unwrap_or(d.recent),
            single: self.single.unwrap_or(d.single),
        };
        let sum = c.latest + c.recent + c.single;
        if sum > c.total {
            bail!(
                "[thread.view]: latest + recent + single ({} + {} + {} = {sum}) is more than total \
                 ({}).",
                c.latest,
                c.recent,
                c.single,
                c.total
            );
        }
        Ok(c)
    }

    /// These settings, then `base`'s for those unset here.
    pub fn over(self, base: View) -> View {
        View {
            total: self.total.or(base.total),
            latest: self.latest.or(base.latest),
            recent: self.recent.or(base.recent),
            single: self.single.or(base.single),
        }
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
    /// The entries left to the fold: `total` less the turns shown item by item.
    pub(super) fn fold(&self) -> usize {
        self.total.saturating_sub(self.latest + self.recent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_over_the_total_are_an_error_naming_the_keys() {
        let view = View {
            total: Some(5),
            single: Some(2),
            ..View::default()
        };
        let err = view.counts().unwrap_err().to_string();
        assert_eq!(
            err,
            "[thread.view]: latest + recent + single (1 + 3 + 2 = 6) is more than total (5)."
        );
        assert_eq!(View::default().counts().unwrap(), Counts::default());
    }
}
