//! What an item says, as HTML, for each page that shows items.

use maud::{Html, html};

use crate::thread::Marker;

/// A message: who says it, what the harness wrote around it, and its text.
pub fn message(who: &Html, notice: Option<&str>, text: &Html) -> Html {
    html! {
        div.by {
            p.who { (who) }
            @if let Some(n) = notice {
                // Datastar leaves it open when it merges the page.
                details.harness data-preserve-attr="open" {
                    summary { "From the harness" }
                    p dir="auto" { (n) }
                }
            }
        }
        div.text { (text) }
    }
}

/// The error that a run failed with, after what stands for the marker.
pub fn reason(m: &Marker) -> Html {
    html! {
        @if let Marker::Failed(e) = m && !e.trim().is_empty() {
            ": " span dir="auto" { (e) }
        }
    }
}
