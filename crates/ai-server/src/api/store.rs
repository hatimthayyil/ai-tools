//! The store as a whole: how it is, and its export.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// `POST`: brings the export up to date, and answers with the [`Export`].
pub const EXPORT: &str = "/v1/export";

/// `POST`: adds to the export what the store has and it lacks, without a snapshot, and answers with the
/// [`Export`]. It is for those who ask often.
pub const UPDATE_EXPORT: &str = "/v1/export/update";

/// The store of a server.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoreStatus {
    /// The device that it adds records as.
    pub device: String,
    /// How many records it holds, of every device.
    pub records: u64,
    pub snapshot: SnapshotStatus,
    #[serde(default)]
    pub archive: ArchiveStatus,
    /// Why it takes no more records, once a snapshot found it damaged.
    pub damage: Option<String>,
}

/// How the snapshots of the store go.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SnapshotStatus {
    /// When the last one was taken; absent until the server has looked.
    pub last: Option<Timestamp>,
    /// Why the server's latest try at one failed, if it did.
    pub failure: Option<String>,
    /// Files in the export's folder of records that the export did not make.
    pub strays: Vec<PathBuf>,
}

/// How the checks of the archive go, which compare all that it has with the records of the store.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ArchiveStatus {
    /// When the last one found all of it as it should be.
    pub last: Option<Timestamp>,
    /// What the latest one found wrong, or why it could not be made.
    pub failure: Option<String>,
}

/// The complete export of the store, up to date.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Export {
    pub folder: PathBuf,
    /// The time that it is of.
    pub time: Timestamp,
    /// Files in its folder of records that it did not make.
    pub strays: Vec<PathBuf>,
}
