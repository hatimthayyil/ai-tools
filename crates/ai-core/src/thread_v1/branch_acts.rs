//! The acts on a thread's branches: Start, Fold, Land, Delete and Restore.

use super::{
    Branch, Id, LandedSegment, Refused, Stack, Thread,
    branch::{end_open_segment, has_open_segment},
    tip,
};

impl Thread {
    pub fn can_start_branch(&self, name: &str) -> bool {
        !self.branches.contains_key(name)
    }

    /// Start: adds a branch to a thread's branches, under a name that none of the thread's branches
    /// has. Its base is the trunk's tip and its stack is empty.
    pub fn start_branch(&mut self, name: &str, id: Id) -> Result<(), Refused> {
        if !self.can_start_branch(name) {
            return Err(Refused);
        }
        let branch = Branch {
            id,
            base: tip(&self.trunk),
            stack: Stack::new(),
        };
        self.branches.insert(name.to_owned(), branch);
        Ok(())
    }

    pub fn can_fold_branch(&self, name: &str) -> bool {
        self.branches.contains_key(name)
    }

    /// Fold: on one of a thread's branches: ends the open segment of its stack, if there is one,
    /// and sets the branch's base to the trunk's tip.
    pub fn fold_branch(&mut self, name: &str) -> Result<(), Refused> {
        if !self.can_fold_branch(name) {
            return Err(Refused);
        }
        let branch = self.branches.get_mut(name).ok_or(Refused)?;
        end_open_segment(&mut branch.stack);
        branch.base = tip(&self.trunk);
        Ok(())
    }

    pub fn can_land_branch(&self, name: &str) -> bool {
        self.branches
            .get(name)
            .is_some_and(|branch| !has_open_segment(&branch.stack))
    }

    /// Land: on one of a thread's branches, if its stack has no open segment: moves the segments of
    /// the stack, in order, to the end of the trunk, each with the branch's id, then sets the
    /// branch's base to the trunk's tip.
    pub fn land_branch(&mut self, name: &str) -> Result<(), Refused> {
        if !self.can_land_branch(name) {
            return Err(Refused);
        }
        let branch = self.branches.get_mut(name).ok_or(Refused)?;
        let branch_id = branch.id;
        let landed = branch.stack.drain(..);
        self.trunk
            .extend(landed.map(|segment| LandedSegment { segment, branch_id }));
        branch.base = tip(&self.trunk);
        Ok(())
    }

    pub fn can_delete_branch(&self, name: &str) -> bool {
        self.branches.contains_key(name)
    }

    /// Delete: on one of a thread's branches: ends the open segment of its stack, if there is one,
    /// and moves the branch from the thread's branches to the end of its deleted branches.
    pub fn delete_branch(&mut self, name: &str) -> Result<(), Refused> {
        if !self.can_delete_branch(name) {
            return Err(Refused);
        }
        let (name, mut branch) = self.branches.remove_entry(name).ok_or(Refused)?;
        end_open_segment(&mut branch.stack);
        self.deleted_branches.push((name, branch));
        Ok(())
    }

    pub fn can_restore_branch(&self, old_name: &str, new_name: &str) -> bool {
        self.last_deleted(old_name).is_some() && !self.branches.contains_key(new_name)
    }

    /// Restore: moves the last of a thread's deleted branches that had a given name back to its
    /// branches, under a name that none of the thread's branches has.
    ///
    /// The new name may be the old one. The branch has the base and the stack that it was deleted
    /// with.
    pub fn restore_branch(&mut self, old_name: &str, new_name: &str) -> Result<(), Refused> {
        if !self.can_restore_branch(old_name, new_name) {
            return Err(Refused);
        }
        let position = self.last_deleted(old_name).ok_or(Refused)?;
        let (_, branch) = self.deleted_branches.remove(position);
        self.branches.insert(new_name.to_owned(), branch);
        Ok(())
    }

    /// The position of the last deleted branch that had this name, if one had it.
    fn last_deleted(&self, name: &str) -> Option<usize> {
        self.deleted_branches
            .iter()
            .rposition(|(had, _)| had == name)
    }
}
