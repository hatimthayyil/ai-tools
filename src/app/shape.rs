//! Threads as the model in `ai-core` has them, for reading: a branch with its view, each segment of it,
//! each sidethread, and what of the stored thread did not fit.
//!
//! These pages stand outside the core, `app-core`: each is drawn whole for its address. While it is open it
//! follows its thread by a stream at the same address ([`follow`]). What a tool call was given and put out is a
//! page of its own, which the script `shape.js` puts under the call. The script has the keys too, and without
//! it every link still leads to a page. [`kept`] reads the threads and holds them between requests.

mod drawing;
mod files;
mod follow;
mod kept;
mod page;
#[cfg(test)]
mod tests;
mod watch;

use std::sync::Arc;

use ai_core::thread_v1::Id;
use app_core::ThreadId;
use axum::{
    Router,
    extract::{FromRequest, Path, Request, State},
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use datastar::axum::ReadSignals;
use percent_encoding::utf8_percent_encode;
use serde::Deserialize;
use tokio::task::{JoinError, spawn_blocking};

use self::{
    follow::{Draw, follow},
    kept::Kept,
    watch::Watched,
};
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
    served(Arc::new(Server::new(homes)))
}

fn served<S>(server: Arc<Server>) -> Router<S> {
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
        .with_state(server)
}

/// What the routes share.
struct Server {
    kept: Kept,
    watched: Arc<Watched>,
}

impl Server {
    fn new(homes: Homes) -> Server {
        let watched = Arc::<Watched>::default();
        Server {
            kept: Kept::new(homes, watched.clone()),
            watched,
        }
    }
}

type Shared = State<Arc<Server>>;

// The numbers come as they stand in the address: one that cannot be read leads to nothing, as one does that is
// too high.

async fn of_branch(
    server: Shared,
    Path((project, name, branch)): Path<(String, String, String)>,
    request: Request,
) -> Response {
    let draw = move |read: &_| page::branch(read, &branch);
    answer(server, project, name, request, draw).await
}

async fn of_segment(
    server: Shared,
    Path((project, name, branch, segment, part)): Path<(String, String, String, String, String)>,
    request: Request,
) -> Response {
    answer(server, project, name, request, move |read: &_| {
        page::segment(read, &branch, segment.parse().ok()?, part.parse().ok()?)
    })
    .await
}

async fn of_sidethread(
    server: Shared,
    Path((project, name, id, part)): Path<(String, String, String, String)>,
    request: Request,
) -> Response {
    answer(server, project, name, request, move |read: &_| {
        let id = u64::from_str_radix(&id, 16).ok()?;
        page::sidethread(read, Id(id), part.parse().ok()?)
    })
    .await
}

async fn of_sidethreads(
    server: Shared,
    Path((project, name, part)): Path<(String, String, String)>,
    request: Request,
) -> Response {
    answer(server, project, name, request, move |read: &_| {
        page::sidethreads(read, part.parse().ok()?)
    })
    .await
}

async fn of_misfits(
    server: Shared,
    Path((project, name, part)): Path<(String, String, String)>,
    request: Request,
) -> Response {
    answer(server, project, name, request, move |read: &_| {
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
    State(server): Shared,
    headers: HeaderMap,
    Path((project, name, call, how)): Path<(String, String, String, String)>,
) -> Response {
    let thread = ThreadId { project, name };
    let of = thread.clone();
    let id = u64::from_str_radix(&call, 16).ok().map(Id);
    let is_whole = how == WHOLE;
    let id = id.filter(|_| is_whole || how == START);
    let is_inside = headers.contains_key(BY_SCRIPT);
    let made = spawn_blocking(move || {
        let Some(id) = id else { return Ok(None) };
        let found = server.kept.call(&of, id)?;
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

/// The header by which Datastar's requests are told.
const BY_SCRIPT: &str = "datastar-request";

/// What a page has when it asks for its stream.
#[derive(Deserialize)]
struct Has {
    marks: String,
}

/// The page that `draw` makes of a thread; it makes none of what the thread does not have. The script of an open
/// page is answered with the stream that brings it on.
async fn answer(
    State(server): Shared,
    project: String,
    name: String,
    request: Request,
    draw: impl Draw,
) -> Response {
    let thread = ThreadId { project, name };
    if request.headers().contains_key(BY_SCRIPT) {
        let has = ReadSignals::<Has>::from_request(request, &()).await;
        return match has.map(|ReadSignals(has)| has.marks.parse()) {
            Ok(Ok(has)) => follow(server, thread, has, draw),
            Ok(Err(())) => (StatusCode::BAD_REQUEST, "These are no marks.\n").into_response(),
            Err(refusal) => refusal,
        };
    }
    let id = thread.clone();
    // Not on the server's own thread, since this can wait a second for the reading.
    let made = spawn_blocking(move || {
        let read = server.kept.read(&id)?;
        let page = read.and_then(|read| draw(&read.get()));
        anyhow::Ok(page.map(|page| page::whole(&page)))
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
