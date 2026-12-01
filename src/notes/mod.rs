//! Notes: a global knowledge store for agents, claims filed in a tree of summarised topics, kept
//! in `~/.ai/notes`.

mod cli;
mod leaf;
mod store;
mod summary;
mod topic;

pub use cli::{Cli, Runtime, VIEW_MAX};
pub use leaf::{Confidence, Front, LEAF_MAX, Leaf};
pub use store::{ME, Node, SUMMARY, Store, Summary};
pub use summary::{GIST_MAX, PROMPT, SCOPE_MAX};
pub use topic::Topic;
