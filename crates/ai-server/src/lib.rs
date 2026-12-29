//! The server of `ai`, and the client by which its commands ask it.
//!
//! One server runs for each data folder. It listens on a socket in that folder, which only the
//! user's own programs may reach, and speaks HTTP with JSON bodies, the version of the interface in
//! each path. [`server`] is its process, `routes` what it answers, `store` what it keeps, [`client`] the
//! other end, and [`api`] what the two say to each other. [`service`] has the user's service manager run
//! the server.

pub mod api;
pub mod client;
mod lock;
mod routes;
pub mod server;
pub mod service;
mod socket;
mod store;

pub use socket::path as socket_path;
pub use store::export::{Snapshots, write_text};
