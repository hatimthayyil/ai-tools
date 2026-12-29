//! The logic of `ai` that a specification in `spec/` describes, under the specification's names.
//!
//! It reads no file, clock or harness. [`rule`] is `spec/rule/`, and [`thread`] is
//! `spec/thread/`. [`thread_v1`] is the model before it, kept for the prototypes that use it.

pub mod rule;
pub mod thread;
pub mod thread_v1;
