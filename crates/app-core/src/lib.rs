//! The core of `ai app`: what one page has open, and what is on its screen.
//!
//! A [Crux](crux_core) application. [`Event`]s go in, [`Effect`]s come out, and the [`View`] is what
//! the page shows. It reads no file, network or clock, so the same events and answers always give
//! the same view and the same effects. It holds no message text either: a view names blocks, and
//! whoever draws them has their text.
//!
//! Each page has a core of its own, a [`Core`]:
//!
//! - [`Core::process_event`] takes an event and returns the effects, in the order to carry them out.
//! - [`Core::resolve`] takes a request that was answered, and returns the effects of the answer.
//! - [`Core::view`] is what the page shows now. It changed if there was an [`Effect::Render`].
//!
//! Every request for data is to be resolved, with an error when it fails. One that is dropped leaves
//! what it asked for waiting for good.
//!
//! [`tabs::Tabs`] holds the cores of all pages, for a server that many pages ask.
//!
//! One task is to hold a core. Several may call it, but when two do at once, the effects of both can
//! come back from either call.
//!
//! [`Core::process_event`]: crux_core::Core::process_event
//! [`Core::resolve`]: crux_core::Core::resolve
//! [`Core::view`]: crux_core::Core::view

mod index;
mod list;
mod request;
mod state;
pub mod tabs;
mod view;

pub use self::{
    index::{Project, Thread, ThreadId, ThreadKey, find},
    list::{Block, BlockId, BranchKey, Edge, Kind, Other, Reading, Turn},
    request::{BringIntoSight, Effect, Part, ReadIndex, ReadList},
    state::{Answer, App, Event, Limits, Model},
    view::{BlockView, ListView, Load, Trouble, View, WindowView},
};

/// The core of one page. `Core::new()` makes it, and [`Event::Start`] starts it.
pub type Core = crux_core::Core<App>;
