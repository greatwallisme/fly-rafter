//! The bounded, coalescing event queue behind the TUI bus.
//!
//! The TUI's `on_event` runs on the activation lane holding the plugin
//! instance lock, so it must never block: the queue bounds itself by
//! dropping the oldest entries instead of applying backpressure. Dropping
//! display frames is harmless (the durable `assistant/message` event renders
//! the final text), but dropping durable session events desynchronizes the
//! view — so a drop sets the `lagged` flag, and the UI thread rebuilds its
//! log-derived state from the durable log instead of trusting the local copy
//! (see [`crate::model::Model::resync`]).

use std::collections::VecDeque;
use std::sync::Mutex;

use tokio::sync::Notify;

/// One item handed to the UI thread.
#[derive(Debug)]
pub enum Pop<T> {
    /// The next queued event.
    Event(T),
    /// Events were dropped since the last pop; the caller must resync from
    /// the durable log before folding further events.
    Lagged,
    /// The producer side closed (teardown); the consumer should exit.
    Closed,
}

/// The shared producer/consumer queue.
#[derive(Debug)]
pub struct BoundedQueue<T> {
    state: Mutex<QueueState<T>>,
    notify: Notify,
    capacity: usize,
}

#[derive(Debug)]
struct QueueState<T> {
    pending: VecDeque<T>,
    lagged: bool,
    closed: bool,
}

/// How a producer merges an incoming item with the queue tail.
///
/// Returns `None` when the item was merged into the tail (no new entry), or
/// `Some(item)` (possibly the same item) when it must be pushed.
pub type Coalesce<T> = fn(&mut T, T) -> Option<T>;

impl<T> BoundedQueue<T> {
    /// Builds an empty queue holding at most `capacity` entries.
    ///
    /// `capacity` must be nonzero; a zero-capacity queue would drop every
    /// event.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "the bus queue needs a positive capacity");
        Self {
            state: Mutex::new(QueueState {
                pending: VecDeque::with_capacity(capacity.min(64)),
                lagged: false,
                closed: false,
            }),
            notify: Notify::new(),
            capacity,
        }
    }

    /// Enqueues one item, coalescing against the tail via `coalesce` and
    /// dropping the oldest entries when the bound is exceeded.
    ///
    /// Never blocks on a full queue: the caller is the FFI event lane.
    pub fn push(&self, item: T, coalesce: Coalesce<T>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.closed {
            return;
        }
        if let Some(tail) = state.pending.back_mut() {
            if let Some(item) = coalesce(tail, item) {
                state.pending.push_back(item);
            }
        } else {
            state.pending.push_back(item);
        }
        while state.pending.len() > self.capacity {
            state.pending.pop_front();
            state.lagged = true;
        }
        drop(state);
        self.notify.notify_one();
    }

    /// Marks the producer side closed and wakes every waiter.
    pub fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
        }
        self.notify.notify_waiters();
    }

    /// Removes the next item without waiting; `None` means the queue is
    /// momentarily empty (the caller should await [`Self::recv`]).
    pub fn try_pop(&self) -> Option<Pop<T>> {
        let Ok(mut state) = self.state.lock() else {
            return Some(Pop::Closed);
        };
        if state.lagged {
            state.lagged = false;
            return Some(Pop::Lagged);
        }
        if let Some(event) = state.pending.pop_front() {
            return Some(Pop::Event(event));
        }
        state.closed.then_some(Pop::Closed)
    }

    /// Waits for the next item (an event, a lag marker, or closure).
    pub(crate) async fn recv(&self) -> Pop<T> {
        loop {
            // Register interest before checking so a push between the check
            // and the await cannot be lost.
            let notified = self.notify.notified();
            if let Some(pop) = self.try_pop() {
                return pop;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BoundedQueue, Pop};

    /// Coalesce consecutive integers into their running sum.
    fn merge_into_tail(tail: &mut u64, incoming: u64) -> Option<u64> {
        if (*tail).is_multiple_of(2) && incoming.is_multiple_of(2) {
            *tail += incoming;
            None
        } else {
            Some(incoming)
        }
    }

    fn drain(queue: &BoundedQueue<u64>) -> Vec<Pop<u64>> {
        let mut out = Vec::new();
        while let Some(pop) = queue.try_pop() {
            let closed = matches!(pop, Pop::Closed);
            out.push(pop);
            if closed {
                break;
            }
        }
        out
    }

    #[test]
    fn adjacent_merges_reduce_entries_without_losing_order() {
        let queue = BoundedQueue::new(8);
        queue.push(2, merge_into_tail);
        queue.push(4, merge_into_tail); // merged: 6
        queue.push(1, merge_into_tail); // odd: stays its own entry
        queue.push(6, merge_into_tail);
        queue.push(8, merge_into_tail); // merged with 6: 14
        let events: Vec<u64> = drain(&queue)
            .into_iter()
            .filter_map(|pop| match pop {
                Pop::Event(value) => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(events, vec![6, 1, 14]);
    }

    #[test]
    fn exceeding_the_bound_drops_oldest_and_reports_lagged() {
        let queue = BoundedQueue::new(2);
        queue.push(1, merge_into_tail);
        queue.push(3, merge_into_tail);
        queue.push(5, merge_into_tail); // drops 1
        let pops = drain(&queue);
        assert!(
            matches!(pops.first(), Some(Pop::Lagged)),
            "a drop sets lagged"
        );
        let events: Vec<u64> = pops
            .into_iter()
            .filter_map(|pop| match pop {
                Pop::Event(value) => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(events, vec![3, 5], "the oldest entry is the one dropped");
    }

    #[test]
    fn an_empty_open_queue_yields_no_pop() {
        let queue: BoundedQueue<u64> = BoundedQueue::new(4);
        assert!(queue.try_pop().is_none());
    }

    #[test]
    fn close_reports_closed_once_drained() {
        let queue: BoundedQueue<u64> = BoundedQueue::new(4);
        queue.push(7, merge_into_tail);
        queue.close();
        let pops = drain(&queue);
        assert!(matches!(pops.first(), Some(Pop::Event(7))));
        assert!(matches!(pops.get(1), Some(Pop::Closed)));
    }

    #[tokio::test]
    async fn recv_wakes_on_push() {
        let queue = BoundedQueue::new(4);
        queue.push(9, merge_into_tail);
        match queue.recv().await {
            Pop::Event(value) => assert_eq!(value, 9),
            other => panic!("expected the pushed event, got {other:?}"),
        }
    }
}
