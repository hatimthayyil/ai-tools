//! What a reader does not know of an entry, by name ([`crate::thread::Entry::unknown`]).

use jiff::Timestamp;
use serde_json::{Map, Value};

/// What a read of one entry did not know, or did not find as the harness writes it: `unknown field
/// 'said' of a 'user' message`. It names fields, types and other tags, and never holds what was
/// said in the session.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Notes(pub Vec<String>);

impl Notes {
    pub fn note(&mut self, what: impl Into<String>) {
        self.0.push(what.into());
    }

    /// Notes every field of `fields`, those of `of` (such as "a 'user' message"), that is in none
    /// of the lists `known`.
    pub fn only(&mut self, of: &str, fields: &Map<String, Value>, known: &[&[&str]]) {
        for field in fields.keys() {
            if !known.iter().any(|list| list.contains(&field.as_str())) {
                self.note(format!("unknown field '{field}' of {of}"));
            }
        }
    }

    /// The field `key` of `of`, which the harness always writes; notes one that is missing.
    pub fn field<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v Value> {
        let value = fields.get(key);
        if value.is_none() {
            self.note(format!("no field '{key}' in {of}"));
        }
        value
    }

    /// Notes each of `keys`, fields of `of` that the harness always writes and ai reads nothing
    /// from, that is missing.
    pub fn has(&mut self, of: &str, fields: &Map<String, Value>, keys: &[&str]) {
        for key in keys {
            self.field(of, fields, key);
        }
    }

    /// Notes that the field `key` of `of` holds a value of a type the harness does not write there.
    pub fn odd(&mut self, of: &str, key: &str, value: &Value) {
        self.note(format!("field '{key}' of {of} is {}", shape(value)));
    }

    /// The text field `key` of `of`, which the harness leaves out when it has no value.
    pub fn optional<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v str> {
        let value = fields.get(key)?;
        if !value.is_string() {
            self.odd(of, key, value);
        }
        value.as_str()
    }

    /// The text field `key` of `of`, which the harness always writes.
    pub fn text<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v str> {
        self.field(of, fields, key)?;
        self.optional(of, fields, key)
    }

    /// Whether the field `key` of `of` is true.
    pub fn flag(&mut self, of: &str, fields: &Map<String, Value>, key: &str) -> bool {
        match fields.get(key) {
            None => false,
            Some(Value::Bool(set)) => *set,
            Some(value) => {
                self.odd(of, key, value);
                false
            }
        }
    }

    /// The time in the field `timestamp` of `of`.
    pub fn time(&mut self, of: &str, fields: &Map<String, Value>) -> Option<Timestamp> {
        let time = self.text(of, fields, "timestamp")?.parse().ok();
        if time.is_none() {
            self.note(format!("field 'timestamp' of {of} is no time"));
        }
        time
    }
}

/// What a value is, without what it says.
fn shape(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// `tag` quoted after its article, as a note names what it is of: `a 'user'`, `an 'image'`.
pub(super) fn a(tag: &str) -> String {
    match tag.starts_with(['a', 'e', 'i', 'o']) {
        true => format!("an '{tag}'"),
        false => format!("a '{tag}'"),
    }
}
