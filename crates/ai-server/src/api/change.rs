//! What changed since a point, so that whoever shows threads need not read all of them again.

use serde::{Deserialize, Serialize};

use super::ListedThread;

/// `GET`, with a [`Since`]: the [`Changes`].
pub const CHANGES: &str = "/v1/changes";

/// For how many seconds a request may wait at most. One that asks for longer waits for this long.
pub const LONGEST_WAIT: u64 = 60;

/// A point in the life of the store. The server makes the text, and only it knows what it says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Point(pub(crate) String);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Since {
    /// Without it, the answer is the present point alone, at once.
    pub since: Option<Point>,
    /// For how many seconds to wait for a change, if there is none yet.
    pub wait: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    /// To ask from next.
    pub point: Point,
    /// Whether the point that was given is none of this store's, as after an older copy of it was put in its
    /// place. `threads` is then every thread that there is, which may be none, and comes at once: whoever
    /// asked forgets those that are not in it, and all that was told of the others.
    pub is_whole: bool,
    /// The threads whose model changed, or whose project was given a name, in the order in which they were
    /// made: none where the wait ended first, or the server stops. One may be as it was.
    pub threads: Vec<ListedThread>,
}
