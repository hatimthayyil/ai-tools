//! The threads that open pages follow, and a look at their files now and then. A thread that no page follows is
//! not looked at.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use app_core::ThreadId;
use tokio::{sync::watch, task::spawn_blocking, time::sleep};

use super::files::Files;

/// How often the files are looked at.
const EVERY: Duration = Duration::from_secs(1);

/// Whom to tell that a thread has changed, for each thread that is followed.
#[derive(Default)]
pub struct Watched(Mutex<HashMap<ThreadId, watch::Sender<()>>>);

impl Watched {
    fn threads(&self) -> MutexGuard<'_, HashMap<ThreadId, watch::Sender<()>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells of each change that comes to `thread`, whose folder is `dir`, from now on and for as long as what
    /// this returns is held.
    pub fn watch(self: &Arc<Self>, thread: &ThreadId, dir: PathBuf) -> watch::Receiver<()> {
        let mut threads = self.threads();
        if let Some(told) = threads.get(thread) {
            return told.subscribe();
        }
        let (told, changes) = watch::channel(());
        threads.insert(thread.clone(), told.clone());
        // What cannot be looked at is as if it was not there, and whoever is told then sees why.
        let files = Files::of(&dir).ok();
        tokio::spawn(self.clone().look(thread.clone(), dir, files, told));
        changes
    }

    /// Whether a page follows `thread`.
    pub fn is_followed(&self, thread: &ThreadId) -> bool {
        let threads = self.threads();
        threads
            .get(thread)
            .is_some_and(|told| told.receiver_count() > 0)
    }

    async fn look(
        self: Arc<Self>,
        thread: ThreadId,
        dir: PathBuf,
        mut files: Option<Files>,
        told: watch::Sender<()>,
    ) {
        loop {
            tokio::select! {
                () = told.closed() => {}
                () = sleep(EVERY) => {}
            }
            {
                // Under the lock, so that nobody joins one that ends.
                let mut threads = self.threads();
                if told.receiver_count() == 0 {
                    threads.remove(&thread);
                    return;
                }
            }
            let dir = dir.clone();
            let now = spawn_blocking(move || Files::of(&dir).ok()).await;
            let now = now.ok().flatten();
            if now != files {
                files = now;
                told.send_replace(());
            }
        }
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.threads().len()
    }
}
