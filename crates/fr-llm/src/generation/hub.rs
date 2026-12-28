use super::{
    DrainReply, GENERATION_PREFIX, GenerationSource, NOTIFY_COALESCE, Notify, ServiceError,
    transport_error,
};
use crate::adapter::AbortSignal;
use crate::adapter::LlmCallConfig;
use crate::error::LlmError;
use crate::error::TRANSPORT_CODE;
use fr_wire::StreamChunk;
use fr_wire::call_config::Failure;
use fr_wire::call_config::FinishReason;
use fr_wire::call_config::FinishReasonKind;
use fr_wire::stream::KnownStreamChunk;
use futures_core::Stream;
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;

// ---------------------------------------------------------------------------
// The per-generation FIFO and the worker-side stream bridge.
// ---------------------------------------------------------------------------

/// One generation's buffered output: the worker appends, the consumer
/// drains. `done` lands in the same batch as the final chunks.
#[derive(Debug, Default)]
pub(super) struct Fifo {
    pub(super) state: Mutex<FifoState>,
}

#[derive(Debug, Default)]
pub(super) struct FifoState {
    pub(super) chunks: Vec<StreamChunk>,
    pub(super) done: bool,
}

impl Fifo {
    /// Buffers one chunk.
    pub(super) fn push(&self, chunk: StreamChunk) {
        if let Ok(mut state) = self.state.lock() {
            state.chunks.push(chunk);
        }
    }

    /// Marks the terminal settlement.
    pub(super) fn finish(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.done = true;
        }
    }

    /// Takes the buffered batch. The entry itself stays until the
    /// consumer observes `done` (the drain path retires it).
    pub(super) fn take(&self) -> (Vec<StreamChunk>, bool) {
        match self.state.lock() {
            Ok(mut state) => (std::mem::take(&mut state.chunks), state.done),
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                (std::mem::take(&mut state.chunks), state.done)
            }
        }
    }
}

/// The condvar gate a stream's registered waker signals: `wake` sets the
/// flag and notifies, the driver's wait consumes it. The flag is reset
/// before every poll so a wake racing the poll is never lost.
pub(super) struct WakeGate {
    pub(super) notified: Mutex<bool>,
    pub(super) ready: std::sync::Condvar,
}

impl std::task::Wake for WakeGate {
    fn wake(self: Arc<Self>) {
        if let Ok(mut notified) = self.notified.lock() {
            *notified = true;
        }
        self.ready.notify_all();
    }
}

/// Locks the gate's flag, recovering a poisoned lock: the flag is a bool
/// no panic path mutates mid-operation, so recovery is lossless.
pub(super) fn lock_notified(gate: &WakeGate) -> std::sync::MutexGuard<'_, bool> {
    gate.notified
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Drives one boxed stream to completion on the calling worker thread:
/// every chunk goes to `on_chunk`, the terminal settlement to
/// `on_finish`. A `Pending` poll parks on the gate's condvar until the
/// stream's registered waker fires; a stream must wake that waker on
/// every item and on close for chunks to reach the consumer incrementally
/// (the first-party adapters stream through
/// [`crate::chunk_channel::chunk_channel`], whose senders do exactly
/// that).
pub(super) fn drive_stream(
    mut stream: Pin<Box<dyn Stream<Item = StreamChunk> + Send>>,
    mut on_chunk: impl FnMut(StreamChunk),
    on_finish: impl FnOnce(),
) {
    let gate = Arc::new(WakeGate {
        notified: Mutex::new(false),
        ready: std::sync::Condvar::new(),
    });
    let waker = Waker::from(Arc::clone(&gate));
    let mut context = Context::from_waker(&waker);
    loop {
        *lock_notified(&gate) = false;
        match stream.as_mut().poll_next(&mut context) {
            Poll::Ready(Some(chunk)) => on_chunk(chunk),
            Poll::Ready(None) => {
                on_finish();
                return;
            }
            // The flag was armed before the poll; a wake that arrived
            // between the poll and this lock is already visible and the
            // predicate loop re-polls instead of sleeping.
            Poll::Pending => {
                let notified = lock_notified(&gate);
                if !*notified {
                    // The wait releases the lock while parked and regains
                    // it on wake; the guard drops at the arm's end before
                    // the loop re-polls.
                    let _woken = gate
                        .ready
                        .wait_while(notified, |flag| !*flag)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The hub and the service.
// ---------------------------------------------------------------------------

/// One generation the hub tracks until its terminal drain (or shutdown)
/// retires it.
pub(super) struct Generation {
    pub(super) session: Option<String>,
    pub(super) signal: AbortSignal,
    pub(super) fifo: Arc<Fifo>,
    pub(super) worker: Option<std::thread::JoinHandle<()>>,
    /// The prepared binding this generation was dispatched through, keyed
    /// in the service's table. The binding's one-shot gate must survive
    /// until the dispatch decision is final, so the hub drops the table
    /// entry when this generation retires (dsh: the prepared closure and
    /// the stream share one lifetime).
    pub(super) prepared: Option<String>,
}

/// The B2 generation hub: per-generation FIFO buffers behind memory-level
/// service methods. Hosted by the shells through [`GenerationService`].
pub(super) struct GenerationHub {
    pub(super) state: Mutex<HubState>,
    pub(super) notify: Notify,
    pub(super) counter: AtomicU64,
    /// The prepared bindings this hub's generations were dispatched
    /// through (shared with the hosting service). A binding must outlive
    /// its dispatch decision so the dsh one-shot gate keeps answering
    /// verbatim, but it must not outlive the generation: retiring one
    /// (terminal drain, release, shutdown) drops its binding here.
    pub(super) prepared: Arc<Mutex<HashMap<String, Arc<PreparedBinding>>>>,
}

#[derive(Default)]
pub(super) struct HubState {
    pub(super) generations: HashMap<String, Generation>,
    pub(super) retired: Vec<std::thread::JoinHandle<()>>,
    pub(super) stopping: bool,
}

impl GenerationHub {
    pub(super) fn new(
        notify: Notify,
        prepared: Arc<Mutex<HashMap<String, Arc<PreparedBinding>>>>,
    ) -> Self {
        Self {
            state: Mutex::new(HubState::default()),
            notify,
            counter: AtomicU64::new(0),
            prepared,
        }
    }

    /// Runs one stream to completion on a fresh worker thread, appending
    /// every chunk to the generation's FIFO and notifying per append
    /// (the terminal settlement included).
    pub(super) fn spawn(
        &self,
        session: Option<String>,
        signal: AbortSignal,
        prepared: Option<String>,
        lowered: Option<u64>,
        stream: Pin<Box<dyn Stream<Item = StreamChunk> + Send>>,
    ) -> String {
        let generation_id = format!(
            "{GENERATION_PREFIX}{}",
            self.counter.fetch_add(1, Ordering::Relaxed)
        );
        let fifo = Arc::new(Fifo::default());
        let notify = Arc::clone(&self.notify);
        let notified_id = generation_id.clone();
        let notified_session = session.clone();
        let push_fifo = Arc::clone(&fifo);
        let finish_fifo = Arc::clone(&fifo);
        // A panic in the adapter stream or a buffer closure must settle the
        // FIFO with a terminal error; letting the thread die silently would
        // leave the consumer parked on a `done` that never arrives.
        let panic_fifo = Arc::clone(&fifo);
        let panic_notify = Arc::clone(&notify);
        // The worker coalesces chunk notifications; the terminal settlement
        // below always notifies (decision 46: a lost wake is harmless).
        let last_notify = std::cell::Cell::new(
            std::time::Instant::now()
                .checked_sub(NOTIFY_COALESCE)
                .unwrap_or_else(std::time::Instant::now),
        );
        let panic_id = notified_id.clone();
        let panic_session = notified_session.clone();
        let spawned = std::thread::Builder::new()
            .name("fr-llm-generation".to_owned())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    drive_stream(
                        stream,
                        |chunk| {
                            // The runtime stamps the lowered output cap on
                            // the `max-tokens` finish it caused (dsh
                            // `2026-12-23-max-tokens-lowered-cap`).
                            let chunk = crate::output_cap::tag_lowered_cap(
                                consume_fr_error(chunk),
                                lowered,
                            );
                            push_fifo.push(chunk);
                            let now = std::time::Instant::now();
                            if now.duration_since(last_notify.get()) >= NOTIFY_COALESCE {
                                last_notify.set(now);
                                notify(notified_session.as_deref(), &notified_id);
                            }
                        },
                        || {
                            finish_fifo.finish();
                            notify(notified_session.as_deref(), &notified_id);
                        },
                    );
                }));
                if outcome.is_err() {
                    // The normal worker arm maps the internal `fr-error`
                    // record to the loop-facing Finish settlement; the
                    // panic arm must do the same or the consumer sees only
                    // an inert `Other` chunk and never a terminal reason.
                    panic_fifo.push(consume_fr_error(fr_error_chunk(&transport_error(
                        "generation worker panicked",
                    ))));
                    panic_fifo.finish();
                    panic_notify(panic_session.as_deref(), &panic_id);
                }
            });
        match spawned {
            Ok(worker) => {
                let mut state = lock(&self.state);
                state.generations.insert(
                    generation_id.clone(),
                    Generation {
                        session,
                        signal,
                        fifo,
                        worker: Some(worker),
                        prepared,
                    },
                );
            }
            Err(error) => {
                // The worker never started: settle the FIFO with the
                // transport failure so the consumer's drain converges
                // instead of waiting for a batch that never comes.
                fifo.push(fr_error_chunk(&transport_error(&format!(
                    "failed to start generation worker thread: {error}"
                ))));
                fifo.finish();
                let mut state = lock(&self.state);
                state.generations.insert(
                    generation_id.clone(),
                    Generation {
                        session,
                        signal,
                        fifo,
                        worker: None,
                        prepared,
                    },
                );
            }
        }
        generation_id
    }

    /// Pulls one buffered batch. A batch that observes `done` retires the
    /// generation: its worker is joined right here when the thread has
    /// already exited (the normal case — the terminal append happens
    /// before this drain), so the hub never accumulates finished handle
    /// records; a worker still unwinding joins at `shutdown`.
    pub(super) fn drain(&self, generation_id: &str) -> Result<DrainReply, ServiceError> {
        let mut state = lock(&self.state);
        let Some(generation) = state.generations.get_mut(generation_id) else {
            return Err(ServiceError::Text(format!(
                "unknown generation \"{generation_id}\""
            )));
        };
        let (chunks, done) = generation.fifo.take();
        let session = generation.session.clone();
        let mut released = None;
        if done && let Some(generation) = state.generations.remove(generation_id) {
            released = generation.prepared;
            if let Some(worker) = generation.worker {
                state.retired.push(worker);
            }
        }
        drop(state);
        self.forget_binding(released.as_deref());
        self.reap_finished();
        Ok(DrainReply {
            session_id: session,
            generation_id: generation_id.to_owned(),
            chunks,
            done,
        })
    }

    /// Flags one generation cancelled (best effort: unknown and settled
    /// ids are no-ops, matching the loop's best-effort abort).
    pub(super) fn abort(&self, generation_id: &str) {
        let state = lock(&self.state);
        if let Some(generation) = state.generations.get(generation_id) {
            generation.signal.abort();
        }
    }

    /// Discards one generation without a terminal drain: the consumer has
    /// given up on the stream, so the buffered chunks and the session
    /// marker go with the entry (the dsh reference's garbage collection —
    /// a caller that drops the stream leaves nothing behind).
    ///
    /// The worker is flagged cancelled first (it may still be pushing) and
    /// joined outside the lock, so a worker parked mid-append converges.
    /// Unknown and already-retired ids are no-ops.
    pub(super) fn release(&self, generation_id: &str) {
        let (worker, prepared) = {
            let mut state = lock(&self.state);
            match state.generations.remove(generation_id) {
                Some(generation) => {
                    generation.signal.abort();
                    (generation.worker, generation.prepared)
                }
                None => (None, None),
            }
        };
        self.forget_binding(prepared.as_deref());
        if let Some(worker) = worker {
            lock(&self.state).retired.push(worker);
        }
        self.reap_finished();
    }

    /// Joins the retired workers that have already exited, keeping the
    /// handle list bounded by genuinely running threads. The join runs
    /// outside the hub lock; a handle that is still running stays parked
    /// for `shutdown` (the unbounded join by adjudication).
    pub(super) fn reap_finished(&self) {
        let finished: Vec<std::thread::JoinHandle<()>> = {
            let mut state = lock(&self.state);
            let mut running = Vec::with_capacity(state.retired.len());
            let mut finished = Vec::new();
            for worker in state.retired.drain(..) {
                if worker.is_finished() {
                    finished.push(worker);
                } else {
                    running.push(worker);
                }
            }
            state.retired = running;
            finished
        };
        for worker in finished {
            // A worker that panicked already finished its accounting; the
            // join result is diagnostic only.
            drop(worker.join());
        }
    }

    /// Drops one retired generation's prepared binding (the one-shot gate
    /// has served its purpose once the generation is gone; the dsh
    /// reference drops the prepared closure with the stream).
    pub(super) fn forget_binding(&self, prepared: Option<&str>) {
        let Some(prepared) = prepared else {
            return;
        };
        lock(&self.prepared).remove(prepared);
    }

    /// Flags every live generation cancelled without joining anything:
    /// the abort-relay callback rail the channel proxies register fires
    /// here, so the proxies converge and exit before their owner joins
    /// them (the teardown order: cancel, join proxies, then
    /// [`Self::shutdown`]).
    pub(super) fn cancel_all(&self) {
        let state = lock(&self.state);
        for generation in state.generations.values() {
            generation.signal.abort();
        }
    }

    /// Stops new generations, flags every live one cancelled, and joins
    /// every worker (live and retired). The join is unbounded by
    /// adjudication (Q84-B2: detaching races the vtable-lifetime UB; the
    /// adapters' watchdogs and timeouts settle stuck flows themselves).
    pub(super) fn shutdown(&self) {
        let mut state = lock(&self.state);
        state.stopping = true;
        let mut handles = std::mem::take(&mut state.retired);
        let mut bindings: Vec<String> = Vec::new();
        for (_, generation) in state.generations.drain() {
            generation.signal.abort();
            bindings.extend(generation.prepared);
            if let Some(worker) = generation.worker {
                handles.push(worker);
            }
        }
        drop(state);
        if !bindings.is_empty() {
            let mut prepared = lock(&self.prepared);
            for binding in bindings {
                prepared.remove(&binding);
            }
        }
        for handle in handles {
            // A worker that panicked already finished its accounting; the
            // join result is diagnostic only.
            drop(handle.join());
        }
    }

    /// Whether the hub stopped accepting generations.
    pub(super) fn is_stopping(&self) -> bool {
        lock(&self.state).stopping
    }
}

/// Locks a hub mutex, recovering a poisoned lock: the guarded state is
/// plain data whose invariants no panic path breaks mid-operation.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Builds the adapter-private terminal failure record (Q73-A verbatim:
/// `{"type":"fr-error","message":...,"code":...}`) for a worker that
/// never started.
pub(super) fn fr_error_chunk(error: &LlmError) -> StreamChunk {
    let failure = error.failure();
    let mut record = serde_json::Map::new();
    record.insert(
        "type".to_owned(),
        serde_json::Value::String("fr-error".to_owned()),
    );
    record.insert(
        "message".to_owned(),
        serde_json::Value::String(failure.message.clone()),
    );
    record.insert(
        "code".to_owned(),
        serde_json::Value::String(failure.code.clone()),
    );
    StreamChunk::Other(record)
}

/// Consumes one adapter-private `fr-error` record into the loop-facing
/// error settlement (the Q73-A consumption mapping: the adapters keep
/// the full `Result` channel internally and surface a held error as a
/// terminal `{"type":"fr-error", ...}` record before terminating; the
/// runtime maps it to the `finish(kind error)` settlement the consumers
/// already classify). Every other chunk passes through unchanged.
#[must_use]
pub(super) fn consume_fr_error(chunk: StreamChunk) -> StreamChunk {
    let StreamChunk::Other(ref object) = chunk else {
        return chunk;
    };
    let is_fr_error = object
        .get("type")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|kind| kind == "fr-error");
    if !is_fr_error {
        return chunk;
    }
    let message = object
        .get("message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("provider stream failed")
        .to_owned();
    let code = object
        .get("code")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(TRANSPORT_CODE)
        .to_owned();
    StreamChunk::Known(KnownStreamChunk::Finish {
        reason: FinishReason::Known(FinishReasonKind::Error {
            failure: Failure {
                message,
                code,
                status: object
                    .get("status")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|status| u16::try_from(status).ok()),
                provider_retry_after_ms: object
                    .get("providerRetryAfterMs")
                    .and_then(serde_json::Value::as_u64),
                request_id: None,
                offload_images: None,
                trace_id: None,
            },
        }),
        replay_state: None,
        request_id: None,
        trace_id: None,
    })
}

/// One prepared-call binding (dsh `PreparedLlmCall`'s one-shot dispatch
/// gates, service-side): the registration snapshot travels with the
/// binding, exactly as dsh captures it in the prepared closure.
pub(super) struct PreparedBinding {
    pub(super) source: Arc<dyn GenerationSource>,
    pub(super) config: LlmCallConfig,
    pub(super) dispatched: AtomicBool,
}

/// The registry size for the Debug face (a poisoned lock still reports).
pub(super) fn map_len<V>(map: &Mutex<HashMap<String, V>>) -> usize {
    map.lock().map_or(0, |entries| entries.len())
}
