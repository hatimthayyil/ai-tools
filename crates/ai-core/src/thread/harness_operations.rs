//! The harness's operations on a session: Begin a session, Begin a turn, Add an item and End the
//! turn. They change sessions, and no thread. We read them from the harness's files; we do not
//! cause them.
//!
//! Three things are assumed of every harness, and the operations of a thread rest on them: a
//! session holds only what was said in it, and not what the harness copied into its file from
//! elsewhere; each turn is ended at some time; and nothing is added to a turn after its end.

use super::{Id, Item, Refused, Session, Sessions, State, Turn};

impl Sessions {
    pub fn can_begin_session(&self, harness: &str, key: &str) -> Result<(), Refused> {
        let keys = self.keys.get(harness);
        if keys.is_some_and(|keys| keys.contains(key)) {
            return Err(Refused::KeyIsTaken);
        }
        Ok(())
    }

    /// Begin a session: makes a session with a harness, a key that no other session of that harness
    /// has, and no turns.
    pub fn begin_session(&mut self, id: Id, harness: &str, key: &str) -> Result<(), Refused> {
        self.can_begin_session(harness, key)?;
        if self.get(id).is_some() {
            return Err(Refused::IdIsTaken(id));
        }
        let session = Session::new(id, harness.to_owned(), key.to_owned(), Vec::new());
        self.by_id.insert(id, session);
        let keys = self.keys.entry(harness.to_owned()).or_default();
        keys.insert(key.to_owned());
        Ok(())
    }

    pub fn can_begin_turn(&self, session_id: Id) -> Result<(), Refused> {
        let session = self.get(session_id).ok_or(Refused::NoSession(session_id))?;
        if is_in_a_turn(session) {
            return Err(Refused::TurnIsOpen(session_id));
        }
        Ok(())
    }

    /// Begin a turn: adds an open turn to the end of a session whose last turn, if there is one,
    /// has ended. The turn holds one item.
    ///
    /// The turn's id is refused if another turn of the session has it, and the item's if another
    /// item has. The other sessions are not looked at: an operation of a thread refuses what two of
    /// them hold.
    pub fn begin_turn(&mut self, session_id: Id, turn_id: Id, first: Item) -> Result<(), Refused> {
        self.can_begin_turn(session_id)?;
        let session = self.session_mut(session_id)?;
        if session.turn_ids.contains(&turn_id) {
            return Err(Refused::IdIsTaken(turn_id));
        }
        is_new_item(session, first.id)?;
        session.turn_ids.insert(turn_id);
        session.item_ids.insert(first.id);
        session.turns.push(Turn {
            id: turn_id,
            state: State::Open,
            items: vec![first],
        });
        Ok(())
    }

    pub fn can_add_item(&self, session_id: Id) -> Result<(), Refused> {
        self.has_open_turn(session_id)
    }

    /// Add an item: adds an item to the end of the last turn of a session, if that turn is open.
    ///
    /// The item's id is refused if another item of the session has it, as in [`Self::begin_turn`].
    pub fn add_item(&mut self, session_id: Id, added: Item) -> Result<(), Refused> {
        self.can_add_item(session_id)?;
        let session = self.session_mut(session_id)?;
        is_new_item(session, added.id)?;
        session.item_ids.insert(added.id);
        self.last_turn_mut(session_id)?.items.push(added);
        Ok(())
    }

    pub fn can_end_turn(&self, session_id: Id) -> Result<(), Refused> {
        self.has_open_turn(session_id)
    }

    /// End the turn: ends the last turn of a session, if it is open.
    pub fn end_turn(&mut self, session_id: Id) -> Result<(), Refused> {
        self.can_end_turn(session_id)?;
        self.last_turn_mut(session_id)?.state = State::Ended;
        Ok(())
    }

    fn has_open_turn(&self, session_id: Id) -> Result<(), Refused> {
        let session = self.get(session_id).ok_or(Refused::NoSession(session_id))?;
        if !is_in_a_turn(session) {
            return Err(Refused::NoOpenTurn(session_id));
        }
        Ok(())
    }

    fn session_mut(&mut self, id: Id) -> Result<&mut Session, Refused> {
        self.by_id.get_mut(&id).ok_or(Refused::NoSession(id))
    }

    fn last_turn_mut(&mut self, session_id: Id) -> Result<&mut Turn, Refused> {
        let turns = &mut self.session_mut(session_id)?.turns;
        turns.last_mut().ok_or(Refused::NoOpenTurn(session_id))
    }
}

/// Whether no item of a session has this id, so that a new one can have it.
fn is_new_item(session: &Session, id: Id) -> Result<(), Refused> {
    if session.item_ids.contains(&id) {
        return Err(Refused::IdIsTaken(id));
    }
    Ok(())
}

/// Whether the last turn of a session is open. A session with no turns has none.
fn is_in_a_turn(session: &Session) -> bool {
    session
        .turns
        .last()
        .is_some_and(|turn| turn.state == State::Open)
}
