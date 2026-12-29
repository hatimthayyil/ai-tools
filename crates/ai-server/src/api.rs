//! What the server and its clients say to each other: the paths, and the JSON bodies.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// `GET`: the [`Status`] of the server.
pub const STATUS: &str = "/v1/status";

/// `POST` with a [`Stop`]: the server stops. It answers with its [`Status`] as soon as it has begun to.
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
}

/// Which server is to stop. Another than the one asked refuses with 409, so that who asks the server it
/// knows never stops the one that came after it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stop {
    pub process_id: u32,
}

/// The part of a [`Status`] that every version of the server tells, and so all that a client may read of
/// one that may be older.
#[derive(Clone, Debug, Deserialize)]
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
