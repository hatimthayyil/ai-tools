use std::sync::Arc;

use ai_core::thread::Address;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{BytesRejection, QueryRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};

use super::{Answer, Failed, Shared, failed, failure, found, read};
use crate::{
    api::{self, Done, ItemId, Items, OfProject, Operations, Portion, ThreadId, Threads, ToldItem},
    ingest::{self, Setup},
    items::{self, Teller},
    store::Store,
};

/// How many bytes the operations of a request may take. The longest line of a harness has pictures in it,
/// and what it sends its model at once is limited to 32 MB, so this is for several such lines.
const LONGEST: usize = 256 << 20;

pub fn routes() -> Router<Arc<Shared>> {
    let (threads_at, items_at) = (api::THREADS, api::ITEMS);
    Router::new()
        .route(
            api::OPERATIONS,
            post(operate).layer(DefaultBodyLimit::max(LONGEST)),
        )
        .route(threads_at, get(threads))
        .route(&format!("{threads_at}/{{thread}}"), get(thread))
        .route(
            &format!("{threads_at}/{{thread}}/items/{{address}}"),
            get(items),
        )
        .route(&format!("{items_at}/{{item}}"), get(item))
}

async fn operate(
    State(shared): State<Arc<Shared>>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Failed> {
    if let Setup::Refuses(why) = &*shared.ingest {
        return Err(failure(StatusCode::FORBIDDEN, why));
    }
    let body = body.map_err(|e| failure(e.status(), e.body_text()))?;
    let work = move |store: &Store| {
        let operations = match serde_json::from_slice::<Operations>(&body) {
            Ok(Operations { operations }) => operations,
            Err(e) => return Ok(Err(e)),
        };
        let outcome = store.operate(&operations)?;
        Ok(Ok(outcome.map(|()| operations.len())))
    };
    let outcome = shared.store.with(work).await.map_err(failed)?;
    match outcome.map_err(|e| failure(StatusCode::BAD_REQUEST, e))? {
        Ok(done) => Ok(Json(Done { done }).into_response()),
        Err(refusal) => Ok((StatusCode::CONFLICT, Json(refusal)).into_response()),
    }
}

async fn threads(
    State(shared): State<Arc<Shared>>,
    query: Result<Query<OfProject>, QueryRejection>,
) -> Answer<Threads> {
    let Query(OfProject { project }) = query.map_err(|e| failure(e.status(), e.body_text()))?;
    let threads = shared.store.with(move |store| store.threads(project)).await;
    Ok(Json(Threads {
        threads: threads.map_err(failed)?,
    }))
}

async fn thread(State(shared): State<Arc<Shared>>, Path(id): Path<String>) -> Answer<api::Thread> {
    let id: ThreadId = read(&id)?;
    let (setup, archive) = (shared.ingest.clone(), shared.store.archive());
    let work = move |store: &Store| {
        let mut thread = store.thread(id)?;
        let latest = thread.as_mut().and_then(|its| its.latest_session.as_mut());
        if let Some(latest) = latest {
            latest.folder = ingest::began_in(&setup, store, &archive, &latest.harness, latest.id);
        }
        Ok(thread)
    };
    let thread = shared.store.with(work).await;
    found(thread.map_err(failed)?, || {
        format!("There is no thread {id}.")
    })
}

async fn items(
    State(shared): State<Arc<Shared>>,
    Path((thread, address)): Path<(String, String)>,
    portion: Result<Query<Portion>, QueryRejection>,
) -> Answer<Items> {
    let id: ThreadId = read(&thread)?;
    let at: Address = read(&address)?;
    let Query(portion) = portion.map_err(|e| failure(e.status(), e.body_text()))?;
    let (setup, archive) = (shared.ingest.clone(), shared.store.archive());
    let work = move |store: &Store| {
        let mut teller = Teller::new(&setup, store, &archive)?;
        items::at(&mut teller, store, (id, at), portion)
    };
    let items = shared.store.with(work).await.map_err(failed)?;
    items
        .map(Json)
        .map_err(|missing| failure(StatusCode::NOT_FOUND, missing))
}

async fn item(State(shared): State<Arc<Shared>>, Path(id): Path<String>) -> Answer<ToldItem> {
    let id: ItemId = read(&id)?;
    let (setup, archive) = (shared.ingest.clone(), shared.store.archive());
    let work = move |store: &Store| Teller::new(&setup, store, &archive)?.tell(id);
    let item = shared.store.with(work).await;
    found(item.map_err(failed)?, || format!("There is no item {id}."))
}
