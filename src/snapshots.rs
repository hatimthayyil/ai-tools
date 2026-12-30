//! `[snapshots]`, in the user's own `ai.toml` alone: where the server writes the export of the
//! store, and how often.
//!
//! ```toml
//! [snapshots]
//! folder = "~/.ai/export"
//! every = "24h"
//! ```

use std::time::Duration;

use ai_server::Snapshots;
use anyhow::Result;

use crate::{
    backup::config::{HomePath, every},
    settings_file::{self, Homes, Layer},
};

/// `[snapshots]` as the file holds it.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[serde(expecting = "a table")]
struct Table {
    folder: Option<HomePath>,
    #[setting(partial(serde(deserialize_with = "every", default)))]
    every: Option<Duration>,
}

/// The user's `ai.toml` as `[snapshots]` reads it: that table, the others left to the parts that read
/// them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested)]
    snapshots: Table,
}

/// `[snapshots]` of the user's `ai.toml` in `~/.ai`: unset, a snapshot a day to `~/.ai/export`. A bad
/// key or value is an error at its place in the file.
pub fn load(homes: &Homes) -> Result<Snapshots> {
    let set = settings_file::file_config::<File>(&homes.settings(), Layer::User)?.snapshots;
    Ok(Snapshots {
        folder: match set.folder {
            Some(folder) => folder.under(&homes.home),
            None => homes.machine.join("export"),
        },
        every: set.every.unwrap_or(Duration::from_secs(24 * 60 * 60)),
    })
}
