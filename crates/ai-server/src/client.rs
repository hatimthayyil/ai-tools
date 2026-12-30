//! The client: how a command of `ai` asks the server.

use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use axum::http::{
    Method, Request, StatusCode,
    header::{CONTENT_TYPE, HOST},
};
use http_body_util::{BodyExt, Full};
use hyper::{body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use serde::{
    Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use tokio::{net::UnixStream, runtime::Runtime, time::timeout};

use crate::{
    api::{self, Failure, Identity, Status, Stop},
    lock::{self, Holder},
    socket,
};

/// Why a request had no answer that can be used.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("No server runs for {0}.")]
    NoServer(PathBuf),
    #[error("The server for {data_folder}, process {process_id}, is stopping.")]
    Stopping {
        data_folder: PathBuf,
        process_id: u32,
    },
    #[error(
        "The server for {data_folder}, process {process_id}, does not listen: it is starting, or another \
         program took its socket. `ai server stop` ends it."
    )]
    NotListening {
        data_folder: PathBuf,
        process_id: u32,
    },
    #[error("Cannot reach the server at {socket}")]
    Unreachable {
        socket: PathBuf,
        #[source]
        cause: io::Error,
    },
    #[error("The server did not answer")]
    Unanswered(#[from] hyper::Error),
    #[error("The server did not answer within {0:?}. It may be starting or stopping.")]
    TimedOut(Duration),
    #[error("The server answered {status}: {message}")]
    Refused { status: StatusCode, message: String },
    #[error("The server, process {process_id}, was asked to stop and has not yet.")]
    NotStopped { process_id: u32 },
    #[error("Cannot tell whether a server runs for {data_folder}")]
    Unknown {
        data_folder: PathBuf,
        #[source]
        cause: io::Error,
    },
    #[error("The server's answer cannot be read")]
    Unreadable(#[source] serde_json::Error),
}

/// A client of the server for one data folder. Each request has a connection of its own.
///
/// Who asks says how long it waits, as an answer may take an instant or minutes. Where a service manager
/// starts the server for the request, that is part of it.
pub struct Client {
    data_folder: PathBuf,
    runtime: Runtime,
}

impl Client {
    /// A client of the server for `data_folder`; it connects at the first request. Its methods wait
    /// for the answer, so they must not be called inside a tokio runtime.
    pub fn new(data_folder: &Path) -> io::Result<Client> {
        Ok(Client {
            data_folder: data_folder.to_path_buf(),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
        })
    }

    /// The server that has the data folder: one that runs, starts or stops. Unlike a request, this
    /// starts none where a service manager listens for it.
    pub fn holder(&self) -> Result<Option<Holder>, Error> {
        lock::holder(&self.data_folder).map_err(|cause| self.unknown(cause))
    }

    pub fn status(&self, limit: Duration) -> Result<Status, Error> {
        self.ask(Method::GET, api::STATUS, Vec::new(), limit)
    }

    /// Which server answers, also where it is of another version than this client.
    pub fn identity(&self, limit: Duration) -> Result<Identity, Error> {
        self.ask(Method::GET, api::STATUS, Vec::new(), limit)
    }

    /// Asks the server that is `process_id` to stop, and waits until it has, both within `limit`. It is no
    /// error that it has stopped before, or that another server came after it, which goes on.
    pub fn stop(&self, process_id: u32, limit: Duration) -> Result<(), Error> {
        let start = Instant::now();
        match self.post::<_, IgnoredAny>(api::STOP, &Stop { process_id }, limit) {
            Ok(_)
            | Err(Error::NoServer(_) | Error::NotListening { .. } | Error::Stopping { .. }) => {}
            Err(Error::Refused { status, .. }) if status == StatusCode::CONFLICT => {}
            Err(e) => return Err(e),
        }
        self.wait_until_stopped(process_id, limit.saturating_sub(start.elapsed()))
    }

    /// Waits until the server that is `process_id` has ended, up to `limit`. One that stops may take
    /// [`FINISHING`](crate::server::FINISHING) and a little more.
    pub fn wait_until_stopped(&self, process_id: u32, limit: Duration) -> Result<(), Error> {
        match lock::wait_for_release(&self.data_folder, process_id, limit) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Error::NotStopped { process_id }),
            Err(cause) => Err(self.unknown(cause)),
        }
    }

    fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &'static str,
        body: &B,
        limit: Duration,
    ) -> Result<T, Error> {
        let body = serde_json::to_vec(body).expect("what the interface sends is JSON");
        self.ask(Method::POST, path, body, limit)
    }

    fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &'static str,
        body: Vec<u8>,
        limit: Duration,
    ) -> Result<T, Error> {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, "ai")
            .header(CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(body)))
            .expect("the path is a constant of the interface");
        self.runtime
            .block_on(async { timeout(limit, self.send(request)).await })
            .unwrap_or_else(|_| Err(self.not_serving(Some(Error::TimedOut(limit)))))
    }

    async fn send<T: DeserializeOwned>(&self, request: Request<Full<Bytes>>) -> Result<T, Error> {
        let stream = self.connect().await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        // It carries the request and the answer. What fails in it fails the request too.
        tokio::spawn(connection);
        let (head, body) = sender.send_request(request).await?.into_parts();
        let body = body.collect().await?.to_bytes();
        if !head.status.is_success() {
            return Err(Error::Refused {
                status: head.status,
                message: match serde_json::from_slice::<Failure>(&body) {
                    Ok(failure) => failure.error,
                    Err(_) => String::from_utf8_lossy(&body).into_owned(),
                },
            });
        }
        serde_json::from_slice(&body).map_err(Error::Unreadable)
    }

    /// A connection to the server. With no socket, or one that nobody listens on, no server runs, or it
    /// has the lock but does not listen yet, or any more.
    async fn connect(&self) -> Result<UnixStream, Error> {
        let socket = socket::path(&self.data_folder);
        UnixStream::connect(&socket)
            .await
            .map_err(|cause| match cause.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                    self.not_serving(None)
                }
                _ => Error::Unreachable { socket, cause },
            })
    }

    fn unknown(&self, cause: io::Error) -> Error {
        let data_folder = self.data_folder.clone();
        Error::Unknown { data_folder, cause }
    }

    /// Why nothing answered, as the lock tells it: `otherwise`, unless the server stops.
    fn not_serving(&self, otherwise: Option<Error>) -> Error {
        let data_folder = self.data_folder.clone();
        match (self.holder(), otherwise) {
            (Err(e), _) => e,
            (Ok(Some(holder)), _) if holder.is_stopping => Error::Stopping {
                data_folder,
                process_id: holder.process_id,
            },
            (Ok(_), Some(otherwise)) => otherwise,
            (Ok(Some(holder)), None) => Error::NotListening {
                data_folder,
                process_id: holder.process_id,
            },
            (Ok(None), None) => Error::NoServer(data_folder),
        }
    }
}
