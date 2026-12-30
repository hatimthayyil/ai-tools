use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{get, post},
};

use super::{Answer, Failed, Shared, failed, failure, found, read};
use crate::api::{
    self, Added, AddedSummaries, Lines, NewNotes, NewSummaries, Notes, Outline, Request, Run, Runs,
    Summarising, TreeChange, Trees,
};

pub fn routes() -> Router<Arc<Shared>> {
    Router::new()
        .route(api::MEMORY, get(outline))
        .route(api::NOTES, get(notes).post(add_notes))
        .route(&format!("{}/{{run}}", api::NOTES), get(notes_of))
        .route(api::LINES, post(lines))
        .route(api::TREES, get(trees).post(change_tree))
        .route(&format!("{}/{{tree}}", api::TREES), get(outline_of))
        .route(
            &format!("{}/{{tree}}/summaries", api::TREES),
            post(add_summaries),
        )
        .route(api::SUMMARIES, get(summarising).post(ask))
        .route(&format!("{}/{{from}}", api::SUMMARIES), get(followed))
        // Notes and runs can be any number, and only programs of the user's own ask.
        .layer(DefaultBodyLimit::disable())
}

/// What the store refused, in a sentence.
fn refused(why: String) -> Failed {
    let mut rest = why.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    let error: String = first.chain(rest).chain(['.']).collect();
    failure(StatusCode::CONFLICT, error)
}

async fn outline(State(shared): State<Arc<Shared>>) -> Answer<Outline> {
    outline_in(&shared, None).await
}

async fn outline_of(
    State(shared): State<Arc<Shared>>,
    Path(tree): Path<String>,
) -> Answer<Outline> {
    outline_in(&shared, Some(read(&tree)?)).await
}

async fn outline_in(shared: &Shared, tree: Option<u64>) -> Answer<Outline> {
    let outline = shared.store.with(move |store| store.memory(tree)).await;
    found(outline.map_err(failed)?, || no_tree(tree))
}

fn no_tree(tree: Option<u64>) -> String {
    format!("No tree {}.", tree.unwrap_or_default())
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
    Json(NewNotes { notes, first }): Json<NewNotes>,
) -> Answer<Added> {
    let is_any_new = notes.iter().any(|note| note.time.is_none());
    let added = shared
        .store
        .with(move |store| store.add_notes(notes, first))
        .await;
    let numbers = added.map_err(failed)?.map_err(refused)?;
    if is_any_new {
        shared.summaries.tell();
    }
    Ok(Json(Added { numbers }))
}

async fn lines(
    State(shared): State<Arc<Shared>>,
    Json(Runs { tree, runs }): Json<Runs>,
) -> Answer<Lines> {
    let lines = shared
        .store
        .with(move |store| store.lines(tree, &runs))
        .await;
    found(lines.map_err(failed)?.map(|lines| Lines { lines }), || {
        no_tree(tree)
    })
}

async fn trees(State(shared): State<Arc<Shared>>) -> Answer<Trees> {
    let trees = shared.store.with(|store| store.trees()).await;
    trees.map(Json).map_err(failed)
}

async fn change_tree(
    State(shared): State<Arc<Shared>>,
    Json(change): Json<TreeChange>,
) -> Answer<Trees> {
    let changed = shared
        .store
        .with(move |store| store.change_tree(change))
        .await;
    let trees = changed.map_err(failed)?.map_err(refused)?;
    Ok(Json(trees))
}

async fn add_summaries(
    State(shared): State<Arc<Shared>>,
    Path(tree): Path<String>,
    Json(NewSummaries { summaries }): Json<NewSummaries>,
) -> Answer<AddedSummaries> {
    let tree = read(&tree)?;
    let added = shared
        .store
        .with(move |store| store.add_summaries(tree, summaries))
        .await;
    let added = added.map_err(failed)?.map_err(refused)?;
    Ok(Json(AddedSummaries { added }))
}

async fn summarising(State(shared): State<Arc<Shared>>) -> Answer<Summarising> {
    // With no events.
    status(shared, u64::MAX).await
}

async fn followed(
    State(shared): State<Arc<Shared>>,
    Path(from): Path<String>,
) -> Answer<Summarising> {
    status(shared, read(&from)?).await
}

async fn ask(
    State(shared): State<Arc<Shared>>,
    Json(request): Json<Request>,
) -> Answer<Summarising> {
    let asked = shared.summaries.ask(request);
    asked.map_err(failed)?.map_err(refused)?;
    status(shared, u64::MAX).await
}

async fn status(shared: Arc<Shared>, from: u64) -> Answer<Summarising> {
    let of = shared.clone();
    let status = shared.store.with(move |_| of.summaries.status(from)).await;
    status.map(Json).map_err(failed)
}
