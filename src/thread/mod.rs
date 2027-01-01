//! Threads: perpetual conversations that sessions of any harness attach to, kept per project in
//! `~/ai`, with a tree of summaries over their turns.

mod backup;
mod cli;
pub mod complete;
mod holder;
pub mod id;
pub mod model;
pub mod record;
pub mod render;
mod reply;
pub mod rollup;
pub mod shape;
pub mod source;
mod store;
mod summarise;
mod sync;
mod table;
#[cfg(test)]
pub(crate) mod testing;
mod view;
pub mod write;

pub use cli::{
    Cli, Commit, NO_PAIR, NOT_ATTACHED, NoPair, Resume, Session, THREAD_HELP, ThreadView,
    VIEW_HELP, thread_view,
};
pub use id::Id;
pub use model::{
    Belongs, Entry, EntryPart, Item, Kind, Marker, Parent, Place, Reading, Says, Sender, SourceId,
    Transcript, Tree, Turn, TurnEnd, What, turns,
};
pub use record::{Agent, Binding, Head, Key, Line, LineKind, check_name, pair, paired, parent};
pub use rollup::{Branch, Part, Rollup, Source};
pub use source::{Version, restore};
pub use store::{
    ATTACHMENTS, Added, FORMAT, ITEMS, LINES, Mark, OLD_DIR, Rows, SESSIONS, SOURCES,
    SUBAGENT_ITEMS, SUBAGENTS, Snapshot, Store, THREADS, Thread, ThreadInfo, everywhere, local,
    refuse_old, split_address,
};
pub use summarise::{
    Built, OnFail, Preview, PreviewLine, Rewrote, STREAK, build, plan, preview, rebuild, rewrite,
    summarise,
};
pub use sync::read;
pub use table::{Counts, Table, View, user_harness, write_user_harness};
