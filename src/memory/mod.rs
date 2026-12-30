//! `ai memory`: the user's memory, notes that every thread of every project reads, with a tree of summaries
//! over them that a view rolls up to one read. The server keeps it; this asks for it, and words what it says.

mod build;
mod cli;
mod compact;
mod config;
mod cover;
mod grep;
mod hook;
mod index;
mod meta;
pub mod old;
pub mod prov;
mod record;
mod served;
mod stats;
mod usage;
mod writing;
mod zoom;

use std::path::PathBuf;

pub use build::told;
pub use cli::{AWAKE, Cli, Runtime, instructions, spawn_summariser};
pub use config::{Config, Knob, View};
pub use hook::{LONG_PROMPT, REMIND_EVERY, REMINDER};
pub use meta::{Field, Meta};
pub use record::{Kind, Message, Node, Place, ts_of};
pub use served::{Memory, PLACEHOLDER};
pub use writing::{WithBackend, setup};

use crate::settings_file::Homes;

/// The directory of this machine's logs of the memory: how it is used, and the summariser's calls.
pub fn dir(homes: &Homes) -> PathBuf {
    homes.machine.join("memory")
}
