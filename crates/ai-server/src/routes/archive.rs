use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::StatusCode,
    routing::get,
};

use super::{Answer, Failed, Shared, failed, failure, found, read};
use crate::{
    api::{
        self, Addition, ArchivedFiles, ArchivedSessions, LONGEST_ADDITION, Newest, OfFile, Range,
        SessionFile, SessionId, Span, Version,
    },
    archive::Refused,
};

pub fn routes() -> Router<Arc<Shared>> {
    let session = format!("{}/{{session}}", api::ARCHIVE);
    Router::new()
        .route(api::ARCHIVE, get(sessions))
        .route(&session, get(files))
        .route(&format!("{session}/newest"), get(newest))
        .route(&format!("{session}/bytes"), get(bytes).post(add))
        .layer(DefaultBodyLimit::max(LONGEST_ADDITION))
}

async fn sessions(State(shared): State<Arc<Shared>>) -> Answer<ArchivedSessions> {
    let archive = shared.store.archive();
    let sessions = shared
        .store
        .with(move |store| archive.sessions(store))
        .await;
    let sessions = sessions.map_err(failed)?;
    Ok(Json(ArchivedSessions { sessions }))
}

async fn files(
    State(shared): State<Arc<Shared>>,
    Path(session): Path<String>,
) -> Answer<ArchivedFiles> {
    let id: SessionId = read(&session)?;
    let archive = shared.store.archive();
    let files = shared
        .store
        .with(move |store| archive.files(store, id))
        .await;
    let files = files.map_err(failed)?.map(|files| ArchivedFiles { files });
    found(files, || format!("There is no session {id}."))
}

async fn newest(
    State(shared): State<Arc<Shared>>,
    Path(session): Path<String>,
    Query(OfFile { beside }): Query<OfFile>,
) -> Answer<Option<Newest>> {
    let session = read(&session)?;
    let file = SessionFile { session, beside };
    let archive = shared.store.archive();
    let newest = shared
        .store
        .with(move |store| archive.newest(store, &file))
        .await;
    newest.map(Json).map_err(failed)
}

async fn add(
    State(shared): State<Arc<Shared>>,
    Path(session): Path<String>,
    Query(to): Query<Addition>,
    bytes: Bytes,
) -> Answer<Version> {
    let file = SessionFile {
        session: read(&session)?,
        beside: to.beside,
    };
    let archive = shared.store.archive();
    let added = shared
        .store
        .with(move |store| {
            let at = (to.version, to.from);
            archive.add(store, &file, at, &bytes, to.completes)
        })
        .await;
    added.map_err(failed)?.map(Json).map_err(|refused| {
        let status = match refused {
            Refused::NoSession(_) => StatusCode::NOT_FOUND,
            Refused::NotNext(_) => StatusCode::CONFLICT,
            Refused::Damaged(_) => StatusCode::GONE,
        };
        failure(status, refused)
    })
}

async fn bytes(
    State(shared): State<Arc<Shared>>,
    Path(session): Path<String>,
    Query(range): Query<Range>,
) -> Result<Vec<u8>, Failed> {
    let span = Span {
        file: SessionFile {
            session: read(&session)?,
            beside: range.beside,
        },
        version: range.version,
        from: range.from,
        length: range.length,
    };
    let archive = shared.store.archive();
    let bytes = shared
        .store
        .with(move |store| archive.read(store, &span))
        .await;
    bytes.map_err(failed)?.ok_or_else(|| {
        failure(
            StatusCode::NOT_FOUND,
            "The archive does not have all of these bytes.",
        )
    })
}
