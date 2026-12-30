//! `ai memory`: the user's memory, an append-only store of notes that every thread of every
//! project reads, with a tree of summaries over the notes that a view rolls up to one read.

mod build;
mod cli;
mod compact;
mod config;
mod cover;
mod grep;
mod hook;
mod index;
mod meta;
pub mod prov;
mod record;
mod served;
mod stats;
mod store;
mod usage;
mod view;
mod writing;
mod zoom;

pub use build::{Build, told};
pub use cli::{AWAKE, Cli, Runtime, instructions, spawn_summariser, view_text};
pub use compact::{
    COMPACT, Compactor, Event, GaveUp, Job, Options, RETRIES, RETRY, RETRY_MAX, SourceText, Step,
    summarize,
};
pub use config::{Config, Knob, View};
pub use cover::cover;
pub use hook::{LONG_PROMPT, REMIND_EVERY, REMINDER};
pub use meta::{Field, Meta};
pub use record::{Kind, Message, Node, Place, now, ts_of, valid_ts};
pub use served::Memory;
pub use store::{
    Append, Built, CompleteTree, CopyTree, DropTree, Import, Init, ME, MarkStale, NOTES, PutNode,
    REF, STATE, Site, Snapshot, State, Store, TREES, UseTree, WRITE_LOCK,
};
pub use view::{HIDDEN, Mem, PLACEHOLDER};
pub use writing::{WithBackend, setup};
pub use zoom::zoom;
