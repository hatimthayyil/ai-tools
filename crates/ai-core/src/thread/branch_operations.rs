//! The operations on a thread's branches: Start, Rename, Fold, Land, Delete and Restore. They
//! change the thread and no session. Fold, Land and Delete read the sessions.

use std::mem;

use super::{
    Branch, Id, LandedSegment, Name, Refused, Sessions, Stack, Thread,
    branch::{leave_nothing_open, open_segment_of},
    tip,
    turn::has_open_turn,
};

impl Thread {
    /// Start: adds a branch to a thread's branches. Its count is how many branches and deleted
    /// branches the thread had before it. Its name is given. Its base is the trunk's tip and its
    /// stack is empty.
    ///
    /// It has no condition. An id that is taken is refused.
    pub fn start_branch(&mut self, id: Id, name: Name) -> Result<(), Refused> {
        if self.branches_and_deleted().any(|branch| branch.id == id) {
            return Err(Refused::IdIsTaken(id));
        }
        let branch = Branch {
            id,
            count: self.branches.len() + self.deleted_branches.len(),
            name,
            base: tip(&self.trunk),
            stack: Stack::new(),
        };
        self.branches.insert(id, branch);
        Ok(())
    }

    pub fn can_rename_branch(&self, branch_id: Id) -> Result<(), Refused> {
        self.branch(branch_id)?;
        Ok(())
    }

    /// Rename: changes the name of one of a thread's branches.
    ///
    /// The new name may be one that another branch has, or the one it had.
    pub fn rename_branch(&mut self, branch_id: Id, name: Name) -> Result<(), Refused> {
        self.can_rename_branch(branch_id)?;
        self.branch_mut(branch_id)?.name = name;
        Ok(())
    }

    pub fn can_fold_branch(&self, sessions: &Sessions, branch_id: Id) -> Result<(), Refused> {
        let Some(open) = open_segment_of(&self.branch(branch_id)?.stack) else {
            return Ok(());
        };
        let session = self.read_session(sessions, open.session_id)?;
        if *open != self.as_sync_would_make_it(open, session) {
            return Err(Refused::SegmentIsBehind(open.id));
        }
        if has_open_turn(&open.turns) {
            return Err(Refused::TurnIsOpen(open.session_id));
        }
        Ok(())
    }

    /// Fold: on one of a thread's branches, if the open segment of its stack, when there is one, is
    /// as Sync would make it and holds no open turn: ends that segment, or takes it away if it holds
    /// no turn; and sets the branch's base to the trunk's tip.
    ///
    /// The session of the open segment must be given also when it has said nothing, with no turns.
    /// The harness may have no file for it yet. Delete asks for the same.
    pub fn fold_branch(&mut self, sessions: &Sessions, branch_id: Id) -> Result<(), Refused> {
        self.can_fold_branch(sessions, branch_id)?;
        let tip = tip(&self.trunk);
        let branch = self.branch_mut(branch_id)?;
        leave_nothing_open(&mut branch.stack);
        branch.base = tip;
        Ok(())
    }

    pub fn can_land_branch(&self, sessions: &Sessions, branch_id: Id) -> Result<(), Refused> {
        let stack = &self.branch(branch_id)?.stack;
        if open_segment_of(stack).is_some() {
            return Err(Refused::SegmentIsOpen(branch_id));
        }
        if let Some(last) = stack.last()
            && !self.is_all_in(self.read_session(sessions, last.session_id)?)
        {
            return Err(Refused::TurnsAreOutside(last.session_id));
        }
        Ok(())
    }

    /// Land: on one of a thread's branches, if its stack has no open segment and, when the stack is
    /// not empty, every turn of the session that its last segment names has a copy in the thread:
    /// moves the segments of the stack, in order, to the end of the trunk, each with the branch's
    /// id, then sets the branch's base to the trunk's tip.
    ///
    /// Give the session as it is now. A turn that it has said since it was read is shut out for good,
    /// without an error: once its segments are on the trunk, the session cannot open again.
    pub fn land_branch(&mut self, sessions: &Sessions, branch_id: Id) -> Result<(), Refused> {
        self.can_land_branch(sessions, branch_id)?;
        let stack = mem::take(&mut self.branch_mut(branch_id)?.stack);
        let landed = |segment| LandedSegment { segment, branch_id };
        self.trunk.extend(stack.into_iter().map(landed));
        self.branch_mut(branch_id)?.base = tip(&self.trunk);
        Ok(())
    }

    pub fn can_delete_branch(&self, sessions: &Sessions, branch_id: Id) -> Result<(), Refused> {
        self.can_fold_branch(sessions, branch_id)
    }

    /// Delete: on one of a thread's branches, under the condition of Fold: ends the open segment of
    /// its stack, or takes it away if it holds no turn; and moves the branch from the thread's
    /// branches to the end of its deleted branches. The base stays.
    pub fn delete_branch(&mut self, sessions: &Sessions, branch_id: Id) -> Result<(), Refused> {
        self.can_delete_branch(sessions, branch_id)?;
        let mut branch = self
            .branches
            .remove(&branch_id)
            .ok_or(Refused::NoBranch(branch_id))?;
        leave_nothing_open(&mut branch.stack);
        self.deleted_branches.push(branch);
        Ok(())
    }

    pub fn can_restore_branch(&self, branch_id: Id) -> Result<(), Refused> {
        self.position_of_deleted(branch_id)?;
        Ok(())
    }

    /// Restore: moves one of a thread's deleted branches back to its branches.
    ///
    /// The branch has the count, the name, the base and the stack that it was deleted with. The
    /// other deleted branches keep their order.
    pub fn restore_branch(&mut self, branch_id: Id) -> Result<(), Refused> {
        self.can_restore_branch(branch_id)?;
        let position = self.position_of_deleted(branch_id)?;
        let restored = self.deleted_branches.remove(position);
        self.branches.insert(branch_id, restored);
        Ok(())
    }

    fn position_of_deleted(&self, branch_id: Id) -> Result<usize, Refused> {
        self.deleted_branches
            .iter()
            .position(|branch| branch.id == branch_id)
            .ok_or(Refused::NoDeletedBranch(branch_id))
    }
}
