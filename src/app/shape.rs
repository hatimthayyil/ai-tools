//! Threads as the model in `ai-core` has them, for reading: a branch with its view, each segment of it,
//! each sidethread, and what of the stored thread did not fit.
//!
//! These pages stand outside the core, `app-core`: each is drawn whole for its address, and has no stream. What
//! a tool call was given and put out is a page of its own, which the script `shape.js` puts under the call. The
//! script has the keys too, and without it every link still leads to a page. [`kept`] reads the threads and
//! holds them between requests.

mod files;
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
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use percent_encoding::utf8_percent_encode;
use tokio::task::{JoinError, spawn_blocking};

use self::kept::{Kept, Read};
use super::address::ENCODED;
use crate::{error, settings_file::Homes, thread::shape::MAIN};

/// What the addresses of these pages begin with.
const SHAPES: &str = "/shape/";

/// How much of a call a page shows, as its address says it.
const START: &str = "start";
const WHOLE: &str = "whole";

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

/// The call `id`, or that of an output: the first of each of its texts, or `whole`.
fn call(thread: &ThreadId, Id(id): Id, whole: bool) -> String {
    let how = if whole { WHOLE } else { START };
    format!("{}/call/{id:016x}/{how}", under(thread))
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
        .route(&format!("{under}/call/{{id}}/{{how}}"), get(of_call))
        .route("/shape.js", get(script))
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

async fn script() -> impl IntoResponse {
    let mime = "text/javascript; charset=utf-8";
    ([(CONTENT_TYPE, mime)], include_str!("shape.js"))
}

/// A tool call. Datastar is answered with what stands under the call's line, also when that is an error: it
/// puts no other answer on the page.
async fn of_call(
    State(kept): Store,
    headers: HeaderMap,
    Path((project, name, call, how)): Path<(String, String, String, String)>,
) -> Response {
    let thread = ThreadId { project, name };
    let of = thread.clone();
    let id = u64::from_str_radix(&call, 16).ok().map(Id);
    let is_whole = how == WHOLE;
    let id = id.filter(|_| is_whole || how == START);
    let is_inside = headers.contains_key("datastar-request");
    let made = spawn_blocking(move || {
        let Some(id) = id else { return Ok(None) };
        let found = kept.call(&of, id)?;
        anyhow::Ok(found.map(|(read, call)| match is_inside {
            true => page::inside(&read.get(), id, &call, is_whole),
            false => page::call(&read.get(), id, &call, is_whole),
        }))
    });
    match (made.await, id.filter(|_| is_inside)) {
        (Ok(Ok(None)), Some(id)) => {
            let missing = "The thread no longer has this call. Load the page again.";
            Html(page::not_inside(id, missing).into_string()).into_response()
        }
        (Ok(Err(e)), Some(id)) => {
            Html(page::not_inside(id, &error::line(&e)).into_string()).into_response()
        }
        (Err(_), Some(id)) => Html(page::not_inside(id, FAILED).into_string()).into_response(),
        (made, _) => told(&thread, made),
    }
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
        anyhow::Ok(read.and_then(|read| draw(&read.get())))
    });
    told(&thread, made.await)
}

const FAILED: &str = "ai app failed while it made this page. The terminal it runs in says where.";

/// What was made of `thread`, or a page that says why there is nothing.
fn told(
    thread: &ThreadId,
    made: Result<anyhow::Result<Option<maud::Html>>, JoinError>,
) -> Response {
    let (status, page) = match made {
        Ok(Ok(Some(page))) => (StatusCode::OK, page),
        Ok(Ok(None)) => (StatusCode::NOT_FOUND, page::missing(thread)),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            page::failed(thread, &error::line(&e)),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            page::failed(thread, FAILED),
        ),
    };
    (status, Html(page.into_string())).into_response()
}
