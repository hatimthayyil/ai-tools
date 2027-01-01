//! What a reader does not know of an entry, by name ([`crate::thread::Entry::unknown`]).

/// What a read of one entry did not know, or did not find as the harness writes it: `unknown field
/// 'said' of a 'user' message`. It names fields, types and other tags, and never holds what was
/// said in the session.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Notes(pub Vec<String>);

impl Notes {
    pub fn note(&mut self, what: impl Into<String>) {
        self.0.push(what.into());
    }
}
