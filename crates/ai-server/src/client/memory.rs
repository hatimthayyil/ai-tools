use std::time::Duration;

use super::{Client, Error};
use crate::api::{
    self, Added, AddedSummaries, Line, Lines, NewNote, NewNotes, NewSummaries, NewSummary, Note,
    Notes, Outline, Request, Run, Runs, Summarising, TreeChange, Trees,
};

impl Client {
    /// The outline of the memory in a tree, or in the current one.
    pub fn memory(&self, tree: Option<u64>, limit: Duration) -> Result<Outline, Error> {
        match tree {
            Some(tree) => self.get(&format!("{}/{tree}", api::TREES), limit),
            None => self.get(api::MEMORY, limit),
        }
    }

    /// Adds notes to the memory, all or none, and tells their numbers. One that was added before keeps
    /// its number, so it is safe to ask again where no answer came.
    pub fn add_notes(&self, notes: Vec<NewNote>, limit: Duration) -> Result<Vec<u64>, Error> {
        let first = None;
        let Added { numbers } = self.post(api::NOTES, &NewNotes { notes, first }, limit)?;
        Ok(numbers)
    }

    /// Adds notes that are to get the numbers from `first` on. It is an error, and none is added, if the memory
    /// has another number of notes.
    pub fn add_notes_from(
        &self,
        first: u64,
        notes: Vec<NewNote>,
        limit: Duration,
    ) -> Result<(), Error> {
        let first = Some(first);
        self.post::<Added>(api::NOTES, &NewNotes { notes, first }, limit)?;
        Ok(())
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

    /// The line of each of `runs` in a tree, or in the current one; `None` for a run that has none.
    pub fn lines(
        &self,
        tree: Option<u64>,
        runs: Vec<Run>,
        limit: Duration,
    ) -> Result<Vec<Option<Line>>, Error> {
        let Lines { lines } = self.post(api::LINES, &Runs { tree, runs }, limit)?;
        Ok(lines)
    }

    pub fn trees(&self, limit: Duration) -> Result<Trees, Error> {
        self.get(api::TREES, limit)
    }

    /// Changes the trees, and tells them as they are then.
    pub fn change_tree(&self, change: TreeChange, limit: Duration) -> Result<Trees, Error> {
        self.post(api::TREES, &change, limit)
    }

    /// Adds summaries that were written elsewhere to a tree, all or none, and tells how many were not there
    /// before. It is safe to ask again where no answer came.
    pub fn add_summaries(
        &self,
        tree: u64,
        summaries: Vec<NewSummary>,
        limit: Duration,
    ) -> Result<usize, Error> {
        let path = format!("{}/{tree}/summaries", api::TREES);
        let AddedSummaries { added } = self.post(&path, &NewSummaries { summaries }, limit)?;
        Ok(added)
    }

    /// How the writing of summaries goes, with the events from number `from` on, or without any.
    pub fn summarising(&self, from: Option<u64>, limit: Duration) -> Result<Summarising, Error> {
        match from {
            Some(from) => self.get(&format!("{}/{from}", api::SUMMARIES), limit),
            None => self.get(api::SUMMARIES, limit),
        }
    }

    /// Asks for summaries to be written, or for that to be paused or to go on.
    pub fn ask_for_summaries(
        &self,
        request: Request,
        limit: Duration,
    ) -> Result<Summarising, Error> {
        self.post(api::SUMMARIES, &request, limit)
    }
}
