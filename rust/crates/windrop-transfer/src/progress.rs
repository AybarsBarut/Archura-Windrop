// SPDX-License-Identifier: GPL-2.0-only
//! Linked cancellation and rate-limited byte counters.
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};
use tokio::sync::Notify;

#[derive(Default)]
struct State {
    // Retain intermediate nodes while any descendant is alive. Downward
    // edges stay weak so completed tasks do not leak into a long-lived root.
    _parent: Option<Arc<State>>,
    stopped: AtomicBool,
    wake: Notify,
    children: Mutex<Vec<Weak<State>>>,
}
#[derive(Default, Clone)]
pub struct TransferCancellation(Arc<State>);
impl TransferCancellation {
    pub fn new() -> Self {
        Self::default()
    }
    /// Parent cancellation propagates downwards only.
    pub fn child(&self) -> Self {
        let child = Self(Arc::new(State {
            _parent: Some(self.0.clone()),
            ..State::default()
        }));
        let mut list = self.0.children.lock().unwrap();
        list.retain(|w| w.strong_count() != 0);
        if self.is_cancelled() {
            child.cancel()
        } else {
            list.push(Arc::downgrade(&child.0))
        }
        child
    }
    pub fn cancel(&self) {
        if !self.0.stopped.swap(true, Ordering::AcqRel) {
            self.0.wake.notify_waiters();
            for child in self
                .0
                .children
                .lock()
                .unwrap()
                .drain(..)
                .filter_map(|w| w.upgrade())
            {
                Self(child).cancel()
            }
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }
    pub async fn cancelled(&self) {
        let wake = self.0.wake.notified();
        // Register before checking the flag so cancellation covers both orderings.
        tokio::pin!(wake);
        wake.as_mut().enable();
        if !self.is_cancelled() {
            wake.await
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub done: u64,
    pub total: u64,
}
pub struct ProgressTracker {
    bytes: Snapshot,
    last: Option<Instant>,
    interval: Duration,
}
impl ProgressTracker {
    pub fn new(total: u64) -> Self {
        Self::with_interval(total, Duration::from_millis(150))
    }
    pub fn with_interval(total: u64, interval: Duration) -> Self {
        Self {
            bytes: Snapshot { done: 0, total },
            last: None,
            interval,
        }
    }
    /// Record an absolute byte count, reporting at most once per interval.
    pub fn update(&mut self, done: u64) -> Option<Snapshot> {
        self.bytes.done = done;
        if self.last.is_some_and(|t| t.elapsed() < self.interval) {
            None
        } else {
            Some(self.snapshot())
        }
    }
    /// Force an immediate report, restarting the throttle interval.
    pub fn snapshot(&mut self) -> Snapshot {
        self.last = Some(Instant::now());
        self.bytes
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancellation_during_waiter_registration() {
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..256 {
                let token = TransferCancellation::new();
                let other = token.clone();
                let barrier = Arc::new(tokio::sync::Barrier::new(2));
                let ready = barrier.clone();
                let waiter = tokio::spawn(async move {
                    ready.wait().await;
                    other.cancelled().await;
                });
                barrier.wait().await;
                token.cancel();
                waiter.await.unwrap();
                token.cancelled().await;
            }
        })
        .await
        .expect("a waiter missed cancellation");
    }

    #[tokio::test]
    async fn propagation() {
        let root = TransferCancellation::new();
        let first = root.child();
        first.cancel();
        assert!(!root.is_cancelled());
        let second = root.child().child();
        let waiter = tokio::spawn(async move { second.cancelled().await });
        tokio::task::yield_now().await;
        root.cancel();
        waiter.await.unwrap();
        assert!(root.child().is_cancelled());
    }
    #[test]
    fn throttle() {
        let mut p = ProgressTracker::with_interval(12, Duration::from_secs(60));
        assert_eq!(p.update(1).unwrap().done, 1);
        assert_eq!(p.update(2), None);
        assert_eq!(p.snapshot(), Snapshot { done: 2, total: 12 });
    }
}
