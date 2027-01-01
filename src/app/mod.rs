//! `ai app`: the user's projects and threads, for reading in a browser.
//!
//! A web server that this machine alone can reach. It shows what `ai`'s server tells it: [`list`] has the
//! projects and threads and follows their changes, and [`reading`] reads a thread from its end upwards, as
//! far as a page asks for it. It writes nothing to `~/ai`. [`guard`] says whom it answers.
//!
//! From the open thread the user writes to a harness, through `ai`'s server ([`conversation`]), which keeps
//! what is said in the thread. A start can
//! install or start the server's service, or stop an older server, as any command that needs the server can.
//! Nothing that runs after it does so by itself.
//!
//! What a page shows is decided by the core, the crate `app-core`. Each page has a tab here with a core
//! of its own, in [`tab`], and Datastar puts on the page what the tab's stream sends.
//! The pages of a thread's shape, in [`shape`], are the exception: they have no core and no tab.

mod address;
mod blocks;
mod conversation;
mod guard;
mod list;
mod markdown;
mod page;
mod reading;
#[cfg(test)]
mod replay;
mod said;
mod shape;
mod signal;
mod tab;

use std::{
    env,
    io::{self, Write},
    net::{Ipv4Addr, TcpListener},
    process::ExitCode,
    sync::Arc,
    time::Instant,
};

use anyhow::{Context, Result, anyhow};
use app_core::ThreadId;
use axum::{
    Router,
    extract::{Path, State},
    http::{StatusCode, Uri, header::CONTENT_TYPE},
    middleware::{from_fn, from_fn_with_state},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{MethodRouter, get, post},
};
use clap::Args;
use tokio::task::spawn_blocking;

use self::{
    guard::Guard,
    list::{ANSWER, List},
    signal::Signals,
    tab::Tabs,
};
use crate::{acp, error, log::secs, server, settings_file::Homes, text::plural};

/// The port it listens on unless told another. The same at each start, so that a page left open
/// finds the server again. IANA has given it to no service, browsers do not refuse it, and it is
/// below the ports that systems hand out by themselves (from 32768 on Linux, 49152 elsewhere).
const PORT: u16 = 7424;

/// `ai app`.
#[derive(Args, Debug)]
pub struct Cli {
    #[arg(
        long,
        value_name = "N",
        default_value_t = PORT,
        help = "the port to listen on; 0 for any free one"
    )]
    port: u16,
}

impl Cli {
    /// Serves the user's homes, until a signal ends the program.
    pub fn exec(self) -> Result<ExitCode> {
        run(&Homes::user()?, self.port, &mut io::stdout())
    }
}

/// Serves the threads of `homes` on `port`, once it has written the address to `out`. A signal ends
/// it as it ends every command, once the conversations that it started have ended; a second one does not
/// wait for them. It holds no lock and no file. Where `ai`'s server does not answer it serves all the same:
/// the pages say so, and show the threads once it does.
fn run(homes: &Homes, port: u16, out: &mut dyn Write) -> Result<ExitCode> {
    // Before the reading, which can take a while, so that a port in use is told at once.
    let listener = listen(port)?;
    let start = Instant::now();
    // On this thread, before there is a runtime: the client of the server has one of its own.
    let list = server::client(homes, ANSWER).and_then(|client| List::read(homes, &client));
    let took = secs(start.elapsed());
    let projects = match &list {
        Ok(list) => Ok(list.projects()),
        Err(e) => Err(error::line(e)),
    };
    let guard = Guard::new(listener.local_addr()?.port())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("Cannot start the server's runtime.")?;
    writeln!(
        out,
        "{}\nOpen: {}\nCtrl-C ends it.",
        match &projects {
            Ok(projects) => format!(
                "Read the names of {} of {} in {took} s.",
                plural(
                    projects.iter().map(|p| p.threads.len() as u64).sum(),
                    "thread"
                ),
                plural(projects.len() as u64, "project"),
            ),
            Err(e) => format!("The list of threads could not be read, and is asked for again: {e}"),
        },
        guard.address()
    )?;
    let within = acp::within_session(&|name| env::var(name).ok());
    let tabs = Arc::new(Tabs::new(homes.clone(), projects).within(within));
    let app = router(tabs.clone(), guard);
    let conversations = tabs.conversations().clone();
    // It takes HTTP/2 too, though Cargo.toml asks axum for HTTP/1 alone: another dependency turns that
    // on in hyper-util, which they share, and axum::serve cannot turn it off. The gate is in the router,
    // so it holds for both.
    runtime.block_on(async {
        let mut signals = Signals::new()?;
        tokio::spawn(tabs.clone().keep_time());
        tokio::spawn(tabs.clone().read_on());
        list::follow(tabs, list.ok()).context("Cannot start a thread.")?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let signal = tokio::select! {
            served = axum::serve(listener, app) => return served.map_err(Into::into),
            signal = signals.next() => signal,
        };
        signals.put_back();
        spawn_blocking(move || conversations.end()).await?;
        signal.raise();
        anyhow::Ok(())
    })?;
    Ok(ExitCode::SUCCESS)
}

/// Listens on `port` of 127.0.0.1, which only this machine reaches.
fn listen(port: u16) -> Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| match e.kind() {
        io::ErrorKind::AddrInUse => anyhow!(
            "Port {port} is in use, perhaps by another ai app. Name another: ai app --port <n>, \
             or --port 0 for any free one."
        ),
        _ => anyhow!(e).context(format!("Cannot listen on port {port} of 127.0.0.1")),
    })?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// The routes. A layer covers the routes added before it, so all but [`guard::enter`] need the
/// cookie, and every one has the other two; the fallback is a route like the rest.
fn router(tabs: Arc<Tabs>, guard: Guard) -> Router {
    let guard = Arc::new(guard);
    Router::new()
        .route("/", get(page))
        .route(&format!("{}{{thread}}", address::THREADS), get(page))
        .route(
            &format!("{}{{project}}/{{name}}", address::THREADS),
            get(named),
        )
        .route("/events", get(tab::stream).post(tab::event))
        .route("/leave", post(tab::leave))
        .merge(conversation::routes(tabs.clone()))
        .merge(shape::routes(tabs.homes().clone()))
        .route("/style.css", file("text/css", include_str!("style.css")))
        .route("/page.js", file("text/javascript", include_str!("page.js")))
        .route(
            "/datastar.js",
            file("text/javascript", include_str!("datastar.js")),
        )
        .fallback(missing)
        .layer(from_fn_with_state(guard.clone(), guard::signed_in))
        .with_state(tabs)
        .route(
            &format!("{}{{secret}}", guard::ENTER),
            get(guard::enter).with_state(guard.clone()),
        )
        .layer(from_fn_with_state(guard, guard::own))
        .layer(from_fn(guard::headed))
}

/// `GET /` and `GET /threads/<thread>`: the page before its stream has said anything. Its script asks for
/// the stream, and names the address there.
async fn page(State(tabs): State<Arc<Tabs>>, uri: Uri) -> impl IntoResponse {
    let thread = address::thread(uri.path());
    Html(tabs.blank(thread.as_ref()).into_string())
}

/// `GET /threads/<project>/<name>`: leads on to the address of the thread of that name.
async fn named(
    State(tabs): State<Arc<Tabs>>,
    Path((project, name)): Path<(String, String)>,
) -> Response {
    match tabs.named(&ThreadId { project, name }) {
        Some(thread) => Redirect::to(&address::to(&thread)).into_response(),
        None => missing().await.into_response(),
    }
}

/// Answers with `text`, a file of the program, of type `mime`.
fn file(mime: &str, text: &'static str) -> MethodRouter<Arc<Tabs>> {
    let mime = format!("{mime}; charset=utf-8");
    get(async move || ([(CONTENT_TYPE, mime)], text))
}

async fn missing() -> impl IntoResponse {
    (StatusCode::NOT_FOUND, "There is nothing at this address.\n")
}
