use std::time::Duration;

use super::{Client, Error};
use crate::api::{self, Export};

impl Client {
    /// Brings the complete export up to date by a snapshot, which goes through all of it and of the store.
    pub fn export(&self, limit: Duration) -> Result<Export, Error> {
        self.post(api::EXPORT, &(), limit)
    }

    /// Brings the complete export up to date by adding what it lacks alone.
    pub fn update_export(&self, limit: Duration) -> Result<Export, Error> {
        self.post(api::UPDATE_EXPORT, &(), limit)
    }
}
