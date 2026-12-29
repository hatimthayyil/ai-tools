//! The client: how a command of `ai` asks the server.

use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use axum::http::{Request, StatusCode, header::HOST};
use http_body_util::{BodyExt, Empty};
use hyper::{body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use tokio::{net::UnixStream, runtime::Runtime, time::timeout};

use crate::{
    api::{self, Failure, Status},
    lock, socket,
};

/// How long the server may take to tell its status, which waits on nothing.
const STATUS_LIMIT: Duration = Duration::from_secs(5);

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
    #[error("The server did not answer within {} s. It may be starting or stopping.", .0.as_secs())]
    TimedOut(Duration),
    #[error("The server answered {status}: {message}")]
    Refused { status: StatusCode, message: String },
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

    pub fn status(&self) -> Result<Status, Error> {
        self.runtime
            .block_on(async { timeout(STATUS_LIMIT, self.get(api::STATUS)).await })
            .unwrap_or(Err(Error::TimedOut(STATUS_LIMIT)))
    }

    async fn get<T: DeserializeOwned>(&self, path: &'static str) -> Result<T, Error> {
        let request = Request::get(path)
            .header(HOST, "ai")
            .body(Empty::<Bytes>::new())
            .expect("the path is a constant of the interface");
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
                    let folder = self.data_folder.clone();
                    match lock::is_held(&folder) {
                        Ok(false) => Error::NoServer(folder),
                        Ok(true) => Error::NotListening(folder),
                        Err(cause) => Error::Unreachable { socket, cause },
                    }
                }
                _ => Error::Unreachable { socket, cause },
            })
    }
}
