//! What the server answers.

use std::{path::PathBuf, sync::Arc};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use jiff::Timestamp;
use tokio::sync::Notify;

use crate::{
    api::{self, Failure, Identity, Status, Stop},
    store,
};

/// What the routes share.
pub struct Shared {
    pub identity: Identity,
    pub data_folder: PathBuf,
    pub started: Timestamp,
    pub store: store::Shared,
    /// Told when a client asks the server to stop.
    pub stop: Arc<Notify>,
}

pub fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(api::STATUS, get(status))
        .route(api::STOP, post(stop))
        .fallback(missing)
        .with_state(shared)
}

async fn status(
    State(shared): State<Arc<Shared>>,
) -> Result<Json<Status>, (StatusCode, Json<Failure>)> {
    match shared.store.status().await {
        Ok(store) => Ok(Json(Status {
            version: shared.identity.version.clone(),
            program: shared.identity.program.clone(),
            data_folder: shared.data_folder.clone(),
            process_id: shared.identity.process_id,
            started: shared.started,
            store,
        })),
        Err(e) => {
            let error = format!("{e:#}");
            Err((StatusCode::INTERNAL_SERVER_ERROR, Json(Failure { error })))
        }
    }
}

async fn stop(
    State(shared): State<Arc<Shared>>,
    Json(asked): Json<Stop>,
) -> Result<(StatusCode, Json<Identity>), (StatusCode, Json<Failure>)> {
    let identity = shared.identity.clone();
    if asked.process_id != identity.process_id {
        let error = format!(
            "Process {} is not this server, which is process {}.",
            asked.process_id, identity.process_id
        );
        return Err((StatusCode::CONFLICT, Json(Failure { error })));
    }
    shared.stop.notify_one();
    Ok((StatusCode::ACCEPTED, Json(identity)))
}

async fn missing() -> (StatusCode, Json<Failure>) {
    let error = "The server has nothing at this path.".to_owned();
    (StatusCode::NOT_FOUND, Json(Failure { error }))
}
