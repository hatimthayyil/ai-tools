use std::time::Duration;

use super::{Client, Error};
use crate::api::{self, Added, Line, Lines, NewNote, NewNotes, Note, Notes, Outline, Run, Runs};

impl Client {
    pub fn memory(&self, limit: Duration) -> Result<Outline, Error> {
        self.get(api::MEMORY, limit)
    }

    /// Adds notes to the memory, all or none, and tells their numbers. One that was added before keeps
    /// its number, so it is safe to ask again where no answer came.
    pub fn add_notes(&self, notes: Vec<NewNote>, limit: Duration) -> Result<Vec<u64>, Error> {
        let Added { numbers } = self.post(api::NOTES, &NewNotes { notes }, limit)?;
        Ok(numbers)
    }

    /// Every note of the memory.
    pub fn notes(&self, limit: Duration) -> Result<Vec<Note>, Error> {
        let Notes { notes } = self.get(api::NOTES, limit)?;
        Ok(notes)
    }

    /// The notes of `run`; those that are there, where it goes on past the last note.
    pub fn notes_of(&self, run: Run, limit: Duration) -> Result<Vec<Note>, Error> {
        let Notes { notes } = self.get(&format!("{}/{run}", api::NOTES), limit)?;
        Ok(notes)
    }

    /// The line of each of `runs`; `None` for a run that has none.
    pub fn lines(&self, runs: Vec<Run>, limit: Duration) -> Result<Vec<Option<Line>>, Error> {
        let Lines { lines } = self.post(api::LINES, &Runs { runs }, limit)?;
        Ok(lines)
    }
}
