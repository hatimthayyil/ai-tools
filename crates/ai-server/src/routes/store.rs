use std::sync::Arc;

use axum::{Json, Router, extract::State, routing::post};

use super::{Answer, Shared, failed};
use crate::api::{self, Export};

pub fn routes() -> Router<Arc<Shared>> {
    Router::new().route(api::EXPORT, post(export))
}

async fn export(State(shared): State<Arc<Shared>>) -> Answer<Export> {
    shared.store.export().await.map(Json).map_err(failed)
}
