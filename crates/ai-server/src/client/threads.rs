use std::time::Duration;

use ai_core::thread::Address;
use axum::http::{Method, StatusCode};
use serde::de::IgnoredAny;

use super::{Client, Error, json, read};
use crate::api::{
    self, ItemId, Items, ListedThread, OfProject, Operation, Operations, Portion, ProjectId,
    Refusal, Thread, ThreadId, Threads, ToldItem,
};

impl Client {
    /// Does operations one after another, up to the first that is refused, which is an error. Those that
    /// were done before are passed over, so it is safe to ask again where no answer came.
    pub fn operate(&self, operations: Vec<Operation>, limit: Duration) -> Result<(), Error> {
        let of = operations.len();
        let body = json(&Operations { operations });
        let (status, body) = self.exchange(Method::POST, api::OPERATIONS, body, limit)?;
        if status == StatusCode::CONFLICT {
            let Refusal { error: why, done } =
                serde_json::from_slice(&body).map_err(Error::Unreadable)?;
            return Err(Error::OperationRefused { done, of, why });
        }
        read::<IgnoredAny>(status, &body).map(|_| ())
    }

    /// The threads of `project`, or of every project.
    pub fn threads(
        &self,
        project: Option<ProjectId>,
        limit: Duration,
    ) -> Result<Vec<ListedThread>, Error> {
        let query = serde_urlencoded::to_string(OfProject { project }).expect("it is an id");
        let Threads { threads } = self.get(&format!("{}?{query}", api::THREADS), limit)?;
        Ok(threads)
    }

    pub fn thread(&self, id: ThreadId, limit: Duration) -> Result<Thread, Error> {
        self.get(&format!("{}/{id}", api::THREADS), limit)
    }

    /// The items at an address of a thread, or the `portion` of them that is asked for. Where
    /// [`Items::rest`] names an item, there are more, from that one on.
    pub fn items_at(
        &self,
        thread: ThreadId,
        address: Address,
        portion: Portion,
        limit: Duration,
    ) -> Result<Items, Error> {
        let query = serde_urlencoded::to_string(portion).expect("it is an id and a number");
        let path = format!("{}/{thread}/items/{address}?{query}", api::THREADS);
        self.get(&path, limit)
    }

    pub fn item(&self, id: ItemId, limit: Duration) -> Result<ToldItem, Error> {
        self.get(&format!("{}/{id}", api::ITEMS), limit)
    }
}
