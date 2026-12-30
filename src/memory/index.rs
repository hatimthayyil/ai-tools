use std::{io::Write, path::Path, process::ExitCode};

use anyhow::Result;

use crate::{
    index::{Answer, Asked, Index, Names, Note, told},
    memory::{
        record::Message,
        served::Memory,
        store::{ME, Snapshot},
    },
    page,
    text::word,
    tree::Coord,
};

/// What `index --help` shows after its options.
pub const HELP: &str = "\
For a word, the keywords are the words found in the same notes more often than chance would have it. For an id, they are the words that its notes hold more often than the other notes do: 2048+300 is notes 2048 to 2347, and 7 is note 7. Common words are not left out.

  with-WORD  how many notes hold both the keyword and the word asked about
  in-ID      how many notes of the id hold the keyword
  notes      how many notes hold it in all

Strongest first: the less likely it is that chance put a keyword there, the earlier it comes. A word is too weak to list when its log-likelihood ratio is under 15, or when only one note holds it with the word asked about.

The forms of a word count as one word, in upper or lower case: license, licensed and licence are one, approve and approval are two. A table of English tells the forms. A word that it lacks joins its plain form only when a note holds that: without restack, restacked and restacking are two words. A word that is written in capitals alone, like SAT, is a form of no other. The forms shown for a keyword are those that find the notes of its first number.

For a word that is not written, there are suggestions. Nearest first: the words one change away, then those that contain what was typed, then those two changes away. A change is a letter added, dropped or replaced, or two neighbours swapped. For a short word, fewer changes are allowed. Words are compared without their accents, and Arabic and Hebrew ones without their vowel signs and other marks. One that differs in these alone comes first.

The index counts whole words. It leaves out numbers, hashes, dates, and unbroken runs of more than 100 letters. grep also matches inside longer words, so it can find more notes than the index counts. Everything is counted from the notes on each run.

Exit status: 0 for an answer, also when the word is not written. 1 for an id that the memory does not have, for what is not one word, and when the notes cannot be read.";

/// Prints what the index of the messages of `s` says to `asked`: whole when `whole`, else in
/// parts, saved in `views` and read on with `ai page`.
pub fn index(
    s: &Snapshot,
    out: &mut dyn Write,
    asked: &Asked,
    whole: bool,
    views: &Path,
) -> Result<ExitCode> {
    let messages = messages(s)?;
    // The names of the repositories the notes were written in: "quilts" is no form of "quilt".
    let repos = (messages.iter())
        .filter_map(|m| m.place.repo.rsplit('/').next())
        .map(str::to_lowercase)
        .collect();
    let names = Names {
        ai: ME,
        pick: String::new(),
        store: "memory".into(),
        note: "note",
        beside: "with",
        turns: None,
        id: &|n| n.to_string(),
        elsewhere: &|_| false,
    };
    let answer = answer(&messages, asked, |notes| Index::new(notes, repos));
    let text = told(&answer, &asked.what, &names)?;
    let args: String = (asked.args().iter())
        .map(|a| format!(" {}", word(a)))
        .collect();
    page::print(out, views, &format!("{ME} index{args}"), &text, whole)?;
    Ok(ExitCode::SUCCESS)
}

fn messages(s: &Snapshot) -> Result<Vec<Message>> {
    let mut messages = Vec::new();
    s.scan(s.log_len()?, |_, m| {
        messages.push(m);
        Ok(())
    })?;
    Ok(messages)
}

/// What the index of `messages` says to `asked`. Each is a note of one piece, and `made` makes the
/// index of the notes.
fn answer<'a>(
    messages: &'a [Message],
    asked: &Asked,
    made: impl FnOnce(Vec<Note<'a>>) -> Index<'a>,
) -> Answer {
    let notes = (messages.iter())
        .map(|m| Note {
            text: &m.text,
            pieces: vec![m.text.as_str().into()],
        })
        .collect();
    let index = made(notes);
    match Coord::parse(&asked.what) {
        Some((first, n)) => index.span(first as usize, n as usize, asked.limit()),
        None => index.word(&asked.what, asked.limit()),
    }
}

impl Memory<'_> {
    /// `ai memory index`: what the index of the notes says to `asked`: whole when `whole`, else in
    /// parts, saved in `views` and read on with `ai page`.
    pub fn index(
        &self,
        out: &mut dyn Write,
        asked: &Asked,
        whole: bool,
        views: &Path,
    ) -> Result<ExitCode> {
        let messages = self.messages()?;
        // The names of the repositories the notes were written in: "quilts" is no form of "quilt".
        let repos = (messages.iter())
            .filter_map(|m| m.place.repo.rsplit('/').next())
            .map(str::to_lowercase)
            .collect();
        let names = Names {
            ai: ME,
            pick: String::new(),
            store: "memory".into(),
            note: "note",
            beside: "with",
            turns: None,
            id: &|n| n.to_string(),
            elsewhere: &|_| false,
        };
        let answer = answer(&messages, asked, |notes| Index::new(notes, repos));
        let text = told(&answer, &asked.what, &names)?;
        let args: String = (asked.args().iter())
            .map(|a| format!(" {}", word(a)))
            .collect();
        page::print(out, views, &format!("{ME} index{args}"), &text, whole)?;
        Ok(ExitCode::SUCCESS)
    }
}

#[cfg(test)]
mod replay;
