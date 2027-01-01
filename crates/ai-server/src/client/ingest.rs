use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde::Serialize;

use super::{Client, Compared, Error, read};
use crate::{
    api::{self, HarnessFile, Ingested},
    ingest::read_on,
};

/// How many bytes of a file are sent at once, and the rest of the line that they end in.
const PIECE: u64 = 16 << 20;

impl Client {
    /// Has the server read what `file`, the file of a session, gained since it was last read, up to its
    /// last whole line, and no further than the byte `end`. Of a file that did not grow nothing is read,
    /// unless all of it is to be `compared`. What is read before the last piece of a long file is
    /// recorded, whatever comes of the rest, and it is safe to ask again. `limit` is for each request.
    pub fn ingest(
        &self,
        file: &HarnessFile,
        end: Option<u64>,
        compared: Compared,
        limit: Duration,
    ) -> Result<Ingested, Error> {
        let newest = || {
            let api::Read { newest } = self.get(&at(file), limit)?;
            Ok(newest)
        };
        read_on(file, end, compared, PIECE, newest, |new, bytes| {
            let content_type = "application/octet-stream";
            let (status, body) =
                self.exchange_as(content_type, Method::POST, &at(&new), bytes, limit)?;
            match status {
                StatusCode::CONFLICT => Ok(None),
                _ => read(status, &body).map(Some),
            }
        })
    }
}

/// The path of ingest, with a query.
fn at(query: &impl Serialize) -> String {
    let query = serde_urlencoded::to_string(query).expect("it is names and numbers");
    format!("{}?{query}", api::INGEST)
}
