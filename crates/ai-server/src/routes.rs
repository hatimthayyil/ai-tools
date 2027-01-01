//! What the server answers. Each area has a file, whose `routes` [`router`] takes in.

mod memory;
mod status;
mod store;
mod threads;

mod archive;
mod changes;
mod conversations;
mod ingest;

pub use self::conversations::Connection;

use std::{path::PathBuf, str::FromStr, sync::Arc};

use axum::{Json, Router, http::StatusCode};
use jiff::Timestamp;
use serde::Serialize;
use tokio::sync::{Notify, watch};

use crate::{
    api::{Failure, Identity},
    conversations::Conversations,
    ingest::Setup,
    summaries::Summaries,
};

/// What the routes share.
pub struct Shared {
    pub identity: Identity,
    pub data_folder: PathBuf,
    pub started: Timestamp,
    pub store: crate::store::Shared,
    pub summaries: Summaries,
    pub conversations: Conversations,
    pub ingest: Arc<Setup>,
    /// Told when a client asks the server to stop.
    pub stop: Arc<Notify>,
    /// Whether the server stops, for the requests that wait.
    pub stopping: watch::Sender<bool>,
}

pub fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .merge(memory::routes())
        .merge(status::routes())
        .merge(store::routes())
        .merge(threads::routes())
        .merge(archive::routes())
        .merge(changes::routes())
        .merge(conversations::routes())
        .merge(ingest::routes())
        .fallback(missing)
        .with_state(shared)
}

/// An answer that is not a success.
type Failed = (StatusCode, Json<Failure>);

fn failure(status: StatusCode, error: impl ToString) -> Failed {
    let error = error.to_string();
    (status, Json(Failure { error }))
}

/// The server could not do what it was asked.
fn failed(error: anyhow::Error) -> Failed {
    failure(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
}

type Answer<T> = Result<Json<T>, Failed>;

fn found<T: Serialize>(found: Option<T>, what: impl FnOnce() -> String) -> Answer<T> {
    found
        .map(Json)
        .ok_or_else(|| failure(StatusCode::NOT_FOUND, what()))
}

/// What a part of the path says.
fn read<T: FromStr<Err: ToString>>(text: &str) -> Result<T, Failed> {
    text.parse()
        .map_err(|e: T::Err| failure(StatusCode::BAD_REQUEST, e))
}

async fn missing() -> Failed {
    failure(
        StatusCode::NOT_FOUND,
        "The server has nothing at this path.",
    )
}
