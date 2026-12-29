//! What the server answers.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use tokio::sync::Notify;

use crate::api::{self, Failure, Status, Stop};

/// What the routes share.
pub struct Shared {
    pub status: Status,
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

async fn status(State(shared): State<Arc<Shared>>) -> Json<Status> {
    Json(shared.status.clone())
}

async fn stop(
    State(shared): State<Arc<Shared>>,
    Json(asked): Json<Stop>,
) -> Result<(StatusCode, Json<Status>), (StatusCode, Json<Failure>)> {
    let status = shared.status.clone();
    if asked.process_id != status.process_id {
        let error = format!(
            "Process {} is not this server, which is process {}.",
            asked.process_id, status.process_id
        );
        return Err((StatusCode::CONFLICT, Json(Failure { error })));
    }
    shared.stop.notify_one();
    Ok((StatusCode::ACCEPTED, Json(status)))
}

async fn missing() -> (StatusCode, Json<Failure>) {
    let error = "The server has nothing at this path.".to_owned();
    (StatusCode::NOT_FOUND, Json(Failure { error }))
}
