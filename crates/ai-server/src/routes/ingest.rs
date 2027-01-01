use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Query, State},
    http::StatusCode,
    routing::get,
};

use super::{Answer, Failed, Shared, failed, failure};
use crate::{
    api::{self, HarnessFile, Ingested, LONGEST_INGEST, NewBytes, Read},
    ingest::{self, Refused},
};

pub fn routes() -> Router<Arc<Shared>> {
    let work = get(read_of).post(ingest);
    Router::new()
        .route(api::INGEST, work)
        .layer(DefaultBodyLimit::max(LONGEST_INGEST))
}

async fn read_of(
    State(shared): State<Arc<Shared>>,
    Query(file): Query<HarnessFile>,
) -> Answer<Read> {
    let (setup, archive) = (shared.ingest.clone(), shared.store.archive());
    let work = move |store: &_| ingest::read_of(&setup, store, &archive, &file);
    let read = shared.store.with(work).await.map_err(failed)?;
    read.map(|newest| Json(Read { newest })).map_err(refused)
}

async fn ingest(
    State(shared): State<Arc<Shared>>,
    Query(new): Query<NewBytes>,
    bytes: Bytes,
) -> Answer<Ingested> {
    let (setup, archive) = (shared.ingest.clone(), shared.store.archive());
    let work = move |store: &_| ingest::ingest(&setup, store, &archive, &new, &bytes);
    let ingested = shared.store.with(work).await.map_err(failed)?;
    ingested.map(Json).map_err(refused)
}

fn refused(refused: Refused) -> Failed {
    let status = match refused {
        Refused::Here(_) => StatusCode::FORBIDDEN,
        Refused::NotNext(_) => StatusCode::CONFLICT,
        Refused::Rewritten(_)
        | Refused::NotOfSession(_)
        | Refused::Unread(_)
        | Refused::Damaged { .. } => StatusCode::UNPROCESSABLE_ENTITY,
    };
    failure(status, refused)
}
