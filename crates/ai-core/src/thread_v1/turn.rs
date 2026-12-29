//! A turn: one step of the conversation, with the items in it. The ids that all things have are
//! here too.

/// A value given to a thing when it is made. The thing keeps it, and no other thing is ever given
/// the same value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(pub u64);

/// An id and a content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: Id,
    pub content: String,
}

/// An id and an ordered list of items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: Id,
    pub items: Vec<Item>,
}
