//! A thread's conversation as HTML: what was said, which stands under the stored turns and looks as they do,
//! and the message field. Each part, and each piece of the field that changes, has an id of its own, by which
//! the page's stream brings it up to date.

use app_core::ThreadKey;
use maud::{Html, html};

use super::{
    Field, HARNESSES, address_of,
    exchange::{Part, Question, Says, State, Step},
};
use crate::{
    app::{
        address, markdown,
        page::{aside, full, time},
        said,
    },
    file::pretty,
    harness::Harness,
    thread::render::marker,
};

pub fn parts(parts: &[(usize, Part)]) -> Html {
    html! { @for (at, part) in parts { (one(*at, &part.says)) } }
}

/// What was said that the thread does not have, or is not known to have, under its stored turns.
pub fn exchange(parts: &[(usize, Part)]) -> Html {
    html! { div.live #live { (self::parts(parts)) } }
}

fn one(at: usize, says: &Says) -> Html {
    let id = format!("live-{at}");
    html! {
        @match says {
            Says::User { text, at, harness, doubt, .. } => {
                h2.turn id={ (id) "-turn" } { span { (called(*harness)) } " " (time(at, full(at))) }
                article.block.user id=(id) {
                    (said::message(&html! { "You" }, None, &markdown::typed(text)))
                    @if let Some(why) = doubt { p.error dir="auto" { (why) } }
                }
            }
            Says::Reply { text, .. } => {
                article.block.assistant id=(id) {
                    (said::message(&html! { "Assistant" }, None, &markdown::html(text)))
                }
            }
            Says::Thought { text, .. } => {
                article.block.tools id=(id) {
                    (aside(&html! { "Thought" }, Some(html! { p.as-typed dir="auto" { (text) } })))
                }
            }
            Says::Plan(steps) => {
                article.block.tools id=(id) { (aside(&html! { "Plan" }, Some(plan(steps)))) }
            }
            Says::Other(kind) => article.block.tools id=(id) { p { "A reply of the kind " (kind) } },
            Says::Tools(calls) => {
                article.block.tools id=(id) {
                    @for call in calls {
                        p {
                            span dir="auto" { (call.title) }
                            @if call.is_failed { " " span.error { "failed" } }
                        }
                    }
                }
            }
            Says::Question(q) => {
                article.block.question id=(id) data-question=(at) { (question(q)) }
            }
            Says::Marker(m) => {
                article.block.marker id=(id) { p { (marker(m)) (said::reason(m)) } }
            }
            Says::Ended(why) | Says::Note(Some(why)) => {
                article.block.marker id=(id) { p.error dir="auto" { (why) } }
            }
            Says::Note(None) => div id=(id) hidden {},
            // Both elements of a message that was taken back.
            Says::Nothing => {
                div id={ (id) "-turn" } hidden {}
                div id=(id) hidden {}
            }
        }
    }
}

fn plan(steps: &[Step]) -> Html {
    html! {
        ul {
            @for step in steps {
                li { span dir="auto" { (step.content) } @if !step.status.is_empty() { ": " (step.status) } }
            }
        }
    }
}

fn question(q: &Question) -> Html {
    let asks = html! {
        p dir="auto" { (q.title) }
        @if !q.details.is_empty() {
            div.inside {
                @for (name, value) in &q.details { p.name { (name) } pre dir="auto" { (value) } }
            }
        }
        @match &q.state {
            State::Open => div.options {
                @for o in &q.options { button data-option=(o.id) { (o.name) } }
            },
            State::Answered(name) => p.quiet { (name) },
            State::Withdrawn => p.quiet { "Withdrawn" },
        }
    };
    said::message(&html! { (called(q.harness)) " asks" }, None, &asks)
}

pub fn called(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "Claude Code",
        Harness::Codex => "Codex",
        Harness::Pi => "Pi",
    }
}

/// The message field of `thread`, or why it has none. What the script changes of it is left alone when the
/// page is merged. Where that is of the thread, its id holds the thread's address: another thread's field
/// then never takes it over.
pub fn field(thread: &ThreadKey, name: &str, field: &Field) -> Html {
    let to = format!("Message to {name}");
    let address = address::to(thread);
    let own = |name: &str| format!("{name}:{address}");
    html! {
        @match &field.place {
            Err(why) => p.no-field.error #message-field dir="auto" { (why) },
            Ok(_) => section.compose #message-field aria-label="Message field"
                data-thread=(address) data-preserve-attr="class style" {
                div.compose-box {
                    button.compose-bar id=(own("message-bar")) data-ignore-morph { span dir="auto" {} }
                    div.resize-handle #resize-handle role="separator" aria-orientation="horizontal"
                        aria-label="Height of the message field" aria-controls=(own("message-text")) tabindex="0"
                        data-ignore-morph {}
                    div.compose-entry {
                        textarea id=(own("message-text")) dir="auto" aria-label=(to) placeholder=(to) data-ignore-morph {}
                        div.compose-corner {
                            button #expand aria-label="Maximise" title="Maximise" aria-pressed="false"
                                data-ignore-morph {
                                svg viewBox="0 0 16 16" stroke-width="1.4" aria-hidden="true" {
                                    path.when-low d="M9.5 2.5h4v4M13.5 2.5 9 7M6.5 13.5h-4v-4M2.5 13.5 7 9" {}
                                    path.when-tall d="M13 7H9V3M9 7l4.5-4.5M3 9h4v4M7 9l-4.5 4.5" {}
                                }
                            }
                            button #close-field aria-label="Close the message field" title="Close (Esc)" {
                                svg viewBox="0 0 16 16" stroke-width="1.4" aria-hidden="true" { path d="m4 4 8 8M12 4l-8 8" {} }
                            }
                        }
                        div.compose-notes role="alert" {
                            (failures(thread, field))
                            p.error.refused id=(own("message-refused")) dir="auto" data-ignore-morph {}
                        }
                    }
                    div.compose-actions {
                        (through(thread, field))
                        (send(field))
                    }
                }
            },
        }
    }
}

/// The pieces of the field that change with the conversation.
pub fn pieces(thread: &ThreadKey, field: &Field) -> Html {
    html! {
        @if field.place.is_ok() { (failures(thread, field)) (through(thread, field)) (send(field)) }
    }
}

/// Why each message since the last that was taken was not sent, with the message, which the script puts back
/// into the field. Where a page went to another branch for it, which was removed, it goes back. The name of
/// neither must be one that Datastar knows, such as `data-text`, whose value it would
/// run.
fn failures(thread: &ThreadKey, field: &Field) -> Html {
    html! {
        div #message-failures {
            @for f in &field.failures {
                p.error dir="auto" data-run=(f.run) data-number=(f.number) data-unsent=(f.text)
                    data-to=[f.went.map(|went| address_of(thread, Some(went.to)))]
                    data-from=[f.went.map(|went| address_of(thread, went.from))] { (f.why) }
            }
        }
    }
}

/// What the message goes through: the harness, which can be chosen while no turn runs, and the folder in which
/// it works.
fn through(thread: &ThreadKey, field: &Field) -> Html {
    let choice = format!("harness:{}", address::to(thread));
    html! {
        div.through #message-through data-harness=(field.harness.name()) {
            @if field.is_free {
                // A choice that was made outlives a merge. Without one, the script goes by `data-harness`.
                select id=(choice) aria-label="Harness" data-ignore-morph {
                    @for h in HARNESSES {
                        option value=(h.name()) selected[h == field.harness] { (called(h)) }
                    }
                }
                svg.choose viewBox="0 0 16 16" stroke-width="1.5" aria-hidden="true" { path d="m4 6 4 4 4-4" {} }
            } @else {
                span.harness-name { (called(field.harness)) }
            }
            @if let Ok(place) = &field.place {
                span.folder title=(place.directory.display()) { bdi { (pretty(&place.directory)) } }
            }
        }
    }
}

/// Send, which is Stop while a turn runs.
fn send(field: &Field) -> Html {
    let (does, called, drawing) = match field.is_in_turn {
        true => ("stop", "Stop", "M3.5 3.5h9v9h-9Z"),
        false => ("send", "Send", "M1.5 1.8 15 8 1.5 14.2V9.6L9.5 8 1.5 6.4Z"),
    };
    html! {
        button.send #send data-does=(does) aria-label=(called) title=(called) {
            svg viewBox="0 0 16 16" aria-hidden="true" { path d=(drawing) {} }
        }
    }
}
