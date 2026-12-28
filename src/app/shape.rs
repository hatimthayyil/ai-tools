//! Threads as the model in `ai-core` has them, for reading: a branch with its view, each segment of it,
//! each sidethread, and what of the stored thread did not fit.
//!
//! These pages stand outside the core, `app-core`: each is drawn whole for its address, and has no script
//! and no stream. [`kept`] reads the threads and holds them between requests.

mod kept;
mod page;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use ai_core::thread::Id;
use app_core::ThreadId;
use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use percent_encoding::utf8_percent_encode;
use tokio::task::spawn_blocking;

use self::kept::{Kept, Read};
use super::address::ENCODED;
use crate::{error, settings_file::Homes, thread::shape::MAIN};

/// What the addresses of these pages begin with.
const SHAPES: &str = "/shape/";

/// The address of the page of `thread`'s branch. The store has no more than the one.
pub fn of(thread: &ThreadId) -> String {
    branch(thread, MAIN)
}

fn branch(thread: &ThreadId, name: &str) -> String {
    format!("{}/branch/{}", under(thread), encoded(name))
}

/// A part of a segment of a branch's view, by their numbers.
fn segment(thread: &ThreadId, name: &str, segment: usize, part: usize) -> String {
    format!("{}/{segment}/{part}", branch(thread, name))
}

fn sidethread(thread: &ThreadId, Id(id): Id, part: usize) -> String {
    format!("{}/sidethread/{id:016x}/{part}", under(thread))
}

fn sidethreads(thread: &ThreadId, part: usize) -> String {
    format!("{}/sidethreads/{part}", under(thread))
}

fn misfits(thread: &ThreadId, part: usize) -> String {
    format!("{}/misfits/{part}", under(thread))
}

fn under(thread: &ThreadId) -> String {
    format!(
        "{SHAPES}{}/{}",
        encoded(&thread.project),
        encoded(&thread.name)
    )
}

fn encoded(s: &str) -> String {
    utf8_percent_encode(s, ENCODED).to_string()
}

/// The routes of these pages.
pub fn routes<S>(homes: Homes) -> Router<S> {
    let under = format!("{SHAPES}{{project}}/{{thread}}");
    Router::new()
        .route(&format!("{under}/branch/{{branch}}"), get(of_branch))
        .route(
            &format!("{under}/branch/{{branch}}/{{segment}}/{{part}}"),
            get(of_segment),
        )
        .route(
            &format!("{under}/sidethread/{{id}}/{{part}}"),
            get(of_sidethread),
        )
        .route(
            &format!("{under}/sidethreads/{{part}}"),
            get(of_sidethreads),
        )
        .route(&format!("{under}/misfits/{{part}}"), get(of_misfits))
        .with_state(Arc::new(Kept::new(homes)))
}

type Store = State<Arc<Kept>>;

// The numbers come as they stand in the address: one that cannot be read leads to nothing, as one does that is
// too high.

async fn of_branch(
    kept: Store,
    Path((project, name, branch)): Path<(String, String, String)>,
) -> Response {
    answer(kept, project, name, move |read| page::branch(read, &branch)).await
}

async fn of_segment(
    kept: Store,
    Path((project, name, branch, segment, part)): Path<(String, String, String, String, String)>,
) -> Response {
    answer(kept, project, name, move |read| {
        page::segment(read, &branch, segment.parse().ok()?, part.parse().ok()?)
    })
    .await
}

async fn of_sidethread(
    kept: Store,
    Path((project, name, id, part)): Path<(String, String, String, String)>,
) -> Response {
    answer(kept, project, name, move |read| {
        let id = u64::from_str_radix(&id, 16).ok()?;
        page::sidethread(read, Id(id), part.parse().ok()?)
    })
    .await
}

async fn of_sidethreads(
    kept: Store,
    Path((project, name, part)): Path<(String, String, String)>,
) -> Response {
    answer(kept, project, name, move |read| {
        page::sidethreads(read, part.parse().ok()?)
    })
    .await
}

async fn of_misfits(
    kept: Store,
    Path((project, name, part)): Path<(String, String, String)>,
) -> Response {
    answer(kept, project, name, move |read| {
        page::misfits(read, part.parse().ok()?)
    })
    .await
}

/// The page that `draw` makes of a thread; it makes none of what the thread does not have.
async fn answer(
    State(kept): Store,
    project: String,
    name: String,
    draw: impl FnOnce(&Read) -> Option<maud::Html> + Send + 'static,
) -> Response {
    let thread = ThreadId { project, name };
    let id = thread.clone();
    // Not on the server's own thread, since this can wait a second for the reading.
    let made = spawn_blocking(move || {
        let read = kept.read(&id)?;
        anyhow::Ok(read.and_then(|read| draw(&read)))
    });
    let (status, page) = match made.await {
        Ok(Ok(Some(page))) => (StatusCode::OK, page),
        Ok(Ok(None)) => (StatusCode::NOT_FOUND, page::missing(&thread)),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            page::failed(&thread, &error::line(&e)),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            page::failed(
                &thread,
                "ai app failed while it made this page. The terminal it runs in says where.",
            ),
        ),
    };
    (status, Html(page.into_string())).into_response()
}
