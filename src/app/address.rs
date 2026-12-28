//! A thread's address on the page's server: `/threads/<project>/<thread>`, percent-encoded. The
//! page's links, its address bar and its events all name a thread by it.

use app_core::ThreadId;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

/// What the address of every thread begins with.
pub const THREADS: &str = "/threads/";

/// What RFC 3986 leaves as it is anywhere stays as it is.
pub const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub fn of(thread: &ThreadId) -> String {
    let encoded = |s| utf8_percent_encode(s, ENCODED);
    format!(
        "{THREADS}{}/{}",
        encoded(&thread.project),
        encoded(&thread.name)
    )
}

/// The thread at `path`; `None` when it is no thread's address. Whether there is such a thread is
/// for the core to say.
pub fn thread(path: &str) -> Option<ThreadId> {
    let (project, name) = path.strip_prefix(THREADS)?.split_once('/')?;
    let decoded = |s| Some(percent_decode_str(s).decode_utf8().ok()?.into_owned());
    (!name.contains('/')).then_some(ThreadId {
        project: decoded(project)?,
        name: decoded(name)?,
    })
}
