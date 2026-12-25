//! The index as one page of HTML. maud escapes every value put into it, in text and in attributes.

use jiff::Timestamp;
use maud::{DOCTYPE, Html, html};

use super::index::{Index, Project, Thread};
use crate::{text::plural, thread::when};

/// The page: each project as a heading, its threads as the rows of a table.
pub fn index(index: &Index) -> Html {
    let projects = plural(index.projects.len() as u64, "project");
    let threads = plural(index.threads() as u64, "thread");
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                title { "Threads" }
                link rel="stylesheet" href="/style.css";
            }
            body {
                header {
                    h1 { "Threads" }
                    p {
                        (projects) ", " (threads) ". Read at " (time(&index.read))
                        " and not since: start " code { "ai app" } " again to read them anew. "
                        "Times are in UTC."
                    }
                    @if index.errors() > 0 {
                        p.error { (plural(index.errors() as u64, "error")) ", shown below." }
                    }
                }
                main {
                    @for p in &index.projects { (project(p)) }
                }
            }
        }
    }
}

fn project(p: &Project) -> Html {
    html! {
        section {
            h2 { span dir="auto" { (p.folder) } }
            @if let Some(e) = &p.error { p.error dir="auto" { (e) } }
            @if !p.threads.is_empty() {
                table {
                    thead {
                        tr {
                            th scope="col" { "Thread" }
                            th scope="col" { "Last active" }
                            th.number scope="col" { "Turns" }
                        }
                    }
                    tbody { @for t in &p.threads { (thread(t)) } }
                }
            } @else if p.error.is_none() {
                p { "No threads." }
            }
        }
    }
}

/// A thread's row, and under it, when it has one, its error's. A dash stands for what is not known,
/// as in `ai thread list`.
fn thread(t: &Thread) -> Html {
    html! {
        tr {
            th scope="row" { span dir="auto" { (t.name) } }
            td { @if let Some(at) = &t.last_active { (time(at)) } @else { "-" } }
            td.number { @if let Some(n) = t.turns { (n) } @else { "-" } }
        }
        @if let Some(e) = &t.error {
            tr { td.error colspan="3" dir="auto" { (e) } }
        }
    }
}

/// `at` as `ai thread list` writes it.
fn time(at: &Timestamp) -> Html {
    html! { time datetime=(at) { (when(at)) } }
}
