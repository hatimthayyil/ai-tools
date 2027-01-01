use std::time::Duration;

use super::{Client, Error};
use crate::api::{self, Changes, Point, Since};

impl Client {
    /// The threads that changed since a point, and the point to ask from next: at once if there are any, and
    /// else as soon as there is one, or without any after about `wait`, which counts in whole seconds up to
    /// [`api::LONGEST_WAIT`]. Without a point, the present one at once. With one that is none of the store's,
    /// every thread at once, as [`Changes::is_whole`] tells. `limit` is for the answer beside that.
    pub fn changes(
        &self,
        since: Option<&Point>,
        wait: Duration,
        limit: Duration,
    ) -> Result<Changes, Error> {
        let asked = Since {
            since: since.cloned(),
            wait: Some(wait.as_secs()),
        };
        let query = serde_urlencoded::to_string(asked).expect("it is a text and a number");
        self.get(&format!("{}?{query}", api::CHANGES), wait + limit)
    }
}
