use std::{
    net::Shutdown,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::Arc,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Path, Query, State, connect_info::Connected},
    http::{
        StatusCode,
        header::{CONNECTION, CONTENT_TYPE},
    },
    response::IntoResponse,
    routing::{get, post},
    serve::IncomingStream,
};
use serde::Deserialize;
use tokio::net::UnixListener;

use super::{Answer, Failed, Shared, failure, read};
use crate::{
    api::{
        ConversationId,
        conversation::{self as api, Conversations, End, Message, Sent, Start},
    },
    conversations::{Conversation, Error},
};

pub fn routes() -> Router<Arc<Shared>> {
    let at = api::CONVERSATIONS;
    let of = |path| format!("{at}/{{conversation}}/{path}");
    Router::new()
        .route(at, get(live).post(start))
        .route(&of(api::MESSAGES), post(send))
        .route(&of(api::EVENTS), get(events))
        .route(&of(api::ANSWERS), post(answer))
        .route(&of(api::STOP_TURN), post(stop_turn))
        .route(&of(api::END), post(end))
}

impl From<Error> for Failed {
    fn from(e: Error) -> Failed {
        let status = match &e {
            Error::Missing(_) => StatusCode::NOT_FOUND,
            Error::Wrong(_) => StatusCode::BAD_REQUEST,
            Error::Refused(_) => StatusCode::CONFLICT,
            Error::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        failure(status, e)
    }
}

fn of(shared: &Shared, id: &str) -> Result<Arc<Conversation>, Failed> {
    let id: ConversationId = read(id)?;
    Ok(shared.conversations.of(id)?)
}

async fn live(State(shared): State<Arc<Shared>>) -> Json<Conversations> {
    Json(Conversations {
        conversations: shared.conversations.live(),
    })
}

async fn start(
    State(shared): State<Arc<Shared>>,
    Json(asked): Json<Start>,
) -> Answer<api::Conversation> {
    Ok(Json(shared.conversations.start(asked).await?))
}

async fn send(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<String>,
    Json(message): Json<Message>,
) -> Answer<Sent> {
    Ok(Json(of(&shared, &id)?.send(message)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct After {
    #[serde(default)]
    after: u64,
}

/// A connection to the server, which can be closed from beside what serves it.
#[derive(Clone)]
pub struct Connection(Option<Arc<UnixStream>>);

impl Connected<IncomingStream<'_, UnixListener>> for Connection {
    fn connect_info(stream: IncomingStream<'_, UnixListener>) -> Connection {
        let stream = stream.io().as_fd().try_clone_to_owned();
        Connection(stream.ok().map(|fd| Arc::new(UnixStream::from(fd))))
    }
}

impl Connection {
    fn close(&self) {
        // It fails when the client has closed it.
        let _ = self
            .0
            .as_ref()
            .map(|stream| stream.shutdown(Shutdown::Both));
    }
}

async fn events(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(connection): ConnectInfo<Connection>,
    Path(id): Path<String>,
    Query(After { after }): Query<After>,
) -> Result<impl IntoResponse, Failed> {
    let conversation = of(&shared, &id)?;
    let cut = move || connection.close();
    let events = shared.conversations.events(conversation, after, cut);
    Ok((
        // Nothing follows on a connection that may be cut.
        [
            (CONTENT_TYPE, "application/x-ndjson"),
            (CONNECTION, "close"),
        ],
        Body::from_stream(events),
    ))
}

async fn answer(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<String>,
    Json(answer): Json<api::Answer>,
) -> Answer<api::Conversation> {
    Ok(Json(of(&shared, &id)?.answer(answer)?))
}

async fn stop_turn(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<String>,
) -> Answer<api::Conversation> {
    Ok(Json(of(&shared, &id)?.stop_turn()?))
}

async fn end(State(shared): State<Arc<Shared>>, Path(id): Path<String>) -> Answer<End> {
    Ok(Json(of(&shared, &id)?.end().await?))
}
