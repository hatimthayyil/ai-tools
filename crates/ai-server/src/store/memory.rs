//! The user's memory as the records say it: its notes, and the lines that show them.

use anyhow::Result;
use jiff::{Timestamp, tz::TimeZone};

use super::{
    Store,
    model::Model,
    record::{Note, Record},
};
use crate::api::{self, LINE_LENGTH, Line, NewNote, NoteId, Outline, Run};

#[derive(Debug, Default, PartialEq)]
pub struct Memory {
    /// By number.
    notes: Vec<Note>,
    /// The text of each line, where it has one: by the power of two that is how many notes the line shows,
    /// and then by its place among the lines of as many.
    lines: Vec<Vec<Option<String>>>,
}

impl Memory {
    /// Adds a note, as the next, with the lines that end with it.
    pub fn add(&mut self, note: Note) {
        let mut text = fitting(on_one_line(&note.text));
        self.notes.push(note);
        let count = self.notes.len();
        for power in 0.. {
            if self.lines.len() == power {
                self.lines.push(Vec::new());
            }
            let lines = &mut self.lines[power];
            lines.push(text);
            if !count.is_multiple_of(2 << power) {
                return;
            }
            text = match &lines[lines.len() - 2..] {
                [Some(first), Some(second)] => fitting(format!("{first} {second}")),
                _ => None,
            };
        }
    }

    fn number_of(&self, id: NoteId) -> Option<usize> {
        self.notes.iter().rposition(|note| note.id == id)
    }

    fn outline(&self) -> Outline {
        let unwritten = self.lines.iter().enumerate().flat_map(|(power, lines)| {
            let without = move |(at, text): (usize, &Option<String>)| {
                text.is_none().then_some(Run {
                    first: (at as u64) << power,
                    count: 1 << power,
                })
            };
            lines.iter().enumerate().filter_map(without)
        });
        Outline {
            notes: self.notes.len() as u64,
            unwritten: unwritten.collect(),
        }
    }

    fn line(&self, run: Run) -> Option<Line> {
        let is_line = run.count.is_power_of_two() && run.first.is_multiple_of(run.count);
        let power = run.count.checked_ilog2()? as usize;
        let at = usize::try_from(run.first / run.count).ok()?;
        let text = self.lines.get(power)?.get(at).filter(|_| is_line)?;
        let time = |number: u64| self.notes[number as usize].time;
        Some(Line {
            text: text.clone(),
            first_time: time(run.first),
            last_time: time(run.first + run.count - 1),
        })
    }
}

fn fitting(text: String) -> Option<String> {
    (text.chars().count() <= LINE_LENGTH).then_some(text)
}

fn on_one_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

impl Store {
    /// Adds notes to the memory, all of them or, where one is refused, none, and tells their numbers. One
    /// that is there already, sent again by a client, keeps its number.
    pub fn add_notes(&self, new: Vec<NewNote>) -> Result<Result<Vec<u64>, String>> {
        self.change(|change| {
            // To the millisecond, as the times of records are.
            let mut now = Timestamp::from_millisecond(Timestamp::now().as_millisecond())?;
            let notes = &change.model.memory.notes;
            let mut last = notes.last().map(|note| note.time);
            let mut next = notes.len();
            let (mut adding, mut numbers) = (Vec::new(), Vec::new());
            for new in new {
                if let Some(number) = change.model.memory.number_of(new.id) {
                    if !is_same(&notes[number], &new) {
                        return Ok(Err(format!(
                            "The note {} is there, and is another.",
                            new.id
                        )));
                    }
                    numbers.push(number as u64);
                    continue;
                }
                if new.text.trim().is_empty() {
                    return Ok(Err("A note needs a text.".to_owned()));
                }
                // A clock that was set back gives no time before that of the last note.
                now = last.map_or(now, |last| now.max(last));
                let time = new.time.unwrap_or(now);
                if let Some(last) = last.filter(|last| time < *last) {
                    return Ok(Err(format!(
                        "A note of {} cannot follow one of {} (UTC): the notes are in the order of \
                         their times.",
                        shown(time),
                        shown(last)
                    )));
                }
                last = Some(time);
                numbers.push(next as u64);
                next += 1;
                adding.push(Note {
                    id: new.id,
                    time,
                    text: new.text,
                    writer: new.writer,
                    place: new.place,
                });
            }
            for note in adding {
                let at = change.next()?;
                let done = change.model.note(note.clone(), at);
                done.map_err(anyhow::Error::msg)?;
                change.writer.add(&Record::Note(note))?;
            }
            Ok(Ok(numbers))
        })
    }

    pub fn memory(&self) -> Result<Outline> {
        self.read(|model| Ok(model.memory.outline()))
    }

    /// The notes of `run` that are there, or every note.
    pub fn notes(&self, run: Option<Run>) -> Result<Vec<api::Note>> {
        self.read(|model| {
            let end = model.memory.notes.len();
            let place = |number: u64| usize::try_from(number).map_or(end, |number| number.min(end));
            let (first, end) = match run {
                Some(run) => (place(run.first), place(run.first.saturating_add(run.count))),
                None => (0, end),
            };
            let notes = model.memory.notes[first..end].iter().zip(first..);
            Ok(notes
                .map(|(note, number)| told(model, note, number))
                .collect())
        })
    }

    /// The line of each of `runs`; `None` for a run that has none.
    pub fn lines(&self, runs: &[Run]) -> Result<Vec<Option<Line>>> {
        self.read(|model| Ok(runs.iter().map(|run| model.memory.line(*run)).collect()))
    }
}

/// Whether `new` says what `note` does. A client that left the time to the server does so again.
fn is_same(note: &Note, new: &NewNote) -> bool {
    note.text == new.text
        && note.writer == new.writer
        && note.place == new.place
        && new.time.is_none_or(|time| time == note.time)
}

fn told(model: &Model, note: &Note, number: usize) -> api::Note {
    let (device, _) = model.record_of(note.id).expect("a record made the note");
    api::Note {
        number: number as u64,
        text: note.text.clone(),
        writer: note.writer.clone(),
        place: note.place.clone(),
        time: note.time,
        device: device.to_owned(),
    }
}

fn shown(time: Timestamp) -> impl std::fmt::Display {
    time.to_zoned(TimeZone::UTC).strftime("%Y-%m-%d %H:%M")
}
