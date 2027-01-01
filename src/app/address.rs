//! A thread's address on the page's server: `/threads/<id>`, with the id that `ai`'s server gave it, so a
//! rename leaves it as it is. The page's links, its address bar and its events all name a thread by it.

use app_core::{BranchKey, ThreadId, ThreadKey};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

/// What the address of every thread begins with.
pub const THREADS: &str = "/threads/";

/// What stands before the branch in the address of one.
const BRANCH: &str = "?branch=";

/// What stands in the place of a branch's id for the trunk alone.
pub const TRUNK: &str = "trunk";

/// What RFC 3986 leaves as it is anywhere stays as it is.
pub const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub fn to(ThreadKey(id): &ThreadKey) -> String {
    format!("{THREADS}{}", utf8_percent_encode(id, ENCODED))
}

/// The address of a branch of a thread: the thread's, with the branch as its query. The thread has it only
/// while the reader has asked for that branch.
pub fn of_branch(thread: &ThreadKey, BranchKey(id): &BranchKey) -> String {
    format!("{}{BRANCH}{}", to(thread), utf8_percent_encode(id, ENCODED))
}

/// The address `/threads/<project>/<thread>`, which leads on to that of the thread with this name. It is for
/// what knows no id: the pages of a thread's shape, and a bookmark from before threads had one.
pub fn of(thread: &ThreadId) -> String {
    let encoded = |s| utf8_percent_encode(s, ENCODED);
    format!(
        "{THREADS}{}/{}",
        encoded(&thread.project),
        encoded(&thread.name)
    )
}

/// The branch that `address` names, if it does.
pub fn branch(address: &str) -> Option<BranchKey> {
    let (_, id) = address.split_once(BRANCH)?;
    let id = percent_decode_str(id).decode_utf8().ok()?;
    Some(BranchKey(id.into_owned()))
}

/// The thread at `address`, with a query or without; `None` when it is no thread's address. Whether there is
/// such a thread is for the core to say.
pub fn thread(address: &str) -> Option<ThreadKey> {
    let (path, _) = address.split_once('?').unwrap_or((address, ""));
    let id = path.strip_prefix(THREADS)?;
    let id = percent_decode_str(id).decode_utf8().ok()?;
    (!id.is_empty() && !id.contains('/')).then(|| ThreadKey(id.into_owned()))
}
