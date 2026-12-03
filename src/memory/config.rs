//! `[memory]` in `ai.toml`: the sizes of the memory's view and notes.

use anyhow::Result;
use serde::{Deserialize, Deserializer, de::Error};

use crate::{settings::Settings, summariser::NODE};

/// The longest note: one node, so it is its own line of the view.
pub const NOTE_MAX: u64 = NODE as u64;

/// How far past `entry-chars` a note may run before it is refused.
pub const NOTE_GRACE: u64 = 40;

/// The longest note accepted for a target of `entry-chars` characters.
pub fn note_limit(target: u64) -> u64 {
    (target + NOTE_GRACE).min(NOTE_MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Knob {
    ViewLines,
    EntryChars,
}

impl Knob {
    pub const ALL: [Knob; 2] = [Knob::ViewLines, Knob::EntryChars];

    /// Its key under `[memory]` in `ai.toml`, dotted through nested tables.
    pub fn key(self) -> &'static str {
        match self {
            Knob::ViewLines => "view.lines",
            Knob::EntryChars => "entry-chars",
        }
    }

    pub fn default(self) -> u64 {
        match self {
            Knob::ViewLines => 96,
            Knob::EntryChars => 280,
        }
    }

    pub fn what(self) -> String {
        match self {
            Knob::ViewLines => "how many lines view prints".into(),
            Knob::EntryChars => {
                format!("the length a note aims for, in characters; {NOTE_GRACE} more are accepted")
            }
        }
    }

    fn check(self, n: u64) -> Result<u64, String> {
        if n == 0 {
            return Err("must be a positive whole number".into());
        }
        if self == Knob::EntryChars && n > NOTE_MAX {
            return Err(format!(
                "is at most {NOTE_MAX}: a note has to fit one line of the view"
            ));
        }
        Ok(n)
    }

    fn read<'de, D: Deserializer<'de>>(self, d: D) -> Result<Option<u64>, D::Error> {
        self.check(u64::deserialize(d)?)
            .map(Some)
            .map_err(D::Error::custom)
    }
}

/// `[memory]` in `ai.toml`: the sizes it sets; every other knob follows the tool's default.
/// Each file's sizes go over those beneath it, key by key.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct Config {
    #[setting(nested)]
    pub view: View,
    #[setting(partial(serde(deserialize_with = "entry_chars", default)))]
    pub entry_chars: Option<u64>,
}

/// `[memory.view]`: the sizes of `ai memory view`.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[serde(expecting = "a table")]
pub struct View {
    #[setting(partial(serde(deserialize_with = "view_lines", default)))]
    pub lines: Option<u64>,
}

/// An `ai.toml` as `[memory]` reads it: that table, the others left to the parts that read them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested)]
    memory: Config,
}

fn view_lines<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Knob::ViewLines.read(d)
}

fn entry_chars<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Knob::EntryChars.read(d)
}

impl Config {
    pub fn get(&self, k: Knob) -> u64 {
        self.overridden(k).unwrap_or(k.default())
    }

    pub fn overridden(&self, k: Knob) -> Option<u64> {
        match k {
            Knob::ViewLines => self.view.lines,
            Knob::EntryChars => self.entry_chars,
        }
    }

    /// `[memory]` as `settings` set it, each file's sizes over those beneath it.
    pub fn read(settings: &Settings) -> Result<Config> {
        Ok(settings.layered::<File>()?.config.memory)
    }
}
