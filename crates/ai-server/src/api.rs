//! What the server and its clients say to each other: the paths, and the JSON bodies. Each area has a
//! file here, one in `routes` and one in `client`.

mod archive;
mod change;
mod id;
mod ingest;
mod memory;
mod name;
mod operation;
mod status;
mod store;
mod thread;

use serde::{Deserialize, Serialize};

pub use self::{id::*, memory::*, name::*, operation::*, status::*, store::*, thread::*};

pub use self::{archive::*, change::*, ingest::*};

pub mod conversation;

/// The body of every answer that is not a success.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Failure {
    /// What went wrong, in a sentence for the user.
    pub error: String,
}
