//! Model calls run at once, each on a thread of its own, as many as the backend takes.

use std::{
    collections::HashSet,
    hash::Hash,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use tracing::{Span, dispatcher};

use super::{Backend, Spend};

/// A call that ended: its key, how long it ran, what its requests took, and what it returned.
/// A call that panicked returned an error.
pub struct Done<K, T> {
    pub key: K,
    pub took: Duration,
    pub spent: Spend,
    pub result: Result<T>,
}

/// Calls to one backend, each keyed by what it builds and run under the span that started it.
/// Dropped while calls run, it stops the backend, which ends them.
pub struct Pool<K, T> {
    backend: Arc<dyn Backend>,
    running: HashSet<K>,
    tx: Sender<Done<K, T>>,
    rx: Receiver<Done<K, T>>,
}

impl<K, T> Pool<K, T>
where
    K: Copy + Eq + Hash + Send + 'static,
    T: Send + 'static,
{
    /// A pool with no call running, whose calls go to `backend`.
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        let (tx, rx) = channel();
        Pool {
            backend,
            running: HashSet::new(),
            tx,
            rx,
        }
    }

    /// How many more calls may start before [`Backend::jobs`] run at once.
    pub fn room(&self) -> usize {
        self.backend.jobs().saturating_sub(self.running.len())
    }

    /// The keys of the calls running.
    pub fn running(&self) -> &HashSet<K> {
        &self.running
    }

    /// Starts `call` on its own thread with the backend; what its requests take goes into the
    /// [`Spend`] it is given.
    pub fn start(
        &mut self,
        key: K,
        call: impl FnOnce(&dyn Backend, &mut Spend) -> Result<T> + Send + 'static,
    ) {
        self.running.insert(key);
        let (backend, tx) = (self.backend.clone(), self.tx.clone());
        let (span, dispatch) = (Span::current(), dispatcher::get_default(Clone::clone));
        thread::spawn(move || {
            let _d = dispatcher::set_default(&dispatch);
            let _s = span.enter();
            let at = Instant::now();
            let mut spent = Spend::default();
            let result = catch_unwind(AssertUnwindSafe(|| call(&*backend, &mut spent)))
                .unwrap_or_else(|_| Err(anyhow!("the call panicked")));
            let _ = tx.send(Done {
                key,
                took: at.elapsed(),
                spent,
                result,
            });
        });
    }

    /// Waits up to `timeout` for a call to end, then takes every call that has ended, in the
    /// order they ended.
    pub fn wait(&mut self, timeout: Duration) -> Vec<Done<K, T>> {
        let mut done = Vec::new();
        match self.rx.recv_timeout(timeout) {
            Ok(d) => done.push(d),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => unreachable!("the pool holds a sender"),
        }
        done.extend(self.rx.try_iter());
        for d in &done {
            self.running.remove(&d.key);
        }
        done
    }
}

impl<K, T> Drop for Pool<K, T> {
    fn drop(&mut self) {
        if !self.running.is_empty() {
            self.backend.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::summariser::Conversation;

    struct Two;

    impl Backend for Two {
        fn jobs(&self) -> usize {
            2
        }

        fn agent(&self) -> &str {
            "none"
        }

        fn model(&self) -> &str {
            "none"
        }

        fn open(&self, _: &str) -> Result<Box<dyn Conversation>> {
            unreachable!("no call opens a conversation")
        }
    }

    #[test]
    fn a_call_that_panics_ends_as_an_error_and_frees_its_room() {
        let mut pool: Pool<u32, u32> = Pool::new(Arc::new(Two));
        pool.start(1, |_, _| panic!("boom"));
        assert_eq!(pool.room(), 1);
        assert!(pool.running().contains(&1));
        let done = pool.wait(Duration::MAX);
        let [Done { key, result, .. }] = &done[..] else {
            panic!("one call ended");
        };
        assert_eq!(*key, 1);
        assert_eq!(
            result.as_ref().unwrap_err().to_string(),
            "the call panicked"
        );
        assert_eq!(pool.room(), 2);
    }

    #[test]
    fn a_call_gets_the_backend_and_hands_back_what_it_spent() {
        let mut pool: Pool<u32, String> = Pool::new(Arc::new(Two));
        pool.start(7, |b, spent| {
            spent.requests += 1;
            Ok(b.agent().to_string())
        });
        let done = pool.wait(Duration::MAX);
        let [
            Done {
                key, spent, result, ..
            },
        ] = &done[..]
        else {
            panic!("one call ended");
        };
        assert_eq!((*key, spent.requests), (7, 1));
        assert_eq!(result.as_ref().unwrap(), "none");
        assert!(pool.wait(Duration::ZERO).is_empty());
    }
}
