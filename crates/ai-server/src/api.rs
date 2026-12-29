//! What the server and its clients say to each other: the paths, and the JSON bodies.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// `GET`: the [`Status`] of the server.
pub const STATUS: &str = "/v1/status";

/// `POST` with a [`Stop`]: the server stops. It answers with its [`Identity`] as soon as it has begun to.
pub const STOP: &str = "/v1/stop";

/// Which server this is.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    /// The version of `ai` that it runs.
    pub version: String,
    /// The file of the program that runs it.
    pub program: PathBuf,
    pub data_folder: PathBuf,
    pub process_id: u32,
    pub started: Timestamp,
    pub store: StoreStatus,
}

/// Which server is to stop. Another than the one asked refuses with 409, so that who asks the server it
/// knows never stops the one that came after it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stop {
    pub process_id: u32,
}

/// The part of a [`Status`] that every version of the server tells, and so all that a client may read of
/// one that may be older.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Identity {
    pub version: String,
    /// The file of the program that runs it.
    pub program: PathBuf,
    pub process_id: u32,
}

/// The body of every answer that is not a success.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Failure {
    /// What went wrong, in a sentence for the user.
    pub error: String,
}

/// The store of a server.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoreStatus {
    /// The device that it adds records as.
    pub device: String,
    /// How many records it holds, of every device.
    pub records: u64,
    pub snapshot: SnapshotStatus,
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

/// The complete export of the store, up to date.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Export {
    pub folder: PathBuf,
    /// The time that it is of.
    pub time: Timestamp,
    /// Files in its folder of records that it did not make.
    pub strays: Vec<PathBuf>,
}
