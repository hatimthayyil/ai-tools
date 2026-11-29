mod api;
mod backend;
pub mod claude;
mod cli;
mod compact;
mod config;
mod cover;
mod grep;
mod hook;
pub mod log;
mod meta;
pub mod prov;
mod record;
mod stats;
mod store;
mod tree;
mod usage;
mod view;
mod witness;
mod zoom;

#[cfg(test)]
pub(crate) use api::tests as fake_api;
pub use api::{Api, Provider};
pub use backend::{Backend, Block, Conversation, MakeBackend, Usage};
pub use claude::{CALLS, ClaudeCode};
pub use cli::{AWAKE, Cli, Runtime, broken_pipe, plural, spawn_summariser, store_dir};
pub use compact::{
    COMPACT, Compactor, Event, GaveUp, JOBS, Job, Options, RETRIES, RETRY, RETRY_MAX, SCALE, Spend,
    Step, TRIES, ruler, summarize, write_line,
};
pub use config::{Config, Knob, View};
pub use cover::cover;
pub use grep::{excerpt, quote, word};
pub use hook::{LONG_PROMPT, REMIND_EVERY, REMINDER};
pub use meta::{Field, Meta};
pub use record::{Kind, Message, Node, Place, Who, flat, now, valid_ts};
pub use store::{
    Built, DIR_VAR, Import, ME, NOTES, REF, STATE, Site, Snapshot, State, Store, TREES,
};
pub use tree::{Coord, LEVELS, NODE, WORDS, ancestors, limit, overlapping};
pub use view::{HIDDEN, Mem, PLACEHOLDER, VIEW};
pub use witness::{WITNESS, Witnessed, settle};
pub use zoom::zoom;
