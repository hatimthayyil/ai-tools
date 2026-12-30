use std::sync::Arc;

use axum::{Json, Router, extract::State, routing::post};

use super::{Answer, Shared, failed};
use crate::api::{self, Export};

pub fn routes() -> Router<Arc<Shared>> {
    Router::new()
        .route(api::EXPORT, post(export))
        .route(api::UPDATE_EXPORT, post(update_export))
}

async fn export(State(shared): State<Arc<Shared>>) -> Answer<Export> {
    shared.store.export().await.map(Json).map_err(failed)
}

async fn update_export(State(shared): State<Arc<Shared>>) -> Answer<Export> {
    shared.store.update_export().await.map(Json).map_err(failed)
}
