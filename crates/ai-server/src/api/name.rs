//! What a thread and a project can be named.

/// How many bytes the name of a thread or of a project has at most: as many as that of a file, since each has
/// a folder of its name under `~/ai`.
const LONGEST: usize = 255;

/// The text is longer than any name. It holds how the text begins.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("'{0}…' is too long for a name, which has {LONGEST} bytes at most")]
pub struct TooLong(String);

fn check_length(name: &str) -> Result<(), TooLong> {
    match name.len() <= LONGEST {
        true => Ok(()),
        false => Err(TooLong(name.chars().take(20).collect())),
    }
}

/// The text is not a name that a thread can have.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotAThreadName {
    #[error(transparent)]
    TooLong(#[from] TooLong),
    #[error(
        "'{0}' is not a thread name: letters, digits, '-' and '_'; <thread>.<child> for a child thread"
    )]
    Characters(String),
}

/// Refuses what does not name a thread. A name is letters, digits, `-` and `_`, starting with a letter or
/// digit; or, for a child thread, `<thread>.<child>`, each part as a thread's. A child has no children. All of
/// it has 255 bytes at most.
///
/// The store checks the names in its records again each time it reads them. So a rule that refuses more than
/// this one must say how it takes the names of older records.
pub fn check_thread_name(name: &str) -> Result<(), NotAThreadName> {
    check_length(name)?;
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
        false => Err(NotAThreadName::Characters(name.to_owned())),
    }
}

/// The text is not a name that a project can have.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotAProjectName {
    #[error(transparent)]
    TooLong(#[from] TooLong),
    #[error("'{0}' is not a project name: letters, digits, '-' and '_'")]
    Characters(String),
    /// But for its dots it would be one.
    #[error(
        "'{0}' is not a project name: it holds a dot, which ends the project's name in the address of a \
         thread, <project>.<thread>"
    )]
    HoldsADot(String),
}

/// Refuses what does not name a project. A name is letters, digits, `-` and `_`, in any order,
/// and has 255 bytes at most.
///
/// As for the names of threads, a rule that refuses more than this one must say how it takes the names of
/// older records.
pub fn check_project_name(name: &str) -> Result<(), NotAProjectName> {
    check_length(name)?;
    let is_of = |others: &[u8]| {
        let mut bytes = name.bytes();
        bytes.all(|b| b.is_ascii_alphanumeric() || others.contains(&b))
    };
    if name.is_empty() || name == "." || name == ".." || !is_of(b"._-") {
        return Err(NotAProjectName::Characters(name.to_owned()));
    }
    match is_of(b"_-") {
        true => Ok(()),
        false => Err(NotAProjectName::HoldsADot(name.to_owned())),
    }
}
