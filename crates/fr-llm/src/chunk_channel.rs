//! The shared chunk channel the first-party provider adapters stream
//! through: an `std::sync::mpsc` queue whose senders wake the consumer on
//! every chunk and on close.
//!
//! The generation hub's [`drive_stream`](crate::generation) parks the
//! driving thread on a condvar and only re-polls when the stream's
//! registered waker fires. A stream whose sender wakes only at worker
//! exit leaves every chunk after the first buffered until the whole
//! response settles — the batch-at-settlement defect that hid reasoning
//! and text from the four entry points. The senders produced here wake on
//! every [`ChunkSender::send`] and on drop, so the consumer observes each
//! chunk as it is produced.

use std::pin::Pin;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use fr_wire::StreamChunk;
use futures_core::Stream;

/// The consumer's stream is gone: a send could not be delivered. A small
/// marker instead of `SendError<StreamChunk>` keeps `Result` cheap to
/// return (the chunk itself is discarded by every caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsumerGone;

/// The send half of [`chunk_channel`]: every push and the close wake the
/// stream's registered waker, so a parked consumer re-polls immediately.
#[derive(Debug, Clone)]
pub struct ChunkSender {
    sender: Option<Sender<StreamChunk>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl ChunkSender {
    /// Buffers one chunk and wakes the consumer so it drains without
    /// waiting for the worker to finish.
    ///
    /// # Errors
    ///
    /// Returns [`ConsumerGone`] when the consumer's stream is gone; the
    /// wake still fires so the close is observed.
    ///
    /// # Panics
    ///
    /// Panics only if the sender handle was already consumed by a drop,
    /// which cannot happen on a live `&self` — the handle is `Some` for
    /// the whole lifetime of any reachable value.
    pub fn send(&self, chunk: StreamChunk) -> Result<(), ConsumerGone> {
        let sender = self
            .sender
            .as_ref()
            .expect("the sender outlives every send; drop consumes it");
        let outcome = sender.send(chunk).map_err(|_dropped| ConsumerGone);
        self.wake();
        outcome
    }

    /// Fires the registered waker while keeping it in place: a send that
    /// fails (or a burst of chunks) must not cost the next wake, and the
    /// stream overwrites the slot with a fresh waker on each poll.
    fn wake(&self) {
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Drop for ChunkSender {
    fn drop(&mut self) {
        // Close this handle BEFORE waking: `Drop::drop` runs before the
        // struct's fields drop, so a bare `self.wake()` fires while the
        // inner `Sender` is still alive — the woken consumer re-polls,
        // observes `Empty` (not `Disconnected`), parks again, and the
        // later field drop that closes the channel wakes nobody (the lost
        // wakeup). Releasing the handle first makes the last drop observe
        // the close, then the wake lands on a consumer that sees it.
        self.sender.take();
        self.wake();
    }
}

/// The receiving half of one chunk channel: the `futures_core::Stream`
/// the hub drives. Each poll registers the waker before a `try_recv`, so a
/// chunk sent (or the channel close) after a `Pending` return re-wakes the
/// consumer.
struct ChunkStream {
    receiver: Receiver<StreamChunk>,
    waker: Arc<Mutex<Option<Waker>>>,
    closed: bool,
}

impl Stream for ChunkStream {
    type Item = StreamChunk;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<StreamChunk>> {
        let this = self.get_mut();
        if this.closed {
            return Poll::Ready(None);
        }
        // Register before probing: a send that lands between the probe and
        // the park re-wakes this waker instead of being lost.
        *this
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cx.waker().clone());
        match this.receiver.try_recv() {
            Ok(chunk) => Poll::Ready(Some(chunk)),
            Err(TryRecvError::Empty) => Poll::Pending,
            Err(TryRecvError::Disconnected) => {
                this.closed = true;
                Poll::Ready(None)
            }
        }
    }
}

/// Creates one chunk channel: the sender a provider worker feeds and the
/// stream the hub drives.
pub fn chunk_channel() -> (ChunkSender, Pin<Box<dyn Stream<Item = StreamChunk> + Send>>) {
    let (sender, receiver) = channel();
    let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
    let stream = Box::pin(ChunkStream {
        receiver,
        waker: Arc::clone(&waker),
        closed: false,
    });
    (
        ChunkSender {
            sender: Some(sender),
            waker,
        },
        stream,
    )
}

#[cfg(test)]
mod tests {
    use super::chunk_channel;
    use fr_wire::StreamChunk;
    use futures_core::Stream;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};

    /// Counts wakeups so the send/close contract is observable without a
    /// timing window: the parked consumer is represented by the waker
    /// alone (the hub re-polls when the count moves).
    struct CountingWaker {
        wakes: AtomicUsize,
    }

    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.wakes.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn text(value: &str) -> StreamChunk {
        StreamChunk::Known(fr_wire::stream::KnownStreamChunk::TextDelta {
            index: 0,
            text: value.to_owned(),
        })
    }

    fn drained(
        stream: &mut std::pin::Pin<Box<dyn super::Stream<Item = StreamChunk> + Send>>,
        cx: &mut Context<'_>,
    ) -> Vec<StreamChunk> {
        let mut chunks = Vec::new();
        while let Poll::Ready(Some(chunk)) = stream.as_mut().poll_next(cx) {
            chunks.push(chunk);
        }
        chunks
    }

    /// The defect shape: a producer that wakes only at close leaves the
    /// consumer parked through every chunk, so the whole response batches
    /// at settlement. The shared channel must wake on every send, so the
    /// consumer observes each chunk as it is produced.
    #[test]
    fn every_send_wakes_the_parked_consumer() {
        let (sender, mut stream) = chunk_channel();
        let counter = Arc::new(CountingWaker {
            wakes: AtomicUsize::new(0),
        });
        let waker = Waker::from(Arc::clone(&counter));
        let mut cx = Context::from_waker(&waker);
        // Park the consumer: no chunk buffered yet.
        assert!(matches!(stream.as_mut().poll_next(&mut cx), Poll::Pending));

        sender.send(text("a")).expect("consumer alive");
        assert_eq!(
            counter.wakes.load(Ordering::SeqCst),
            1,
            "the first send wakes the parked consumer so it drains immediately"
        );
        // The woken consumer re-polls and drains exactly that one chunk,
        // then parks again — incremental delivery, not a settlement batch.
        assert_eq!(drained(&mut stream, &mut cx), vec![text("a")]);
        assert!(matches!(stream.as_mut().poll_next(&mut cx), Poll::Pending));

        sender.send(text("b")).expect("consumer alive");
        assert_eq!(
            counter.wakes.load(Ordering::SeqCst),
            2,
            "the second send wakes the re-parked consumer again"
        );
        assert_eq!(drained(&mut stream, &mut cx), vec![text("b")]);
    }

    /// Each send wakes exactly once and the close wakes once more, so a
    /// parked consumer observes the disconnect and ends the stream.
    #[test]
    fn chunks_are_delivered_incrementally_then_closed() {
        let (sender, mut stream) = chunk_channel();
        let counter = Arc::new(CountingWaker {
            wakes: AtomicUsize::new(0),
        });
        let waker = Waker::from(Arc::clone(&counter));
        let mut cx = Context::from_waker(&waker);
        assert!(matches!(stream.as_mut().poll_next(&mut cx), Poll::Pending));

        for value in ["a", "b", "c"] {
            sender.send(text(value)).expect("consumer alive");
        }
        assert_eq!(
            counter.wakes.load(Ordering::SeqCst),
            3,
            "each send wakes the parked consumer exactly once"
        );
        drop(sender);
        assert_eq!(
            counter.wakes.load(Ordering::SeqCst),
            4,
            "the close wakes the parked consumer so it observes the disconnect"
        );
        assert_eq!(
            drained(&mut stream, &mut cx),
            vec![text("a"), text("b"), text("c")]
        );
        assert!(matches!(
            stream.as_mut().poll_next(&mut cx),
            Poll::Ready(None)
        ));
    }

    /// The lost-wakeup the batch-at-close fix must not reintroduce. The
    /// final drop must close the channel and then wake. If the drop woke
    /// before releasing the inner sender, a consumer woken by that final
    /// wake would re-poll against a still-live sender, see `Empty`, and
    /// park forever — the provider worker gone yet `done` never flipping
    /// (the gdb-observed hang). The waker here re-polls the stream
    /// synchronously the instant it fires, so the poll sees exactly the
    /// channel state the wake was paired with: `Ready(None)` when the drop
    /// closed first, `Pending` when it woke first.
    #[test]
    fn the_final_drop_closes_before_it_wakes() {
        use std::sync::Mutex as StdMutex;
        use std::sync::atomic::AtomicBool;

        /// The stream shared between the test and the waker: the waker
        /// re-polls it at wake time to observe the state the wake saw.
        struct Shared {
            stream: StdMutex<Pin<Box<dyn Stream<Item = StreamChunk> + Send>>>,
            observed_close: AtomicBool,
            observed_pending: AtomicBool,
        }

        struct Probe(Arc<Shared>);

        impl Wake for Probe {
            fn wake(self: Arc<Self>) {
                // Poll synchronously with a no-op waker so this check does
                // not recurse back into the probe.
                let mut cx = Context::from_waker(Waker::noop());
                let mut stream = self.0.stream.lock().expect("stream lock");
                match stream.as_mut().poll_next(&mut cx) {
                    Poll::Ready(None) => self.0.observed_close.store(true, Ordering::SeqCst),
                    Poll::Pending => self.0.observed_pending.store(true, Ordering::SeqCst),
                    Poll::Ready(Some(_chunk)) => {}
                }
            }
        }

        let (sender, stream) = chunk_channel();
        let shared = Arc::new(Shared {
            stream: StdMutex::new(stream),
            observed_close: AtomicBool::new(false),
            observed_pending: AtomicBool::new(false),
        });
        // Register the probe as the stream's waker: one poll parks the
        // consumer (no chunk buffered) and records the probe waker.
        let probe = Waker::from(Arc::new(Probe(Arc::clone(&shared))));
        let mut cx = Context::from_waker(&probe);
        let parked = shared
            .stream
            .lock()
            .expect("stream lock")
            .as_mut()
            .poll_next(&mut cx);
        assert!(matches!(parked, Poll::Pending));
        // The final drop closes the channel and then wakes; the probe
        // re-polls at wake time and must observe the close.
        drop(sender);
        assert!(
            shared.observed_close.load(Ordering::SeqCst),
            "the drop woke before it closed the channel: the woken poll saw an open (empty) sender and would park forever (lost wakeup)"
        );
        assert!(
            !shared.observed_pending.load(Ordering::SeqCst),
            "the woken poll observed Pending rather than the close"
        );
    }
}

// Rust guideline compliant 2026-11-23
