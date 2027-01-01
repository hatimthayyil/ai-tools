//! The server of `ai`, and the client by which its commands ask it.
//!
//! One server runs for each data folder. It listens on a socket in that folder, which only the
//! user's own programs may reach, and speaks HTTP with JSON bodies, the version of the interface in
//! each path. [`server`] is its process, `routes` what it answers, `store` what it keeps, `archive` the
//! files of harnesses that it keeps beside that, [`conversations`] the harnesses that it runs, [`client`] the other end, and [`api`] what the two say to
//! each other. [`ingest`] reads the sessions of harnesses into the store, and `items` tells what was read. [`service`] has the user's
//! service manager run the server.

pub mod api;
mod archive;
pub mod client;
pub mod conversations;
pub mod ingest;
mod items;
mod lock;
mod routes;
pub mod server;
pub mod service;
mod socket;
mod store;
pub mod summaries;

pub use archive::path as archive_path;
pub use socket::path as socket_path;
pub use store::{
    exists as store_exists,
    export::{
        Snapshots, hold_to_read as hold_export, try_hold_to_read as try_hold_export, write_text,
    },
    ingest::session_of,
};
