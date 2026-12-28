//! The logic of `ai` that a specification in `spec/` describes, under the specification's names.
//!
//! It reads no file, clock or harness. [`rule`] is `spec/rule/`, and [`thread`] is
//! `spec/thread/`.

pub mod rule;
pub mod thread;
