//! Compares the condition of each act, and tries the act.

use ai_core::thread::{Id, Item, Refused, Thread, Turn};
use anyhow::{Context, ensure};
use quint_connect::Result;

use crate::{
    Replay,
    spec::{Conditions, all},
};

impl Replay {
    pub fn compare_conditions(&self, spec: Conditions) -> Result {
        // No other thing has these ids.
        let [new, new2, new3, new4] = [0, 1, 2, 3].map(|n| Id(u64::MAX - n));

        for (name, holds) in &spec.start_branch {
            self.compare_condition(*holds, self.thread.can_start_branch(name), |thread| {
                thread.start_branch(name, new)
            })
            .with_context(|| format!("starting branch {name}"))?;
        }
        for asked in spec.open_segment {
            let session = Id(asked.session);
            let turns: Vec<Turn> = all(asked.turns);
            for (name, holds) in &asked.holds {
                let rust = self.thread.can_open_segment(name, session, &turns);
                self.compare_condition(*holds, rust, |thread| {
                    thread.open_segment(name, session, turns.clone(), new, new2, said(new3))
                })
                .with_context(|| {
                    format!("opening a segment on {name} for {session:?} with {turns:?}")
                })?;
            }
        }
        for (name, holds) in &spec.fold_branch {
            self.compare_condition(*holds, self.thread.can_fold_branch(name), |thread| {
                thread.fold_branch(name)
            })
            .with_context(|| format!("folding branch {name}"))?;
        }
        for (name, holds) in &spec.land_branch {
            self.compare_condition(*holds, self.thread.can_land_branch(name), |thread| {
                thread.land_branch(name)
            })
            .with_context(|| format!("landing branch {name}"))?;
        }
        for (name, holds) in &spec.delete_branch {
            self.compare_condition(*holds, self.thread.can_delete_branch(name), |thread| {
                thread.delete_branch(name)
            })
            .with_context(|| format!("deleting branch {name}"))?;
        }
        for ((had, name), holds) in &spec.restore_branch {
            let rust = self.thread.can_restore_branch(had, name);
            self.compare_condition(*holds, rust, |thread| thread.restore_branch(had, name))
                .with_context(|| format!("restoring branch {had} as {name}"))?;
        }
        for (&id, holds) in &spec.add_turn {
            self.compare_condition(*holds, self.thread.can_add_turn(Id(id)), |thread| {
                thread.add_turn(Id(id), new, said(new2))
            })
            .with_context(|| format!("adding a turn to segment {id}"))?;
        }
        for (&id, holds) in &spec.add_item {
            self.compare_condition(*holds, self.thread.can_add_item(Id(id)), |thread| {
                thread.add_item(Id(id), said(new))
            })
            .with_context(|| format!("adding an item to segment {id}"))?;
        }
        for (&(sender, session), holds) in &spec.start_sidethread {
            let (sender, session) = (Id(sender), Id(session));
            let rust = self.thread.can_start_sidethread(sender, session);
            self.compare_condition(*holds, rust, |thread| {
                thread.start_sidethread(sender, session, new, new2, new3, said(new4))
            })
            .with_context(|| {
                format!("starting a sidethread from item {sender:?} for session {session:?}")
            })?;
        }
        for (&(sidethread, inside, outside), holds) in &spec.add_link {
            let (inside_id, outside_id) = (Id(inside), Id(outside));
            let rust = self
                .thread
                .can_add_link(Id(sidethread), inside_id, outside_id);
            self.compare_condition(*holds, rust, |thread| {
                thread.add_link(Id(sidethread), inside_id, outside_id)
            })
            .with_context(|| {
                format!("linking items {inside} and {outside} in sidethread {sidethread}")
            })?;
        }
        Ok(())
    }

    /// Whether an act's condition holds as in the specification, and the act keeps to it.
    fn compare_condition(
        &self,
        spec: bool,
        rust: bool,
        act: impl FnOnce(&mut Thread) -> std::result::Result<(), Refused>,
    ) -> Result {
        ensure!(
            rust == spec,
            "the condition is {rust} in Rust, and {spec} in the specification"
        );
        let mut tried = self.thread.clone();
        let done = act(&mut tried);
        ensure!(
            done.is_ok() == spec,
            "the condition is {spec}, and the act gives {done:?}"
        );
        ensure!(
            spec || tried == self.thread,
            "the act was refused, and changed the thread to {tried:#?}"
        );
        Ok(())
    }
}

/// An item as the specification's machine makes it.
fn said(id: Id) -> Item {
    Item {
        id,
        content: "said".to_owned(),
    }
}
