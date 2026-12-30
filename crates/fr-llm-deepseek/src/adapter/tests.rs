use super::*;
use crate::codes::INVALID_REQUEST_CODE;
use crate::messages_api::{MESSAGES_FILES_BETA, MESSAGES_TOOL_CHANGES_BETA};
use crate::types::RequestAuth;
use crate::types::{FilePolicy, OptionsCallback, RequestDefaults, ResolveAuthCallback};
use fr_llm::error::TIMEOUT_CODE;
use fr_llm::error::TRANSPORT_CODE;
use fr_llm::retry_policy::Backoff;
use fr_net::http::HttpMethod;
use fr_net::http::HttpRequest;
use fr_net::http::{Fetch, HttpResponse, TransportError};
use fr_wire::ContentBlock;
use fr_wire::RawObject;
use fr_wire::content::ImageMediaType;
use fr_wire::ids::{AttachmentId, MessageId};
use fr_wire::message::{KnownMessage, KnownMessageSource, Message as WireMessage, MessageSource};
use fr_wire::{KnownContentBlock, KnownStreamChunk};
use std::io::Cursor;
use std::io::Read;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

/// A recorded dsh response body: heartbeat comments between frames and
/// the full event vocabulary of one tool-using run.
const RECORDED_RUN_BODY: &str = r#": ping

event: message_start
data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1,"cache_read_input_tokens":2}}}

: ping

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"sh","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":\"ls\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}

event: message_stop
data: {"type":"message_stop"}

"#;

fn bare_options(provider: &str, model: &str) -> GenerateOptions {
    GenerateOptions {
        provider: provider.to_owned(),
        model: model.to_owned(),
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

fn test_connection() -> ConnectionOptions {
    ConnectionOptions {
        base_url: "https://api.deepseek.com".to_owned(),
        defaults: RequestDefaults::default(),
        max_tokens: 8_000,
        default_context_window: 128_000,
        models: Vec::new(),
        stream_idle_timeout_ms: 300_000.0,
        max_request_files_bytes: 100 * 1024 * 1024,
        max_inline_request_image_bytes: 20 * 1024 * 1024,
        max_images_per_request: 5,
        image_offload_byte_quantum: 64 * 1024 * 1024,
        inline_image_offload_byte_quantum: 10 * 1024 * 1024,
        image_offload_count_quantum: 20,
        models_timeout_ms: 5_000,
        models_max_age_ms: 600_000,
        files_api_timeout_ms: 60_000.0,
        file_policy: FilePolicy {
            expires_after_seconds: 7 * 24 * 60 * 60,
            refresh_margin_seconds: 60 * 60,
            quota_cleanup_batch: 100,
        },
        retry_policy: RetryPolicy::Always {
            backoff: Backoff {
                initial_delay_ms: 500,
                max_delay_ms: 10_000,
                jitter_ratio: 0.1,
            },
        },
    }
}

/// One recorded HTTP response; every request is captured in arrival
/// order for the header and URL pins.
struct RecordedFetch {
    status: u16,
    body: Vec<u8>,
    delay: Option<Duration>,
    recorded: Mutex<Vec<HttpRequest>>,
}

impl RecordedFetch {
    fn new(status: u16, body: &str) -> Arc<Self> {
        Arc::new(Self {
            status,
            body: body.as_bytes().to_vec(),
            delay: None,
            recorded: Mutex::new(Vec::new()),
        })
    }

    fn slow(status: u16, body: &str, delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            status,
            body: body.as_bytes().to_vec(),
            delay: Some(delay),
            recorded: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.recorded.lock().expect("recorded lock").clone()
    }
}

impl Fetch for RecordedFetch {
    fn fetch(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.recorded.lock().expect("recorded lock").push(request);
        if let Some(delay) = self.delay {
            std::thread::sleep(delay);
        }
        Ok(HttpResponse {
            status: self.status,
            headers: Vec::new(),
            body: Box::new(Cursor::new(self.body.clone())),
        })
    }
}

/// A response body that streams one prefix and then fails like a
/// dropped connection.
struct FailingAfterPrefix {
    prefix: Vec<u8>,
    position: usize,
}

impl Read for FailingAfterPrefix {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.position < self.prefix.len() {
            let take = (self.prefix.len() - self.position).min(buf.len());
            buf[..take].copy_from_slice(&self.prefix[self.position..self.position + take]);
            self.position += take;
            Ok(take)
        } else {
            Err(std::io::Error::other("connection reset"))
        }
    }
}

fn dependencies_with(fetch: Arc<RecordedFetch>) -> Dependencies {
    let transport: Arc<dyn Fetch> = fetch;
    let options: OptionsCallback = Arc::new(test_connection);
    let resolve_auth: ResolveAuthCallback = Arc::new(|_connection| {
        Ok(RequestAuth {
            headers: vec![("x-api-key".to_owned(), "sk-test".to_owned())],
            on_request_error: None,
        })
    });
    let mut dependencies = Dependencies::new(options, resolve_auth, transport);
    dependencies.now_ms = Arc::new(|| 1_000_000);
    dependencies
}

/// A connection with one explicitly vision-capable `deepseek-flash`
/// entry (the production catalog shape).
fn vision_connection() -> ConnectionOptions {
    let mut connection = test_connection();
    connection.models = vec![crate::models::CatalogModel {
        id: "deepseek-flash".to_owned(),
        name: None,
        description: None,
        context_window: Some(128_000),
        max_tokens: None,
        input_modalities: Some(vec![
            fr_llm::adapter::ModelModality::Text,
            fr_llm::adapter::ModelModality::Image,
        ]),
        image_pixel_budget: None,
        image_target_bytes: None,
        system_prompt_update: None,
        tool_update: None,
        badge: None,
    }];
    connection
}

/// The request-image seam returning one fixed version plus the target
/// it received (the click over the adapter's call contract).
struct CannedImageRead {
    version: fr_attachment::request_image::RequestImageAttachment,
    target: Mutex<Option<fr_llm::adapter::ImageRequestTarget>>,
}

impl fr_attachment::AttachmentRead for CannedImageRead {
    fn read_image_request(
        &self,
        _reference: &ImageAttachmentRef,
        target: fr_llm::adapter::ImageRequestTarget,
        _signal: Option<&fr_llm::adapter::AbortSignal>,
    ) -> Result<fr_attachment::request_image::RequestImageAttachment, fr_attachment::AttachmentError>
    {
        *self.target.lock().expect("target lock") = Some(target);
        Ok(self.version.clone())
    }
}

/// The route gates plus the wired attachment seam: a vision model with
/// the store seam sends one inline image block and no refusal; the
/// same route without the seam keeps the dsh refusal text.
#[test]
fn a_wired_attachment_store_sends_the_vision_image() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let transport: Arc<dyn Fetch> = Arc::<RecordedFetch>::clone(&fetch);
    let options: OptionsCallback = Arc::new(vision_connection);
    let resolve_auth: ResolveAuthCallback = Arc::new(|_connection| {
        Ok(RequestAuth {
            headers: vec![("x-api-key".to_owned(), "sk-test".to_owned())],
            on_request_error: None,
        })
    });
    let mut dependencies = Dependencies::new(options, resolve_auth, transport);
    dependencies.now_ms = Arc::new(|| 1_000_000);
    let reference = ImageAttachmentRef {
        attachment_id: AttachmentId::new(format!("sha256:{}", "ab".repeat(32))),
        media_type: ImageMediaType::Png,
        bytes: 4,
        width: 2,
        height: 2,
        name: None,
        original_dimensions: None,
    };
    dependencies.attachments = Some(Arc::new(CannedImageRead {
        version: fr_attachment::request_image::RequestImageAttachment {
            variant_id: format!("sha256:{}", "cd".repeat(32)),
            attachment: reference.clone(),
            data: vec![1, 2, 3, 4],
            media_type: fr_wire::ImageMediaType::Png,
            bytes: 4,
            width: 2,
            height: 2,
            depth: fr_attachment::request_image::ImageSampleDepth::Uchar,
            space: fr_attachment::request_image::ImageColorSpace::Srgb,
            has_alpha: false,
        },
        target: Mutex::new(None),
    }));
    let unwired = DeepSeekAdapter::new({
        let mut copy = dependencies.clone();
        copy.attachments = None;
        copy
    });
    let adapter = DeepSeekAdapter::new(dependencies);
    let mut request = bare_options("deepseek-official", "deepseek-flash");
    request.messages = vec![fr_llm::adapter::RequestMessage::UserInput {
        content: vec![ContentBlock::Known(KnownContentBlock::Image {
            attachment: reference,
            offloaded: None,
        })],
    }];
    let mut stream = adapter.stream(request.clone());
    let chunks = collect(&mut stream);
    let tags: Vec<String> = chunks
        .iter()
        .map(|chunk| match chunk {
            StreamChunk::Known(known) => serde_json::to_value(known)
                .expect("known chunks serialize")
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            StreamChunk::Other(record) => record
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    assert!(
        !tags.iter().any(|tag| tag == "fr-error"),
        "the wired store sends the image instead of refusing: {tags:?}"
    );
    let body = fetch
        .requests()
        .iter()
        .filter_map(|request| request.body.as_ref())
        .map(|body| String::from_utf8_lossy(body))
        .find(|body| body.contains(r#""messages""#))
        .expect("the Messages request rides after the upload")
        .into_owned();
    assert!(
        body.contains(r#""type":"image""#),
        "the request carries the image block: {body}"
    );
    assert!(
        body.contains("AQIDBA==") || body.contains(r#""file_id""#),
        "the image rides inline or as a file id: {body}"
    );

    let unwired = unwired;
    let mut stream = unwired.stream(request);
    let chunks = collect(&mut stream);
    assert!(
        chunks.iter().any(|chunk| {
            let record = record_of(chunk);
            record.get("code").and_then(serde_json::Value::as_str)
                == Some(crate::codes::UNSUPPORTED_CONTENT_CODE)
        }),
        "without the seam the dsh refusal remains: {chunks:?}"
    );
}

fn adapter_with(fetch: Arc<RecordedFetch>) -> DeepSeekAdapter {
    DeepSeekAdapter::new(dependencies_with(fetch))
}

/// Minimal spin executor: the adapter's async methods and the test
/// streams never genuinely suspend (a Pending poll is retried after a
/// yield), matching the seam tests' driver.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    let mut future = Box::pin(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn collect(stream: &mut Pin<Box<dyn Stream<Item = StreamChunk> + Send>>) -> Vec<StreamChunk> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut chunks = Vec::new();
    loop {
        match stream.as_mut().poll_next(&mut cx) {
            Poll::Ready(Some(chunk)) => chunks.push(chunk),
            Poll::Ready(None) => return chunks,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn record_of(chunk: &StreamChunk) -> &serde_json::Map<String, serde_json::Value> {
    match chunk {
        StreamChunk::Other(record) => record,
        StreamChunk::Known(_known) => panic!("expected a raw record chunk"),
    }
}

/// The B2 hookup (Q84-B2/Q85-C): the real adapter drives one
/// generation through the shared fr-llm hub — begin returns before
/// any network wait, the settle drain pulls the recorded run's
/// chunks in delivery order, and the terminal batch settles.
#[test]
fn generation_hub_drives_the_recorded_run() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let adapter = Arc::new(adapter_with(Arc::clone(&fetch)));
    let service = fr_llm::generation::GenerationService::new(fr_llm::generation::quiet_notify());
    service.register_source(
        "deepseek-official",
        Arc::new(fr_llm::generation::AdapterSource::new(adapter)),
    );
    let id = service
        .begin(bare_options("deepseek-official", "deepseek-flash"), None)
        .expect("begin starts without waiting on the network");
    let mut chunks = Vec::new();
    for _ in 0..2_000 {
        let batch = service.drain(&id).expect("drain settles");
        chunks.extend(batch.chunks);
        if batch.done {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let tags: Vec<String> = chunks
        .iter()
        .map(|chunk| match chunk {
            StreamChunk::Known(known) => serde_json::to_value(known)
                .expect("known chunk serializes")
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            StreamChunk::Other(record) => record
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    // The recorded run's full tag sequence (the bound scenario's
    // contract): settle drain preserves delivery order exactly.
    assert_eq!(
        tags.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "block-start",
            "text-delta",
            "block-end",
            "block-start",
            "tool-call-delta",
            "tool-call-delta",
            "block-end",
            "usage",
            "finish"
        ]
    );
}

/// The bound scenario: one recorded SSE body replays through
/// serialize, POST, SSE framing, and translation as the recorded
/// chunk sequence, ending in the settled finish.
#[test]
fn stream_replays_recorded_sse() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let adapter = adapter_with(Arc::clone(&fetch));
    let mut stream = adapter.stream(bare_options("deepseek-official", "deepseek-flash"));
    let chunks = collect(&mut stream);
    let tags: Vec<String> = chunks
        .iter()
        .map(|chunk| match chunk {
            StreamChunk::Known(known) => {
                let value = serde_json::to_value(known).expect("known chunks serialize");
                value
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            }
            StreamChunk::Other(record) => record
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    assert_eq!(
        tags,
        [
            "block-start",
            "text-delta",
            "block-end",
            "block-start",
            "tool-call-delta",
            "tool-call-delta",
            "block-end",
            "usage",
            "finish"
        ]
    );
    let StreamChunk::Known(KnownStreamChunk::Usage { usage }) = &chunks[7] else {
        panic!("usage chunk");
    };
    assert_eq!(usage.input_tokens, 5);
    assert_eq!(usage.output_tokens, 9);
}

/// A response body that releases its first frame, blocks on a gate,
/// then releases the rest — so the consumer's incremental delivery is
/// observable: the first chunk must reach the hub while the worker is
/// still parked on the gate. On the settlement-batched defect (the
/// sender waking only at worker exit) the hub sees nothing until the
/// gate opens, so `received_before_release` is empty and the test
/// times out waiting for a chunk.
struct GatedBody {
    prefix: Vec<u8>,
    suffix: Vec<u8>,
    position: usize,
    gate: Arc<(Mutex<bool>, std::sync::Condvar)>,
    prefix_done: Arc<std::sync::atomic::AtomicBool>,
}

impl Read for GatedBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.position < self.prefix.len() {
            let take = (self.prefix.len() - self.position).min(buf.len());
            buf[..take].copy_from_slice(&self.prefix[self.position..self.position + take]);
            self.position += take;
            if self.position == self.prefix.len() {
                self.prefix_done
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            return Ok(take);
        }
        // The prefix is delivered; block until the test releases the
        // suffix so the gap between frames is a real park window.
        let (lock, condvar) = &*self.gate;
        let mut open = lock.lock().expect("gate lock");
        while !*open {
            open = condvar.wait(open).expect("gate wait");
        }
        drop(open);
        let suffix = &self.suffix;
        let remaining = suffix.len() - (self.position - self.prefix.len());
        let take = remaining.min(buf.len());
        let offset = self.position - self.prefix.len();
        buf[..take].copy_from_slice(&suffix[offset..offset + take]);
        self.position += take;
        Ok(take)
    }
}

/// Serves the recorded SSE split at the first text-delta frame; the
/// remainder releases when the test opens the gate.
struct GatedFetch {
    prefix: Vec<u8>,
    suffix: Vec<u8>,
    gate: Arc<(Mutex<bool>, std::sync::Condvar)>,
    prefix_done: Arc<std::sync::atomic::AtomicBool>,
}

impl Fetch for GatedFetch {
    fn fetch(&self, _request: HttpRequest) -> Result<HttpResponse, TransportError> {
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: Box::new(GatedBody {
                prefix: self.prefix.clone(),
                suffix: self.suffix.clone(),
                position: 0,
                gate: Arc::clone(&self.gate),
                prefix_done: Arc::clone(&self.prefix_done),
            }),
        })
    }
}

/// The incrementality contract (REQ-FR-LLM-15): the hub surfaces a
/// chunk the worker produced while the response is still open, before
/// the worker's terminal settlement. The body splits the recorded SSE
/// after the first text-delta and parks; the test drains the first
/// chunk, asserts it arrives while the gate is still closed, then
/// opens the gate and drains the settlement.
#[test]
fn generation_hub_surfaces_chunks_before_the_worker_finishes() {
    // Split the recorded body just after the first text-delta frame so
    // the prefix ends mid-stream (no terminal settlement yet).
    let split_at = RECORDED_RUN_BODY
        .find("event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}")
        .expect("the text block closes after the first delta");
    let prefix = RECORDED_RUN_BODY.as_bytes()[..split_at].to_vec();
    let suffix = RECORDED_RUN_BODY.as_bytes()[split_at..].to_vec();
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let prefix_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fetch = Arc::new(GatedFetch {
        prefix,
        suffix,
        gate: Arc::clone(&gate),
        prefix_done: Arc::clone(&prefix_done),
    });
    let transport: Arc<dyn Fetch> = Arc::<GatedFetch>::clone(&fetch);
    let options: OptionsCallback = Arc::new(test_connection);
    let resolve_auth: ResolveAuthCallback = Arc::new(|_connection| {
        Ok(RequestAuth {
            headers: vec![("x-api-key".to_owned(), "sk-test".to_owned())],
            on_request_error: None,
        })
    });
    let mut dependencies = Dependencies::new(options, resolve_auth, transport);
    dependencies.now_ms = Arc::new(|| 1_000_000);
    let adapter = Arc::new(DeepSeekAdapter::new(dependencies));
    let service = fr_llm::generation::GenerationService::new(fr_llm::generation::quiet_notify());
    service.register_source(
        "deepseek-official",
        Arc::new(fr_llm::generation::AdapterSource::new(adapter)),
    );
    let id = service
        .begin(bare_options("deepseek-official", "deepseek-flash"), None)
        .expect("begin starts without waiting on the network");

    // Wait for the worker to consume the prefix, then drain: the
    // prefix's chunks must arrive while the gate is still closed (the
    // worker is parked mid-response). The final wire chunk is withheld
    // until the test opens the gate.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut batched_before_release = false;
    while !prefix_done.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(
            std::time::Instant::now() < deadline,
            "the worker never consumed the prefix"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    // Drain for up to ~5s without ever opening the gate.
    let probe_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < probe_deadline {
        let batch = service.drain(&id).expect("drain settles");
        if !batch.chunks.is_empty() {
            batched_before_release = true;
            assert!(
                !batch.done,
                "the prefix chunks must arrive before the terminal settlement, while the worker is still parked"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        batched_before_release,
        "the hub surfaced no chunk from the open response: the producer woke only at settlement (the batch-at-close defect)"
    );

    // Release the rest and drain to the terminal settlement.
    {
        let (lock, condvar) = &*gate;
        *lock.lock().expect("gate lock") = true;
        condvar.notify_all();
    }
    let settle_deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut settled = false;
    while std::time::Instant::now() < settle_deadline {
        let batch = service.drain(&id).expect("drain settles");
        if batch.done {
            settled = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(settled, "the generation settles after the gate opens");
}

/// The bound scenario (LLM-14): a `file` content block in the request
/// history is projected to its deterministic handle text before
/// dispatch — the posted wire body names the read-only copy path
/// and carries no `file` block (dsh adapterStream unconditional
/// projection).
#[test]
fn deepseek_projects_file_blocks_to_handle_text_before_dispatch() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let transport: Arc<dyn Fetch> = Arc::<RecordedFetch>::clone(&fetch);
    let options: OptionsCallback = Arc::new(test_connection);
    let resolve_auth: ResolveAuthCallback = Arc::new(|_connection| {
        Ok(RequestAuth {
            headers: vec![("x-api-key".to_owned(), "sk-test".to_owned())],
            on_request_error: None,
        })
    });
    let mut dependencies = Dependencies::new(options, resolve_auth, transport);
    dependencies.now_ms = Arc::new(|| 1_000_000);
    dependencies.file_read_path = Some(Arc::new(|_reference| Some("/exec/notes.md".to_owned())));
    let adapter = DeepSeekAdapter::new(dependencies);

    let mut options = bare_options("deepseek-official", "deepseek-flash");
    let reference: fr_wire::FileAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "a".repeat(64)),
        "name": "notes.md",
        "bytes": 128,
    }))
    .expect("reference");
    options.messages = vec![fr_llm::adapter::RequestMessage::UserInput {
        content: vec![
            ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                text: "review this".to_owned(),
            }),
            ContentBlock::Known(fr_wire::KnownContentBlock::File {
                attachment: reference,
            }),
        ],
    }];
    let mut stream = adapter.stream(options);
    let chunks = collect(&mut stream);
    assert!(
        chunks
            .last()
            .is_some_and(|chunk| matches!(chunk, StreamChunk::Known(_))),
        "the projected request still settles as a normal run"
    );

    let body = String::from_utf8(
        fetch.requests()[0]
            .body
            .clone()
            .expect("POST carries a body"),
    )
    .expect("utf-8 body");
    assert!(
        !body.contains(r#""type":"file""#),
        "no file block on the wire: {body}"
    );
    assert!(
        body.contains("verbatim read-only copy saved at \\\"/exec/notes.md\\\""),
        "the handle text names the execution-world path: {body}"
    );
    assert!(
        body.contains("review this"),
        "the sibling text block survives: {body}"
    );
}

/// The no-store degrade (LLM-14): without a resolver every file
/// occurrence keeps the no-path handle arm and the request still
/// completes.
#[test]
fn file_projection_without_attachment_store_answers_no_path_text() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let adapter = adapter_with(Arc::clone(&fetch));
    let mut options = bare_options("deepseek-official", "deepseek-flash");
    let reference: fr_wire::FileAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "b".repeat(64)),
        "name": "notes.md",
        "bytes": 128,
    }))
    .expect("reference");
    options.messages = vec![fr_llm::adapter::RequestMessage::UserInput {
        content: vec![ContentBlock::Known(fr_wire::KnownContentBlock::File {
            attachment: reference,
        })],
    }];
    let mut stream = adapter.stream(options);
    let chunks = collect(&mut stream);
    assert!(
        chunks
            .last()
            .is_some_and(|chunk| matches!(chunk, StreamChunk::Known(_))),
        "the degraded request still settles as a normal run"
    );
    let body = String::from_utf8(
        fetch.requests()[0]
            .body
            .clone()
            .expect("POST carries a body"),
    )
    .expect("utf-8 body");
    assert!(
        body.contains("cannot access a readable path"),
        "the no-path arm: {body}"
    );
}

/// The bound scenario (LLM-14): a history without file blocks is
/// returned untouched — no block replacement, no message copies.
#[test]
fn file_projection_is_identity_without_file_blocks() {
    let messages = vec![
        fr_llm::adapter::RequestMessage::UserInput {
            content: vec![ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                text: "plain question".to_owned(),
            })],
        },
        fr_llm::adapter::RequestMessage::Durable(fr_wire::Message::Known(Box::new(
            fr_wire::message::KnownMessage::User {
                id: fr_wire::ids::MessageId::new("m1"),
                content: vec![
                    ContentBlock::Known(fr_wire::KnownContentBlock::Reasoning {
                        text: "thought".to_owned(),
                    }),
                    ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                        text: "a followup question".to_owned(),
                    }),
                ],
                source: fr_wire::MessageSource::Known(fr_wire::message::KnownMessageSource::User {
                    extra: fr_wire::RawObject::new(),
                }),
                extra: fr_wire::RawObject::new(),
            },
        ))),
    ];
    let resolve = |_r: &fr_wire::FileAttachmentRef| -> Option<String> { None };
    let projected = fr_llm::projection::project_files_to_text(&messages, &resolve);
    assert_eq!(projected.len(), messages.len());
    // Content equality block-wise: each projected message keeps its
    // original content blocks (no replacement, no synthetic blocks).
    for (projected, original) in projected.iter().zip(messages.iter()) {
        assert_eq!(
            projected.content_blocks(),
            original.content_blocks(),
            "identity: the no-file history is untouched"
        );
    }
}

/// The bound scenario (LLM-14): a resolver backed by a refusing
/// attachments face degrades that occurrence to the no-path arm and
/// the request still completes.
#[test]
fn file_projection_degrades_to_no_path_when_attachment_lookup_refuses() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let transport: Arc<dyn Fetch> = Arc::<RecordedFetch>::clone(&fetch);
    let options: OptionsCallback = Arc::new(test_connection);
    let resolve_auth: ResolveAuthCallback = Arc::new(|_connection| {
        Ok(RequestAuth {
            headers: vec![("x-api-key".to_owned(), "sk-test".to_owned())],
            on_request_error: None,
        })
    });
    let mut dependencies = Dependencies::new(options, resolve_auth, transport);
    dependencies.now_ms = Arc::new(|| 1_000_000);
    // The attachments face refuses (the resolver answers None) — the
    // dsh fileReadPath refusal arm.
    dependencies.file_read_path = Some(Arc::new(|_reference| None));
    let adapter = DeepSeekAdapter::new(dependencies);

    let mut options = bare_options("deepseek-official", "deepseek-flash");
    let reference: fr_wire::FileAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "2".repeat(64)),
        "name": "notes.md",
        "bytes": 128,
    }))
    .expect("reference");
    options.messages = vec![fr_llm::adapter::RequestMessage::UserInput {
        content: vec![ContentBlock::Known(fr_wire::KnownContentBlock::File {
            attachment: reference,
        })],
    }];
    let mut stream = adapter.stream(options);
    let chunks = collect(&mut stream);
    assert!(
        chunks
            .last()
            .is_some_and(|chunk| matches!(chunk, StreamChunk::Known(_))),
        "the refusing-face request still settles as a normal run"
    );
    let body = String::from_utf8(
        fetch.requests()[0]
            .body
            .clone()
            .expect("POST carries a body"),
    )
    .expect("utf-8 body");
    assert!(
        body.contains("cannot access a readable path"),
        "the refusing face keeps the no-path arm: {body}"
    );
}

/// The bound scenario (LLM-14): the fs face refusing after a
/// resolved host path degrades to the no-path arm too.
#[test]
fn file_projection_degrades_to_no_path_when_fs_face_refuses() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let transport: Arc<dyn Fetch> = Arc::<RecordedFetch>::clone(&fetch);
    let options: OptionsCallback = Arc::new(test_connection);
    let resolve_auth: ResolveAuthCallback = Arc::new(|_connection| {
        Ok(RequestAuth {
            headers: vec![("x-api-key".to_owned(), "sk-test".to_owned())],
            on_request_error: None,
        })
    });
    let mut dependencies = Dependencies::new(options, resolve_auth, transport);
    dependencies.now_ms = Arc::new(|| 1_000_000);
    // The fs face declines the mapping (host path resolves, the
    // execution-world path does not).
    dependencies.file_read_path = Some(Arc::new(|reference: &fr_wire::FileAttachmentRef| {
        let _ = reference;
        None
    }));
    let adapter = DeepSeekAdapter::new(dependencies);

    let mut options = bare_options("deepseek-official", "deepseek-flash");
    let reference: fr_wire::FileAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "3".repeat(64)),
        "name": "notes.md",
        "bytes": 128,
    }))
    .expect("reference");
    options.messages = vec![fr_llm::adapter::RequestMessage::UserInput {
        content: vec![ContentBlock::Known(fr_wire::KnownContentBlock::File {
            attachment: reference,
        })],
    }];
    let mut stream = adapter.stream(options);
    let chunks = collect(&mut stream);
    assert!(
        chunks
            .last()
            .is_some_and(|chunk| matches!(chunk, StreamChunk::Known(_))),
        "the fs-refusing request still settles as a normal run"
    );
    let body = String::from_utf8(
        fetch.requests()[0]
            .body
            .clone()
            .expect("POST carries a body"),
    )
    .expect("utf-8 body");
    assert!(
        body.contains("cannot access a readable path"),
        "the fs-refusing face keeps the no-path arm: {body}"
    );
}

/// The bound scenario (LLM-14): a poisoned history (file blocks
/// committed before the projection was wired, exactly what
/// `deriveMessages` rebuilds from the session log) resumes into
/// working turns — the durable history projects, the request
/// settles, and no `UNSUPPORTED_CONTENT` failure appears.
#[test]
fn poisoned_history_with_file_block_resumes_into_working_turns() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let transport: Arc<dyn Fetch> = Arc::<RecordedFetch>::clone(&fetch);
    let options: OptionsCallback = Arc::new(test_connection);
    let resolve_auth: ResolveAuthCallback = Arc::new(|_connection| {
        Ok(RequestAuth {
            headers: vec![("x-api-key".to_owned(), "sk-test".to_owned())],
            on_request_error: None,
        })
    });
    let mut dependencies = Dependencies::new(options, resolve_auth, transport);
    dependencies.now_ms = Arc::new(|| 1_000_000);
    dependencies.file_read_path = Some(Arc::new(|_reference| Some("/exec/review.md".to_owned())));
    let adapter = DeepSeekAdapter::new(dependencies);

    // The rebuilt history shape: the old user turn carries the file
    // block (durable), the new followup is plain text.
    let reference: fr_wire::FileAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "6fa6".to_owned().repeat(16)),
        "name": "README.md",
        "bytes": 10107,
    }))
    .expect("reference");
    let mut options = bare_options("deepseek-official", "deepseek-flash");
    options.messages = vec![
        fr_llm::adapter::RequestMessage::Durable(fr_wire::Message::Known(Box::new(
            fr_wire::message::KnownMessage::User {
                id: fr_wire::ids::MessageId::new("old"),
                content: vec![
                    ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                        text: "@README.md 中有详细说明吗".to_owned(),
                    }),
                    ContentBlock::Known(fr_wire::KnownContentBlock::File {
                        attachment: reference,
                    }),
                ],
                source: fr_wire::MessageSource::Known(fr_wire::message::KnownMessageSource::User {
                    extra: fr_wire::RawObject::new(),
                }),
                extra: fr_wire::RawObject::new(),
            },
        ))),
        fr_llm::adapter::RequestMessage::UserInput {
            content: vec![ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                text: "怎么回事".to_owned(),
            })],
        },
    ];
    let mut stream = adapter.stream(options);
    let chunks = collect(&mut stream);
    let tags: Vec<String> = chunks
        .iter()
        .map(|chunk| match chunk {
            StreamChunk::Known(known) => serde_json::to_value(known)
                .expect("known chunks serialize")
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            StreamChunk::Other(record) => record
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    assert!(
        tags.last().is_some_and(|tag| tag == "finish"),
        "the resumed turn finishes normally, not with fr-error: {tags:?}"
    );
    assert!(
        !tags.iter().any(|tag| tag == "fr-error"),
        "no UNSUPPORTED_CONTENT failure surfaces: {tags:?}"
    );
    let body = String::from_utf8(
        fetch.requests()[0]
            .body
            .clone()
            .expect("POST carries a body"),
    )
    .expect("utf-8 body");
    assert!(!body.contains(r#""type":"file""#));
    assert!(body.contains("verbatim read-only copy saved at \\\"/exec/review.md\\\""));
}

/// A response factory whose body streams one prefix and then fails
/// like a dropped connection.
struct FailingBodyFetch {
    status: u16,
    prefix: &'static [u8],
}

impl Fetch for FailingBodyFetch {
    fn fetch(&self, _request: HttpRequest) -> Result<HttpResponse, TransportError> {
        Ok(HttpResponse {
            status: self.status,
            headers: Vec::new(),
            body: Box::new(FailingAfterPrefix {
                prefix: self.prefix.to_vec(),
                position: 0,
            }),
        })
    }
}

/// The bound scenario: a transport failure mid-stream ends the stream
/// with exactly one terminal fr-error record carrying the verbatim
/// transport wrap and its field insertion order.
#[test]
fn transport_failure_emits_fr_error_record() {
    let transport: Arc<dyn Fetch> = Arc::new(FailingBodyFetch {
        status: 200,
        prefix: br#"data: {"type":"message_start","message":{"usage":{}}}

"#,
    });
    let mut dependencies = Dependencies::new(
        Arc::new(test_connection),
        Arc::new(|_connection| {
            Ok(RequestAuth {
                headers: Vec::new(),
                on_request_error: None,
            })
        }),
        transport,
    );
    dependencies.now_ms = Arc::new(|| 1_000_000);
    let adapter = DeepSeekAdapter::new(dependencies);
    let mut stream = adapter.stream(bare_options("deepseek-official", "m"));
    let chunks = collect(&mut stream);
    assert_eq!(chunks.len(), 1);
    let record = record_of(&chunks[0]);
    assert_eq!(
        record.get("type").and_then(serde_json::Value::as_str),
        Some(FR_ERROR_TYPE)
    );
    assert_eq!(
        record.get("message").and_then(serde_json::Value::as_str),
        Some("DeepSeek Messages transport failed")
    );
    assert_eq!(
        record.get("code").and_then(serde_json::Value::as_str),
        Some(TRANSPORT_CODE)
    );
    // The record's field insertion order is type, message, code.
    let rendered = serde_json::to_string(&chunks[0]).expect("chunk serializes");
    let expected =
        r#"{"type":"fr-error","message":"DeepSeek Messages transport failed","code":"TRANSPORT"}"#;
    assert!(
        rendered.starts_with(expected),
        "unexpected rendering: {rendered}"
    );
}

/// The bound scenario: the POST carries dsh's exact header order —
/// attribution, content negotiation, credential, protocol version —
/// with no harness-branded header, and lands on the Messages root.
#[test]
fn headers_pin_dsh_order_without_private_headers() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let adapter = adapter_with(Arc::clone(&fetch));
    let mut stream = adapter.stream(bare_options("deepseek-official", "deepseek-flash"));
    collect(&mut stream);
    let requests = fetch.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, HttpMethod::Post);
    assert_eq!(request.url, "https://api.deepseek.com/v1/messages");
    let names: Vec<&str> = request
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "user-agent",
            "content-type",
            "accept",
            "x-api-key",
            "anthropic-version"
        ]
    );
    assert!(request.headers[0].1.starts_with("fly-rafter/"));
    assert_eq!(request.headers[1].1, "application/json");
    assert_eq!(request.headers[2].1, "text/event-stream");
    assert_eq!(request.headers[3].1, "sk-test");
    assert_eq!(request.headers[4].1, "2023-06-01");
    assert!(
        !request
            .headers
            .iter()
            .any(|(name, _)| name.starts_with("x-deepseek-harness-"))
    );
}

/// The bound scenario: the beta opt-ins ride exactly when the
/// serialized body carries file ids or tool-change blocks — a plain
/// request sends no beta header, a developer tool addition sends the
/// tool-changes beta alone.
#[test]
fn betas_rule_pins_files_and_tool_changes() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let adapter = adapter_with(Arc::clone(&fetch));
    let mut stream = adapter.stream(bare_options("deepseek-official", "m"));
    collect(&mut stream);
    let mut options = bare_options("deepseek-official", "m");
    options.messages = vec![durable(user_msg(1, "run")), durable(developer_msg(2, "sh"))];
    let mut stream = adapter.stream(options);
    collect(&mut stream);
    let requests = fetch.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        !requests[0]
            .headers
            .iter()
            .any(|(name, _)| name == "anthropic-beta")
    );
    let beta = requests[1]
        .headers
        .iter()
        .find(|(name, _)| name == "anthropic-beta")
        .map(|(_, value)| value.as_str());
    assert_eq!(beta, Some(MESSAGES_TOOL_CHANGES_BETA));
    assert_ne!(beta, Some(MESSAGES_FILES_BETA));
}

/// The bound scenario: a watchdog deadline that fires while the
/// response waits maps to the verbatim idle-timeout failure.
#[test]
fn idle_timeout_maps_to_verbatim_message() {
    let fetch = RecordedFetch::slow(200, RECORDED_RUN_BODY, Duration::from_millis(80));
    let transport: Arc<dyn Fetch> = fetch;
    let mut connection = test_connection();
    connection.stream_idle_timeout_ms = 10.0;
    let mut dependencies = Dependencies::new(
        Arc::new(move || connection.clone()),
        Arc::new(|_connection| {
            Ok(RequestAuth {
                headers: Vec::new(),
                on_request_error: None,
            })
        }),
        transport,
    );
    dependencies.now_ms = Arc::new(|| 1_000_000);
    let adapter = DeepSeekAdapter::new(dependencies);
    let mut stream = adapter.stream(bare_options("deepseek-official", "m"));
    let chunks = collect(&mut stream);
    assert_eq!(chunks.len(), 1);
    let record = record_of(&chunks[0]);
    assert_eq!(
        record.get("message").and_then(serde_json::Value::as_str),
        Some("DeepSeek Messages stream idle timeout")
    );
    assert_eq!(
        record.get("code").and_then(serde_json::Value::as_str),
        Some(TIMEOUT_CODE)
    );
}

/// The bound scenario: an admission refusal surfaces as the terminal
/// fr-error record before any network I/O, both on the direct stream
/// and on a prepared call's dispatch.
#[test]
fn prepare_call_refused_admission_streams_fr_error() {
    let fetch = RecordedFetch::new(200, RECORDED_RUN_BODY);
    let mut dependencies = dependencies_with(Arc::clone(&fetch));
    dependencies.admit = Some(Arc::new(|_connection, _model| {
        Err(LlmError::try_new(
            "route refuses this model",
            INVALID_REQUEST_CODE,
            None,
            None,
            None,
            None,
        )
        .expect("static fields"))
    }));
    let adapter = Arc::new(DeepSeekAdapter::new(dependencies));
    let mut stream = adapter.stream(bare_options("deepseek-official", "m"));
    let chunks = collect(&mut stream);
    assert_eq!(chunks.len(), 1);
    let record = record_of(&chunks[0]);
    assert_eq!(
        record.get("message").and_then(serde_json::Value::as_str),
        Some("route refuses this model")
    );
    assert_eq!(
        record.get("code").and_then(serde_json::Value::as_str),
        Some(INVALID_REQUEST_CODE)
    );
    let prepared = block_on(adapter.prepare_call("deepseek-official", "m"));
    let mut stream = prepared
        .dispatch(bare_options("deepseek-official", "m"))
        .expect("matching config dispatches");
    let chunks = collect(&mut stream);
    assert_eq!(chunks.len(), 1);
    assert_eq!(
        record_of(&chunks[0])
            .get("code")
            .and_then(serde_json::Value::as_str),
        Some(INVALID_REQUEST_CODE)
    );
    assert!(fetch.requests().is_empty());
}

/// The bound scenario: an undeclared model carries the dsh rejection
/// message and the `UNKNOWN_MODEL` code.
#[test]
fn image_request_target_undeclared_model_message() {
    let adapter = adapter_with(RecordedFetch::new(200, RECORDED_RUN_BODY));
    let image = ImageAttachmentRef {
        attachment_id: AttachmentId::new("att-1"),
        media_type: ImageMediaType::Png,
        bytes: 64,
        width: 10,
        height: 10,
        name: None,
        original_dimensions: None,
    };
    let error = adapter
        .request_image_target("deepseek-official", "m", &image)
        .expect_err("uncatalogued model refuses");
    assert_eq!(
        error.message(),
        "DeepSeek model \"m\" has no declared image projection"
    );
    assert_eq!(error.code(), UNKNOWN_MODEL_CODE);
}

/// The bound scenario: the three host warning coordinators emit their
/// dsh warn text on the first occurrence of their dedupe key and
/// nothing on repeats.
#[test]
fn host_warnings_report_first_occurrence() {
    let mut warnings = HostWarnings::default();
    let first = warnings
        .replay_degrade("p", "m", "no-signature")
        .expect("first occurrence");
    assert_eq!(
        first,
        "llm-deepseek: unusable Messages replay state on assistant history for route \"p/m\"; sending provider-neutral content (no-signature)"
    );
    assert!(warnings.replay_degrade("p", "m", "no-signature").is_none());
    assert!(warnings.replay_degrade("p", "m", "other-reason").is_some());
    assert!(
        warnings
            .replay_degrade("other", "m", "no-signature")
            .is_some()
    );

    let omitted = warnings
        .extensions_omitted("p", "m", &["x-field".to_owned()], "boom")
        .expect("first occurrence");
    assert_eq!(
        omitted,
        "llm-deepseek: sending route \"p/m\" without request extension fields x-field because they failed to serialize: boom"
    );
    assert!(
        warnings
            .extensions_omitted("p", "m", &["y-field".to_owned()], "other")
            .is_none()
    );

    let unaccepted = warnings
        .extensions_unaccepted("p", "m", "late")
        .expect("first occurrence");
    assert_eq!(
        unaccepted,
        "llm-deepseek: route \"p/m\" request extension acceptance failed; contributors resend on a later request: late"
    );
    assert!(warnings.extensions_unaccepted("p", "m", "late").is_none());
}

fn durable(known: KnownMessage) -> fr_llm::adapter::RequestMessage {
    fr_llm::adapter::RequestMessage::Durable(WireMessage::Known(Box::new(known)))
}

fn user_msg(number: usize, text: &str) -> KnownMessage {
    KnownMessage::User {
        id: MessageId::new(format!("msg-{number}")),
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: text.to_owned(),
        })],
        source: MessageSource::Known(KnownMessageSource::User {
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }
}

fn developer_msg(number: usize, tool: &str) -> KnownMessage {
    KnownMessage::Developer {
        id: MessageId::new(format!("msg-{number}")),
        content: vec![ContentBlock::Known(KnownContentBlock::ToolAddition {
            tool_name: tool.to_owned(),
        })],
        source: MessageSource::Known(KnownMessageSource::User {
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }
}

// Rust guideline compliant 2026-10-26
