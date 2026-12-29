//! What the server answers.

use std::sync::Arc;

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};

use crate::api::{self, Failure, Status};

/// What the routes share.
pub struct Shared {
    pub status: Status,
}

pub fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(api::STATUS, get(status))
        .fallback(missing)
        .with_state(shared)
}

async fn status(State(shared): State<Arc<Shared>>) -> Json<Status> {
    Json(shared.status.clone())
}

async fn missing() -> (StatusCode, Json<Failure>) {
    let error = "The server has nothing at this path.".to_owned();
    (StatusCode::NOT_FOUND, Json(Failure { error }))
}
