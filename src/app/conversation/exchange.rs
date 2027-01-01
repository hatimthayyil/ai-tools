//! What was said in the conversations of a thread, made from their events: the parts that the page shows
//! under the stored turns, oldest first.
//!
//! A part keeps its place, and each change gives it a higher revision. So a page that has the parts up to
//! a revision is brought to the next by those alone that changed after it.
//!
//! Each turn also lands in the thread. Once the server has told that it is kept, a page has the turn from
//! there, and no more its parts: the exchange keeps them, and whoever draws it leaves them out. A turn that
//! is not kept says so at its end. What was said stands under the branch where its conversation lands.

use std::collections::HashSet;

use ai_server::api::{
    BranchId, MessageId, SegmentId, TurnId,
    conversation::{self as api, Landing, Outcome, Piece, What},
};
use jiff::Timestamp;
use serde_json::Value;

use crate::{harness::Harness, thread::Marker};

#[derive(Debug, Default)]
pub struct Exchange {
    parts: Vec<Part>,
    revision: u64,
    /// The message that began the turn that runs, or is to begin one.
    runs: Option<MessageId>,
    /// What was said in each conversation, the latest as the last.
    landed: Vec<Landed>,
    /// Where the latest conversation has what it says of itself, if it has anything.
    note: Option<usize>,
}

/// The messages that were sent in a conversation, the first as the first, and where in the thread it lands.
#[derive(Clone, Debug)]
pub struct Landed {
    pub branch: BranchId,
    pub segment: SegmentId,
    /// The turns that the segment had before, of a session that is continued.
    pub before: HashSet<TurnId>,
    pub messages: Vec<Said>,
}

#[derive(Clone, Debug)]
pub struct Said {
    pub id: MessageId,
    pub text: String,
    /// When it was sent, and when its turn ended, if it has.
    pub at: Timestamp,
    pub ended: Option<Timestamp>,
    /// Whether the server has told that the turn is in the thread.
    pub is_kept: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub revision: u64,
    /// The branch where its conversation lands.
    pub on: Option<BranchId>,
    /// The message whose turn it is of. What was said outside of a turn is of none.
    pub of: Option<MessageId>,
    pub says: Says,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Says {
    /// The user's message, which begins a turn with `harness`.
    User {
        message: MessageId,
        text: String,
        at: Timestamp,
        harness: Harness,
        /// Why it is not known whether it was sent, where it is not.
        doubt: Option<String>,
    },
    Reply {
        text: String,
        /// What the harness calls the text, if it does.
        of: Option<String>,
    },
    /// What the harness thinks, and what it calls that, if it does.
    Thought {
        text: String,
        of: Option<String>,
    },
    /// What the harness means to do, as it told last.
    Plan(Vec<Step>),
    /// A piece of a reply that is no text, by its kind.
    Other(String),
    /// A run of tool calls.
    Tools(Vec<Call>),
    Question(Question),
    Marker(Marker),
    /// Why it does not go on as it was.
    Ended(String),
    /// What is to be said of how the thread has a turn, at the turn's end, or a conversation. It is nothing
    /// where the thread has all of it, and until that is told.
    Note(Option<String>),
    /// What stood here was taken back.
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    id: String,
    pub title: String,
    pub is_failed: bool,
}

/// A step of a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub content: String,
    /// In words, such as `in progress`.
    pub status: String,
}

/// A question for permission.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    id: String,
    pub harness: Harness,
    pub title: String,
    /// What the harness would do, by the names that it gives: what goes into the call, and what it shows of
    /// the call.
    pub details: Vec<(String, String)>,
    pub options: Vec<Choice>,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Open,
    /// With the name of the option.
    Answered(String),
    Withdrawn,
}

impl Exchange {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// How many parts there are, those that say nothing with them.
    pub fn len(&self) -> usize {
        self.parts.len()
    }

    /// The parts that changed after the revision `after`, each with its place.
    pub fn since(&self, after: u64) -> Vec<(usize, Part)> {
        let parts = self.parts.iter().enumerate();
        let new = parts.filter(|(_, part)| part.revision > after);
        new.map(|(at, part)| (at, part.clone())).collect()
    }

    /// The id of the open question at `place`.
    pub fn question(&self, place: usize) -> Option<&str> {
        match &self.parts.get(place)?.says {
            Says::Question(q) if q.state == State::Open => Some(&q.id),
            _ => None,
        }
    }

    fn add(&mut self, says: Says) {
        self.add_of(self.runs, says);
    }

    fn add_of(&mut self, of: Option<MessageId>, says: Says) {
        self.revision += 1;
        let (revision, on) = (self.revision, self.landed.last().map(|l| l.branch));
        self.parts.push(Part {
            revision,
            on,
            of,
            says,
        });
    }

    /// Begins another conversation, which lands at `landing`. What the one before it said of itself would stand
    /// below the turns of this one, and goes.
    pub fn begin(&mut self, landing: Landing, before: HashSet<TurnId>) {
        for at in 0..self.parts.len() {
            let Part { of, says, .. } = &self.parts[at];
            if of.is_none() && matches!(says, Says::Ended(_) | Says::Note(_)) {
                self.set(at, None);
            }
        }
        self.runs = None;
        self.note = None;
        self.landed.push(Landed {
            branch: landing.branch,
            segment: landing.segment,
            before,
            messages: Vec::new(),
        });
    }

    /// The segment of the latest conversation had the turns `before`, as far as is known now.
    pub fn goes_on_after(&mut self, before: HashSet<TurnId>) {
        if let Some(landed) = self.landed.last_mut() {
            landed.before = before;
        }
    }

    /// What was said in each conversation, to look for it in the thread.
    pub fn landed(&self) -> &[Landed] {
        &self.landed
    }

    /// The parts, newest first, for one of them to be [changed](Self::change).
    fn newest(&self) -> impl Iterator<Item = (usize, &Says)> {
        let parts = self.parts.iter().map(|p| &p.says).enumerate();
        parts.rev()
    }

    fn change(&mut self, place: usize) -> &mut Says {
        self.revision += 1;
        let part = &mut self.parts[place];
        part.revision = self.revision;
        &mut part.says
    }

    /// Adds the user's message `message`, unless it is there. Then there is no doubt of it any more.
    pub fn say(&mut self, message: &api::Message, harness: Harness, at: Timestamp) {
        self.runs = Some(message.id);
        match self.message(message.id) {
            None => {
                if let Some(landed) = self.landed.last_mut() {
                    landed.messages.push(Said {
                        id: message.id,
                        text: message.text.clone(),
                        at,
                        ended: None,
                        is_kept: false,
                    });
                }
                self.add(Says::User {
                    message: message.id,
                    text: message.text.clone(),
                    at,
                    harness,
                    doubt: None,
                });
            }
            Some(at) => self.set_doubt(at, None),
        }
    }

    /// Has the message `id` say `why` it is not known whether it was sent.
    pub fn doubt(&mut self, id: MessageId, why: &str) {
        if let Some(at) = self.message(id) {
            self.set_doubt(at, Some(why.to_owned()));
        }
    }

    fn set_doubt(&mut self, at: usize, new: Option<String>) {
        if matches!(&self.parts[at].says, Says::User { doubt, .. } if *doubt != new)
            && let Says::User { doubt, .. } = self.change(at)
        {
            *doubt = new;
        }
    }

    fn message(&self, id: MessageId) -> Option<usize> {
        let mut parts = self.newest();
        parts.find_map(|(at, says)| {
            matches!(says, Says::User { message, .. } if *message == id).then_some(at)
        })
    }

    /// Takes back the message `id`, which was not sent.
    pub fn take_back(&mut self, id: MessageId) {
        if let Some(at) = self.message(id) {
            *self.change(at) = Says::Nothing;
        }
        for landed in &mut self.landed {
            landed.messages.retain(|m| m.id != id);
        }
        self.runs.take_if(|runs| *runs == id);
    }

    /// Ends what is open, for the reason `why`.
    pub fn end(&mut self, why: String) {
        self.close(|_| true, &State::Withdrawn);
        self.runs = None;
        self.add(Says::Ended(why));
    }

    fn said(&mut self, message: MessageId) -> Option<&mut Said> {
        let mut said = self.landed.iter_mut().flat_map(|l| &mut l.messages);
        said.find(|said| said.id == message)
    }

    /// Notes that the turn of `message` is in the thread.
    fn is_kept(&mut self, message: MessageId) {
        if let Some(said) = self.said(message) {
            said.is_kept = true;
        }
        self.note_turn(message, None);
    }

    fn note_turn(&mut self, message: MessageId, text: Option<String>) {
        let mut parts = self.parts.iter();
        let at = parts.rposition(|p| p.of == Some(message) && matches!(p.says, Says::Note(_)));
        if let Some(at) = at {
            self.set(at, text);
        }
    }

    fn note_all(&mut self, text: Option<String>) {
        match (self.note, text) {
            (Some(at), text) => self.set(at, text),
            (None, None) => {}
            (None, text) => {
                self.note = Some(self.parts.len());
                self.add_of(None, Says::Note(text));
            }
        }
    }

    fn set(&mut self, at: usize, text: Option<String>) {
        let new = Says::Note(text);
        if self.parts[at].says != new {
            *self.change(at) = new;
        }
    }

    /// Whether a turn of the latest conversation says so of itself.
    fn is_told(&self, why: &str) -> bool {
        let messages = self.landed.last().into_iter().flat_map(|l| &l.messages);
        let of: Vec<_> = messages.map(|m| Some(m.id)).collect();
        let mut parts = self.parts.iter().filter(|p| of.contains(&p.of));
        parts.any(|p| matches!(&p.says, Says::Note(Some(text)) if text.ends_with(why)))
    }

    /// Takes in an event of a conversation with `harness`. What the harness tells of itself, such as what it
    /// has used, is left out.
    pub fn take(&mut self, event: api::Event, harness: Harness) {
        match event.what {
            What::Message(message) => self.say(&message, harness, event.at),
            What::Reply(piece) => self.reply(piece),
            What::ToolCall { call } | What::ToolCallChanged { call } => self.call(&call),
            What::Question(question) => {
                let asked = self.asked(question, harness);
                self.add(Says::Question(asked));
            }
            What::Answered(answer) => {
                let named = self.newest().find_map(|(_, says)| match says {
                    Says::Question(q) if q.state == State::Open && q.id == answer.question => {
                        q.options.iter().find(|o| o.id == answer.option)
                    }
                    _ => None,
                });
                let name = named.map_or(answer.option, |o| o.name.clone());
                self.close(|id| id == answer.question, &State::Answered(name));
            }
            What::Withdrawn { question } => self.close(|id| id == question, &State::Withdrawn),
            What::TurnEnded { message, outcome } => {
                if let Some(said) = self.said(message) {
                    said.ended = Some(event.at);
                }
                match outcome {
                    Outcome::Reason(why) if why == "end_turn" => {}
                    Outcome::Reason(why) if why == "cancelled" => {
                        self.add(Says::Marker(Marker::Interrupt));
                    }
                    Outcome::Reason(why) => {
                        let why = why.replace('_', " ");
                        self.add(Says::Ended(format!("The turn ended early: {why}")));
                    }
                    Outcome::Error(e) => self.add(Says::Marker(Marker::Failed(e))),
                }
                // Whether it is kept is told later, by when the next turn can have begun.
                self.add(Says::Note(None));
                self.runs = None;
            }
            What::Ended(end) => self.end(format!("The conversation ended: {}", end.how)),
            What::Kept { message, left_out } => {
                if let Some(message) = message {
                    self.is_kept(message);
                }
                let note = format!(
                    "Files that go with this session were not read, and what they say is not in the \
                     thread. {}",
                    left_out.join(" ")
                );
                self.note_all((!left_out.is_empty()).then_some(note));
            }
            What::NotKept {
                message: Some(message),
                why,
            } => self.note_turn(
                message,
                Some(format!("This turn is not kept in the thread. {why}")),
            ),
            What::NotKept { message: None, why } => {
                let is_told = self.is_told(&why);
                let note = format!("Not all of this session is kept in the thread. {why}");
                self.note_all((!is_told).then_some(note));
            }
            What::Thought(piece) => self.thought(piece),
            What::Update { params, .. } => self.update(&params["update"]),
        }
    }

    fn thought(&mut self, piece: Piece) {
        if let Some(Says::Thought { of, .. }) = self.parts.last().map(|p| &p.says)
            && *of == piece.of
            && let Says::Thought { text, .. } = self.change(self.parts.len() - 1)
        {
            text.push_str(&piece.text);
        } else {
            self.add(Says::Thought {
                text: piece.text,
                of: piece.of,
            });
        }
    }

    /// Takes in a `SessionUpdate` of the protocol that the server passes on as it came.
    fn update(&mut self, update: &Value) {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match update["sessionUpdate"].as_str() {
            Some("plan") => {
                let steps = update["entries"].as_array().into_iter().flatten();
                let steps = steps.map(|step| Step {
                    content: text(&step["content"]),
                    status: text(&step["status"]).replace('_', " "),
                });
                let plan = Says::Plan(steps.collect());
                // Each tells the whole plan. It stands where the turn's first one does.
                let known = self
                    .newest()
                    .take_while(|(_, says)| !matches!(says, Says::User { .. }))
                    .find(|(_, says)| matches!(says, Says::Plan(_)))
                    .map(|(at, says)| (at, *says == plan));
                match known {
                    Some((_, true)) => {}
                    Some((at, false)) => *self.change(at) = plan,
                    None => self.add(plan),
                }
            }
            Some("agent_message_chunk") => {
                self.add(Says::Other(text(&update["content"]["type"])));
            }
            Some("agent_thought_chunk") => {
                let kind = text(&update["content"]["type"]);
                self.add(Says::Other(format!("{kind}, in a thought")));
            }
            _ => {}
        }
    }

    fn reply(&mut self, piece: Piece) {
        if let Some(Says::Reply { of, .. }) = self.parts.last().map(|p| &p.says)
            && *of == piece.of
            && let Says::Reply { text, .. } = self.change(self.parts.len() - 1)
        {
            text.push_str(&piece.text);
        } else {
            self.add(Says::Reply {
                text: piece.text,
                of: piece.of,
            });
        }
    }

    /// Takes in a tool call, or what has changed of one.
    fn call(&mut self, call: &Value) {
        let text = |name: &str| call[name].as_str().map(str::to_owned);
        let id = text("toolCallId").unwrap_or_default();
        let (title, is_failed) = (text("title"), text("status").map(|s| s == "failed"));
        let known = self.newest().find_map(|(at, says)| match says {
            Says::Tools(calls) => Some((at, calls.iter().position(|c| c.id == id)?)),
            _ => None,
        });
        if let Some((at, n)) = known {
            let Says::Tools(calls) = &self.parts[at].says else {
                return;
            };
            let new = Call {
                title: title.unwrap_or_else(|| calls[n].title.clone()),
                is_failed: is_failed.unwrap_or(calls[n].is_failed),
                id,
            };
            // Most of what changes of a call is its output, which is not shown.
            if calls[n] != new
                && let Says::Tools(calls) = self.change(at)
            {
                calls[n] = new;
            }
            return;
        }
        let new = Call {
            title: title.unwrap_or_else(|| id.clone()),
            is_failed: is_failed.unwrap_or_default(),
            id,
        };
        if let Some(Says::Tools(_)) = self.parts.last().map(|p| &p.says)
            && let Says::Tools(calls) = self.change(self.parts.len() - 1)
        {
            calls.push(new);
        } else {
            self.add(Says::Tools(vec![new]));
        }
    }

    /// A question as it is shown. What it does not say of its call an earlier event may have said.
    fn asked(&self, question: api::Question, harness: Harness) -> Question {
        let api::Question { id, call, options } = question;
        let of = call["toolCallId"].as_str().unwrap_or_default();
        let earlier = || {
            self.newest().find_map(|(_, says)| match says {
                Says::Tools(calls) => calls.iter().find(|c| c.id == of).map(|c| &*c.title),
                _ => None,
            })
        };
        let title = call["title"].as_str().or_else(earlier).unwrap_or(of);
        let mut details = Vec::new();
        match &call["rawInput"] {
            Value::Null => {}
            Value::Object(fields) => {
                details.extend(fields.iter().map(|(k, v)| (k.clone(), text(v))))
            }
            other => details.push(("input".into(), text(other))),
        }
        for content in call["content"].as_array().into_iter().flatten() {
            let (kind, told) = (content["type"].as_str(), &content["content"]["text"]);
            match (kind, content.as_object()) {
                (Some("content"), _) if told.is_string() => {
                    details.push(("content".into(), text(told)));
                }
                // A change of a file, above all.
                (Some(_), Some(fields)) => {
                    let fields = fields.iter().filter(|(k, v)| *k != "type" && !v.is_null());
                    details.extend(fields.map(|(k, v)| (k.clone(), text(v))));
                }
                _ => details.push(("content".into(), text(content))),
            }
        }
        Question {
            title: title.to_owned(),
            id,
            harness,
            details,
            options: options
                .into_iter()
                .map(|o| Choice {
                    id: o.id,
                    name: o.name,
                })
                .collect(),
            state: State::Open,
        }
    }

    /// Gives the open questions that `is` holds of `state`.
    fn close(&mut self, is: impl Fn(&str) -> bool, state: &State) {
        for at in 0..self.parts.len() {
            if self.question(at).is_some_and(&is)
                && let Says::Question(q) = self.change(at)
            {
                q.state = state.clone();
            }
        }
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn take(exchange: &mut Exchange, what: Value) {
        let mut event = json!({"number": 1, "at": "2026-01-01T00:00:00Z"});
        let fields = what.as_object().unwrap().clone();
        event.as_object_mut().unwrap().extend(fields);
        exchange.take(serde_json::from_value(event).unwrap(), Harness::Claude);
    }

    /// What is no message is there too, and a plan that changes stays one.
    #[test]
    fn a_thought_a_plan_and_a_picture_are_parts() {
        let mut all = Exchange::default();
        let plan = |status: &str| {
            let entry = json!({"content": "Fire it", "status": status, "priority": "high"});
            let update = json!({"sessionUpdate": "plan", "entries": [entry]});
            json!({"kind": "update", "method": "session/update", "params": {"update": update}})
        };
        for text in ["It is ", "cold."] {
            take(&mut all, json!({"kind": "thought", "text": text}));
        }
        take(&mut all, plan("pending"));
        let picture = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "image"}});
        take(
            &mut all,
            json!({"kind": "update", "method": "session/update", "params": {"update": picture}}),
        );
        take(&mut all, plan("in_progress"));
        let used = json!({"update": {"sessionUpdate": "usage_update"}});
        take(
            &mut all,
            json!({"kind": "update", "method": "session/update", "params": used}),
        );
        let says: Vec<Says> = all.since(0).into_iter().map(|(_, p)| p.says).collect();
        let step = Step {
            content: "Fire it".into(),
            status: "in progress".into(),
        };
        assert_eq!(
            says,
            [
                Says::Thought {
                    text: "It is cold.".into(),
                    of: None
                },
                Says::Plan(vec![step]),
                Says::Other("image".into()),
            ]
        );
    }

    #[test]
    fn events_become_parts_that_change_where_they_stand() {
        let mut all = Exchange::default();
        let id = MessageId::new();
        let message = api::Message {
            id,
            text: "Write hello.txt".into(),
        };
        all.say(&message, Harness::Claude, Timestamp::UNIX_EPOCH);
        take(
            &mut all,
            json!({"kind": "message", "id": id, "text": "Write hello.txt"}),
        );
        for text in ["I wi", "ll."] {
            take(&mut all, json!({"kind": "reply", "text": text}));
        }
        for title in ["Write", "Write hello.txt"] {
            let call = json!({"toolCallId": "t1", "title": title});
            take(&mut all, json!({"kind": "tool-call", "call": call}));
        }
        let question = json!({
            "kind": "question", "id": "0",
            "call": {"toolCallId": "t1", "title": "Write hello.txt", "rawInput": {"content": "hi"}},
            "options": [{"id": "yes", "name": "Allow", "means": "allow_once"}],
        });
        take(&mut all, question.clone());
        assert_eq!(all.question(3), Some("0"));
        // It says what the call would write, and has its title from the call before it.
        let untitled = json!({
            "kind": "question", "id": "1",
            "call": {"toolCallId": "t1", "rawInput": {"path": "a"}, "content": [
                {"type": "diff", "path": "a", "oldText": null, "newText": "hi"},
                {"type": "content", "content": {"type": "text", "text": "Writes a."}},
            ]},
            "options": [],
        });
        let what: What = serde_json::from_value(untitled).unwrap();
        let What::Question(untitled) = what else {
            panic!("{what:?}")
        };
        let shown = all.asked(untitled, Harness::Claude);
        assert_eq!(shown.title, "Write hello.txt");
        let details: Vec<String> = shown
            .details
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect();
        assert_eq!(
            details,
            ["path: a", "path: a", "newText: hi", "content: Writes a."]
        );
        let before = all.revision();
        take(
            &mut all,
            json!({"kind": "answered", "question": "0", "option": "yes"}),
        );
        // The id of a question that was answered can be another's.
        take(&mut all, question);
        take(&mut all, json!({"kind": "withdrawn", "question": "0"}));
        take(
            &mut all,
            json!({"kind": "turn-ended", "message": id, "reason": "cancelled"}),
        );

        let changed: Vec<usize> = all.since(before).iter().map(|(at, _)| *at).collect();
        assert_eq!(changed, [3, 4, 5, 6]);
        let states: Vec<State> = all
            .since(0)
            .into_iter()
            .filter_map(|(_, part)| match part.says {
                Says::Question(q) => Some(q.state),
                _ => None,
            })
            .collect();
        assert_eq!(states, [State::Answered("Allow".into()), State::Withdrawn]);
        let says = |at: usize| all.parts[at].says.clone();
        assert!(matches!(says(1), Says::Reply { text, .. } if text == "I will."));
        assert!(matches!(says(2), Says::Tools(calls) if calls[0].title == "Write hello.txt"));
        assert_eq!((says(6), all.len()), (Says::Note(None), 7));
        assert!(all.parts.iter().all(|part| part.of == Some(id)));
    }

    /// Of an earlier turn it can be told after the next has begun. Of all of a session it is said only where no
    /// turn of it says the same.
    #[test]
    fn a_turn_says_at_its_end_why_it_is_not_kept() {
        let mut all = Exchange::default();
        let landing = || Landing {
            thread: ai_server::api::ThreadId::new(),
            branch: BranchId::new(),
            segment: SegmentId::new(),
        };
        all.begin(landing(), HashSet::new());
        let ids = [MessageId::new(), MessageId::new()];
        for id in ids {
            let text = "Fire it.".to_owned();
            all.say(
                &api::Message { id, text },
                Harness::Claude,
                Timestamp::now(),
            );
            let ended = json!({"kind": "turn-ended", "message": id, "reason": "end_turn"});
            take(&mut all, ended);
        }
        let notes = |all: &Exchange| -> Vec<_> {
            let notes = all.parts.iter().filter_map(|part| match &part.says {
                Says::Note(Some(text)) => Some((part.of, text.clone())),
                _ => None,
            });
            notes.collect()
        };
        let no_file = "No file is found.";
        take(
            &mut all,
            json!({"kind": "not-kept", "message": ids[0], "why": no_file}),
        );
        take(&mut all, json!({"kind": "not-kept", "why": no_file}));
        let of_first = "This turn is not kept in the thread. No file is found.";
        assert_eq!(notes(&all), [(Some(ids[0]), of_first.to_owned())]);
        for id in ids {
            take(&mut all, json!({"kind": "kept", "message": id}));
        }
        assert_eq!(notes(&all), []);
        assert!(all.landed()[0].messages.iter().all(|m| m.ended.is_some()));
        assert!(all.landed()[0].messages.iter().all(|m| m.is_kept));
        for (told, of_all) in [
            (
                json!({"kind": "not-kept", "why": "It is cut short."}),
                Some("Not all of this session is kept in the thread. It is cut short."),
            ),
            (json!({"kind": "kept"}), None),
            (
                json!({"kind": "kept", "left_out": ["a.jsonl is gone."]}),
                Some(
                    "Files that go with this session were not read, and what they say is not in the \
                     thread. a.jsonl is gone.",
                ),
            ),
        ] {
            take(&mut all, told);
            let expected: Vec<_> = of_all
                .map(|text| (None, text.to_owned()))
                .into_iter()
                .collect();
            assert_eq!(notes(&all), expected);
        }
        let ended = json!({"kind": "ended", "is_asked": false, "how": "It fell over."});
        take(&mut all, ended);
        let says_so = |all: &Exchange| all.parts.iter().any(|p| matches!(p.says, Says::Ended(_)));
        assert!(says_so(&all));
        // It would stand below what is said from now on.
        all.begin(landing(), HashSet::new());
        assert!(!says_so(&all));
        assert_eq!(notes(&all), []);
    }
}
