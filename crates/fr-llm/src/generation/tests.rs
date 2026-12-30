/// Test double for the host side of `dispatch` (D32): no fr test drives an
/// outbound dispatch, so any surprise call fails loudly.
#[cfg(test)]
const unsafe extern "C" fn noop_dispatch(
    _host: *mut std::ffi::c_void,
    _event: *const u8,
    _event_len: usize,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}
use super::GenerationSource;
use super::{
    AbortRequest, AdapterSource, BeginReply, BeginRequest, BeginRequestRef, CHUNK_READY_EVENT,
    DrainReply, DrainRequest, EmitVtable, GenerateOptions, GenerationService, METHOD_ABORT,
    METHOD_BEGIN, METHOD_DRAIN, METHOD_FILE_REQUEST_TEXT, METHOD_IMAGE_REQUEST_PRICING,
    METHOD_LIST_MODELS, METHOD_LIST_PROVIDERS, METHOD_RESOLVE_MODEL_INFO, Notify, PreparedRecord,
    ServiceError, WireGenerateOptions, WireGenerateOptionsRef, WireModelInfo, serve,
};
use super::{DEFAULT_RETRYABLE_CODES, WireBackoff, WireRetryPolicy, from_wire_retry_policy};
use crate::adapter::{
    AbortSignal, LlmAdapter, LlmCallConfig, LlmModelInfo, ModelContext, ModelModality,
    ModelReasoningInfo, PreparedAdapterCall, ProviderInfo, RequestMessage, ResolvedModelInfo,
};
use crate::retry_policy::{Backoff, RetryPolicy};
use dougong_abi::{HostExports, STATUS_OK};
use fr_wire::call_config::{FinishReason, FinishReasonKind};
use fr_wire::{CallControls, StreamChunk};
use futures_core::Stream;
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread::sleep;
use std::time::Duration;

fn text(text: &str) -> StreamChunk {
    StreamChunk::Known(fr_wire::stream::KnownStreamChunk::TextDelta {
        index: 0,
        text: text.to_owned(),
    })
}

fn finish() -> StreamChunk {
    StreamChunk::Known(fr_wire::stream::KnownStreamChunk::Finish {
        reason: FinishReason::Known(FinishReasonKind::Stop),
        replay_state: None,
        request_id: None,
        trace_id: None,
    })
}

/// A stream that yields its chunks immediately (every poll Ready).
struct LoadedStream {
    chunks: VecDeque<StreamChunk>,
}

impl Stream for LoadedStream {
    type Item = StreamChunk;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<StreamChunk>> {
        Poll::Ready(self.chunks.pop_front())
    }
}

fn loaded(chunks: Vec<StreamChunk>) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
    Box::pin(LoadedStream {
        chunks: chunks.into(),
    })
}

/// The channel-backed interactive stream, backed by the real
/// [`crate::chunk_channel::chunk_channel`] the production senders use:
/// the test no longer hand-rolls a per-chunk-waking double that hid the
/// batch-at-close defect from the hub tests. Any change to the send
/// contract now moves both the tests and the providers together.
fn channel_stream() -> (
    crate::chunk_channel::ChunkSender,
    Pin<Box<dyn Stream<Item = StreamChunk> + Send>>,
) {
    crate::chunk_channel::chunk_channel()
}

fn wake(waker: &Arc<Mutex<Option<Waker>>>) {
    if let Ok(mut slot) = waker.lock()
        && let Some(waker) = slot.take()
    {
        waker.wake();
    }
}

/// A stream that ends only when the request's abort signal fires (a
/// ticker thread re-wakes the registered waker so the drive loop
/// re-polls after the flag lands; the real adapters' worker threads
/// play this role).
struct AbortWatchStream {
    signal: AbortSignal,
    waker: Arc<Mutex<Option<Waker>>>,
    done: bool,
}

impl Stream for AbortWatchStream {
    type Item = StreamChunk;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<StreamChunk>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        if this.signal.is_aborted() {
            this.done = true;
            return Poll::Ready(Some(finish()));
        }
        if let Ok(mut slot) = this.waker.lock() {
            *slot = Some(cx.waker().clone());
        }
        Poll::Pending
    }
}

/// A source whose streams the test scripts through senders.
struct ScriptSource {
    streams: Mutex<Vec<Pin<Box<dyn Stream<Item = StreamChunk> + Send>>>>,
}

impl ScriptSource {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            streams: Mutex::new(Vec::new()),
        })
    }

    fn push(&self, stream: Pin<Box<dyn Stream<Item = StreamChunk> + Send>>) {
        self.streams.lock().expect("stream queue").push(stream);
    }
}

impl super::GenerationSource for ScriptSource {
    fn prepare(
        &self,
        config: &LlmCallConfig,
    ) -> Result<(PreparedRecord, LlmCallConfig), crate::error::LlmError> {
        Ok((
            PreparedRecord {
                model: model_info(),
                adapter_defaults: None,
                retry_policy: None,
            },
            config.clone(),
        ))
    }

    fn stream(&self, _options: GenerateOptions) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
        self.streams
            .lock()
            .expect("stream queue")
            .pop()
            .expect("scripted stream is queued")
    }
}

fn model_info() -> ResolvedModelInfo {
    ResolvedModelInfo {
        provider: "p".to_owned(),
        id: "m".to_owned(),
        name: "m".to_owned(),
        context: Some(ModelContext {
            context_window: 128,
        }),
        ..ResolvedModelInfo::default()
    }
}

fn request() -> GenerateOptions {
    GenerateOptions {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        reasoning_effort: None,
        messages: Vec::new(),
        system: None,
        tools: None,
        tool_history: None,
        temperature: None,
        max_tokens: None,
        stop: None,
        signal: None,
        session_id: None,
        purpose: None,
    }
}

/// Polls `drain` until the terminal batch lands (bounded; the
/// non-blocking face means tests drive the settle loop the loop
/// thread parks through).
fn drain_until_done(service: &GenerationService, id: &str) -> DrainReply {
    let mut chunks = Vec::new();
    for _ in 0..500 {
        let batch = service.drain(id).expect("drain in settle loop");
        chunks.extend(batch.chunks);
        if batch.done {
            return DrainReply {
                session_id: batch.session_id,
                generation_id: batch.generation_id,
                chunks,
                done: true,
            };
        }
        sleep(Duration::from_millis(2));
    }
    panic!("generation did not settle within the test budget");
}

/// The notification log: `(session, generation)` per append.
type NotifyLog = Arc<Mutex<Vec<(Option<String>, String)>>>;

fn recording_notify() -> (Notify, NotifyLog) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&log);
    let notify: Notify = Arc::new(move |session: Option<&str>, generation: &str| {
        sink.lock()
            .expect("notify log")
            .push((session.map(str::to_owned), generation.to_owned()));
    });
    (notify, log)
}

/// The Q73-A consumption mapping: an adapter-held error surfaces as a
/// terminal `fr-error` record; the runtime maps it to the
/// `finish(kind error)` settlement with the record's message and code.
#[test]
fn fr_error_chunk_maps_to_llm_error() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    let (sender, stream) = channel_stream();
    source.push(stream);
    service.register_source("p", source);

    let _ = sender.send(StreamChunk::Other({
        let mut record = serde_json::Map::new();
        record.insert(
            "type".to_owned(),
            serde_json::Value::String("fr-error".to_owned()),
        );
        record.insert(
            "message".to_owned(),
            serde_json::Value::String("upstream exploded".to_owned()),
        );
        record.insert(
            "code".to_owned(),
            serde_json::Value::String("SERVER".to_owned()),
        );
        record
    }));
    drop(sender);
    let id = service.begin(request(), None).expect("begin");
    let reply = drain_until_done(&service, &id);
    assert_eq!(reply.chunks.len(), 1, "the record maps one-to-one");
    let fr_wire::StreamChunk::Known(fr_wire::stream::KnownStreamChunk::Finish {
        reason,
        replay_state,
        ..
    }) = &reply.chunks[0]
    else {
        panic!(
            "expected the mapped error finish, got {:?}",
            reply.chunks[0]
        );
    };
    assert!(replay_state.is_none());
    match reason {
        FinishReason::Known(FinishReasonKind::Error { failure }) => {
            assert_eq!(failure.message, "upstream exploded");
            assert_eq!(failure.code, "SERVER");
        }
        other => panic!("expected the error finish reason, got {other:?}"),
    }
}

/// begin/drain round trip: batches keep delivery order, the terminal
/// batch carries `done`, and the drained generation retires (a later
/// drain is an unknown id).
#[test]
fn begin_drain_round_trips_in_order() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    let (sender, stream) = channel_stream();
    source.push(stream);
    service.register_source("p", source);

    let id = service.begin(request(), None).expect("begin");
    // A drain before any chunk lands answers an empty, not-done batch
    // (notification loss tolerance: the consumer polls freely).
    let first = service.drain(&id).expect("drain before chunks");
    assert_eq!(first.chunks, Vec::<StreamChunk>::new());
    assert!(!first.done);

    let _ = sender.send(text("a"));
    let _ = sender.send(text("b"));
    let _ = sender.send(finish());
    drop(sender);
    let batch = drain_until_done(&service, &id);
    assert_eq!(
        batch.chunks,
        vec![text("a"), text("b"), finish()],
        "terminal batch carries the settlement chunk and done"
    );
    let error = service.drain(&id).expect_err("retired generation");
    assert!(matches!(error, ServiceError::Text(ref text) if text.contains("unknown generation")));
}

/// Appends inside the coalescing window share one notification; the
/// terminal settlement always emits its own (decision 46: loss is
/// harmless, the drain still returns every chunk in order).
#[test]
fn notifications_coalesce_and_the_settlement_always_fires() {
    let (notify, log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    source.push(loaded(vec![text("a"), text("b"), finish()]));
    service.register_source("p", source);

    let id = service.begin(request(), None).expect("begin");
    sleep(Duration::from_millis(20));
    let batch = service.drain(&id).expect("drain");
    assert!(batch.done);
    drop(service);
    let (count, all_for_generation) = {
        let log = log.lock().expect("notify log");
        (
            log.len(),
            log.iter().all(|(_, generation)| generation == &id),
        )
    };
    assert_eq!(
        count, 2,
        "one leading notification for the burst plus the settlement"
    );
    assert!(all_for_generation);
}

/// The wire carries no signal: the hub mints one and the source sees
/// it in the request (abort drives the adapter's own settlement).
/// A source capturing the request's abort signal and ending only on
/// it (the ticker thread re-wakes the stream's registered waker; the
/// real adapters' worker threads play this role).
struct WatchingSource {
    seen: Arc<Mutex<Option<AbortSignal>>>,
}

impl super::GenerationSource for WatchingSource {
    fn prepare(
        &self,
        config: &LlmCallConfig,
    ) -> Result<(PreparedRecord, LlmCallConfig), crate::error::LlmError> {
        Ok((
            PreparedRecord {
                model: ResolvedModelInfo::default(),
                adapter_defaults: None,
                retry_policy: None,
            },
            config.clone(),
        ))
    }
    fn stream(&self, options: GenerateOptions) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
        let signal = options.signal.expect("hub injected a signal");
        *self.seen.lock().expect("seen") = Some(signal.clone());
        let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let ticker_waker = Arc::clone(&waker);
        let thread_signal = signal.clone();
        std::thread::spawn(move || {
            loop {
                if thread_signal.is_aborted() {
                    wake(&ticker_waker);
                    return;
                }
                sleep(Duration::from_millis(2));
            }
        });
        Box::pin(AbortWatchStream {
            signal,
            waker,
            done: false,
        })
    }
}

#[test]
fn abort_flags_the_signal_the_source_observes() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let seen = Arc::new(Mutex::new(None::<AbortSignal>));
    service.register_source(
        "p",
        Arc::new(WatchingSource {
            seen: Arc::clone(&seen),
        }),
    );

    let id = service.begin(request(), None).expect("begin");
    service.abort(&id);
    service.abort("gen-unknown");
    let batch = drain_until_done(&service, &id);
    assert!(batch.done);
    assert_eq!(batch.chunks, vec![finish()]);
    let observed = seen.lock().expect("seen").clone();
    assert!(observed.expect("signal observed").is_aborted());
}

/// Shutdown cancels every live generation, joins the workers, and
/// refuses new ones.
#[test]
fn shutdown_cancels_and_joins_and_refuses() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    let (sender, stream) = channel_stream();
    source.push(stream);
    service.register_source("p", source);
    let id = service.begin(request(), None).expect("begin");
    drop(sender);

    service.shutdown();
    let error = service.begin(request(), None).expect_err("stopped service");
    assert!(matches!(error, ServiceError::Text(ref text) if text.contains("shutting down")));
    // Shutdown is final: the generation entries retire with the join
    // (a host makes no service calls after teardown returns).
    let error = service.drain(&id).expect_err("retired at shutdown");
    assert!(matches!(error, ServiceError::Text(ref text) if text.contains("unknown generation")));
}

/// The prepared table is bounded by the dispatch window: a binding is
/// dropped when its generation retires, so a long session never grows
/// the table (the dsh reference drops the prepared closure with the
/// stream).
#[test]
fn prepared_bindings_retire_with_their_generations() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    source.push(loaded(vec![finish()]));
    source.push(loaded(vec![finish()]));
    service.register_source("p", source);

    let config = LlmCallConfig {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        controls: CallControls::default(),
        agent_loop: false,
    };
    for _ in 0..2 {
        let (prepared_id, _record, _resolved) = service.prepare_call(&config).expect("prepare");
        assert_eq!(prepared_table_len(&service), 1, "one in-flight binding");
        let id = service
            .begin(request(), Some(&prepared_id))
            .expect("dispatch");
        let batch = drain_until_done(&service, &id);
        assert!(batch.done);
        assert_eq!(
            prepared_table_len(&service),
            0,
            "the settled generation releases its binding"
        );
    }
}

/// A consumer that gives up on a stream discards it: the entry, its
/// buffered chunks, and its prepared binding all go, so nothing waits
/// for a drain that never comes.
#[test]
fn release_discards_a_generation_the_consumer_abandoned() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    let (sender, stream) = channel_stream();
    source.push(stream);
    service.register_source("p", source);

    let config = LlmCallConfig {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        controls: CallControls::default(),
        agent_loop: false,
    };
    let (prepared_id, _record, _resolved) = service.prepare_call(&config).expect("prepare");
    let id = service
        .begin(request(), Some(&prepared_id))
        .expect("dispatch");
    let _ = sender.send(text("partial"));
    sleep(Duration::from_millis(20));
    let first = service.drain(&id).expect("drain the prefix");
    assert_eq!(first.chunks, vec![text("partial")]);
    assert!(!first.done);

    service.release(&id);
    service.release(&id);
    let error = service.drain(&id).expect_err("released generation");
    assert!(matches!(error, ServiceError::Text(ref text) if text.contains("unknown generation")));
    assert_eq!(prepared_table_len(&service), 0, "release drops the binding");
}

/// A terminal drain joins the worker record instead of parking the
/// handle until shutdown, so a long session keeps no finished handle.
#[test]
fn a_terminal_drain_reaps_the_finished_worker_record() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    source.push(loaded(vec![finish()]));
    service.register_source("p", source);

    let id = service.begin(request(), None).expect("begin");
    let batch = drain_until_done(&service, &id);
    assert!(batch.done);
    // The worker appended the terminal before this drain observed it,
    // so the handle is already reapable; allow the short unwind window
    // for the thread to reach its exit.
    for _ in 0..100 {
        if retired_worker_count(&service) == 0 {
            return;
        }
        sleep(Duration::from_millis(2));
    }
    panic!("the finished worker record never left the retired list");
}

/// The hub's prepared table length (the white-box probe the three
/// retirement tests share).
fn prepared_table_len(service: &GenerationService) -> usize {
    super::lock(&service.prepared).len()
}

/// The hub's parked worker-handle count.
fn retired_worker_count(service: &GenerationService) -> usize {
    super::lock(&service.hub.state).retired.len()
}

/// The prepared-call gates verbatim: second dispatch refuses, a
/// config drift refuses and leaves the binding consumable for a
/// matching request.
#[test]
fn prepared_gates_match_dsh_verbatim() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    source.push(loaded(vec![finish()]));
    source.push(loaded(vec![finish()]));
    service.register_source("p", source);

    let config = LlmCallConfig {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        controls: CallControls::default(),
        agent_loop: false,
    };
    let (prepared_id, _record, _resolved) = service.prepare_call(&config).expect("prepare");

    let drifted = GenerateOptions {
        temperature: Some(0.5),
        ..request()
    };
    let error = service
        .begin(drifted, Some(&prepared_id))
        .expect_err("config drift");
    assert!(
        matches!(error, ServiceError::Llm(ref failure) if failure.message()
            == "prepared LLM call config changed before adapter dispatch")
    );

    let id = service
        .begin(request(), Some(&prepared_id))
        .expect("matching dispatch");

    // The one-shot gate belongs to the dispatch window: while the
    // generation runs, the caller still holds the handle and a second
    // dispatch answers the dsh message verbatim.
    let error = service
        .begin(request(), Some(&prepared_id))
        .expect_err("second dispatch");
    assert!(
        matches!(error, ServiceError::Llm(ref failure) if failure.message()
            == "a prepared LLM call can only be dispatched once")
    );

    let batch = drain_until_done(&service, &id);
    assert!(batch.done);

    let error = service
        .begin(request(), Some("prep-unknown"))
        .expect_err("unknown binding");
    assert!(matches!(error, ServiceError::Text(_)));
}

/// The unregistered route refuses with the dsh message and code.
#[test]
fn unregistered_route_refuses_no_adapter() {
    let service = GenerationService::new(super::quiet_notify());
    let error = service
        .prepare_call(&LlmCallConfig {
            provider: "missing".to_owned(),
            model: "m".to_owned(),
            controls: CallControls::default(),
            agent_loop: false,
        })
        .expect_err("no source");
    assert_eq!(error.code(), "NO_ADAPTER");
    assert_eq!(
        error.message(),
        "no adapter registered for provider \"missing\""
    );

    let mut options = request();
    options.provider = "missing".to_owned();
    let error = service.begin(options, None).expect_err("bare begin");
    assert!(matches!(error, ServiceError::Llm(ref failure) if failure.code() == "NO_ADAPTER"));
}

/// The serve dispatch round-trips the JSON contracts of the trio.
#[test]
fn serve_round_trips_the_trio_contracts() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let source = ScriptSource::new();
    source.push(loaded(vec![text("a"), finish()]));
    service.register_source("p", source);

    let begin = serde_json::to_vec(&BeginRequest {
        request: WireGenerateOptions::from(request()),
        prepared_id: None,
    })
    .expect("encode begin");
    let reply: BeginReply =
        serde_json::from_slice(&serve(&service, METHOD_BEGIN, &begin).expect("serve begin"))
            .expect("decode begin reply");
    assert!(reply.generation_id.starts_with("gen-"));

    let drain = serde_json::to_vec(&DrainRequest {
        generation_id: reply.generation_id.clone(),
    })
    .expect("encode drain");
    sleep(Duration::from_millis(20));
    let batch: DrainReply =
        serde_json::from_slice(&serve(&service, METHOD_DRAIN, &drain).expect("serve drain"))
            .expect("decode drain reply");
    assert!(batch.done);
    assert_eq!(batch.generation_id, reply.generation_id);
    assert_eq!(batch.chunks.len(), 2);

    let abort = serde_json::to_vec(&AbortRequest {
        generation_id: reply.generation_id,
    })
    .expect("encode abort");
    let body = serve(&service, METHOD_ABORT, &abort).expect("serve abort");
    assert_eq!(body, b"{}");

    let error = serve(&service, 99, b"{}").expect_err("unknown method");
    assert!(
        matches!(error, ServiceError::Text(ref text) if text.contains("unknown llm service method 99"))
    );
    let error = serve(&service, METHOD_BEGIN, b"not json").expect_err("malformed payload");
    assert!(
        matches!(error, ServiceError::Text(ref text) if text.contains("invalid method 3 payload"))
    );
}

/// The llm-shaped failure surfaces as the Llm arm (the shell wraps it
/// as `{"llmError": ...}`).
#[test]
fn serve_surfaces_llm_failures_on_the_llm_arm() {
    let service = GenerationService::new(super::quiet_notify());
    let begin = serde_json::to_vec(&BeginRequest {
        request: WireGenerateOptions {
            provider: "missing".to_owned(),
            model: "m".to_owned(),
            reasoning_effort: None,
            messages: Vec::new(),
            system: None,
            tools: None,
            tool_history: None,
            temperature: None,
            max_tokens: None,
            stop: None,
            session_id: None,
            purpose: None,
        },
        prepared_id: None,
    })
    .expect("encode begin");
    let error = serve(&service, METHOD_BEGIN, &begin).expect_err("unregistered route");
    assert!(matches!(error, ServiceError::Llm(ref failure) if failure.code() == "NO_ADAPTER"));
}

/// The emit vtable publishes the chunk-ready payload through the
/// copied `HostExports` emit entry.
#[test]
fn emit_vtable_publishes_chunk_ready() {
    // The emit entry is a plain fn: the log travels through the host
    // handle, the FakeSession pattern (session_client.rs judgment).
    type EmitLog = Mutex<Vec<(String, Vec<u8>)>>;
    unsafe extern "C" fn recording_emit(
        host: *mut std::ffi::c_void,
        event: *const u8,
        event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the handle aliases the test-owned log for this call.
        let log = unsafe { &*(host.cast::<EmitLog>()) };
        // SAFETY: the vtable contract passes valid readable slices for
        // this call.
        let event = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(event, event_len)).into_owned()
        };
        // SAFETY: same per-call validity.
        let payload = unsafe { fr_host_link::read_host_slice(payload, payload_len) }.to_vec();
        log.lock().expect("emit log").push((event, payload));
        STATUS_OK
    }
    let seen: Arc<EmitLog> = Arc::new(Mutex::new(Vec::new()));
    let handle: *const EmitLog = Arc::into_raw(Arc::clone(&seen));
    let vtable = EmitVtable::new(HostExports {
        host_handle: handle.cast_mut().cast::<std::ffi::c_void>(),
        require: unreachable_require,
        emit: recording_emit,
        grant: unreachable_grant,
        dispatch: noop_dispatch,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    vtable.notify_seam()(Some("s1"), "gen-0");
    {
        let log = seen.lock().expect("emit log");
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].0, CHUNK_READY_EVENT);
        assert_eq!(
            String::from_utf8_lossy(&log[0].1),
            "{\"sessionId\":\"s1\",\"generationId\":\"gen-0\"}"
        );
    }
    vtable.notify_seam_for_service(CHUNK_READY_EVENT, "llm-deepseek")(Some("s1"), "gen-0");
    let log = seen.lock().expect("emit log");
    assert_eq!(log.len(), 2);
    assert_eq!(
        String::from_utf8_lossy(&log[1].1),
        "{\"sessionId\":\"s1\",\"service\":\"llm-deepseek\",\"generationId\":\"gen-0\"}"
    );
}

unsafe extern "C" fn unreachable_grant(
    _host: *mut std::ffi::c_void,
    _target: *const u8,
    _target_len: usize,
    _granted: *const u8,
    _granted_len: usize,
) -> i32 {
    panic!("grant is not part of this test's surface")
}

unsafe extern "C" fn unreachable_require(
    _host: *mut std::ffi::c_void,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
    _in_data: *const u8,
    _in_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    panic!("emit vtable never requires");
}

/// The [`GenerateOptions`] wire face drops the signal and keeps every
/// other field (round-trip identity).
#[test]
fn generate_options_wire_round_trips_without_signal() {
    let options = GenerateOptions {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        reasoning_effort: None,
        messages: vec![
            RequestMessage::Durable(fr_wire::Message::Known(Box::new(
                fr_wire::KnownMessage::User {
                    id: fr_wire::MessageId::new("msg-1"),
                    content: vec![fr_wire::ContentBlock::Known(
                        fr_wire::KnownContentBlock::Text {
                            text: "hello".to_owned(),
                        },
                    )],
                    source: fr_wire::MessageSource::Known(fr_wire::KnownMessageSource::User {
                        extra: serde_json::Map::default(),
                    }),
                    extra: serde_json::Map::default(),
                },
            ))),
            RequestMessage::UserInput {
                content: Vec::new(),
            },
        ],
        system: Some("system".to_owned()),
        tools: None,
        tool_history: None,
        temperature: Some(0.25),
        max_tokens: Some(64),
        stop: Some(vec!["\n".to_owned()]),
        signal: Some(AbortSignal::new()),
        session_id: Some(fr_wire::SessionId::new("s1")),
        purpose: Some("compaction".to_owned()),
    };
    let wire = WireGenerateOptions::from(options.clone());
    let owned_begin = BeginRequest {
        request: wire.clone(),
        prepared_id: Some("prep-1".to_owned()),
    };
    let borrowed_begin = BeginRequestRef {
        request: WireGenerateOptionsRef::from_options(&options),
        prepared_id: Some("prep-1"),
    };
    assert_eq!(
        serde_json::to_vec(&owned_begin).expect("owned begin json"),
        serde_json::to_vec(&borrowed_begin).expect("borrowed begin json"),
        "the borrowed request face is byte-identical on the wire"
    );
    assert_eq!(
        serde_json::to_value(&wire).expect("wire json")["sessionId"],
        "s1"
    );
    let back = GenerateOptions::from(wire);
    assert_eq!(back.provider, options.provider);
    assert_eq!(back.messages.len(), 2);
    assert_eq!(back.purpose, options.purpose);
    assert!(
        back.signal.is_none(),
        "the wire face never carries a signal"
    );
}

/// The model-info wire face round-trips the metadata the loop's
/// header derivation consumes.
#[test]
fn model_info_wire_round_trips() {
    let model = ResolvedModelInfo {
        provider: "p".to_owned(),
        id: "m".to_owned(),
        name: "Model".to_owned(),
        description: Some("desc".to_owned()),
        input_modalities: Some(vec![crate::adapter::ModelModality::Text]),
        context: Some(ModelContext {
            context_window: 128,
        }),
        default_max_tokens: Some(4096),
        reasoning: Some(ModelReasoningInfo {
            efforts: Vec::new(),
            default_effort: Some(fr_wire::ReasoningEffortId::new("high")),
        }),
        system_prompt_update: None,
        tool_update: None,
    };
    let wire = WireModelInfo::from(&model);
    let json = serde_json::to_value(&wire).expect("wire json");
    assert_eq!(json["defaultMaxTokens"], 4096);
    assert_eq!(json["context"]["contextWindow"], 128);
    let back = ResolvedModelInfo::from(wire);
    assert_eq!(back, model);
}

/// The resolve-model-info face serves the exact-route metadata
/// through the registered source and refuses an unregistered route
/// with the dsh `NO_ADAPTER` text (the Q16b-1A route-gate seam).
#[test]
fn resolve_model_info_serves_the_registered_route() {
    struct ImageAdapter;
    impl LlmAdapter for ImageAdapter {
        fn stream(
            &self,
            _options: GenerateOptions,
        ) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
            loaded(vec![finish()])
        }

        fn prepare_call(
            self: &Arc<Self>,
            provider: &str,
            model: &str,
        ) -> impl Future<Output = PreparedAdapterCall> {
            std::future::ready(PreparedAdapterCall::new(
                ResolvedModelInfo {
                    provider: provider.to_owned(),
                    id: model.to_owned(),
                    name: model.to_owned(),
                    input_modalities: Some(vec![ModelModality::Text, ModelModality::Image]),
                    ..ResolvedModelInfo::default()
                },
                LlmCallConfig {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    controls: CallControls::default(),
                    agent_loop: false,
                },
                Arc::new(|_options| loaded(vec![finish()])),
            ))
        }
    }
    let service = GenerationService::new(crate::generation::quiet_notify());
    service.register_source(
        "vision",
        Arc::new(AdapterSource::new(Arc::new(ImageAdapter))),
    );
    let payload = serde_json::to_vec(&serde_json::json!({
        "provider": "vision",
        "model": "vl",
    }))
    .expect("encodes");
    let reply = serve(&service, METHOD_RESOLVE_MODEL_INFO, &payload).expect("resolves");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["provider"], "vision");
    assert_eq!(
        parsed["inputModalities"],
        serde_json::json!(["text", "image"])
    );
    // The unregistered route refuses with the dsh index.ts:1018 text.
    let payload = serde_json::to_vec(&serde_json::json!({
        "provider": "missing",
        "model": "m",
    }))
    .expect("encodes");
    let error = serve(&service, METHOD_RESOLVE_MODEL_INFO, &payload)
        .expect_err("unregistered route refuses");
    match error {
        ServiceError::Llm(failure) => {
            assert_eq!(failure.code(), "NO_ADAPTER");
            assert_eq!(
                failure.message(),
                "no adapter registered for provider \"missing\""
            );
        }
        ServiceError::Text(_) => panic!("expected the llm failure"),
    }
}

/// The token-meter's route-pricing face: a pricing-declaring adapter
/// prices the ordered occurrences, and an unregistered route answers
/// `null` prices (the dsh soft-get keeps the fixed heuristic instead
/// of failing).
#[test]
fn image_request_pricing_prices_and_answers_null_without_a_route() {
    struct VisionPricing;
    impl crate::adapter::ImageRequestPricing for VisionPricing {
        fn price_images(
            &self,
            images: &[fr_wire::content::ContentBlock],
        ) -> Option<Vec<crate::adapter::ImageRequestPrice>> {
            Some(
                images
                    .iter()
                    .map(|_| crate::adapter::ImageRequestPrice {
                        visual_tokens: 42,
                        text: "T".to_owned(),
                    })
                    .collect(),
            )
        }
    }
    struct PricingAdapter;
    impl LlmAdapter for PricingAdapter {
        fn stream(
            &self,
            _options: GenerateOptions,
        ) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
            loaded(vec![finish()])
        }

        fn image_request_pricing(
            &self,
            _provider: &str,
            _model: &str,
        ) -> Option<Arc<dyn crate::adapter::ImageRequestPricing>> {
            Some(Arc::new(VisionPricing))
        }
    }
    let service = GenerationService::new(crate::generation::quiet_notify());
    service.register_source(
        "vision",
        Arc::new(AdapterSource::new(Arc::new(PricingAdapter))),
    );
    let image = serde_json::json!({
        "type": "image",
        "attachment": {
            "attachmentId": "a1",
            "mediaType": "image/png",
            "bytes": 10,
            "width": 4,
            "height": 4,
        },
    });
    let payload = serde_json::to_vec(&serde_json::json!({
        "provider": "vision",
        "model": "vl",
        "images": [image, image],
    }))
    .expect("encodes");
    let reply = serve(&service, METHOD_IMAGE_REQUEST_PRICING, &payload).expect("prices");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["prices"],
        serde_json::json!([
            {"visualTokens": 42, "text": "T"},
            {"visualTokens": 42, "text": "T"},
        ])
    );

    // The unregistered route answers null prices: the meter prices
    // the same occurrences under the fixed heuristic.
    let payload = serde_json::to_vec(&serde_json::json!({
        "provider": "missing",
        "model": "m",
        "images": [image],
    }))
    .expect("encodes");
    let reply = serve(&service, METHOD_IMAGE_REQUEST_PRICING, &payload).expect("null prices");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["prices"], serde_json::Value::Null);
}

/// The token-meter's file-text face answers the no-path handle at
/// the service level when no resolver is installed (the dsh
/// `fileReadPath` undefined arm), and the resolved arm when one is.
#[test]
fn file_request_text_serves_the_no_path_handle() {
    let mut service = GenerationService::new(crate::generation::quiet_notify());
    let reference = fr_wire::content::FileAttachmentRef {
        attachment_id: fr_wire::ids::AttachmentId::new("a1"),
        name: "report.txt".to_owned(),
        bytes: 128,
    };
    let payload = serde_json::to_vec(&serde_json::json!({ "ref": reference })).expect("encodes");
    let reply = serve(&service, METHOD_FILE_REQUEST_TEXT, &payload).expect("file text");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["text"],
        crate::projection::file_handle_text(&reference, None)
    );
    assert_eq!(parsed["resolved"], false);

    // The resolver installed, the same face answers the resolved arm
    // (the meter prices the text the requests actually carry).
    service.set_file_read_path(Arc::new(|_reference| Some("/exec/notes.txt".to_owned())));
    let reply = serve(&service, METHOD_FILE_REQUEST_TEXT, &payload).expect("file text");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["text"],
        crate::projection::file_handle_text(&reference, Some("/exec/notes.txt"))
    );
    assert_eq!(parsed["resolved"], true);
}

/// The [`AdapterSource`] face: the AFIT `prepare_call` future resolves
/// under one noop-waker poll, and the adapter-defaults rule
/// materializes exactly the dsh pair.
#[test]
fn adapter_source_materializes_defaults() {
    struct TestAdapter;
    impl LlmAdapter for TestAdapter {
        fn stream(
            &self,
            _options: GenerateOptions,
        ) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
            loaded(vec![finish()])
        }

        fn prepare_call(
            self: &Arc<Self>,
            _provider: &str,
            _model: &str,
        ) -> impl Future<Output = PreparedAdapterCall> {
            std::future::ready(PreparedAdapterCall::new(
                ResolvedModelInfo {
                    provider: "p".to_owned(),
                    id: "m".to_owned(),
                    name: "m".to_owned(),
                    default_max_tokens: Some(4096),
                    reasoning: Some(ModelReasoningInfo {
                        efforts: Vec::new(),
                        default_effort: Some(fr_wire::ReasoningEffortId::new("high")),
                    }),
                    ..ResolvedModelInfo::default()
                },
                LlmCallConfig {
                    provider: "p".to_owned(),
                    model: "m".to_owned(),
                    controls: CallControls::default(),
                    agent_loop: false,
                },
                Arc::new(|_options| loaded(vec![finish()])),
            ))
        }

        fn provider_retry_policy(&self, _provider: &str) -> Option<RetryPolicy> {
            Some(RetryPolicy::Always {
                backoff: Backoff {
                    initial_delay_ms: 500,
                    max_delay_ms: 10_000,
                    jitter_ratio: 0.1,
                },
            })
        }
    }
    let source = AdapterSource::new(Arc::new(TestAdapter));
    let config = LlmCallConfig {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        controls: CallControls::default(),
        agent_loop: false,
    };
    let (record, resolved) = source.prepare(&config).expect("prepare");
    assert_eq!(
        resolved
            .controls
            .reasoning_effort
            .as_ref()
            .map(fr_wire::ReasoningEffortId::as_str),
        Some("high")
    );
    assert_eq!(resolved.controls.max_tokens, Some(4096));
    let defaults = record.adapter_defaults.expect("defaults present");
    assert!(defaults.reasoning_effort.is_some());
    assert!(defaults.max_tokens.is_some());
    assert!(record.retry_policy.is_some());

    // Explicit proposals stay untouched and flag nothing.
    let explicit = LlmCallConfig {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        controls: CallControls {
            reasoning_effort: Some(fr_wire::ReasoningEffortId::new("low")),
            temperature: None,
            max_tokens: Some(16),
            stop: None,
        },
        agent_loop: false,
    };
    let (record, resolved) = source.prepare(&explicit).expect("prepare explicit");
    assert_eq!(
        resolved
            .controls
            .reasoning_effort
            .as_ref()
            .map(fr_wire::ReasoningEffortId::as_str),
        Some("low")
    );
    assert_eq!(resolved.controls.max_tokens, Some(16));
    let defaults = record.adapter_defaults.expect("defaults present");
    assert!(defaults.reasoning_effort.is_none());
    assert!(defaults.max_tokens.is_none());
}

/// The catalog face: providers list in stable id order, the adapter's
/// model summaries cross the `listModels` reply, and an unregistered
/// provider refuses with the route error.
#[test]
fn adapter_source_serves_provider_and_model_catalogs() {
    struct CatalogAdapter;
    impl LlmAdapter for CatalogAdapter {
        fn stream(
            &self,
            _options: GenerateOptions,
        ) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
            loaded(vec![finish()])
        }

        fn provider_info(&self, provider: &str) -> ProviderInfo {
            ProviderInfo {
                id: provider.to_owned(),
                name: "Catalog Provider".to_owned(),
            }
        }

        fn list_models(&self, provider: &str) -> impl Future<Output = Vec<LlmModelInfo>> {
            std::future::ready(vec![LlmModelInfo {
                provider: provider.to_owned(),
                id: "m-1".to_owned(),
                name: "Model One".to_owned(),
                description: Some("first".to_owned()),
                input_modalities: None,
                badge: None,
            }])
        }
    }
    let service = GenerationService::new(super::quiet_notify());
    for provider in ["zeta", "alpha"] {
        service.register_source(
            provider,
            Arc::new(AdapterSource::new(Arc::new(CatalogAdapter))),
        );
    }
    let providers = service.list_providers();
    let ids: Vec<&str> = providers.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["alpha", "zeta"]);
    assert_eq!(providers[0].name, "Catalog Provider");

    let reply = serve(&service, METHOD_LIST_PROVIDERS, b"{}").expect("providers reply");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["providers"][0]["id"], "alpha");
    assert_eq!(parsed["providers"][1]["name"], "Catalog Provider");

    let reply =
        serve(&service, METHOD_LIST_MODELS, br#"{"provider":"alpha"}"#).expect("models reply");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["models"][0]["id"], "m-1");
    assert_eq!(parsed["models"][0]["name"], "Model One");
    assert_eq!(parsed["models"][0]["description"], "first");

    let error = serve(&service, METHOD_LIST_MODELS, br#"{"provider":"missing"}"#)
        .expect_err("unregistered route");
    assert!(matches!(error, ServiceError::Llm(_)));
}

/// A panicking adapter stream settles the generation with a terminal
/// transport error instead of leaving the consumer parked forever.
#[test]
fn worker_panic_settles_the_generation() {
    struct PanicStream;
    impl Stream for PanicStream {
        type Item = StreamChunk;
        fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            panic!("adapter stream panic");
        }
    }
    let service = GenerationService::new(super::quiet_notify());
    let id = service.hub.spawn(
        Some("s-panic".to_owned()),
        AbortSignal::new(),
        None,
        None,
        Box::pin(PanicStream),
    );
    let reply = drain_until_done(&service, &id);
    assert!(reply.done);
    let message = reply.chunks.iter().find_map(|chunk| match chunk {
        StreamChunk::Known(fr_wire::stream::KnownStreamChunk::Finish {
            reason: FinishReason::Known(FinishReasonKind::Error { failure }),
            ..
        }) => Some(failure.message.clone()),
        _ => None,
    });
    assert_eq!(message.as_deref(), Some("generation worker panicked"));
}

/// An absent `retryableCodes` on the wire means the default set, not "retry
/// nothing".
///
/// The field is optional (`skip_serializing_if = "Option::is_none"`), so a
/// peer that trims it — or a third-party provider plugin — sends `null`.
/// `resolve_retry_policy` already reads absence as
/// `DEFAULT_RETRYABLE_CODES`; the round trip must agree, or every error
/// becomes non-retryable with no diagnostic.
#[test]
fn an_absent_wire_retry_list_keeps_the_default_set() {
    let policy = WireRetryPolicy {
        mode: "normal".to_owned(),
        max_retries: None,
        retryable_codes: None,
        backoff: WireBackoff {
            initial_delay_ms: 500,
            max_delay_ms: 30_000,
            jitter_ratio: 0.0,
        },
    };
    let RetryPolicy::Normal {
        max_retries,
        retryable_codes,
        ..
    } = from_wire_retry_policy(&policy)
    else {
        panic!("a normal wire policy must round-trip to the normal arm");
    };
    assert_eq!(max_retries, 5, "an absent max_retries keeps the default");
    let expected: Vec<String> = DEFAULT_RETRYABLE_CODES
        .iter()
        .map(|code| (*code).to_owned())
        .collect();
    assert_eq!(
        retryable_codes, expected,
        "an absent code list must keep the default retryable set, not become empty"
    );
    assert!(
        !retryable_codes.is_empty(),
        "the default set is never empty"
    );
}

/// A route reporting a 128k context window whose scripted stream ends in
/// `max-tokens`; it records the `maxTokens` the adapter received.
struct CapSource {
    received: Mutex<Vec<u64>>,
    finish: FinishReason,
}

impl super::GenerationSource for CapSource {
    fn prepare(
        &self,
        config: &LlmCallConfig,
    ) -> Result<(PreparedRecord, LlmCallConfig), crate::error::LlmError> {
        Ok((
            PreparedRecord {
                model: ResolvedModelInfo {
                    provider: "p".to_owned(),
                    id: "m".to_owned(),
                    name: "m".to_owned(),
                    context: Some(ModelContext {
                        context_window: 128_000,
                    }),
                    ..ResolvedModelInfo::default()
                },
                adapter_defaults: None,
                retry_policy: None,
            },
            config.clone(),
        ))
    }

    fn stream(&self, options: GenerateOptions) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
        self.received
            .lock()
            .expect("received caps")
            .push(options.max_tokens.unwrap_or(0));
        loaded(vec![
            text("partial"),
            StreamChunk::Known(fr_wire::stream::KnownStreamChunk::Finish {
                reason: self.finish.clone(),
                replay_state: None,
                request_id: None,
                trace_id: None,
            }),
        ])
    }
}

fn input_of(text: &str) -> Vec<RequestMessage> {
    vec![RequestMessage::UserInput {
        content: vec![fr_wire::content::ContentBlock::Known(
            fr_wire::content::KnownContentBlock::Text {
                text: text.to_owned(),
            },
        )],
    }]
}

/// dsh `2026-12-23-max-tokens-lowered-cap`: the runtime fits the request's
/// output cap to the model's context window, sends the lowered cap to the
/// adapter, and stamps it on the `max-tokens` finish it caused; a request
/// whose cap was not lowered finishes without `maxTokens`.
#[test]
fn a_lowered_output_cap_is_reported_on_the_max_tokens_finish_reason() {
    let (notify, _log) = recording_notify();
    let service = GenerationService::new(notify);
    let cut = Arc::new(CapSource {
        received: Mutex::new(Vec::new()),
        finish: FinishReason::Known(FinishReasonKind::MaxTokens { max_tokens: None }),
    });
    service.register_source("p", Arc::clone(&cut) as Arc<dyn GenerationSource>);
    let mut options = request();
    options.max_tokens = Some(256_000);
    options.messages = input_of("abcdefgh");
    let id = service.begin(options, None).expect("begin");
    let reply = drain_until_done(&service, &id);
    let expected = crate::output_cap::fitted_request_cap(256_000, 128_000, 10);
    assert!(expected < 256_000, "the fit lowers this cap");
    assert_eq!(*cut.received.lock().expect("received caps"), vec![expected]);
    let StreamChunk::Known(fr_wire::stream::KnownStreamChunk::Finish { reason, .. }) =
        reply.chunks.last().expect("terminal chunk")
    else {
        panic!("the stream ends in a finish chunk");
    };
    assert_eq!(
        *reason,
        FinishReason::Known(FinishReasonKind::MaxTokens {
            max_tokens: Some(expected)
        })
    );

    // A cap the room leaves intact reaches the adapter unchanged and the
    // finish carries no `maxTokens`.
    let kept = Arc::new(CapSource {
        received: Mutex::new(Vec::new()),
        finish: FinishReason::Known(FinishReasonKind::MaxTokens { max_tokens: None }),
    });
    service.register_source("kept", Arc::clone(&kept) as Arc<dyn GenerationSource>);
    let mut options = request();
    options.provider = "kept".to_owned();
    options.max_tokens = Some(8_192);
    let id = service.begin(options, None).expect("begin");
    let reply = drain_until_done(&service, &id);
    assert_eq!(*kept.received.lock().expect("received caps"), vec![8_192]);
    let StreamChunk::Known(fr_wire::stream::KnownStreamChunk::Finish { reason, .. }) =
        reply.chunks.last().expect("terminal chunk")
    else {
        panic!("the stream ends in a finish chunk");
    };
    assert_eq!(
        *reason,
        FinishReason::Known(FinishReasonKind::MaxTokens { max_tokens: None })
    );
}
