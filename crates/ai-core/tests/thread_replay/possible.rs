//! Compares which operations are possible, and tries each operation.

use std::{collections::BTreeSet, fmt::Debug};

use ai_core::thread::{Id, Refused};
use anyhow::ensure;
use quint_connect::Result;

use crate::{Replay, SessionsAndThread, said, spec::Possible};

type Done = std::result::Result<(), Refused>;

impl Replay {
    /// Asks about the same things as the specification does.
    pub fn compare_possible(&self, spec: &Possible) -> Result {
        let SessionsAndThread { sessions, thread } = &self.both;
        // No other thing has these ids.
        let [new, new2] = [0, 1].map(|n| Id(u64::MAX - n));
        // Each with the next id, which nothing has.
        let with_free = |mut ids: Vec<u64>| {
            ids.push(self.next_id);
            ids
        };
        let ids: Vec<u64> = (0..=self.next_id).collect();
        let branches = with_free(self.branches().map(|branch| branch.id.0).collect());
        let said_turns = sessions.iter().flat_map(|session| &session.turns);
        let said_items = said_turns.flat_map(|turn| &turn.items);
        let items = with_free(said_items.map(|item| item.id.0).collect());
        let sessions = with_free(sessions.iter().map(|session| session.id.0).collect());
        let sidethreads = with_free(thread.sidethreads.keys().map(|id| id.0).collect());

        self.compare(
            "Begin a session",
            &spec.begin_session,
            pairs(
                &["claude", "codex"].map(str::to_owned),
                &["one", "two", "three"].map(str::to_owned),
            ),
            |both, (harness, key)| both.sessions.can_begin_session(harness, key),
            |both, (harness, key)| both.sessions.begin_session(new, harness, key),
        )?;
        self.compare(
            "Begin a turn",
            &spec.begin_turn,
            ids.clone(),
            |both, &id| both.sessions.can_begin_turn(Id(id)),
            |both, &id| both.sessions.begin_turn(Id(id), new, said(new2)),
        )?;
        self.compare(
            "Add an item",
            &spec.add_item,
            ids.clone(),
            |both, &id| both.sessions.can_add_item(Id(id)),
            |both, &id| both.sessions.add_item(Id(id), said(new)),
        )?;
        self.compare(
            "End the turn",
            &spec.end_turn,
            ids.clone(),
            |both, &id| both.sessions.can_end_turn(Id(id)),
            |both, &id| both.sessions.end_turn(Id(id)),
        )?;
        self.compare(
            "Rename",
            &spec.rename_branch,
            ids.clone(),
            |both, &id| both.thread.can_rename_branch(Id(id)),
            |both, &id| both.thread.rename_branch(Id(id), "renamed".to_owned()),
        )?;
        self.compare(
            "Open a segment",
            &spec.open_segment,
            pairs(&branches, &sessions),
            |both, &(branch, session)| {
                both.thread
                    .can_open_segment(&both.sessions, Id(branch), Id(session))
            },
            |both, &(branch, session)| {
                both.thread
                    .open_segment(&both.sessions, Id(branch), Id(session), new)
            },
        )?;
        self.compare(
            "Sync",
            &spec.sync,
            ids.clone(),
            |both, &id| both.thread.can_sync(&both.sessions, Id(id)),
            |both, &id| both.thread.sync(&both.sessions, Id(id)),
        )?;
        self.compare(
            "Fold",
            &spec.fold_branch,
            ids.clone(),
            |both, &id| both.thread.can_fold_branch(&both.sessions, Id(id)),
            |both, &id| both.thread.fold_branch(&both.sessions, Id(id)),
        )?;
        self.compare(
            "Land",
            &spec.land_branch,
            ids.clone(),
            |both, &id| both.thread.can_land_branch(&both.sessions, Id(id)),
            |both, &id| both.thread.land_branch(&both.sessions, Id(id)),
        )?;
        self.compare(
            "Delete",
            &spec.delete_branch,
            ids.clone(),
            |both, &id| both.thread.can_delete_branch(&both.sessions, Id(id)),
            |both, &id| both.thread.delete_branch(&both.sessions, Id(id)),
        )?;
        self.compare(
            "Restore",
            &spec.restore_branch,
            ids,
            |both, &id| both.thread.can_restore_branch(Id(id)),
            |both, &id| both.thread.restore_branch(Id(id)),
        )?;
        self.compare(
            "Start a sidethread",
            &spec.start_sidethread,
            pairs(&sessions, &items),
            |both, &(session, sender)| {
                both.thread
                    .can_start_sidethread(&both.sessions, Id(session), Id(sender))
            },
            |both, &(session, sender)| {
                both.thread
                    .start_sidethread(&both.sessions, Id(session), Id(sender), new, new2)
            },
        )?;
        self.compare(
            "Add a link",
            &spec.add_link,
            pairs(&sidethreads, &pairs(&items, &items))
                .into_iter()
                .map(|(sidethread, (inside, outside))| (sidethread, inside, outside))
                .collect(),
            |both, &(sidethread, inside, outside)| {
                both.thread
                    .can_add_link(Id(sidethread), Id(inside), Id(outside))
            },
            |both, &(sidethread, inside, outside)| {
                both.thread
                    .add_link(Id(sidethread), Id(inside), Id(outside))
            },
        )
    }

    /// Whether an operation's condition holds for the same things as in the specification, and the
    /// operation keeps to its condition.
    fn compare<T: Ord + Debug>(
        &self,
        operation: &str,
        possible: &BTreeSet<T>,
        asked: Vec<T>,
        condition: impl Fn(&SessionsAndThread, &T) -> Done,
        change: impl Fn(&mut SessionsAndThread, &T) -> Done,
    ) -> Result {
        // Every refused operation is tried on this copy.
        let mut unchanged = self.both.clone();
        let mut agreed = 0;
        for its in asked {
            let spec = possible.contains(&its);
            let rust = condition(&self.both, &its);
            ensure!(
                rust.is_ok() == spec,
                "{operation} with {its:?}: the condition gives {rust:?} in Rust, and {spec} in the \
                 specification"
            );
            let done = if spec {
                agreed += 1;
                change(&mut self.both.clone(), &its)
            } else {
                change(&mut unchanged, &its)
            };
            ensure!(
                done == rust,
                "{operation} with {its:?}: the condition gives {rust:?}, and the operation {done:?}"
            );
        }
        ensure!(
            agreed == possible.len(),
            "{operation} was not asked about with all of {possible:?}"
        );
        ensure!(
            unchanged == self.both,
            "{operation}, where it was refused, left {unchanged:#?}"
        );
        Ok(())
    }
}

fn pairs<T: Clone, U: Clone>(ones: &[T], others: &[U]) -> Vec<(T, U)> {
    let with_each = |one: &T| {
        let one = one.clone();
        others.iter().map(move |other| (one.clone(), other.clone()))
    };
    ones.iter().flat_map(with_each).collect()
}
