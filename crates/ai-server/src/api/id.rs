//! Permanent ids: what a thing is given when it is made, and keeps.

use std::{fmt, str::FromStr};

use mti::prelude::{MagicTypeId, MagicTypeIdExt, TypeIdSuffix, V7};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use uuid::Uuid;

/// The text is not the id of the kind of thing that it should be.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("'{text}' is not the id of a thing of the kind '{kind}'")]
pub struct NotAnId {
    text: String,
    kind: &'static str,
}

/// For each kind of thing, the type of its id. Its text is a TypeID: the kind, `_`, and a UUID.
macro_rules! ids {
    ($($name:ident $kind:ident $prefix:literal)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        enum Kind { $($kind),* }

        impl Kind {
            fn prefix(self) -> &'static str {
                match self { $(Kind::$kind => $prefix),* }
            }
        }

        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
            pub struct $name(Uuid);

            impl $name {
                /// An id that no other thing has. Whoever makes a thing gives it its id.
                #[expect(clippy::new_without_default, reason = "each call gives another")]
                pub fn new() -> Self {
                    Self($prefix.create_type_id::<V7>().suffix().to_uuid())
                }
            }

            impl From<$name> for AnyId {
                fn from(id: $name) -> AnyId {
                    AnyId { kind: Kind::$kind, uuid: id.0 }
                }
            }

            impl fmt::Display for $name {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    AnyId::from(*self).fmt(f)
                }
            }

            impl FromStr for $name {
                type Err = NotAnId;

                fn from_str(text: &str) -> Result<Self, NotAnId> {
                    match MagicTypeId::from_str(text) {
                        Ok(id) if id.prefix().as_str() == $prefix => Ok(Self(id.suffix().to_uuid())),
                        _ => Err(NotAnId { text: text.to_owned(), kind: $prefix }),
                    }
                }
            }

            impl TryFrom<AnyId> for $name {
                type Error = NotAnId;

                fn try_from(id: AnyId) -> Result<Self, NotAnId> {
                    match id.kind {
                        Kind::$kind => Ok(Self(id.uuid)),
                        _ => Err(NotAnId { text: id.to_string(), kind: $prefix }),
                    }
                }
            }

            impl Serialize for $name {
                fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                    serializer.collect_str(self)
                }
            }

            impl<'de> Deserialize<'de> for $name {
                fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                    String::deserialize(deserializer)?.parse().map_err(D::Error::custom)
                }
            }
        )*
    };
}

ids! {
    SessionId Session "session"
    TurnId Turn "turn"
    ItemId Item "item"
    ThreadId Thread "thread"
    BranchId Branch "branch"
    SegmentId Segment "segment"
    SidethreadId Sidethread "sidethread"
    OperationId Operation "operation"
    NoteId Note "note"
    SummaryId Summary "summary"
    TreeId Tree "tree"
}

/// The id of a thing of any kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnyId {
    kind: Kind,
    uuid: Uuid,
}

impl fmt::Display for AnyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}_{}",
            self.kind.prefix(),
            TypeIdSuffix::from(self.uuid)
        )
    }
}
