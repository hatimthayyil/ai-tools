//! `[store]` in `ai.toml`: how `~/ai`, the git repository that holds the memory and the threads,
//! is kept.

use std::fmt;

use anyhow::Result;
use bytesize::ByteSize;
use serde::{
    Deserializer,
    de::{self, Unexpected, Visitor},
};

use crate::settings::Settings;

/// `[store]` in `ai.toml`. Each file's keys go over those beneath it, key by key.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct Table {
    /// The bytes of loose objects written to `~/ai` since the last `git gc` past which a commit
    /// starts the next; default [`GC_THRESHOLD`]. At 0, every commit that writes an object starts
    /// one.
    #[setting(partial(serde(deserialize_with = "size", default)))]
    pub gc_threshold: Option<u64>,
}

/// An `ai.toml` as `[store]` reads it: that table, the others left to the parts that read them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested)]
    store: Table,
}

/// [`Table::gc_threshold`] unset: 32 MiB.
pub const GC_THRESHOLD: u64 = 32 << 20;

/// The units a size takes, one of them after its number.
const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];

impl Table {
    /// `[store]` as `settings` set it, each file's keys over those beneath it.
    pub fn read(settings: &Settings) -> Result<Table> {
        Ok(settings.layered::<File>()?.config.store)
    }

    /// The bytes of loose objects `~/ai` holds before a commit starts `git gc` on it.
    pub fn gc_threshold(&self) -> u64 {
        self.gc_threshold.unwrap_or(GC_THRESHOLD)
    }
}

/// A size as [`Size`] reads one.
fn size<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    d.deserialize_str(Size).map(Some)
}

/// A number, a space or none, and a binary unit of [`UNITS`] in any case: `32 MiB`, `1.5GiB`.
/// A bare number, and the decimal units bytesize also reads (`MB`, `M`), are refused: a bare
/// number has no unit, and `32M` would be 32 000 000 bytes.
struct Size;

impl Visitor<'_> for Size {
    type Value = u64;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "a size: a number and one of {}, such as \"32 MiB\"",
            UNITS.join(", ")
        )
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<u64, E> {
        let given = v.trim();
        let unit = given
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.')
            .trim_start();
        let bytes = UNITS
            .iter()
            .any(|u| u.eq_ignore_ascii_case(unit))
            .then(|| given.parse::<ByteSize>().ok())
            .flatten();
        bytes
            .map(|b| b.as_u64())
            .ok_or_else(|| E::invalid_value(Unexpected::Str(v), &self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Table, String> {
        let mut loader = schematic::ConfigLoader::<File>::new();
        loader.code(text, "/home/u/.ai/ai.toml").unwrap();
        loader
            .load()
            .map(|l| l.config.store)
            .map_err(|e| crate::error::line(&crate::settings_file::located(e)))
    }

    fn threshold(value: &str) -> Result<u64, String> {
        read(&format!("[store]\ngc-threshold = {value}\n")).map(|t| t.gc_threshold())
    }

    #[test]
    fn unset_is_32_mib() {
        assert_eq!(read("").unwrap().gc_threshold(), 32 << 20);
        assert_eq!(read("[store]\n").unwrap().gc_threshold(), 32 << 20);
    }

    #[test]
    fn a_number_and_a_binary_unit_is_a_size() {
        for (given, bytes) in [
            ("\"32 MiB\"", 32 << 20),
            ("\"32MiB\"", 32 << 20),
            ("\"32 mib\"", 32 << 20),
            ("\"1 GiB\"", 1 << 30),
            ("\"1.5 GiB\"", 3 << 29),
            ("\"512 KiB\"", 512 << 10),
            ("\"100 B\"", 100),
            ("\"0 B\"", 0),
        ] {
            assert_eq!(threshold(given), Ok(bytes), "{given}");
        }
    }

    #[test]
    fn a_bare_number_or_a_decimal_unit_is_refused() {
        for given in [
            "\"32\"",
            "32",
            "\"32 MB\"",
            "\"32M\"",
            "\"32 Mi\"",
            "\"MiB\"",
            "\"-1 MiB\"",
            "\"\"",
        ] {
            let e = threshold(given).unwrap_err();
            assert!(
                e.contains("expected a size: a number and one of B, KiB, MiB, GiB, TiB"),
                "{given}: {e}"
            );
        }
    }
}
