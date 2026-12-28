use super::{
    NowMsCallback, OpenAiAdapterOptions, PI_CACHE_RETENTION_ENV, ProtocolTranslator, RequestPlan,
    completions_wire_messages, has_tool_history, image_resolver, prepare_history,
    usage_input_with_cache_read,
};
use crate::codes::NO_ADAPTER_CODE;
use crate::codes::UNKNOWN_MODEL_CODE;
use crate::compat::Api;
use crate::compat::ResolvedCompat;
use crate::compat::SessionAffinityFormat;
use crate::config::CacheRetention;
use crate::config::ResolvedRouteProfile;
use crate::error_body::format_provider_error;
use crate::error_body::normalize as normalize_error_body;
use crate::estimate::clamp_max_tokens_to_context;
use crate::history_transform::IdNormalization;
use crate::history_transform::RouteIdentity;
use crate::history_transform::transform_history;
use crate::models::Modality;
use crate::models::ModelDescriptor;
use crate::params::BuildParamsOptions;
use crate::params::build_params;
use crate::responses::ResponsesConvertContext;
use crate::responses::ResponsesParamsOptions;
use crate::responses::build_params_responses;
use crate::responses::is_chat_gpt_sign_in;
use crate::responses_stream::ResponsesTranslator;
use crate::settle::Settlement;
use crate::settle::settle_failure;
use crate::sse::SseFrame;
use crate::sse::SseParser;
use crate::transcript::fold_transcript;
use crate::translate::Translator;
use fr_llm::adapter::AbortSignal;
use fr_llm::adapter::GenerateOptions;
use fr_llm::attribution::attribution_headers;
use fr_llm::chunk_channel::ChunkSender;
use fr_llm::chunk_channel::chunk_channel;
use fr_llm::error::ABORTED_CODE;
use fr_llm::error::LlmError;
use fr_llm::error::TIMEOUT_CODE;
use fr_llm::error::TRANSPORT_CODE;
use fr_llm::js_string::trim_ecmascript;
use fr_net::http::Fetch;
use fr_net::http::HttpMethod;
use fr_net::http::HttpRequest;
use fr_timeout::IdleWatchdog;
use fr_timeout::idle_watchdog;
use fr_timeout::timeout_of;
use fr_wire::AttachmentId;
use fr_wire::KnownStreamChunk;
use fr_wire::StreamChunk;
use fr_wire::call_config::FinishReason;
use fr_wire::call_config::FinishReasonKind;
use fr_wire::call_config::TokenUsage;
use futures_core::Stream;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::Read;
use std::pin::Pin;
use std::sync::Arc;

/// The idle-watchdog's recorded reason code (dsh
/// `'LLM_STREAM_IDLE_TIMEOUT'` verbatim).
pub(super) const LLM_STREAM_IDLE_TIMEOUT: &str = "LLM_STREAM_IDLE_TIMEOUT";

/// The terminal error record's type tag (Q73-A; adapter-private value
/// domain of the merge-extensible `StreamChunk::Other` face).
pub(super) const FR_ERROR_TYPE: &str = "fr-error";

/// The read window of the response body loop: deadline checks and
/// activity pulses happen at most one window apart.
pub(super) const READ_WINDOW_BYTES: usize = 8192;

/// The completions resource path (npm SDK `resources/chat/completions`).
pub(super) const CHAT_COMPLETIONS_PATH: &str = "/chat/completions";

/// The responses resource path (npm SDK `resources/responses`).
pub(super) const RESPONSES_PATH: &str = "/responses";

/// The SDK connection-failure message the settle face classifies
/// (`APIConnectionError`, verbatim; fr-net's own texts never surface).
pub(super) const CONNECTION_ERROR_MESSAGE: &str = "Connection error.";

/// The SDK request-timeout message (`APIConnectionTimeoutError`,
/// verbatim), the `timeout-ms` deadline's settle face.
pub(super) const REQUEST_TIMED_OUT_MESSAGE: &str = "Request timed out.";

/// The pi-ai terminal-gate abort throw (completions.ts:687 verbatim).
pub(super) const REQUEST_ABORTED_MESSAGE: &str = "Request was aborted";

/// The ChatGPT-usage hint appended to the subscription-sharing quota
/// failure (responses.ts:34 `CHATGPT_USAGE_URL` verbatim).
pub(super) const CHATGPT_USAGE_HINT: &str =
    "\nCheck your ChatGPT usage: https://chatgpt.com/settings/usage";

/// One frozen profiles view's profile/model pair (dsh `modelOf`'s two
/// refusals inlined).
pub(super) fn snapshot_of<'a>(
    profiles: &'a BTreeMap<String, ResolvedRouteProfile>,
    provider: &str,
    model: &str,
) -> Result<(&'a ResolvedRouteProfile, &'a ModelDescriptor), LlmError> {
    let profile = profiles.get(provider).ok_or_else(|| {
        static_error(
            &format!("fr-llm-openai adapter does not own provider \"{provider}\""),
            NO_ADAPTER_CODE,
        )
    })?;
    profile
        .catalog
        .models
        .iter()
        .find(|candidate| candidate.id == model)
        .map(|model| (profile, model))
        .ok_or_else(|| {
            static_error(
                &format!(
                    "fr-llm-openai provider \"{provider}\" has no configured model \"{model}\""
                ),
                UNKNOWN_MODEL_CODE,
            )
        })
}

/// Run one generation's request on a plugin-owned worker thread (Q69-B)
/// and stream its chunks from the shared chunk channel. The worker owns
/// the full `Result` channel of the execution and, on every
/// adapter-level failure, sends the terminal fr-error record before
/// closing the channel (Q73-A; deepseek-crate judgment, thread name
/// adapted). Every chunk and the close wake the consumer
/// ([`chunk_channel`] contract), so reasoning and text stream
/// incrementally instead of batching at settlement.
pub(super) fn spawn_generation(
    options: OpenAiAdapterOptions,
    request: GenerateOptions,
    plan: RequestPlan,
) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
    let (sender, stream) = chunk_channel();
    let worker_sender = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("fr-llm-openai".to_owned())
        .spawn(move || {
            let outcome = run_stream(&options, &request, &plan, &worker_sender);
            if let Err(error) = outcome {
                let _ = worker_sender.send(fr_error_record(&error));
            }
            drop(worker_sender);
        });
    if spawned.is_err() {
        let _ = sender.send(fr_error_record(&transport_wrapped()));
    }
    stream
}

/// A stream that carries one admission refusal record.
pub(super) fn terminal_error_stream(
    error: &LlmError,
) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
    let (sender, stream) = chunk_channel();
    let _ = sender.send(fr_error_record(error));
    drop(sender);
    stream
}

/// The adapter-private terminal error record (Q73-A): the field names
/// are verbatim and the value domain is owned by this adapter.
pub(super) fn fr_error_record(error: &LlmError) -> StreamChunk {
    let mut record = serde_json::Map::new();
    record.insert(
        "type".to_owned(),
        serde_json::Value::String(FR_ERROR_TYPE.to_owned()),
    );
    record.insert(
        "message".to_owned(),
        serde_json::Value::String(error.message().to_owned()),
    );
    record.insert(
        "code".to_owned(),
        serde_json::Value::String(error.code().to_owned()),
    );
    StreamChunk::Other(record)
}

/// Why one request execution failed: the two dsh failure faces. A
/// pipeline failure inside the pi-ai executor settles as the terminal
/// error event (usage plus finish), while an adapter-level `LlmError`
/// throws out and becomes the fr-error record.
pub(super) struct EventFailure {
    /// The composed error message (`formatProviderError` plus the
    /// protocol arms).
    pub(super) message: String,
    /// The accumulated usage at failure (zeros before any chunk).
    pub(super) usage: TokenUsage,
    /// The content blocks produced before the failure.
    pub(super) blocks_len: usize,
}

pub(super) enum RequestFailure {
    /// An adapter-level `LlmError` passthrough (admission refusals, the
    /// offload bound, the transport wrap of attachment failures).
    Direct(LlmError),
    /// The pi-ai error-event face.
    Event(EventFailure),
}

impl RequestFailure {
    /// The pre-request shape of the event face: no usage, no blocks.
    pub(super) fn event(message: impl Into<String>) -> Self {
        Self::Event(EventFailure {
            message: message.into(),
            usage: TokenUsage::default(),
            blocks_len: 0,
        })
    }
}

/// The dsh `streamWithSnapshot` mapping: one watchdog-armed execution
/// whose failure settles by face — the watchdog timeout wins first, then
/// caller cancellation over a direct failure, then the event face (where
/// caller cancellation rewrites the settlement stop, dsh `toStreamChunks`
/// error arm).
pub(super) fn run_stream(
    options: &OpenAiAdapterOptions,
    request: &GenerateOptions,
    plan: &RequestPlan,
    sender: &ChunkSender,
) -> Result<(), LlmError> {
    let watchdog = idle_watchdog(
        None,
        plan.profile.stream_idle_timeout_ms,
        LLM_STREAM_IDLE_TIMEOUT,
    )
    .map_err(|_rejected| transport_wrapped())?;
    match run_request(options, request, plan, &watchdog, sender) {
        Ok(()) => Ok(()),
        Err(failure) => {
            if timeout_of(watchdog.signal().reason(), Some(LLM_STREAM_IDLE_TIMEOUT)).is_some() {
                Err(static_error(
                    &format!(
                        "fr-llm-openai stream idle timeout after {}ms",
                        plan.profile.stream_idle_timeout_ms
                    ),
                    TIMEOUT_CODE,
                ))
            } else {
                match failure {
                    RequestFailure::Direct(error) => {
                        if caller_aborted(request) {
                            Err(static_error(
                                "fr-llm-openai request aborted by caller",
                                ABORTED_CODE,
                            ))
                        } else {
                            Err(error)
                        }
                    }
                    RequestFailure::Event(event) => {
                        // Caller cancellation rewrites the settlement stop
                        // (dsh `toStreamChunks`); the message keeps the
                        // pipeline's own face.
                        let stop: &'static str = if caller_aborted(request) {
                            "aborted"
                        } else {
                            "error"
                        };
                        settle_event(&event, stop, &plan.model, sender);
                        Ok(())
                    }
                }
            }
        }
    }
}

/// Emit the error event's two chunks: the accumulated usage, then the
/// settled finish (dsh `toStreamChunks` error arm; no replay state).
pub(super) fn settle_event(
    event: &EventFailure,
    stop: &'static str,
    model: &ModelDescriptor,
    sender: &ChunkSender,
) {
    let settlement = Settlement {
        stop,
        error_message: Some(event.message.clone()),
        model: model.id.clone(),
        provider: model.provider.clone(),
        blocks_len: event.blocks_len,
        input_tokens: usage_input_with_cache_read(&event.usage),
        output_tokens: event.usage.output_tokens,
        context_window: Some(model.context_window),
    };
    let _ = sender.send(StreamChunk::Known(KnownStreamChunk::Usage {
        usage: event.usage,
    }));
    let _ = sender.send(StreamChunk::Known(KnownStreamChunk::Finish {
        reason: settle_failure(&settlement),
        replay_state: None,
        request_id: None,
        trace_id: None,
    }));
}

/// One full request (the dsh adapter try block over `toPiContext` and
/// the pi-ai stream executor): history admission, image preparation, the
/// wire conversion, the POST, and the SSE translation.
pub(super) fn run_request(
    options: &OpenAiAdapterOptions,
    request: &GenerateOptions,
    plan: &RequestPlan,
    watchdog: &IdleWatchdog,
    sender: &ChunkSender,
) -> Result<(), RequestFailure> {
    let (projected_request, versions) = prepare_history(options, request, plan)?;
    // The effective credential (dsh `getClientApiKey`): the resolved key
    // wins, an authorization header the route supplies stands on its
    // own, and nothing else serves the request.
    let key_face = match plan.api_key.as_deref().filter(|key| !key.is_empty()) {
        Some(key) => KeyFace::Bearer(key),
        None if has_auth_header(&plan.profile.headers) => KeyFace::HeaderAuth,
        None => {
            return Err(RequestFailure::event(format!(
                "No API key for provider: {}",
                plan.model.provider
            )));
        }
    };
    match plan.model.api {
        Api::OpenaiCompletions => run_completions(
            options,
            request,
            plan,
            &projected_request,
            &versions,
            &key_face,
            watchdog,
            sender,
        ),
        Api::OpenaiResponses => run_responses(
            options,
            request,
            plan,
            &projected_request,
            &versions,
            &key_face,
            watchdog,
            sender,
        ),
    }
}

/// Which authorization face the request carries.
pub(super) enum KeyFace<'a> {
    /// `Authorization: Bearer <key>` (the SDK's own header).
    Bearer(&'a str),
    /// A route-supplied authorization header stands on its own (dsh
    /// `getClientApiKey`'s `"unused"` arm: the SDK never overwrites a
    /// name the caller already set).
    HeaderAuth,
}

/// Whether the route headers carry their own authorization (dsh
/// `hasHeader`: case-insensitive over `authorization` and
/// `cf-aig-authorization`, a trimmed non-empty value).
pub(super) fn has_auth_header(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        (name.eq_ignore_ascii_case("authorization")
            || name.eq_ignore_ascii_case("cf-aig-authorization"))
            && !trim_ecmascript(value).is_empty()
    })
}

/// The `x-stainless-*` telemetry family the openai-node SDK sends on
/// every request (client.js:1205-1213 + detect-platform.ts, verdict 3
/// "补齐对发", 2026-10-27): same header names and the same conditional
/// set — retry count always, the timeout only when one was configured,
/// seconds-truncated like `Math.trunc(timeout / 1000)`. The values carry
/// fr's own client facts rather than a fabricated js/node environment
/// (the decision-37-3 attribution principle; the value-domain deviation
/// is registered as PRD 19.2 item 23): `rust` as the language, this
/// crate's version as the package, the true host OS and CPU mapped onto
/// the SDK's spellings, `fly-rafter` as the runtime, and the single
/// network attempt of D11 pins the retry count at zero.
pub(super) fn stainless_headers(timeout_ms: Option<u64>) -> Vec<(String, String)> {
    let mut headers = vec![("x-stainless-retry-count".to_owned(), "0".to_owned())];
    if let Some(milliseconds) = timeout_ms {
        headers.push((
            "x-stainless-timeout".to_owned(),
            (milliseconds / 1000).to_string(),
        ));
    }
    headers.push(("x-stainless-lang".to_owned(), "rust".to_owned()));
    headers.push((
        "x-stainless-package-version".to_owned(),
        env!("CARGO_PKG_VERSION").to_owned(),
    ));
    headers.push(("x-stainless-os".to_owned(), stainless_os()));
    headers.push(("x-stainless-arch".to_owned(), stainless_arch()));
    headers.push(("x-stainless-runtime".to_owned(), "fly-rafter".to_owned()));
    headers.push((
        "x-stainless-runtime-version".to_owned(),
        env!("CARGO_PKG_VERSION").to_owned(),
    ));
    headers
}

/// The host OS on the SDK's `PlatformName` vocabulary
/// (`MacOS`/`Linux`/`Windows`/... , else `Other:<raw>`).
pub(super) fn stainless_os() -> String {
    match std::env::consts::OS {
        "macos" => "MacOS".to_owned(),
        "linux" => "Linux".to_owned(),
        "windows" => "Windows".to_owned(),
        "freebsd" => "FreeBSD".to_owned(),
        "openbsd" => "OpenBSD".to_owned(),
        raw => format!("Other:{raw}"),
    }
}

/// The host CPU on the SDK's `Arch` vocabulary (`x32`/`x64`/`arm`/
/// `arm64`, else `Other:<raw>`).
pub(super) fn stainless_arch() -> String {
    match std::env::consts::ARCH {
        "x86" => "x32".to_owned(),
        "x86_64" => "x64".to_owned(),
        "aarch64" => "arm64".to_owned(),
        "arm" => "arm".to_owned(),
        raw => format!("Other:{raw}"),
    }
}

/// The request headers (dsh `createClient` plus the SDK's own auth and
/// content negotiation): attribution first and collision-immune, the
/// configured session-id header (a route-level convention; none when the
/// route does not declare one), the session-affinity trio per protocol gate,
/// the bearer credential, the JSON content negotiation and content type,
/// and the route headers merged last so they override everything but
/// attribution. The accept value is the SDK's unconditional
/// `application/json` (it never negotiates `text/event-stream`: the body's
/// `stream` flag decides the response face, client.js:1206), the
/// `x-stainless-*` telemetry family with fr's own facts, and no
/// `github-copilot` dynamic headers (D9).
#[expect(
    clippy::too_many_arguments,
    reason = "the header construction environment (protocol, affinity switches, session ids, credential face, timeout, route headers) passes as explicit parameters"
)]
pub(super) fn build_headers(
    api: Api,
    send_session_affinity_headers: bool,
    session_affinity_format: SessionAffinityFormat,
    cache_session_id: Option<&str>,
    session_id_header: Option<(&str, &str)>,
    key_face: &KeyFace<'_>,
    timeout_ms: Option<u64>,
    route_headers: &[(String, String)],
) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = attribution_headers()
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    if let Some((name, session)) = session_id_header {
        headers.push((name.to_owned(), session.to_owned()));
    }
    if let Some(session) = cache_session_id {
        let gated = match api {
            Api::OpenaiCompletions => send_session_affinity_headers,
            // The responses client gates on the session id alone.
            Api::OpenaiResponses => true,
        };
        if gated {
            match session_affinity_format {
                SessionAffinityFormat::Openrouter => {
                    headers.push(("x-session-id".to_owned(), session.to_owned()));
                }
                SessionAffinityFormat::Openai => {
                    headers.push(("session_id".to_owned(), session.to_owned()));
                    headers.push(("x-client-request-id".to_owned(), session.to_owned()));
                    // Only the completions client also claims affinity.
                    if api == Api::OpenaiCompletions {
                        headers.push(("x-session-affinity".to_owned(), session.to_owned()));
                    }
                }
            }
        }
    }
    if let KeyFace::Bearer(key) = key_face {
        headers.push(("authorization".to_owned(), format!("Bearer {key}")));
    }
    headers.push(("accept".to_owned(), "application/json".to_owned()));
    headers.extend(stainless_headers(timeout_ms));
    headers.push(("content-type".to_owned(), "application/json".to_owned()));
    for (name, value) in route_headers {
        if name.eq_ignore_ascii_case("user-agent") {
            continue;
        }
        if session_id_header.is_some_and(|(header, _)| name.eq_ignore_ascii_case(header)) {
            continue;
        }
        headers.push((name.clone(), value.clone()));
    }
    headers
}

/// The SDK's URL join (`client.js` `buildURL`): a trailing base slash
/// plus a leading path slash collapse to one. The SDK default base
/// (`https://api.openai.com/v1`) is dead here — the strict profile face
/// requires a non-empty `base-url`.
pub(super) fn sdk_url(base: &str, path: &str) -> String {
    if base.ends_with('/') && path.starts_with('/') {
        format!("{base}{}", &path[1..])
    } else {
        format!("{base}{path}")
    }
}

/// The ambient retention resolution (dsh `resolveCacheRetention`):
/// explicit route preference, then the ambient long override, then the
/// default.
pub(super) fn resolve_cache_retention(
    profile: Option<CacheRetention>,
    ambient: Option<&str>,
) -> CacheRetention {
    if let Some(explicit) = profile {
        return explicit;
    }
    if ambient == Some("long") {
        return CacheRetention::Long;
    }
    CacheRetention::Short
}

/// One completions request (dsh `openai-completions.ts` `stream`): the
/// folded conversion, the params, the POST, and the chunk translation.
#[expect(
    clippy::too_many_arguments,
    reason = "the dsh stream closure environment (options, request, plan, projected history, versions, credential, watchdog, sender) passes as explicit parameters"
)]
pub(super) fn run_completions(
    options: &OpenAiAdapterOptions,
    request: &GenerateOptions,
    plan: &RequestPlan,
    projected: &GenerateOptions,
    versions: &HashMap<AttachmentId, fr_attachment::request_image::RequestImageAttachment>,
    key_face: &KeyFace<'_>,
    watchdog: &IdleWatchdog,
    sender: &ChunkSender,
) -> Result<(), RequestFailure> {
    let ResolvedCompat::Completions(compat) = &plan.model.compat else {
        // The plan's model carries the protocol it was declared with.
        return Err(RequestFailure::Direct(transport_wrapped()));
    };
    let (messages, turns) = completions_wire_messages(plan, projected, versions, compat);
    let retention = resolve_cache_retention(
        plan.profile.cache_retention,
        fr_config::process::var(PI_CACHE_RETENTION_ENV)
            .ok()
            .as_deref(),
    );
    let max_tokens = clamp_max_tokens_to_context(
        plan.model.context_window.cast_signed(),
        request.max_tokens,
        plan.model.max_tokens,
        // The clamp prices the projected history: the dispatch projection
        // replaces file blocks with their handle text (the resolved arm
        // where the path resolved), so the estimate must read the same
        // text the wire carries — the dsh adapterStream projects before
        // any capacity arithmetic (index.ts:1096-1118).
        projected,
    );
    let params = build_params(
        &plan.model,
        compat,
        retention,
        messages,
        request.tools.as_deref(),
        has_tool_history(&turns),
        plan.profile.thinking_budgets.as_ref(),
        &BuildParamsOptions {
            effort: plan.effort,
            temperature: request.temperature,
            max_tokens: Some(max_tokens),
            session_id: request.session_id.as_ref().map(fr_wire::SessionId::as_str),
            tool_choice: None,
        },
    );
    let session_id = request.session_id.as_ref().map(fr_wire::SessionId::as_str);
    let cache_session_id = (retention != CacheRetention::None)
        .then_some(session_id)
        .flatten();
    let session_id_header = plan.profile.session_id_header.as_deref().zip(session_id);
    let headers = build_headers(
        plan.model.api,
        compat.send_session_affinity_headers,
        compat.session_affinity_format,
        cache_session_id,
        session_id_header,
        key_face,
        plan.profile.timeout_ms,
        &plan.profile.headers,
    );
    // The request deadline starts when the runner takes the request,
    // ahead of the POST (the SDK timeout covers the whole fetch).
    let deadline_ms = request_deadline(options, plan);
    let response = post(
        &options.fetch,
        sdk_url(&plan.model.base_url, CHAT_COMPLETIONS_PATH),
        headers,
        &params.to_string(),
    )?;
    if !(200..300).contains(&response.status) {
        return Err(error_event_of_response(
            response.status,
            response.body,
            plan.model.api,
            plan.model.provider.as_str(),
        ));
    }
    let cycle = BodyLoop {
        request,
        model: &plan.model,
        watchdog,
        deadline_ms,
        now_ms: &options.now_ms,
        sender,
    };
    consume_response(
        response.body,
        ProtocolTranslator::Completions(Translator::new(
            plan.model.id.clone(),
            compat.supports_finish_reason,
        )),
        &cycle,
    )
}

/// One responses request (dsh `openai-responses.ts` `stream`).
#[expect(
    clippy::too_many_arguments,
    reason = "the dsh stream closure environment (options, request, plan, projected history, versions, credential, watchdog, sender) passes as explicit parameters"
)]
pub(super) fn run_responses(
    options: &OpenAiAdapterOptions,
    request: &GenerateOptions,
    plan: &RequestPlan,
    projected: &GenerateOptions,
    versions: &HashMap<AttachmentId, fr_attachment::request_image::RequestImageAttachment>,
    key_face: &KeyFace<'_>,
    watchdog: &IdleWatchdog,
    sender: &ChunkSender,
) -> Result<(), RequestFailure> {
    let ResolvedCompat::Responses(compat) = &plan.model.compat else {
        return Err(RequestFailure::Direct(transport_wrapped()));
    };
    let folded = fold_transcript(projected);
    let route = RouteIdentity {
        provider: plan.model.provider.as_str(),
        model: plan.model.id.as_str(),
    };
    let supports_images = plan.model.input.contains(&Modality::Image);
    let turns = transform_history(
        &folded.messages,
        &route,
        supports_images,
        IdNormalization::Responses,
    );
    let images = image_resolver(versions);
    let convert_ctx = ResponsesConvertContext {
        route,
        reasoning: plan.model.reasoning,
        supports_developer_role: compat.supports_developer_role,
        supports_images,
        images: &images,
    };
    let retention = resolve_cache_retention(
        plan.profile.cache_retention,
        fr_config::process::var(PI_CACHE_RETENTION_ENV)
            .ok()
            .as_deref(),
    );
    let max_tokens = clamp_max_tokens_to_context(
        plan.model.context_window.cast_signed(),
        request.max_tokens,
        plan.model.max_tokens,
        // The clamp prices the projected history (see run_completions):
        // the estimate must read the text the wire carries.
        projected,
    );
    let omit_unsupported_fields = is_chat_gpt_sign_in(
        plan.model.provider.as_str(),
        plan.model.base_url.as_str(),
        plan.api_key.as_deref(),
    );
    let params = build_params_responses(
        &plan.model,
        compat,
        retention,
        Some(folded.system.as_str()),
        &turns,
        &convert_ctx,
        request.tools.as_deref(),
        &ResponsesParamsOptions {
            effort: plan.effort,
            temperature: request.temperature,
            max_tokens: Some(max_tokens),
            session_id: request.session_id.as_ref().map(fr_wire::SessionId::as_str),
            tool_choice: None,
            omit_unsupported_fields,
        },
    );
    let session_id = request.session_id.as_ref().map(fr_wire::SessionId::as_str);
    let cache_session_id = (retention != CacheRetention::None)
        .then_some(session_id)
        .flatten();
    let session_id_header = plan.profile.session_id_header.as_deref().zip(session_id);
    // The responses client gates affinity on the session id alone (no
    // `sendSessionAffinityHeaders` compat switch exists there).
    let headers = build_headers(
        plan.model.api,
        true,
        compat.session_affinity_format,
        cache_session_id,
        session_id_header,
        key_face,
        plan.profile.timeout_ms,
        &plan.profile.headers,
    );
    // The request deadline starts when the runner takes the request,
    // ahead of the POST (the SDK timeout covers the whole fetch).
    let deadline_ms = request_deadline(options, plan);
    let response = post(
        &options.fetch,
        sdk_url(&plan.model.base_url, RESPONSES_PATH),
        headers,
        &params.to_string(),
    )?;
    if !(200..300).contains(&response.status) {
        return Err(error_event_of_response(
            response.status,
            response.body,
            plan.model.api,
            plan.model.provider.as_str(),
        ));
    }
    let cycle = BodyLoop {
        request,
        model: &plan.model,
        watchdog,
        deadline_ms,
        now_ms: &options.now_ms,
        sender,
    };
    consume_response(
        response.body,
        ProtocolTranslator::Responses(ResponsesTranslator::new(plan.model.id.clone())),
        &cycle,
    )
}

/// Send one streaming POST and return the response (dsh
/// `retryProviderRequest` at `maxRetries: 0`: one SDK attempt; transport
/// failures wear the SDK connection message verbatim).
pub(super) fn post(
    fetch: &Arc<dyn Fetch>,
    url: String,
    headers: Vec<(String, String)>,
    body: &str,
) -> Result<fr_net::http::HttpResponse, RequestFailure> {
    fetch
        .fetch(HttpRequest {
            method: HttpMethod::Post,
            url,
            headers,
            body: Some(body.as_bytes().to_vec()),
        })
        .map_err(|_transport| RequestFailure::event(CONNECTION_ERROR_MESSAGE))
}

/// The non-2xx face (dsh catch: `normalizeProviderError` over the read
/// body, `formatProviderError`, and the protocol arms — the responses
/// prefix and the ChatGPT-usage hint; completions carries no prefix and
/// its `OpenRouter` raw-metadata append is dead here, no SDK error object
/// exists to carry `error.metadata.raw`). A redirect a custom `Fetch`
/// still hands back wears the SDK's refused-redirect connection face.
pub(super) fn error_event_of_response(
    status: u16,
    body: Box<dyn Read + Send>,
    api: Api,
    provider: &str,
) -> RequestFailure {
    let mut body = body;
    let mut bytes = Vec::new();
    let text = body
        .read_to_end(&mut bytes)
        .map(|_| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    if fr_net::http::is_refused_redirect(status) {
        return RequestFailure::event(CONNECTION_ERROR_MESSAGE);
    }
    let normalized = normalize_error_body(Some(status), &text);
    let prefix = match api {
        Api::OpenaiResponses => Some(format!(
            "{} API error",
            if provider == "openai" {
                "OpenAI"
            } else {
                provider
            }
        )),
        Api::OpenaiCompletions => None,
    };
    let mut message = format_provider_error(&normalized, prefix.as_deref());
    if api == Api::OpenaiResponses && message.contains("subscription_sharing_usage_limit_exceeded")
    {
        message.push_str(CHATGPT_USAGE_HINT);
    }
    RequestFailure::event(message)
}

/// The shared facts of one response-body loop.
pub(super) struct BodyLoop<'a> {
    pub(super) request: &'a GenerateOptions,
    pub(super) model: &'a ModelDescriptor,
    pub(super) watchdog: &'a IdleWatchdog,
    /// The whole-request deadline of `timeout-ms` (dsh SDK request
    /// timeout; the launch wall clock starts it).
    pub(super) deadline_ms: Option<u64>,
    pub(super) now_ms: &'a NowMsCallback,
    pub(super) sender: &'a ChunkSender,
}

/// The event-face failure carrying the translator's snapshot.
pub(super) fn event_failure(
    translator: &ProtocolTranslator,
    message: impl Into<String>,
) -> RequestFailure {
    RequestFailure::Event(EventFailure {
        message: message.into(),
        usage: translator.usage(),
        blocks_len: translator.blocks_len(),
    })
}

/// Consume one streamed response body: read-window boundary checks
/// (watchdog, caller abort, request deadline), SDK-semantics SSE framing
/// with the `[DONE]` sentinel, chunk translation, and the terminal gate
/// (dsh `stream`'s event loop plus `finishBlock` close).
pub(super) fn consume_response(
    mut body: Box<dyn Read + Send>,
    mut translator: ProtocolTranslator,
    cycle: &BodyLoop<'_>,
) -> Result<(), RequestFailure> {
    let mut parser = SseParser::new();
    let mut window = [0_u8; READ_WINDOW_BYTES];
    let mut done_sentinel = false;
    loop {
        if cycle.watchdog.check() || caller_aborted(cycle.request) {
            // The watchdog abort surfaces through the outer timeout
            // mapping; a caller abort settles `aborted` (the pi-ai
            // terminal-gate throw, whose wording both faces share).
            return Err(event_failure(&translator, REQUEST_ABORTED_MESSAGE));
        }
        if let Some(deadline) = cycle.deadline_ms
            && (cycle.now_ms)() >= deadline
        {
            return Err(event_failure(&translator, REQUEST_TIMED_OUT_MESSAGE));
        }
        let read = body
            .read(&mut window)
            .map_err(|error| event_failure(&translator, error.to_string()))?;
        let frames = if read == 0 {
            parser.flush()
        } else {
            cycle.watchdog.pulse();
            parser.feed(&window[..read])
        }
        .map_err(|error| {
            event_failure(
                &translator,
                Into::<LlmError>::into(error).message().to_owned(),
            )
        })?;
        for frame in frames {
            match frame {
                SseFrame::Done => {
                    done_sentinel = true;
                }
                SseFrame::Message { data, .. } => {
                    // A non-object data payload reads as no choices and
                    // no usage in the JS face; it translates to nothing.
                    if let serde_json::Value::Object(object) = data {
                        for chunk in translator.translate_frame(&object).map_err(|error| {
                            event_failure(&translator, error.message().to_owned())
                        })? {
                            cycle.sender.send(chunk).map_err(|_consumer_gone| {
                                RequestFailure::Direct(transport_wrapped())
                            })?;
                        }
                    }
                }
            }
            if done_sentinel {
                break;
            }
        }
        if read == 0 || done_sentinel {
            break;
        }
    }
    // The terminal gate (dsh `finishBlock` loop and the stop checks; the
    // pi-ai `Request was aborted` throw is superseded by the boundary
    // checks above).
    let mut chunks = translator
        .end_of_stream()
        .map_err(|error| event_failure(&translator, error.message().to_owned()))?;
    apply_done_settlement(&mut chunks, cycle, &translator);
    for chunk in chunks {
        cycle
            .sender
            .send(chunk)
            .map_err(|_consumer_gone| RequestFailure::Direct(transport_wrapped()))?;
    }
    Ok(())
}

/// The terminal gate's settlement (dsh `toStreamChunks` done arm through
/// `mapStopReason`): a clean stop with no content blocks is the
/// degenerate empty completion, and the usage-driven overflow cases
/// re-settle the finish; the replay state rides unchanged.
pub(super) fn apply_done_settlement(
    chunks: &mut [StreamChunk],
    cycle: &BodyLoop<'_>,
    translator: &ProtocolTranslator,
) {
    let usage = translator.usage();
    for chunk in chunks {
        let StreamChunk::Known(KnownStreamChunk::Finish { reason, .. }) = chunk else {
            continue;
        };
        let stop: &'static str = match reason {
            FinishReason::Known(FinishReasonKind::Stop) => "stop",
            FinishReason::Known(FinishReasonKind::MaxTokens { .. }) => "length",
            FinishReason::Known(FinishReasonKind::ToolCalls) => "toolUse",
            // The translators' success faces never carry these two; the
            // mapping keeps the settlement total.
            FinishReason::Known(
                FinishReasonKind::Error { .. } | FinishReasonKind::Aborted { .. },
            )
            | FinishReason::Other(_) => "error",
        };
        let settlement = Settlement {
            stop,
            error_message: None,
            model: cycle.model.id.clone(),
            provider: cycle.model.provider.clone(),
            blocks_len: translator.blocks_len(),
            input_tokens: usage_input_with_cache_read(&usage),
            output_tokens: usage.output_tokens,
            context_window: Some(cycle.model.context_window),
        };
        *reason = settle_failure(&settlement);
    }
}

/// The whole-request deadline of `timeout-ms` (dsh SDK request timeout
/// face: the fetch-scoped deadline, started when the protocol runner
/// takes the request).
pub(super) fn request_deadline(options: &OpenAiAdapterOptions, plan: &RequestPlan) -> Option<u64> {
    plan.profile
        .timeout_ms
        .map(|milliseconds| (options.now_ms)().saturating_add(milliseconds))
}

pub(super) fn caller_aborted(options: &GenerateOptions) -> bool {
    options.signal.as_ref().is_some_and(AbortSignal::is_aborted)
}

pub(super) fn static_error(message: &str, code: &str) -> LlmError {
    LlmError::try_new(message, code, None, None, None, None)
        .expect("static message and code satisfy the LlmError invariants")
}

/// The non-LLM pipeline-failure wrap (deepseek-crate judgment: the fr
/// error has no cause chain for the raw attachment or thread-start
/// failure).
pub(super) fn transport_wrapped() -> LlmError {
    static_error("fr-llm-openai transport failed", TRANSPORT_CODE)
}
