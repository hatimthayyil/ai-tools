//! The kinds of record, and what the body of each says.

use std::collections::BTreeMap;

use ai_core::thread::RULES_VERSION;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::memory::MemoryRecord;
use crate::api::{
    Aside, Content, HarnessOperation, Item, NameProject, OnThread, OperationId, SessionId,
    ThreadId, ThreadOperation,
};

const MISMATCH: &str = "Its body is not as its kind says";

/// `C` is how the content of an item is held.
pub enum Record<C = Content> {
    Device(Device),
    /// What a harness wrote. Each of its operations is a kind of its own.
    Harness(Wrote<HarnessOperation<C>>),
    /// An item that is in no turn.
    Aside(Aside<C>),
    /// Bytes that the archive has.
    Block(super::block::Block),
    Operation(Operation),
    /// An operation too, with a place in the same log.
    ProjectName(NameProject),
    Placement(Placement),
    /// One of the user's memory, which has kinds of its own.
    Memory(MemoryRecord),
}

/// Something that a harness did, in a record of its kind.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wrote<T> {
    /// The [`RULES_VERSION`] that the device checked it under.
    pub rules: u32,
    pub wrote: T,
}

impl<T> Wrote<T> {
    fn map<U>(self, of: impl FnOnce(T) -> U) -> Wrote<U> {
        Wrote {
            rules: self.rules,
            wrote: of(self.wrote),
        }
    }
}

/// The first record of each device: what the store held when the device began to add to it. So the
/// order of the records of several devices is known without their clocks.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    /// The last sequence number of each device before it.
    pub after: BTreeMap<String, u64>,
}

/// An operation on a thread.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// The [`RULES_VERSION`] that the device checked it under.
    pub rules: u32,
    pub id: OperationId,
    pub thread: ThreadId,
    pub operation: OnThread,
}

/// The place of an operation in the log of operations, given by the authority. An operation without
/// one is not done yet. The authority is this server, which places each as it records it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub operation: OperationId,
    /// From 0, without gaps.
    pub place: u64,
}

impl Operation {
    pub fn of(operation: &ThreadOperation) -> Operation {
        let ThreadOperation {
            id,
            thread,
            operation,
        } = operation.clone();
        Operation {
            rules: RULES_VERSION,
            id,
            thread,
            operation,
        }
    }
}

impl From<Operation> for ThreadOperation {
    fn from(record: Operation) -> ThreadOperation {
        ThreadOperation {
            id: record.id,
            thread: record.thread,
            operation: record.operation,
        }
    }
}

impl<C: DeserializeOwned> Record<C> {
    pub fn read(kind: &str, body: &str) -> Result<Record<C>> {
        fn of<T: DeserializeOwned>(body: &str) -> Result<T> {
            serde_json::from_str(body).context(MISMATCH)
        }
        fn wrote<T: DeserializeOwned, C>(
            body: &str,
            operation: impl FnOnce(T) -> HarnessOperation<C>,
        ) -> Result<Record<C>> {
            Ok(Record::Harness(of::<Wrote<T>>(body)?.map(operation)))
        }
        Ok(match kind {
            "device" => Record::Device(of(body)?),
            "session" => wrote(body, HarnessOperation::BeginSession)?,
            "turn" => wrote(body, HarnessOperation::BeginTurn)?,
            "item" => wrote(body, HarnessOperation::AddItem)?,
            "turn-end" => wrote(body, HarnessOperation::EndTurn)?,
            "aside" => Record::Aside(of(body)?),
            "block" => Record::Block(of(body)?),
            "operation" => Record::Operation(of(body)?),
            "project-name" => Record::ProjectName(of(body)?),
            "placement" => Record::Placement(of(body)?),
            _ => match MemoryRecord::read(kind, body).context(MISMATCH)? {
                Some(record) => Record::Memory(record),
                None => bail!("This ai knows no record of the kind '{kind}'. Update ai."),
            },
        })
    }
}

impl Record {
    /// The record of what a harness did.
    pub fn of_harness(wrote: HarnessOperation) -> Record {
        Record::Harness(Wrote {
            rules: RULES_VERSION,
            wrote,
        })
    }

    /// The item that it makes, if it makes one, and the session of that.
    pub fn into_item(self) -> Option<(SessionId, Item)> {
        let wrote = match self {
            Record::Harness(Wrote { wrote, .. }) => wrote,
            Record::Aside(aside) => return Some((aside.session, aside.item)),
            _ => return None,
        };
        match wrote {
            HarnessOperation::BeginTurn(turn) => Some((turn.session, turn.first_item)),
            HarnessOperation::AddItem(item) => Some((item.session, item.item)),
            HarnessOperation::BeginSession(_) | HarnessOperation::EndTurn(_) => None,
        }
    }

    /// The kind and the body, as the database keeps them. serde_json writes JSON as SQLite does,
    /// without spaces between its parts, which the database asks for.
    pub fn write(&self) -> serde_json::Result<(&'static str, String)> {
        fn wrote(rules: u32, wrote: &impl Serialize) -> serde_json::Result<String> {
            serde_json::to_string(&Wrote { rules, wrote })
        }
        Ok(match self {
            Record::Device(device) => ("device", serde_json::to_string(device)?),
            Record::Aside(aside) => ("aside", serde_json::to_string(aside)?),
            Record::Block(block) => ("block", serde_json::to_string(block)?),
            Record::Operation(operation) => ("operation", serde_json::to_string(operation)?),
            Record::ProjectName(name) => ("project-name", serde_json::to_string(name)?),
            Record::Placement(placement) => ("placement", serde_json::to_string(placement)?),
            Record::Memory(record) => record.write()?,
            Record::Harness(Wrote {
                rules,
                wrote: operation,
            }) => match operation {
                HarnessOperation::BeginSession(new) => ("session", wrote(*rules, new)?),
                HarnessOperation::BeginTurn(new) => ("turn", wrote(*rules, new)?),
                HarnessOperation::AddItem(new) => ("item", wrote(*rules, new)?),
                HarnessOperation::EndTurn(end) => ("turn-end", wrote(*rules, end)?),
            },
        })
    }
}
