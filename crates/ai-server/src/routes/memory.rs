use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{get, post},
};

use super::{Answer, Shared, failed, failure, read};
use crate::api::{self, Added, Lines, NewNotes, Notes, Outline, Run, Runs};

pub fn routes() -> Router<Arc<Shared>> {
    Router::new()
        .route(api::MEMORY, get(outline))
        .route(api::NOTES, get(notes).post(add_notes))
        .route(&format!("{}/{{run}}", api::NOTES), get(notes_of))
        .route(api::LINES, post(lines))
        // Notes and runs can be any number, and only programs of the user's own ask.
        .layer(DefaultBodyLimit::disable())
}

async fn outline(State(shared): State<Arc<Shared>>) -> Answer<Outline> {
    let outline = shared.store.with(|store| store.memory()).await;
    outline.map(Json).map_err(failed)
}

async fn notes(State(shared): State<Arc<Shared>>) -> Answer<Notes> {
    let notes = shared.store.with(|store| store.notes(None)).await;
    notes.map(|notes| Json(Notes { notes })).map_err(failed)
}

async fn notes_of(State(shared): State<Arc<Shared>>, Path(run): Path<String>) -> Answer<Notes> {
    let run: Run = read(&run)?;
    let notes = shared.store.with(move |store| store.notes(Some(run))).await;
    notes.map(|notes| Json(Notes { notes })).map_err(failed)
}

async fn add_notes(
    State(shared): State<Arc<Shared>>,
    Json(NewNotes { notes }): Json<NewNotes>,
) -> Answer<Added> {
    let added = shared.store.with(move |store| store.add_notes(notes)).await;
    match added.map_err(failed)? {
        Ok(numbers) => Ok(Json(Added { numbers })),
        Err(refused) => Err(failure(StatusCode::CONFLICT, refused)),
    }
}

async fn lines(
    State(shared): State<Arc<Shared>>,
    Json(Runs { runs }): Json<Runs>,
) -> Answer<Lines> {
    let lines = shared.store.with(move |store| store.lines(&runs)).await;
    lines.map(|lines| Json(Lines { lines })).map_err(failed)
}
