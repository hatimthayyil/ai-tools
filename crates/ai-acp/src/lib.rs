//! A client of the Agent Client Protocol (ACP), version 1: it starts an agent program, which speaks the
//! protocol over its input and output, opens sessions in it or continues them, sends them prompts, and
//! hands on what comes back. It knows the protocol and nothing of any one agent, and prints nothing.
//!
//! [`Agent`] is the program, from its start to its end. A [`Session`] is one conversation in it, and
//! [`Events`] is all that the agent tells of that session, in the order in which it told it: the
//! updates, the questions for permission, and the end of each turn.
//!
//! The messages themselves are the types of the official crate, here as [`schema`].
//!
//! Everything runs as tasks of the tokio runtime that [`Agent::start`] is called in, which needs its
//! I/O and its time turned on.
//!
//! # Limits
//!
//! - A question for permission that has an option of a kind unknown to the library never reaches the
//!   caller. The library answers the agent with an error.
//! - An agent is ended with all that is in its process group. What a harness starts outside of it, in a
//!   session of its own, goes on unless the harness ends it.
//! - The agent is offered no files and no terminals, so it asks for none.
//! - What an agent tells beside its sessions, such as who is signed in, is not handed on. A record of
//!   the lines has it.

mod agent;
mod error;
mod lines;
mod process;
mod session;

pub use agent_client_protocol::v1::schema;

pub use agent::Agent;
pub use error::Error;
pub use session::{Event, Events, Permission, Session};
