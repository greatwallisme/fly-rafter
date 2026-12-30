use super::*;
use crate::config::resolve_route_profile;
use fr_attachment::AttachmentRead;
use fr_llm::adapter::AbortSignal;
use fr_llm::adapter::RequestMessage;
use fr_llm::error::INVALID_CREDENTIAL_CODE;
use fr_llm::error::MISSING_CREDENTIAL_CODE;
use fr_llm::error::TIMEOUT_CODE;
use fr_llm::error::TRANSPORT_CODE;
use fr_llm::error::{AUTH_CODE, CONTEXT_WINDOW_EXCEEDED_CODE, EMPTY_RESPONSE_CODE};
use fr_net::http::Fetch;
use fr_net::http::HttpMethod;
use fr_net::http::HttpRequest;
use fr_net::http::HttpResponse;
use fr_net::http::TransportError;
use fr_wire::AttachmentId;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::KnownStreamChunk;
use fr_wire::call_config::FinishReason;
use fr_wire::call_config::FinishReasonKind;
use fr_wire::ids::ReasoningEffortId;
use std::io::Cursor;
use std::io::Read;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

/// One recorded completions run: a streamed tool call with usage and
/// the `[DONE]` sentinel.
const RECORDED_TOOL_RUN: &str = concat!(
    "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{\"role\":\"assistant\",\"tool_calls\":",
    "[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"sh\",\"arguments\":\"{\\\"cmd\\\":\\\"ls -la\\\"}\"}}]}}]}\n\n",
    "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
    "data: {\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15,",
    "\"prompt_tokens_details\":{\"cached_tokens\":3}}}\n\n",
    "data: [DONE]\n\n",
);

fn route_profile(api: &str, base_url: &str) -> ResolvedRouteProfile {
    let raw = serde_json::json!({
        "api": api,
        "base-url": base_url,
        "models": [{ "id": "acme-large" }],
    });
    resolve_route_profile("acme", &raw).expect("route resolves")
}

fn with_key(mut profile: ResolvedRouteProfile, reference: &str) -> ResolvedRouteProfile {
    profile.api_key_env = Some(reference.to_owned());
    profile
}

fn reasoning_route() -> ResolvedRouteProfile {
    let raw = serde_json::json!({
        "api": "openai-completions",
        "base-url": "https://gw.example/v1",
        "models": [{
            "id": "acme-think",
            "reasoning-efforts": {
                "off": null,
                "high": "high",
                "xhigh": "xhigh",
            },
        }],
    });
    resolve_route_profile("acme", &raw).expect("route resolves")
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

/// A failing-body response factory (the transport drop face).
struct FailingBodyFetch {
    prefix: &'static str,
}

impl Fetch for FailingBodyFetch {
    fn fetch(&self, _request: HttpRequest) -> Result<HttpResponse, TransportError> {
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: Box::new(FailingAfterPrefix {
                prefix: self.prefix.as_bytes().to_vec(),
                position: 0,
            }),
        })
    }
}

fn options_with(
    fetch: Arc<dyn Fetch>,
    profiles: Vec<ResolvedRouteProfile>,
) -> OpenAiAdapterOptions {
    let routes: BTreeMap<String, ResolvedRouteProfile> = profiles
        .into_iter()
        .map(|profile| (profile.provider.clone(), profile))
        .collect();
    let fetch_for_key = Arc::clone(&fetch);
    let resolve: ResolveApiKeyCallback = Arc::new(move |provider, profile| {
        resolve_env_api_key(
            &|_name: &str| {
                let _ = &fetch_for_key;
                None
            },
            provider,
            profile,
        )
    });
    OpenAiAdapterOptions {
        profiles: Arc::new(move || routes.clone()),
        resolve_api_key: resolve,
        fetch,
        attachments: None,
        image_access: None,
        file_read_path: None,
        now_ms: Arc::new(|| 1_000_000),
    }
}

fn keyed_options(
    fetch: Arc<dyn Fetch>,
    profiles: Vec<ResolvedRouteProfile>,
    env: BTreeMap<String, String>,
) -> OpenAiAdapterOptions {
    let routes: BTreeMap<String, ResolvedRouteProfile> = profiles
        .into_iter()
        .map(|profile| (profile.provider.clone(), profile))
        .collect();
    let resolve: ResolveApiKeyCallback = Arc::new(move |provider, profile| {
        resolve_env_api_key(&|name: &str| env.get(name).cloned(), provider, profile)
    });
    OpenAiAdapterOptions {
        profiles: Arc::new(move || routes.clone()),
        resolve_api_key: resolve,
        fetch,
        attachments: None,
        image_access: None,
        file_read_path: None,
        now_ms: Arc::new(|| 1_000_000),
    }
}

/// The keyed options with one file path resolver (the LLM-14 pin
/// harness).
fn keyed_options_with_file_resolver(
    fetch: Arc<dyn Fetch>,
    profiles: Vec<ResolvedRouteProfile>,
    env: BTreeMap<String, String>,
    resolve_file_path: crate::adapter::FileReadPathCallback,
) -> OpenAiAdapterOptions {
    let routes: BTreeMap<String, ResolvedRouteProfile> = profiles
        .into_iter()
        .map(|profile| (profile.provider.clone(), profile))
        .collect();
    let resolve: ResolveApiKeyCallback = Arc::new(move |provider, profile| {
        resolve_env_api_key(&|name: &str| env.get(name).cloned(), provider, profile)
    });
    OpenAiAdapterOptions {
        profiles: Arc::new(move || routes.clone()),
        resolve_api_key: resolve,
        fetch,
        attachments: None,
        image_access: None,
        file_read_path: Some(resolve_file_path),
        now_ms: Arc::new(|| 1_000_000),
    }
}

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

fn record_of(chunk: &StreamChunk) -> &serde_json::Map<String, serde_json::Value> {
    match chunk {
        StreamChunk::Other(record) => record,
        StreamChunk::Known(_known) => panic!("expected a raw record chunk"),
    }
}

fn finish_of(chunk: &StreamChunk) -> &FinishReason {
    let StreamChunk::Known(KnownStreamChunk::Finish { reason, .. }) = chunk else {
        panic!("expected a finish chunk");
    };
    reason
}

fn finish_code(chunk: &StreamChunk) -> String {
    match finish_of(chunk) {
        FinishReason::Known(
            FinishReasonKind::Error { failure } | FinishReasonKind::Aborted { failure },
        ) => failure.code.clone(),
        _ => String::new(),
    }
}

/// The B2 hookup (Q84-B2/Q85-C): the real adapter drives one
/// generation through the shared fr-llm hub; the settle drain pulls
/// the recorded tool run and its terminal settlement.
#[test]
fn generation_hub_drives_the_recorded_run() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = Arc::new(OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    )));
    let service = fr_llm::generation::GenerationService::new(fr_llm::generation::quiet_notify());
    service.register_source(
        "acme",
        Arc::new(fr_llm::generation::AdapterSource::new(adapter)),
    );
    let id = service
        .begin(bare_options("acme", "acme-large"), None)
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
    assert!(chunks.len() > 1, "the recorded run flows");
    let last = serde_json::to_value(&chunks[chunks.len() - 1]).expect("last chunk json");
    assert_eq!(last["type"], "finish", "terminal settlement lands");
}

/// A response body that releases its first frames, blocks on a gate,
/// then releases the rest — so the consumer's incremental delivery is
/// observable while the worker is still parked mid-response.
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
        let (lock, condvar) = &*self.gate;
        let mut open = lock.lock().expect("gate lock");
        while !*open {
            open = condvar.wait(open).expect("gate wait");
        }
        drop(open);
        let suffix = &self.suffix;
        let offset = self.position - self.prefix.len();
        let take = (suffix.len() - offset).min(buf.len());
        buf[..take].copy_from_slice(&suffix[offset..offset + take]);
        self.position += take;
        Ok(take)
    }
}

/// Serves the split SSE through a gated body so the test can observe
/// a chunk the worker produced before the response closes.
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
/// chunk the worker produced while the response is still open. On the
/// settlement-batched defect the hub sees nothing until the gate
/// opens; here the prefix's chunk arrives while the gate is closed.
#[test]
fn generation_hub_surfaces_chunks_before_the_worker_finishes() {
    // Split after the first tool-call data line so the prefix ends
    // mid-stream (no terminal settlement yet).
    let split_at = RECORDED_TOOL_RUN
        .find("data: {\"id\":\"c1\",\"choices\":[{\"delta\":{},\"finish_reason\"")
        .expect("the finish_reason frame follows the tool-call delta");
    let prefix = RECORDED_TOOL_RUN.as_bytes()[..split_at].to_vec();
    let suffix = RECORDED_TOOL_RUN.as_bytes()[split_at..].to_vec();
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let prefix_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fetch = Arc::new(GatedFetch {
        prefix,
        suffix,
        gate: Arc::clone(&gate),
        prefix_done: Arc::clone(&prefix_done),
    });
    let adapter = Arc::new(OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    )));
    let service = fr_llm::generation::GenerationService::new(fr_llm::generation::quiet_notify());
    service.register_source(
        "acme",
        Arc::new(fr_llm::generation::AdapterSource::new(adapter)),
    );
    let id = service
        .begin(bare_options("acme", "acme-large"), None)
        .expect("begin starts without waiting on the network");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !prefix_done.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(
            std::time::Instant::now() < deadline,
            "the worker never consumed the prefix"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut batched_before_release = false;
    let probe_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < probe_deadline {
        let batch = service.drain(&id).expect("drain settles");
        if !batch.chunks.is_empty() {
            batched_before_release = true;
            assert!(
                !batch.done,
                "the prefix chunk must arrive before the terminal settlement, while the worker is still parked"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        batched_before_release,
        "the hub surfaced no chunk from the open response: the producer woke only at settlement (the batch-at-close defect)"
    );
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
/// history is projected to its deterministic handle text before the
/// wire conversion — the posted completions body names the
/// read-only copy path and carries no `file` block (dsh adapterStream
/// unconditional projection, one behavior across every route).
#[test]
fn openai_projects_file_blocks_to_handle_text_before_dispatch() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options_with_file_resolver(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
        Arc::new(|_reference| Some("/exec/notes.md".to_owned())),
    ));
    let mut options = bare_options("acme", "acme-large");
    let reference: fr_wire::FileAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "c".repeat(64)),
        "name": "notes.md",
        "bytes": 128,
    }))
    .expect("reference");
    options.messages = vec![RequestMessage::UserInput {
        content: vec![
            ContentBlock::Known(KnownContentBlock::Text {
                text: "review this".to_owned(),
            }),
            ContentBlock::Known(KnownContentBlock::File {
                attachment: reference,
            }),
        ],
    }];
    let mut stream = adapter.stream(options);
    let chunks = collect(&mut stream);
    let last = serde_json::to_value(&chunks[chunks.len() - 1]).expect("last chunk json");
    assert_eq!(
        last["type"], "finish",
        "the projected request still settles"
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
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut options = bare_options("acme", "acme-large");
    let reference: fr_wire::FileAttachmentRef = serde_json::from_value(serde_json::json!({
        "attachmentId": format!("sha256:{}", "d".repeat(64)),
        "name": "notes.md",
        "bytes": 128,
    }))
    .expect("reference");
    options.messages = vec![RequestMessage::UserInput {
        content: vec![ContentBlock::Known(KnownContentBlock::File {
            attachment: reference,
        })],
    }];
    let mut stream = adapter.stream(options);
    let chunks = collect(&mut stream);
    let last = serde_json::to_value(&chunks[chunks.len() - 1]).expect("last chunk json");
    assert_eq!(last["type"], "finish", "the degraded request still settles");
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

/// The base-url override scenario: a custom endpoint receives the
/// request at the joined completions resource path — never a
/// hard-coded provider address.
#[test]
fn openai_base_url_overrides_endpoint() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.internal/acme"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut stream = adapter.stream(bare_options("acme", "acme-large"));
    collect(&mut stream);
    let requests = fetch.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url, "https://gw.internal/acme/chat/completions");
    assert_eq!(requests[0].method, HttpMethod::Post);
    assert!(!requests[0].url.contains("api.openai.com"));
}

/// A distinct responses route targets `/responses` under its own
/// base-url with the SDK join (trailing slash collapses).
#[test]
fn responses_route_targets_responses_path() {
    let fetch = RecordedFetch::new(200, "");
    let responses_profile = {
        let raw = serde_json::json!({
            "api": "openai-responses",
            "base-url": "https://gw.internal/acme/",
            "models": [{ "id": "acme-r" }],
        });
        resolve_route_profile("acme-r", &raw).expect("route resolves")
    };
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(responses_profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut stream = adapter.stream(bare_options("acme-r", "acme-r"));
    collect(&mut stream);
    let requests = fetch.requests();
    assert_eq!(requests[0].url, "https://gw.internal/acme/responses");
}

/// The undeclared-model scenario: the request refuses with the
/// verbatim message naming the model, no network I/O happens, and no
/// catalog fallback exists to save it.
#[test]
fn openai_undeclared_model_refuses_without_catalog() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(options_with(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![route_profile("openai-completions", "https://gw.example/v1")],
    ));
    let mut stream = adapter.stream(bare_options("acme", "gpt-imagination"));
    let chunks = collect(&mut stream);
    assert_eq!(chunks.len(), 1);
    let record = record_of(&chunks[0]);
    assert_eq!(
        record.get("message").and_then(serde_json::Value::as_str),
        Some("fr-llm-openai provider \"acme\" has no configured model \"gpt-imagination\"")
    );
    assert_eq!(
        record.get("code").and_then(serde_json::Value::as_str),
        Some("UNKNOWN_MODEL")
    );
    assert!(fetch.requests().is_empty());
}

/// The fail-settle scenario: a transport drop mid-body settles as one
/// usage plus one error finish — no terminal fr-error record — and a
/// completed tool call's durable arguments stay byte-identical to the
/// provider's raw string.
#[test]
fn openai_fail_settle_emits_usage_and_error_finish() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut clean = adapter.stream(bare_options("acme", "acme-large"));
    let chunks = collect(&mut clean);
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
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    assert_eq!(
        tags,
        [
            "block-start",
            "tool-call-delta",
            "block-end",
            "usage",
            "finish"
        ]
    );
    // The durable tool-call arguments re-stringify to exactly the
    // provider's raw bytes (the Q75-C contract face).
    let StreamChunk::Known(KnownStreamChunk::BlockEnd { block, .. }) = &chunks[2] else {
        panic!("expected the tool-call block end");
    };
    let ContentBlock::Known(KnownContentBlock::ToolCall { arguments, .. }) = block else {
        panic!("expected a tool-call block");
    };
    assert_eq!(arguments, r#"{"cmd":"ls -la"}"#);
    assert!(matches!(
        finish_of(&chunks[4]),
        FinishReason::Known(FinishReasonKind::ToolCalls)
    ));

    // The drop face: chunks before the drop stay, then usage plus an
    // error finish classified from the transport wording.
    let failing: Arc<dyn Fetch> = Arc::new(FailingBodyFetch {
        prefix: "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
    });
    let adapter = OpenAiAdapter::new(keyed_options(
        failing,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut dropped = adapter.stream(bare_options("acme", "acme-large"));
    let chunks = collect(&mut dropped);
    assert_eq!(chunks.len(), 4);
    let StreamChunk::Known(KnownStreamChunk::Usage { usage }) = &chunks[2] else {
        panic!("expected the settle usage");
    };
    assert_eq!(usage.input_tokens, 0);
    let reason = finish_of(&chunks[3]);
    let FinishReason::Known(FinishReasonKind::Error { failure }) = reason else {
        panic!("expected an error finish");
    };
    assert_eq!(failure.code, TRANSPORT_CODE);
    assert_eq!(failure.message, "connection reset");
}

/// The admission chain refuses before any network I/O: the `stop`
/// face, the unowned route, the unsupported reasoning effort, and
/// the named-credential miss.
#[test]
fn admission_refuses_before_network() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(reasoning_route(), "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut options = bare_options("acme", "acme-think");
    options.stop = Some(vec!["END".to_owned()]);
    let chunks = collect(&mut adapter.stream(options));
    assert_eq!(
        record_of(&chunks[0])
            .get("message")
            .and_then(serde_json::Value::as_str),
        Some("fr-llm-openai does not support GenerateOptions.stop")
    );
    assert_eq!(
        record_of(&chunks[0])
            .get("code")
            .and_then(serde_json::Value::as_str),
        Some("UNSUPPORTED_OPTION")
    );

    let chunks = collect(&mut adapter.stream(bare_options("other", "acme-think")));
    assert_eq!(
        record_of(&chunks[0])
            .get("message")
            .and_then(serde_json::Value::as_str),
        Some("fr-llm-openai adapter does not own provider \"other\"")
    );

    let mut options = bare_options("acme", "acme-think");
    options.reasoning_effort = Some(ReasoningEffortId::new("minimal"));
    let chunks = collect(&mut adapter.stream(options));
    assert_eq!(
        record_of(&chunks[0])
            .get("message")
            .and_then(serde_json::Value::as_str),
        Some(
            "fr-llm-openai provider \"acme\" model \"acme-think\" does not support \
             reasoning effort \"minimal\""
        )
    );

    // A declared-valueless off stays selectable (the SendNothing
    // face): the request streams instead of refusing.
    let mut options = bare_options("acme", "acme-think");
    options.reasoning_effort = Some(ReasoningEffortId::new("off"));
    let chunks = collect(&mut adapter.stream(options));
    assert!(
        !chunks
            .iter()
            .any(|chunk| matches!(chunk, StreamChunk::Other(_))),
        "off is selectable and the request proceeds"
    );
    // Only the off request reached the network; the three refusals
    // above never did.
    assert_eq!(fetch.requests().len(), 1);
}

/// The header pin: attribution first, the bearer credential, the JSON
/// content type, and the route headers merged last (they override the
/// credential and every protocol default but attribution); the
/// session-affinity trio rides only with a session id on an endpoint
/// that asks for it.
#[test]
fn headers_pin_attribution_bearer_and_route_merge() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let mut profile = with_key(
        route_profile("openai-completions", "https://gw.example/v1"),
        "ACME_KEY",
    );
    profile.headers = vec![("x-route".to_owned(), "1".to_owned())];
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![profile],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut stream = adapter.stream(bare_options("acme", "acme-large"));
    collect(&mut stream);
    let request = &fetch.requests()[0];
    let names: Vec<&str> = request
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "user-agent",
            "authorization",
            "accept",
            "x-stainless-retry-count",
            "x-stainless-lang",
            "x-stainless-package-version",
            "x-stainless-os",
            "x-stainless-arch",
            "x-stainless-runtime",
            "x-stainless-runtime-version",
            "content-type",
            "x-route",
        ]
    );
    assert!(request.headers[0].1.starts_with("fly-rafter/"));
    assert_eq!(request.headers[1].1, "Bearer sk-test");
    assert_eq!(request.headers[2].1, "application/json");

    // The affinity trio: a session id rides the default openai format
    // only when the compat switch sends it (the default openai
    // endpoint detection does not).
    let mut options = bare_options("acme", "acme-large");
    options.session_id = Some(fr_wire::SessionId::new("sess-1"));
    let mut stream = adapter.stream(options);
    collect(&mut stream);
    let request = &fetch.requests()[1];
    assert!(
        !request
            .headers
            .iter()
            .any(|(name, _)| name == "x-client-request-id"),
        "the default openai endpoint sends no affinity headers"
    );
}

/// The telemetry family carries fr's own facts (verdict 3): the
/// language and runtime identity, this crate's version twice, the
/// true host OS and CPU on the SDK spellings, the D11 single attempt
/// as a zero retry count, and the seconds-truncated timeout only
/// when the route configured one.
#[test]
fn telemetry_family_pins_fr_facts_and_conditionals() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut stream = adapter.stream(bare_options("acme", "acme-large"));
    collect(&mut stream);
    let request = &fetch.requests()[0];
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(header("x-stainless-retry-count"), Some("0"));
    assert_eq!(header("x-stainless-timeout"), None);
    assert_eq!(header("x-stainless-lang"), Some("rust"));
    assert_eq!(
        header("x-stainless-package-version"),
        Some(env!("CARGO_PKG_VERSION"))
    );
    let expected_os = match std::env::consts::OS {
        "macos" => "MacOS",
        "linux" => "Linux",
        "windows" => "Windows",
        "freebsd" => "FreeBSD",
        "openbsd" => "OpenBSD",
        raw => raw,
    };
    assert_eq!(header("x-stainless-os"), Some(expected_os));
    assert!(header("x-stainless-arch").is_some_and(|arch| !arch.is_empty()));
    assert_eq!(header("x-stainless-runtime"), Some("fly-rafter"));
    assert_eq!(
        header("x-stainless-runtime-version"),
        Some(env!("CARGO_PKG_VERSION"))
    );

    // The timeout header rides seconds-truncated when configured.
    let mut profile = with_key(
        route_profile("openai-completions", "https://gw.example/v1"),
        "ACME_KEY",
    );
    profile.timeout_ms = Some(1_500);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![profile],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut stream = adapter.stream(bare_options("acme", "acme-large"));
    collect(&mut stream);
    let request = &fetch.requests()[1];
    let timeout = request
        .headers
        .iter()
        .find(|(name, _)| name == "x-stainless-timeout")
        .map(|(_, value)| value.as_str());
    assert_eq!(timeout, Some("1"));
}

/// The affinity faces: the responses client gates on the session id
/// alone and sends the openai-format pair without the completions
/// affinity claim; an openrouter-detected completions route sends
/// `x-session-id` alone (the openai-format completions trio is
/// structurally unreachable here: its compat switch is withheld and
/// the detection couples sending with the openrouter format).
#[test]
fn affinity_headers_pin_both_protocol_gates() {
    let fetch = RecordedFetch::new(200, "");
    let responses_profile = {
        let raw = serde_json::json!({
            "api": "openai-responses",
            "base-url": "https://gw.example/v1",
            "models": [{ "id": "acme-r" }],
        });
        resolve_route_profile("acme-r", &raw).expect("route resolves")
    };
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(responses_profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut options = bare_options("acme-r", "acme-r");
    options.session_id = Some(fr_wire::SessionId::new("sess-1"));
    let mut stream = adapter.stream(options);
    collect(&mut stream);
    let request = &fetch.requests()[0];
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(header("session_id"), Some("sess-1"));
    assert_eq!(header("x-client-request-id"), Some("sess-1"));
    assert_eq!(header("x-session-affinity"), None);

    let openrouter_profile = {
        let raw = serde_json::json!({
            "api": "openai-completions",
            "base-url": "https://openrouter.ai/api/v1",
            "models": [{ "id": "acme-or" }],
        });
        resolve_route_profile("openrouter", &raw).expect("route resolves")
    };
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(openrouter_profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut options = bare_options("openrouter", "acme-or");
    options.session_id = Some(fr_wire::SessionId::new("sess-2"));
    let mut stream = adapter.stream(options);
    collect(&mut stream);
    let request = &fetch.requests()[1];
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(header("x-session-id"), Some("sess-2"));
    assert_eq!(header("session_id"), None);
    assert_eq!(header("x-client-request-id"), None);
}

/// A route-level `session-id-header` stamps the conversation's session
/// id on both protocols, independent of cache retention, and the dynamic
/// id wins over a static route header.
#[test]
fn configured_session_id_header_pins_conversation_id_on_both_protocols() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let completions_profile = {
        let raw = serde_json::json!({
            "api": "openai-completions",
            "base-url": "https://gw.example/v1",
            "cache-retention": "none",
            "session-id-header": "x-session-conversation",
            "headers": { "x-session-conversation": "static-route-value" },
            "models": [{ "id": "acme-k" }],
        });
        with_key(
            resolve_route_profile("acme", &raw).expect("route resolves"),
            "ACME_API_KEY",
        )
    };
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![completions_profile],
        BTreeMap::from([("ACME_API_KEY".to_owned(), "sk_test".to_owned())]),
    ));
    let mut options = bare_options("acme", "acme-k");
    options.session_id = Some(fr_wire::SessionId::new("ses_conversation_1"));
    let mut stream = adapter.stream(options);
    collect(&mut stream);
    let request = &fetch.requests()[0];
    let values = |name: &str| {
        request
            .headers
            .iter()
            .filter(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(values("x-session-conversation"), vec!["ses_conversation_1"]);

    let responses_profile = {
        let raw = serde_json::json!({
            "api": "openai-responses",
            "base-url": "https://gw.example/v1",
            "session-id-header": "x-session-conversation",
            "models": [{ "id": "acme-k" }],
        });
        with_key(
            resolve_route_profile("acme", &raw).expect("route resolves"),
            "ACME_API_KEY",
        )
    };
    let fetch = RecordedFetch::new(200, "");
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![responses_profile],
        BTreeMap::from([("ACME_API_KEY".to_owned(), "sk_test".to_owned())]),
    ));
    let mut options = bare_options("acme", "acme-k");
    options.session_id = Some(fr_wire::SessionId::new("ses_conversation_2"));
    let mut stream = adapter.stream(options);
    collect(&mut stream);
    let request = &fetch.requests()[0];
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(header("x-session-conversation"), Some("ses_conversation_2"));
}

/// The unnamed-route credential face: no key and no authorization
/// header settles as the error event with the verbatim SDK message.
#[test]
fn missing_key_settles_as_event_with_sdk_text() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(options_with(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![route_profile("openai-completions", "https://gw.example/v1")],
    ));
    let mut stream = adapter.stream(bare_options("acme", "acme-large"));
    let chunks = collect(&mut stream);
    assert_eq!(chunks.len(), 2);
    let StreamChunk::Known(KnownStreamChunk::Usage { .. }) = &chunks[0] else {
        panic!("expected the settle usage");
    };
    let FinishReason::Known(FinishReasonKind::Error { failure }) = finish_of(&chunks[1]) else {
        panic!("expected an error finish");
    };
    assert_eq!(failure.message, "No API key for provider: acme");
    assert_eq!(failure.code, "PI_AI_ERROR");
    assert!(fetch.requests().is_empty());
}

/// The named-credential texts: the miss, the blank key, and the
/// header-unsafe key.
#[test]
fn credential_texts_pin_the_q66b_adaptation() {
    let profile = with_key(
        route_profile("openai-completions", "https://gw.example/v1"),
        "ACME_KEY",
    );
    let miss = resolve_env_api_key(&|_| None, "acme", &profile).expect_err("miss");
    assert_eq!(miss.code(), MISSING_CREDENTIAL_CODE);
    assert_eq!(
        miss.message(),
        "fr-llm-openai: no credential for provider route \"acme\"; its profile resolves \
         ACME_KEY, which is not set — set ACME_KEY in the fly-rafter configuration, or \
         export it in the launching environment, and remove api-key-env only if this \
         provider should authenticate from the ambient environment"
    );
    let blank =
        resolve_env_api_key(&|_| Some("   ".to_owned()), "acme", &profile).expect_err("blank");
    assert_eq!(blank.code(), INVALID_CREDENTIAL_CODE);
    assert!(
        blank
            .message()
            .contains("is blank; set ACME_KEY to the raw key")
    );
    let unsafe_key = resolve_env_api_key(&|_| Some("sk-\u{00e9}".to_owned()), "acme", &profile)
        .expect_err("unsafe");
    assert_eq!(unsafe_key.code(), INVALID_CREDENTIAL_CODE);
    assert!(
        unsafe_key
            .message()
            .contains("characters no HTTP header can carry")
    );
    // A named miss surfaces as the terminal fr-error record.
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(options_with(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![profile],
    ));
    let chunks = collect(&mut adapter.stream(bare_options("acme", "acme-large")));
    assert_eq!(
        record_of(&chunks[0])
            .get("code")
            .and_then(serde_json::Value::as_str),
        Some("MISSING_CREDENTIAL")
    );
    assert!(fetch.requests().is_empty());
}

/// The non-2xx faces: completions formats the status and body without
/// a prefix and classifies; responses adds the provider prefix and
/// the ChatGPT-usage hint on the subscription-sharing quota failure.
#[test]
fn non_2xx_settles_with_protocol_arms() {
    let fetch = RecordedFetch::new(401, r#"{"error":{"message":"bad key"}}"#);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let chunks = collect(&mut adapter.stream(bare_options("acme", "acme-large")));
    assert_eq!(chunks.len(), 2);
    let FinishReason::Known(FinishReasonKind::Error { failure }) = finish_of(&chunks[1]) else {
        panic!("expected an error finish");
    };
    assert_eq!(failure.code, AUTH_CODE);
    assert_eq!(failure.message, r#"401: {"error":{"message":"bad key"}}"#);

    let responses_profile = {
        let raw = serde_json::json!({
            "api": "openai-responses",
            "base-url": "https://gw.example/v1",
            "models": [{ "id": "acme-r" }],
        });
        resolve_route_profile("acme-r", &raw).expect("route resolves")
    };
    let fetch = RecordedFetch::new(
        429,
        r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"quota"}}"#,
    );
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(responses_profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let chunks = collect(&mut adapter.stream(bare_options("acme-r", "acme-r")));
    let FinishReason::Known(FinishReasonKind::Error { failure }) = finish_of(&chunks[1]) else {
        panic!("expected an error finish");
    };
    assert_eq!(
        failure.message,
        "acme-r API error (429): {\"error\":{\"code\":\
         \"subscription_sharing_usage_limit_exceeded\",\"message\":\"quota\"}}\n\
         Check your ChatGPT usage: https://chatgpt.com/settings/usage"
    );
    assert_eq!(failure.code, "RATE_LIMIT");
}

/// The done-path settlement: a clean stop with no content blocks is
/// the degenerate empty completion, and the usage-driven overflow
/// case re-settles a stopped stream.
#[test]
fn done_settlement_pins_empty_and_overflow_faces() {
    let empty_run = concat!(
        "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let fetch = RecordedFetch::new(200, empty_run);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let chunks = collect(&mut adapter.stream(bare_options("acme", "acme-large")));
    assert_eq!(finish_code(&chunks[chunks.len() - 1]), EMPTY_RESPONSE_CODE);

    let overflow_run = concat!(
        "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
        "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"usage\":{\"prompt_tokens\":900,\"completion_tokens\":1,",
        "\"total_tokens\":901}}\n\n",
        "data: [DONE]\n\n",
    );
    let mut tiny_profile = with_key(
        route_profile("openai-completions", "https://gw.example/v1"),
        "ACME_KEY",
    );
    tiny_profile.catalog.models[0].context_window = 800;
    let fetch = RecordedFetch::new(200, overflow_run);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![tiny_profile],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let chunks = collect(&mut adapter.stream(bare_options("acme", "acme-large")));
    assert_eq!(
        finish_code(&chunks[chunks.len() - 1]),
        CONTEXT_WINDOW_EXCEEDED_CODE
    );
}

/// The watchdog face: an idle deadline that fires while the response
/// waits maps to the adapted verbatim timeout record.
#[test]
fn idle_timeout_maps_to_adapted_record() {
    let fetch = RecordedFetch::slow(200, RECORDED_TOOL_RUN, Duration::from_millis(80));
    let mut profile = route_profile("openai-completions", "https://gw.example/v1");
    profile.stream_idle_timeout_ms = 10.0;
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let chunks = collect(&mut adapter.stream(bare_options("acme", "acme-large")));
    assert_eq!(chunks.len(), 1);
    let record = record_of(&chunks[0]);
    assert_eq!(
        record.get("message").and_then(serde_json::Value::as_str),
        Some("fr-llm-openai stream idle timeout after 10ms")
    );
    assert_eq!(
        record.get("code").and_then(serde_json::Value::as_str),
        Some(TIMEOUT_CODE)
    );
}

/// The caller-cancellation face: an already-aborted signal settles as
/// the aborted finish with the pi-ai terminal-gate wording.
#[test]
fn caller_abort_settles_aborted_finish() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let signal = AbortSignal::new();
    signal.abort();
    let mut options = bare_options("acme", "acme-large");
    options.signal = Some(signal);
    let chunks = collect(&mut adapter.stream(options));
    assert_eq!(chunks.len(), 2);
    assert!(
        matches!(
            finish_of(&chunks[1]),
            FinishReason::Known(FinishReasonKind::Aborted { failure }) if failure.message == "Request was aborted"
        ),
        "the aborted finish carries the pi-ai wording"
    );
}

/// The whole-request deadline of `timeout-ms` settles with the SDK
/// timeout wording.
#[test]
fn request_deadline_settles_sdk_timeout_text() {
    let fetch = RecordedFetch::slow(200, RECORDED_TOOL_RUN, Duration::from_millis(120));
    let mut profile = route_profile("openai-completions", "https://gw.example/v1");
    profile.timeout_ms = Some(20);
    let started = std::time::Instant::now();
    let mut options = keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    );
    options.now_ms = Arc::new(move || u64::try_from(started.elapsed().as_millis()).unwrap_or(0));
    let adapter = OpenAiAdapter::new(options);
    let chunks = collect(&mut adapter.stream(bare_options("acme", "acme-large")));
    let FinishReason::Known(FinishReasonKind::Error { failure }) =
        finish_of(&chunks[chunks.len() - 1])
    else {
        panic!("expected an error finish");
    };
    assert_eq!(failure.message, "Request timed out.");
    assert_eq!(failure.code, TIMEOUT_CODE);
}

/// The image gates refuse before the network: a non-vision model, and
/// a vision model without the attachment service.
#[test]
fn image_gates_refuse_without_attachments() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(
            route_profile("openai-completions", "https://gw.example/v1"),
            "ACME_KEY",
        )],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut options = bare_options("acme", "acme-large");
    options.messages = vec![image_user_message()];
    let chunks = collect(&mut adapter.stream(options));
    assert_eq!(
        record_of(&chunks[0])
            .get("message")
            .and_then(serde_json::Value::as_str),
        Some("fr-llm-openai model \"acme-large\" does not support image input")
    );
    assert_eq!(
        record_of(&chunks[0])
            .get("code")
            .and_then(serde_json::Value::as_str),
        Some("UNSUPPORTED_CONTENT")
    );

    let vision_profile = {
        let raw = serde_json::json!({
            "api": "openai-completions",
            "base-url": "https://gw.example/v1",
            "models": [{ "id": "acme-vision", "input": ["text", "image"] }],
        });
        resolve_route_profile("acme", &raw).expect("route resolves")
    };
    let adapter = OpenAiAdapter::new(keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(vision_profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    ));
    let mut options = bare_options("acme", "acme-vision");
    options.messages = vec![image_user_message()];
    let chunks = collect(&mut adapter.stream(options));
    assert_eq!(
        record_of(&chunks[0])
            .get("message")
            .and_then(serde_json::Value::as_str),
        Some("fr-llm-openai image input requires the durable attachment service")
    );
    assert!(fetch.requests().is_empty());
}

/// An image in a non-user, non-tool message refuses with the adapted
/// history-shape text.
#[test]
fn image_in_assistant_history_refuses() {
    let vision_profile = {
        let raw = serde_json::json!({
            "api": "openai-completions",
            "base-url": "https://gw.example/v1",
            "models": [{ "id": "acme-vision", "input": ["text", "image"] }],
        });
        resolve_route_profile("acme", &raw).expect("route resolves")
    };
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let mut options = keyed_options(
        Arc::clone(&fetch) as Arc<dyn Fetch>,
        vec![with_key(vision_profile, "ACME_KEY")],
        BTreeMap::from([("ACME_KEY".to_owned(), "sk-test".to_owned())]),
    );
    // The attachment service present, so the history-shape check is
    // the refusal that fires (it never reads the store).
    options.attachments = Some(Arc::new(EmptyAttachments));
    let adapter = OpenAiAdapter::new(options);
    let assistant_image =
        RequestMessage::Durable(fr_wire::Message::Known(Box::new(assistant_image_message())));
    let mut options = bare_options("acme", "acme-vision");
    options.messages = vec![assistant_image];
    let chunks = collect(&mut adapter.stream(options));
    assert_eq!(
        record_of(&chunks[0])
            .get("message")
            .and_then(serde_json::Value::as_str),
        Some("fr-llm-openai cannot represent an image in an in-history assistant message")
    );
    assert!(fetch.requests().is_empty());
}

/// An attachment store the history-shape refusal never reaches.
struct EmptyAttachments;

impl AttachmentRead for EmptyAttachments {
    fn read_image_request(
        &self,
        _reference: &ImageAttachmentRef,
        _target: fr_llm::adapter::ImageRequestTarget,
        _signal: Option<&AbortSignal>,
    ) -> Result<fr_attachment::request_image::RequestImageAttachment, fr_attachment::AttachmentError>
    {
        unreachable!("the history-shape refusal fires before any read")
    }
}

/// The prepared call binds one frozen profiles generation: dispatch
/// still serves the prepared route after the live profiles change,
/// and the metadata comes from the same snapshot.
#[test]
fn prepare_call_dispatches_the_frozen_generation() {
    let fetch = RecordedFetch::new(200, RECORDED_TOOL_RUN);
    let live: Arc<Mutex<Vec<ResolvedRouteProfile>>> = Arc::new(Mutex::new(vec![with_key(
        route_profile("openai-completions", "https://gw.example/v1"),
        "ACME_KEY",
    )]));
    let resolve: ResolveApiKeyCallback = Arc::new(|provider, profile| {
        resolve_env_api_key(
            &|name: &str| (name == "ACME_KEY").then(|| "sk-test".to_owned()),
            provider,
            profile,
        )
    });
    let options = OpenAiAdapterOptions {
        profiles: {
            let live = Arc::clone(&live);
            Arc::new(move || {
                live.lock()
                    .expect("live lock")
                    .iter()
                    .map(|profile| (profile.provider.clone(), profile.clone()))
                    .collect()
            })
        },
        resolve_api_key: resolve,
        fetch: Arc::clone(&fetch) as Arc<dyn Fetch>,
        attachments: None,
        image_access: None,
        file_read_path: None,
        now_ms: Arc::new(|| 1_000_000),
    };
    let adapter = Arc::new(OpenAiAdapter::new(options));
    let prepared = block_on(adapter.prepare_call("acme", "acme-large"));
    assert_eq!(prepared.model().name, "acme-large");
    // The live route moves away; the frozen generation still serves.
    live.lock().expect("live lock").push(route_profile(
        "openai-responses",
        "https://other.example/v1",
    ));
    let mut stream = prepared
        .dispatch(bare_options("acme", "acme-large"))
        .expect("frozen generation dispatches");
    let chunks = collect(&mut stream);
    assert!(
        !chunks
            .iter()
            .any(|chunk| matches!(chunk, StreamChunk::Other(_)))
    );
    assert_eq!(fetch.requests().len(), 1);
    assert_eq!(
        fetch.requests()[0].url,
        "https://gw.example/v1/chat/completions"
    );
}

fn image_user_message() -> RequestMessage {
    RequestMessage::UserInput {
        content: vec![ContentBlock::Known(KnownContentBlock::Image {
            attachment: ImageAttachmentRef {
                attachment_id: AttachmentId::new("att-1"),
                media_type: fr_wire::content::ImageMediaType::Png,
                bytes: 64,
                width: 10,
                height: 10,
                name: None,
                original_dimensions: None,
            },
            offloaded: None,
        })],
    }
}

fn assistant_image_message() -> fr_wire::message::KnownMessage {
    fr_wire::message::KnownMessage::Assistant {
        id: fr_wire::ids::MessageId::new("m-1"),
        content: vec![ContentBlock::Known(KnownContentBlock::Image {
            attachment: ImageAttachmentRef {
                attachment_id: AttachmentId::new("att-2"),
                media_type: fr_wire::content::ImageMediaType::Png,
                bytes: 64,
                width: 10,
                height: 10,
                name: None,
                original_dimensions: None,
            },
            offloaded: None,
        })],
        source: fr_wire::message::MessageSource::Known(
            fr_wire::message::KnownMessageSource::Model {
                provider: "acme".to_owned(),
                model: "acme-vision".to_owned(),
                replay_state: None,
                extra: fr_wire::RawObject::new(),
            },
        ),
        extra: fr_wire::RawObject::new(),
    }
}

// Rust guideline compliant 2026-10-27

/// The 36f resolution chain (spec: 三 provider api-key 解析经
/// store): the production lookup consults the managed store before
/// the ambient environment; the absent service falls back to it.
#[test]
fn credential_store_resolution_openai_wins_over_the_environment() {
    let profile = with_key(
        route_profile("openai-completions", "https://api.openai.com/v1"),
        "OPENAI_API_KEY",
    );
    let store = |service: &str, method: u32, payload: &[u8]| {
        assert_eq!(service, fr_wire::services::credentials::SERVICE_NAME);
        assert_eq!(method, fr_wire::services::credentials::METHOD_RESOLVE);
        assert_eq!(payload, br#"{"ref":"OPENAI_API_KEY"}"#);
        Ok(br#"{"value":"sk-store","source":"file"}"#.to_vec())
    };
    // SAFETY: the harness serializes tests; the variable is restored
    // before the test ends.
    unsafe { std::env::set_var("OPENAI_API_KEY", "sk-ambient") };
    let lookup = |name: &str| {
        fr_credentials::resolve_credential(store, name)
            .or_else(|| fr_config::process::var(name).ok())
    };
    let hit = super::resolve_env_api_key(&lookup, "openai", &profile).expect("resolves");
    assert_eq!(
        hit.as_deref(),
        Some("sk-store"),
        "the store outranks the environment"
    );
    let absent = |_service: &str, _method: u32, _payload: &[u8]| Err("undeclared".to_owned());
    let lookup = |name: &str| {
        fr_credentials::resolve_credential(absent, name)
            .or_else(|| fr_config::process::var(name).ok())
    };
    let hit = super::resolve_env_api_key(&lookup, "openai", &profile).expect("resolves");
    assert_eq!(
        hit.as_deref(),
        Some("sk-ambient"),
        "the absent service falls back"
    );
    // SAFETY: same single-threaded test context as the set above.
    unsafe { std::env::remove_var("OPENAI_API_KEY") };
}

/// The route target derives the effective per-image cap from the
/// aggregate allocation and the 2000px default dimensions
/// (dsh `resolveImageRequestBudget` / `requestImageTarget`).
#[test]
fn route_image_target_uses_allocated_cap_and_default_dimensions() {
    let mut profile = route_profile("openai-completions", "https://gw.example/v1");
    profile.max_request_image_bytes = 20 * 1024 * 1024;
    profile.request_image_budget_count = 20;
    profile.request_image_max_bytes = 2 * 1024 * 1024;
    let image = fr_wire::ImageAttachmentRef {
        attachment_id: AttachmentId::new("a"),
        media_type: fr_wire::ImageMediaType::Png,
        bytes: 100,
        width: 4096,
        height: 2048,
        name: None,
        original_dimensions: None,
    };
    let target = super::route_image_target(&image, &profile);
    // allocated = floor(20 MiB / 20 / 4) * 3 = 786_432 raw bytes.
    assert_eq!(target.max_image_bytes, 786_432);
    assert_eq!(target.image_target_bytes, 786_432);
    assert_eq!((target.width, target.height), (2000, 1000));
}
