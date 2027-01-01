//! What a thread can be named.

/// The text is not a name that a thread can have.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "'{0}' is not a thread name: letters, digits, '-' and '_'; <thread>.<child> for a child thread"
)]
pub struct NotAThreadName(String);

/// Refuses what does not name a thread. A name is letters, digits, `-` and `_`, starting with a letter or
/// digit; or, for a child thread, `<thread>.<child>`, each part as a thread's. A child has no children.
///
/// The store checks the names in its records again each time it reads them. So a rule that refuses more than
/// this one must say how it takes the names of older records.
pub fn check_thread_name(name: &str) -> Result<(), NotAThreadName> {
    let one = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphanumeric())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let is_name = match name.split_once('.') {
        Some((parent, child)) => one(parent) && one(child),
        None => one(name),
    };
    match is_name {
        true => Ok(()),
        false => Err(NotAThreadName(name.to_owned())),
    }
}
