use std::time::Duration;

use super::{Client, Error};
use crate::api::{self, Export};

impl Client {
    /// Brings the complete export up to date.
    pub fn export(&self, limit: Duration) -> Result<Export, Error> {
        self.post(api::EXPORT, &(), limit)
    }
}
