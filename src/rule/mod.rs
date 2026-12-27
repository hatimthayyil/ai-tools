//! The rule book: the rules that Hatim and his agents keep, and which of them an agent is shown
//! when it is about to make a tool call. `spec/rule/` specifies it, and [`logic`] is its Rust.

mod book;
mod cli;
pub mod logic;
#[cfg(test)]
mod replay;

pub use cli::Cli;
