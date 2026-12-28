//! The rule book: the rules that Hatim and his agents keep, and which of them an agent is shown
//! for a tool call that it makes. `spec/rule/` specifies it, and [`ai_core::rule`] is its Rust.

mod book;
mod cli;
mod hook;
mod matcher;

pub use cli::Cli;
