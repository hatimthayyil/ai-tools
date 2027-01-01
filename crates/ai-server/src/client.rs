//! The client: how a command of `ai` asks the server. The methods of each area are in a file of its own.

mod memory;
mod status;
mod store;
mod threads;

mod archive;
mod changes;
mod conversations;
mod ingest;

pub use self::{
    archive::{Archived, Compared},
    conversations::Events,
};

use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use axum::http::{
    Method, Request, Response, StatusCode,
    header::{CONTENT_TYPE, HOST},
};
use http_body_util::{BodyExt, Full};
use hyper::{
    body::{Bytes, Incoming},
    client::conn::http1,
};
use hyper_util::rt::TokioIo;
use serde::{Serialize, de::DeserializeOwned};
use tokio::{net::UnixStream, runtime::Runtime, time::timeout};

use crate::{
    api::{Failure, Passage},
    ingest::Refused,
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
    /// None of the operations from this one on was done.
    #[error("Operation {} of {of} was refused: {why}.", .done + 1)]
    OperationRefused { done: usize, of: usize, why: String },
    #[error("The server, process {process_id}, was asked to stop and has not yet.")]
    NotStopped { process_id: u32 },
    #[error("Cannot tell whether a server runs for {data_folder}")]
    Unknown {
        data_folder: PathBuf,
        #[source]
        cause: io::Error,
    },
    #[error("Cannot read {file} to archive it")]
    FileUnreadable {
        file: PathBuf,
        #[source]
        cause: io::Error,
    },
    #[error(
        "{0} is not the file that was read before: it does not go on from what was read. Nothing more of it was \
         read."
    )]
    OtherFile(PathBuf),
    #[error(
        "The archive has other bytes at {} of version {} of a file of {}.",
        .0.span.from, .0.span.version, .0.span.file.session
    )]
    OtherBytes(Passage),
    #[error("The server's answer cannot be read")]
    Unreadable(#[source] serde_json::Error),
    /// Of the server, where it reads the file of a session by itself.
    #[error(transparent)]
    NotRead(#[from] Refused),
    /// Of the server too.
    #[error(transparent)]
    Failed(anyhow::Error),
    /// Of the server too, as it stops.
    #[error("The file was not read on, as the server stops.")]
    GivenUp,
}

/// A client of the server for one data folder. Each request has a connection of its own.
///
/// Who asks says how long it waits, as an answer may take an instant or minutes. Where a service manager
/// starts the server for the request, that is part of it.
pub struct Client {
    data_folder: PathBuf,
    runtime: Runtime,
}

impl Error {
    /// Whether a file is refused for what is in it, so that asking again changes nothing.
    pub fn is_of_the_file(&self) -> bool {
        matches!(
            self,
            Error::OtherFile(_)
                | Error::Refused {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    ..
                }
                | Error::NotRead(
                    Refused::Rewritten(_)
                        | Refused::NotOfSession(_)
                        | Refused::Unread(_)
                        | Refused::Damaged { .. }
                )
        )
    }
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

    fn get<T: DeserializeOwned>(&self, path: &str, limit: Duration) -> Result<T, Error> {
        let (status, body) = self.exchange(Method::GET, path, Vec::new(), limit)?;
        read(status, &body)
    }

    fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
        limit: Duration,
    ) -> Result<T, Error> {
        let (status, body) = self.exchange(Method::POST, path, json(body), limit)?;
        read(status, &body)
    }

    fn exchange(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
        limit: Duration,
    ) -> Result<(StatusCode, Bytes), Error> {
        self.exchange_as("application/json", method, path, body, limit)
    }

    /// [`Self::exchange`] with a body of another type than JSON.
    fn exchange_as(
        &self,
        content_type: &str,
        method: Method,
        path: &str,
        body: Vec<u8>,
        limit: Duration,
    ) -> Result<(StatusCode, Bytes), Error> {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, "ai")
            .header(CONTENT_TYPE, content_type)
            .body(Full::new(Bytes::from(body)))
            .expect("ids and addresses can stand in a path as they are");
        self.runtime
            .block_on(async { timeout(limit, self.send(request)).await })
            .unwrap_or_else(|_| Err(self.not_serving(Some(Error::TimedOut(limit)))))
    }

    async fn send(&self, request: Request<Full<Bytes>>) -> Result<(StatusCode, Bytes), Error> {
        let (head, body) = self.begin(request).await?.into_parts();
        Ok((head.status, body.collect().await?.to_bytes()))
    }

    /// The answer to `request` as it begins, with what is still to come of it.
    async fn begin(&self, request: Request<Full<Bytes>>) -> Result<Response<Incoming>, Error> {
        let stream = self.connect().await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        // It carries the request and the answer. What fails in it fails the request too.
        tokio::spawn(connection);
        Ok(sender.send_request(request).await?)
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

fn json(body: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(body).expect("what the interface sends is JSON")
}

/// What an answer says, or the failure that it tells of.
fn read<T: DeserializeOwned>(status: StatusCode, body: &[u8]) -> Result<T, Error> {
    if !status.is_success() {
        return Err(refused(status, body));
    }
    serde_json::from_slice(body).map_err(Error::Unreadable)
}

/// The failure that an answer tells of.
fn refused(status: StatusCode, body: &[u8]) -> Error {
    Error::Refused {
        status,
        message: match serde_json::from_slice::<Failure>(body) {
            Ok(failure) => failure.error,
            Err(_) => String::from_utf8_lossy(body).into_owned(),
        },
    }
}
