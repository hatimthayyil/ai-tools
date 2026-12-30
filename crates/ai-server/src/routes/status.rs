use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};

use super::{Answer, Failed, Shared, failed, failure};
use crate::api::{self, Identity, Status, Stop};

pub fn routes() -> Router<Arc<Shared>> {
    Router::new()
        .route(api::STATUS, get(status))
        .route(api::STOP, post(stop))
}

async fn status(State(shared): State<Arc<Shared>>) -> Answer<Status> {
    Ok(Json(Status {
        version: shared.identity.version.clone(),
        program: shared.identity.program.clone(),
        data_folder: shared.data_folder.clone(),
        process_id: shared.identity.process_id,
        started: shared.started,
        store: shared.store.status().await.map_err(failed)?,
    }))
}

async fn stop(
    State(shared): State<Arc<Shared>>,
    Json(asked): Json<Stop>,
) -> Result<(StatusCode, Json<Identity>), Failed> {
    let identity = shared.identity.clone();
    if asked.process_id != identity.process_id {
        let error = format!(
            "Process {} is not this server, which is process {}.",
            asked.process_id, identity.process_id
        );
        return Err(failure(StatusCode::CONFLICT, error));
    }
    shared.stop.notify_one();
    Ok((StatusCode::ACCEPTED, Json(identity)))
}
