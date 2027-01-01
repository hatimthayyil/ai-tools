use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{Query, State, rejection::QueryRejection},
    routing::get,
};
use tokio::time::{Instant, sleep_until};

use super::{Answer, Shared, failed, failure};
use crate::api::{self, Changes, LONGEST_WAIT, Since};

pub fn routes() -> Router<Arc<Shared>> {
    Router::new().route(api::CHANGES, get(changes))
}

async fn changes(
    State(shared): State<Arc<Shared>>,
    asked: Result<Query<Since>, QueryRejection>,
) -> Answer<Changes> {
    let Query(Since { since, wait }) = asked.map_err(|e| failure(e.status(), e.body_text()))?;
    let wait = Duration::from_secs(wait.unwrap_or_default().min(LONGEST_WAIT));
    let end = Instant::now() + wait;
    // Before the store is looked at, so that no change comes between.
    let mut placed = shared.store.placed();
    let mut stopping = shared.stopping.subscribe();
    loop {
        let point = since.clone();
        let changes = shared
            .store
            .with(move |store| store.changes(point.as_ref()))
            .await
            .map_err(failed)?;
        let is_told = since.is_none() || changes.is_whole || !changes.threads.is_empty();
        if is_told || *stopping.borrow() || Instant::now() >= end {
            return Ok(Json(changes));
        }
        tokio::select! {
            _ = placed.changed() => {}
            _ = stopping.changed() => {}
            () = sleep_until(end) => {}
        }
    }
}
