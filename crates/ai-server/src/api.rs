//! What the server and its clients say to each other: the paths, and the JSON bodies.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// `GET`: the [`Status`] of the server.
pub const STATUS: &str = "/v1/status";

/// Which server this is.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    /// The version of `ai` that it runs.
    pub version: String,
    pub data_folder: PathBuf,
    pub process_id: u32,
    pub started: Timestamp,
}

/// The body of every answer that is not a success.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Failure {
    /// What went wrong, in a sentence for the user.
    pub error: String,
}
