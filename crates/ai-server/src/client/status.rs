use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde::de::IgnoredAny;

use super::{Client, Error};
use crate::{
    api::{self, Identity, Status, Stop},
    lock,
};

impl Client {
    pub fn status(&self, limit: Duration) -> Result<Status, Error> {
        self.get(api::STATUS, limit)
    }

    /// Which server answers, also where it is of another version than this client.
    pub fn identity(&self, limit: Duration) -> Result<Identity, Error> {
        self.get(api::STATUS, limit)
    }

    /// Asks the server that is `process_id` to stop, and waits until it has, both within `limit`. It is no
    /// error that it has stopped before, or that another server came after it, which goes on.
    pub fn stop(&self, process_id: u32, limit: Duration) -> Result<(), Error> {
        let start = Instant::now();
        match self.post::<IgnoredAny>(api::STOP, &Stop { process_id }, limit) {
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
}
