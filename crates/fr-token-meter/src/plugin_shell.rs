//! The C-ABI dylib plugin shell (PRD 4.5): fr-token-meter's artifact
//! surface over the dougong dynamic channel.
//!
//! The shell provides the `token-meter` service (PRD 4.5 row; PRD 19.2
//! entry 37 erratum) and wires itself into the assembly at `setup`: it
//! grants the session-projections relay the fold-call right over its
//! three projection-unit endpoints (Q110′A′, the permission-presets
//! precedent), then registers `tokenUsage` (stateVersion 2),
//! `contextPressure` (stateVersion 5), and `contextBreakdown`
//! (stateVersion 6). The `llm` inject is the fr declared-dependency
//! shape of the dsh soft get (see the crate docs).

pub use fr_host_link::HostLink;
use std::collections::{HashMap, VecDeque};

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_wire::event::SessionEvent;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::file_text_cache::{FileTextCache, lock as lock_file_text_cache};
use crate::meter::{ReplayState, RouteResolvers, fold_event};

/// The provided-service name consumers inject.
pub const SERVICE_NAME: &str = fr_wire::services::token_meter::SERVICE_NAME;

const fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct ReadReply {
    #[serde(default)]
    events: Vec<SessionEvent>,
    total: u64,
}

#[derive(Debug, serde::Serialize)]
struct SessionReadRequest<'a> {
    id: &'a str,
    from: u64,
    to: u64,
    #[serde(rename = "includeEvents")]
    include_events: bool,
    #[serde(rename = "includeSurface")]
    include_surface: bool,
}

/// Reads the session's durable tail from `from` in bounded windows (the
/// 2026-12-28 huge-session fix: a full-log reply crosses the host's 16 MiB
/// ABI ceiling). The probe reads the total without serializing the
/// transcript; each window halves on a ceiling refusal and grows back
/// toward the default after a successful read.
fn read_session_events<F>(mut require: F, id: &str, from: u64) -> Result<Vec<SessionEvent>, String>
where
    F: FnMut(u32, &[u8]) -> Result<Vec<u8>, String>,
{
    const DEFAULT_CHUNK: u64 = 256;
    let probe = SessionReadRequest {
        id,
        from: 0,
        to: 0,
        include_events: false,
        include_surface: false,
    };
    let probe_bytes = serde_json::to_vec(&probe)
        .map_err(|error| format!("session read encode failed: {error}"))?;
    let probe_reply = require(
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        &probe_bytes,
    )?;
    let probe: ReadReply = serde_json::from_slice(&probe_reply)
        .map_err(|error| format!("session read reply decode failed: {error}"))?;
    let total = probe.total;
    let mut events = Vec::new();
    let mut cursor = from;
    let mut chunk = DEFAULT_CHUNK;
    while cursor < total {
        let to = cursor.saturating_add(chunk).min(total);
        let read = SessionReadRequest {
            id,
            from: cursor,
            to,
            include_events: true,
            include_surface: false,
        };
        let bytes = serde_json::to_vec(&read)
            .map_err(|error| format!("session read encode failed: {error}"))?;
        match require(
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &bytes,
        ) {
            Ok(reply) => {
                let decoded: ReadReply = serde_json::from_slice(&reply)
                    .map_err(|error| format!("session read reply decode failed: {error}"))?;
                events.extend(decoded.events);
                cursor = to;
                if chunk < DEFAULT_CHUNK {
                    chunk = (chunk.saturating_mul(2)).min(DEFAULT_CHUNK);
                }
            }
            Err(error) if chunk > 1 && fr_wire::session_read::is_reply_ceiling(&error) => {
                chunk = (chunk / 2).max(1);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(events)
}

#[derive(Debug, serde::Deserialize)]
struct FoldRequest {
    #[serde(default)]
    seed: Option<Value>,
    #[serde(rename = "fromSeq", default)]
    from_seq: Option<i64>,
    #[serde(default)]
    events: Vec<TokenUsageEvent>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantMessageData {
    turn: u64,
    step: u64,
    #[serde(default)]
    usage: Option<fr_wire::call_config::TokenUsage>,
    #[serde(default)]
    stream: Vec<fr_wire::stream::AssistantStreamRecord>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantAttemptData {
    turn: u64,
    step: u64,
    #[serde(default)]
    stream: Vec<fr_wire::stream::AssistantStreamRecord>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RetryData {
    #[serde(default)]
    turn: Option<u64>,
    #[serde(default)]
    step: Option<u64>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "type")]
enum TokenUsageEvent {
    #[serde(rename = "assistant/message")]
    AssistantMessage {
        #[serde(default)]
        seq: Option<i64>,
        data: AssistantMessageData,
    },
    #[serde(rename = "assistant/attempt")]
    AssistantAttempt {
        #[serde(default)]
        seq: Option<i64>,
        data: AssistantAttemptData,
    },
    #[serde(rename = "llm/retry-started")]
    RetryStarted {
        #[serde(default)]
        seq: Option<i64>,
        data: RetryData,
    },
    #[serde(other)]
    Other,
}

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-token-meter";

/// Method selector: shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = fr_wire::services::token_meter::METHOD_DESCRIBE;
/// Method selector: measure one session's request pressure and surface.
pub const METHOD_MEASURE: u32 = fr_wire::services::token_meter::METHOD_MEASURE;
/// Method selector: price one message under the fixed estimator.
pub const METHOD_ESTIMATE_MESSAGE: u32 = fr_wire::services::token_meter::METHOD_ESTIMATE_MESSAGE;
/// Method selector: price one content-block list under the fixed estimator.
pub const METHOD_ESTIMATE_CONTENT: u32 = fr_wire::services::token_meter::METHOD_ESTIMATE_CONTENT;
/// Method selector: fold the `tokenUsage` unit (stateVersion 2).
pub const METHOD_FOLD_TOKEN_USAGE: u32 = fr_wire::services::token_meter::METHOD_FOLD_TOKEN_USAGE;
/// Method selector: fold the `contextPressure` unit (stateVersion 5).
pub const METHOD_FOLD_CONTEXT_PRESSURE: u32 =
    fr_wire::services::token_meter::METHOD_FOLD_CONTEXT_PRESSURE;
/// Method selector: fold the `contextBreakdown` unit (stateVersion 6).
pub const METHOD_FOLD_CONTEXT_BREAKDOWN: u32 =
    fr_wire::services::token_meter::METHOD_FOLD_CONTEXT_BREAKDOWN;
/// Method selector: the `tokenUsage` unit's wire view.
pub const METHOD_VIEW_TOKEN_USAGE: u32 = fr_wire::services::token_meter::METHOD_VIEW_TOKEN_USAGE;
/// Method selector: the `contextPressure` unit's wire view.
pub const METHOD_VIEW_CONTEXT_PRESSURE: u32 =
    fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_PRESSURE;
/// Method selector: the `contextBreakdown` unit's wire view.
pub const METHOD_VIEW_CONTEXT_BREAKDOWN: u32 =
    fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_BREAKDOWN;

/// The descriptor the loader consumes: provides `token-meter`, injects
/// the three consumed services, and listens for nothing (the dsh eager
/// `session/event` sync has no fr kernel event; the fold catches up at
/// measure time — behavior-identical, see the crate docs).
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-token-meter\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"token-meter\"],\"inject\":[\"session-persistence\",",
    "\"session-projections\",\"llm\"],\"listen\":{}}"
)
.as_bytes();

/// The per-session replay-state cache bound (the dsh `WeakMap`+GC
/// counterpart: eviction only forces a from-scratch re-replay).
const SESSION_CACHE_CAPACITY: usize = 128;

/// The per-session replay-state cache (the dsh `WeakMap` keyed by live
/// session; keyed by id here, bounded, with recomputation on eviction).
#[derive(Debug, Default)]
struct LruSessions {
    map: HashMap<String, ReplayState>,
    order: VecDeque<String>,
}

impl LruSessions {
    /// The entry for one session, refreshed to most-recently-used and
    /// created when absent; the oldest entry evicts past the bound.
    fn entry(&mut self, id: &str) -> &mut ReplayState {
        if self.map.contains_key(id) {
            if let Some(position) = self.order.iter().position(|seen| seen == id) {
                self.order.remove(position);
            }
        } else if self.order.len() >= SESSION_CACHE_CAPACITY
            && let Some(evicted) = self.order.pop_front()
        {
            self.map.remove(&evicted);
        }
        self.order.push_back(id.to_owned());
        self.map.entry(id.to_owned()).or_default()
    }
}

/// The shell state: the replay cache, the per-reference request-text
/// cache, and the copied vtable every seam rides.
pub struct ShellState {
    link: HostLink,
    sessions: LruSessions,
    /// Resolved `llm#METHOD_FILE_REQUEST_TEXT` answers keyed by the durable
    /// file reference. File handle text is immutable for one reference, so
    /// caching it keeps repeated meter measurements from re-entering the
    /// LLM/fs path-resolution chain (whose `fr-tools-builtin` lock can be
    /// held across a TUI approval wait).
    file_text_cache: std::sync::Mutex<crate::file_text_cache::FileTextCache>,
    /// Last raw request-header JSON and its canonical envelope, keyed by
    /// session, so repeated measures with the same caller header compare raw
    /// JSON instead of reparsing the full tool catalog every call.
    canonical_headers: HashMap<String, (String, std::sync::Arc<fr_wire::event::EpochHeader>)>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cached = crate::file_text_cache::lock(&self.file_text_cache).len();
        f.debug_struct("ShellState")
            .field("sessions", &self.sessions)
            .field("file_text_cache", &cached)
            .finish_non_exhaustive()
    }
}

/// The unit registrations (key, stateVersion, fold method, view method)
/// the setup issues, in dsh constructor order.
///
/// Every token unit crops its wire value (`totals`, the pressure triple,
/// `breakdown`), so each carries a view endpoint: the relay serves the
/// crop and may never call back into this activation mid-push.
const REGISTRATIONS: [(&str, u64, u32, u32); 3] = [
    (
        "tokenUsage",
        2,
        fr_wire::services::token_meter::METHOD_FOLD_TOKEN_USAGE,
        fr_wire::services::token_meter::METHOD_VIEW_TOKEN_USAGE,
    ),
    (
        "contextPressure",
        5,
        fr_wire::services::token_meter::METHOD_FOLD_CONTEXT_PRESSURE,
        fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_PRESSURE,
    ),
    (
        "contextBreakdown",
        6,
        fr_wire::services::token_meter::METHOD_FOLD_CONTEXT_BREAKDOWN,
        fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_BREAKDOWN,
    ),
];

impl ShellState {
    /// Assembles the state over one copied vtable, wiring the whole
    /// registration sequence; `None` declines the activation
    /// fail-closed (any grant or registration refusal leaves the
    /// assembly without a meter rather than a half-wired one).
    #[must_use]
    pub fn try_new(link: Option<HostLink>) -> Option<Self> {
        let link = link?;
        link.grant(
            fr_wire::services::session_projections::SERVICE_NAME,
            SERVICE_NAME,
        )
        .ok()?;
        for (key, state_version, method, view) in REGISTRATIONS {
            let mut registration = json!({
                "key": key,
                "stateVersion": state_version,
                "fold": { "service": SERVICE_NAME, "method": method },
                "view": { "service": SERVICE_NAME, "method": view },
            });
            match key {
                "tokenUsage" => {
                    registration["eventTypes"] = json!([
                        "assistant/message",
                        "assistant/attempt",
                        "llm/retry-started",
                    ]);
                    registration["dataFields"] = json!({
                        // The usage fold reads only the settlement buckets (and
                        // the stream's last usage chunk when the bucket is
                        // absent); the message body never crosses this wire.
                        "assistant/message": ["turn", "step", "usage", "stream"],
                        "assistant/attempt": ["turn", "step", "stream"],
                        "llm/retry-started": ["turn", "step"],
                    });
                    registration["compactStream"] = json!(true);
                }
                "contextPressure" => {
                    registration["eventTypes"] = json!([
                        "user/message",
                        "developer/message",
                        "system/message",
                        "assistant/message",
                        "assistant/attempt",
                        "tool/result",
                        "request/context",
                        "compaction/summary",
                        "compaction/prune",
                    ]);
                    registration["dataFields"] = json!({
                        "assistant/message": ["turn", "step", "message", "usage", "stream"],
                        "assistant/attempt": ["turn", "step", "stream"],
                        "tool/result": ["turn", "step", "message"],
                        "compaction/summary": [
                            "shadowedSeqs",
                            "shadowedRange",
                            "shadowedTokenCount",
                        ],
                        "compaction/prune": [
                            "shadowedSeqs",
                            "shadowedRange",
                            "shadowedTokenCount",
                        ],
                    });
                    registration["compactStream"] = json!(true);
                }
                "contextBreakdown" => {
                    registration["eventTypes"] = json!([
                        "user/message",
                        "developer/message",
                        "system/message",
                        "assistant/message",
                        "tool/result",
                        "request/header",
                        "compaction/summary",
                        "compaction/prune",
                    ]);
                    registration["dataFields"] = json!({
                        // The breakdown prices message text only; the compact
                        // stream/usage never cross for this unit.
                        "assistant/message": ["turn", "step", "message"],
                        "tool/result": ["turn", "step", "message"],
                        "compaction/summary": [
                            "shadowedSeqs",
                            "shadowedRange",
                            "shadowedTokenCount",
                        ],
                        "compaction/prune": [
                            "shadowedSeqs",
                            "shadowedRange",
                            "shadowedTokenCount",
                        ],
                    });
                    registration["compactStream"] = json!(true);
                }
                _ => {}
            }
            let bytes = serde_json::to_vec(&registration).ok()?;
            link.require(
                fr_wire::services::session_projections::SERVICE_NAME,
                fr_wire::services::session_projections::METHOD_REGISTER,
                &bytes,
            )
            .ok()?;
        }
        Some(Self {
            link,
            sessions: LruSessions::default(),
            file_text_cache: std::sync::Mutex::new(FileTextCache::default()),
            canonical_headers: HashMap::new(),
        })
    }
}

impl ShellState {
    /// Serves one method invocation against the shell state (the
    /// `call` export's pure face, so the surface stays testable).
    ///
    /// # Errors
    ///
    /// Returns the failure text the host surfaces as `STATUS_FAILED`.
    pub fn serve(&mut self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        match method {
            METHOD_DESCRIBE => {
                let _ = payload;
                Ok(serde_json::to_vec(&json!({
                    "name": PLUGIN_NAME,
                    "service": SERVICE_NAME,
                    "abiVersion": ABI_VERSION,
                }))
                .unwrap_or_default())
            }
            METHOD_MEASURE => self.serve_measure(payload),
            METHOD_ESTIMATE_MESSAGE => serve_estimate_message(payload),
            METHOD_ESTIMATE_CONTENT => serve_estimate_content(payload),
            METHOD_FOLD_TOKEN_USAGE => serve_token_usage_fold(payload),
            METHOD_FOLD_CONTEXT_PRESSURE => serve_typed_fold(payload, |seed, events| {
                crate::usage_projection::fold_context_pressure_from(seed, events)
            }),
            METHOD_FOLD_CONTEXT_BREAKDOWN => serve_typed_fold(payload, |seed, events| {
                crate::breakdown_projection::fold_context_breakdown_from(seed, events)
            }),
            METHOD_VIEW_TOKEN_USAGE => serve_view(payload, |state| {
                // `totals` is required by the dsh wire schema: an absent key
                // has no valid wire value, so the row is declined rather than
                // answered with a fabricated `null`.
                state
                    .get("totals")
                    .cloned()
                    .ok_or_else(|| "tokenUsage state carries no totals".to_owned())
            }),
            METHOD_VIEW_CONTEXT_PRESSURE => serve_view(payload, |state| {
                let parsed: crate::usage_projection::ContextPressureState =
                    serde_json::from_value(state.clone())
                        .map_err(|error| format!("contextPressure view state decode: {error}"))?;
                serde_json::to_value(crate::projection::ContextPressureProjection::view(&parsed))
                    .map_err(|error| format!("contextPressure view encode: {error}"))
            }),
            METHOD_VIEW_CONTEXT_BREAKDOWN => serve_view(payload, |state| {
                // `breakdown` is required by the dsh wire schema (see the
                // `tokenUsage` arm above).
                state
                    .get("breakdown")
                    .cloned()
                    .ok_or_else(|| "contextBreakdown state carries no breakdown".to_owned())
            }),
            other => Err(format!("unknown token-meter method {other}")),
        }
    }
}

/// Serves one view call: applies `view` to the push state and answers
/// `{value}` (the dsh `wire.view` crop, executed on the owner side).
///
/// # Errors
///
/// The payload decode refusal, or the view's own state-shape refusal.
fn serve_view(
    payload: &[u8],
    view: impl Fn(&Value) -> Result<Value, String>,
) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("view payload must be JSON: {error}"))?;
    let state = request
        .get("state")
        .cloned()
        .ok_or_else(|| "projection view requires a state".to_owned())?;
    let reply = json!({ "value": view(&state)? });
    serde_json::to_vec(&reply).map_err(|error| format!("view reply encode failed: {error}"))
}

impl ShellState {
    /// The `measure` face: `{id, requestHeader?}` → `TokenMeasurement`.
    ///
    /// The fold catches up through the `session-persistence` read face
    /// incrementally (from the consumed offset; the dsh `_sync`
    /// while-loop shape), then the measurement resolves the route seams
    /// over the `llm` face. A fold refusal leaves the consumed offset
    /// untouched, so the same malformed event fails identically on
    /// every retry.
    fn serve_measure(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct MeasureWire<'a> {
            id: String,
            #[serde(default)]
            #[serde(borrow)]
            request_header: Option<&'a serde_json::value::RawValue>,
            #[serde(default = "default_true")]
            include_nodes: bool,
        }
        let request: MeasureWire<'_> = serde_json::from_slice(payload)
            .map_err(|error| format!("measure payload must be JSON: {error}"))?;
        let id = request.id;
        let include_nodes = request.include_nodes;
        let Self {
            link,
            sessions,
            file_text_cache,
            canonical_headers,
        } = self;
        let cached_header = match request.request_header {
            Some(raw) => {
                let raw = raw.get();
                if let Some((source, canonical)) = canonical_headers.get(&id)
                    && source == raw
                {
                    Some(std::sync::Arc::clone(canonical))
                } else {
                    let header: fr_wire::event::EpochHeader =
                        serde_json::from_str(raw).map_err(|error| error.to_string())?;
                    let canonical = std::sync::Arc::new(fr_session::canonical_header(&header));
                    canonical_headers.insert(
                        id.clone(),
                        (raw.to_owned(), std::sync::Arc::clone(&canonical)),
                    );
                    Some(canonical)
                }
            }
            None => None,
        };
        let state = sessions.entry(&id);
        let events = read_session_events(
            |method, payload| {
                link.require(
                    fr_wire::services::session_persistence::SERVICE_NAME,
                    method,
                    payload,
                )
            },
            &id,
            state.consumed_events,
        )?;
        for event in events {
            fold_event(state, &event)?;
            state.consumed_events += 1;
        }
        let image_prices = Box::new(
            |provider: &str, model: &str, images: &[fr_wire::content::ContentBlock]| {
                route_image_prices(link, provider, model, images)
            },
        );
        let link: &HostLink = link;
        let file_text_cache: &std::sync::Mutex<FileTextCache> = file_text_cache;
        let file_text = Some(
            Box::new(move |reference: &fr_wire::content::FileAttachmentRef| {
                cached_file_text(link, file_text_cache, reference)
            })
                as Box<dyn Fn(&fr_wire::content::FileAttachmentRef) -> Result<String, String>>,
        );
        let resolvers = RouteResolvers {
            image_prices,
            file_text,
        };
        let mut measurement =
            crate::meter::measure_resolved(state, cached_header.as_ref(), &resolvers)?;
        if !include_nodes {
            measurement.nodes.clear();
        }
        serde_json::to_vec(&measurement.to_wire())
            .map_err(|error| format!("measurement encode failed: {error}"))
    }
}

/// Resolves the route's per-occurrence image prices over the `llm`
/// face (the dsh `_routeImagePricing` + `priceImages` pair): `None`
/// keeps the fixed heuristic, mirroring the dsh soft-get where a route
/// with no declared pricing answers `undefined`.
fn route_image_prices(
    link: &HostLink,
    provider: &str,
    model: &str,
    images: &[fr_wire::content::ContentBlock],
) -> Option<Vec<fr_llm::adapter::ImageRequestPrice>> {
    let request = json!({
        "provider": provider,
        "model": model,
        "images": images,
    });
    let bytes = serde_json::to_vec(&request).ok()?;
    let reply = link
        .require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_IMAGE_REQUEST_PRICING,
            &bytes,
        )
        .ok()?;
    let decoded: Value = serde_json::from_slice(&reply).ok()?;
    let prices = decoded.get("prices")?;
    if prices.is_null() {
        return None;
    }
    let prices = prices.as_array()?;
    prices
        .iter()
        .map(|price| {
            // The price shape decodes field-wise (`ImageRequestPrice`
            // is a plain struct without Deserialize).
            Some(fr_llm::adapter::ImageRequestPrice {
                visual_tokens: price.get("visualTokens")?.as_u64()?,
                text: price.get("text")?.as_str()?.to_owned(),
            })
        })
        .collect()
}

/// Resolves one file reference's handle text, reusing the cached answer
/// for the same durable reference. Only a resolved handle text is cached:
/// fr-llm answers the no-path fallback as a successful text when the
/// inner attachments/path-mapping chain fails, and caching that would
/// poison every later measurement for the reference.
///
/// # Errors
///
/// The `llm` face refusal or reply decode failure; failures are not cached
/// so a transient refusal can recover on the next measurement.
fn cached_file_text(
    link: &HostLink,
    cache: &std::sync::Mutex<FileTextCache>,
    reference: &fr_wire::content::FileAttachmentRef,
) -> Result<String, String> {
    let cached = lock_file_text_cache(cache).get(reference);
    if let Some(text) = cached {
        return Ok(text);
    }
    let (text, resolved) = route_file_text(link, reference)?;
    if resolved {
        lock_file_text_cache(cache).insert(reference.clone(), text.clone());
    }
    Ok(text)
}

/// Resolves the exact request-time file handle text over the `llm`
/// face (the dsh `fileRequestText`), paired with whether the execution
/// world resolved a readable path (the no-path fallback is `false`).
fn route_file_text(
    link: &HostLink,
    reference: &fr_wire::content::FileAttachmentRef,
) -> Result<(String, bool), String> {
    let request = json!({ "ref": reference });
    let bytes = serde_json::to_vec(&request)
        .map_err(|error| format!("file text encode failed: {error}"))?;
    let reply = link.require(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_FILE_REQUEST_TEXT,
        &bytes,
    )?;
    let decoded: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("file text reply decode failed: {error}"))?;
    let text = decoded
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "file text reply requires a text".to_owned())?;
    // A reply without the explicit flag (an older/alternate llm artifact)
    // stays uncached: only an affirmative `resolved: true` can prove the
    // handle text is not the no-path fallback.
    let resolved = decoded
        .get("resolved")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok((text, resolved))
}

/// The `estimate-message` face (the dsh instance `estimateMessage`):
/// `{message}` → `{tokens}`.
fn serve_estimate_message(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("estimate payload must be JSON: {error}"))?;
    let message: fr_wire::message::Message = serde_json::from_value(
        request
            .get("message")
            .cloned()
            .ok_or_else(|| "estimate requires a message".to_owned())?,
    )
    .map_err(|error| format!("message decode: {error}"))?;
    let tokens = crate::estimate::estimate_message(&message);
    Ok(serde_json::to_vec(&json!({ "tokens": tokens })).unwrap_or_default())
}

/// The `estimate-content` face (the dsh instance `estimateContent`):
/// `{blocks}` → `{tokens}`.
fn serve_estimate_content(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("estimate payload must be JSON: {error}"))?;
    let blocks: Vec<fr_wire::content::ContentBlock> = serde_json::from_value(
        request
            .get("blocks")
            .cloned()
            .ok_or_else(|| "estimate requires blocks".to_owned())?,
    )
    .map_err(|error| format!("blocks decode: {error}"))?;
    let tokens = crate::estimate::estimate_content(&blocks);
    Ok(serde_json::to_vec(&json!({ "tokens": tokens })).unwrap_or_default())
}

/// A typed projection-unit fold: the wire request is decoded directly into
/// typed events (no intermediate `Value` tree and per-event clone), the
/// seed is tolerated as before, and the unit state is serialized once.
fn serve_typed_fold<S, T>(
    payload: &[u8],
    fold: impl FnOnce(S, &[SessionEvent]) -> Result<T, String>,
) -> Result<Vec<u8>, String>
where
    S: serde::de::DeserializeOwned + Default,
    T: serde::Serialize,
{
    #[derive(serde::Deserialize)]
    struct FoldRequest {
        #[serde(default)]
        seed: Option<Value>,
        #[serde(rename = "fromSeq", default)]
        from_seq: Option<i64>,
        #[serde(default)]
        events: Vec<SessionEvent>,
    }
    let request: FoldRequest = serde_json::from_slice(payload)
        .map_err(|error| format!("fold payload must be JSON: {error}"))?;
    let seed = request
        .seed
        .and_then(|value| serde_json::from_value::<S>(value).ok())
        .unwrap_or_default();
    let events: Vec<SessionEvent> = request
        .events
        .into_iter()
        .filter(|event| {
            !request
                .from_seq
                .is_some_and(|from| i64::try_from(event.seq.get()).is_ok_and(|seq| seq <= from))
        })
        .collect();
    let state = fold(seed, &events)?;
    serde_json::to_vec(&json!({ "state": state })).map_err(|error| error.to_string())
}

/// The `tokenUsage` fold endpoint decodes only the settlement facts it reads:
/// `usage` buckets plus the compact stream (kept only when the settlement's
/// own bucket is absent, as the relay's `compactStream` filter does). The
/// assistant message body never has to be materialized here.
fn serve_token_usage_fold(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: FoldRequest = serde_json::from_slice(payload)
        .map_err(|error| format!("fold payload must be JSON: {error}"))?;
    let mut state = request
        .seed
        .and_then(|value| {
            serde_json::from_value::<crate::usage_projection::TokenUsageState>(value).ok()
        })
        .unwrap_or_default();
    for event in request.events {
        let seq = match &event {
            TokenUsageEvent::AssistantMessage { seq, .. }
            | TokenUsageEvent::AssistantAttempt { seq, .. }
            | TokenUsageEvent::RetryStarted { seq, .. } => *seq,
            TokenUsageEvent::Other => None,
        };
        if request
            .from_seq
            .zip(seq)
            .is_some_and(|(from, seq)| seq <= from)
        {
            continue;
        }
        state = match event {
            TokenUsageEvent::AssistantMessage { data, .. } => {
                let sample = crate::usage_projection::usage_of_parts(data.usage, &data.stream);
                crate::usage_projection::apply_token_usage_sample(
                    &state, data.turn, data.step, sample,
                )
            }
            TokenUsageEvent::AssistantAttempt { data, .. } => {
                let sample = crate::usage_projection::stream_usage(&data.stream);
                crate::usage_projection::apply_token_usage_sample(
                    &state, data.turn, data.step, sample,
                )
            }
            TokenUsageEvent::RetryStarted { data, .. } => {
                crate::usage_projection::close_token_usage_slot(&state, data.turn, data.step)
            }
            TokenUsageEvent::Other => state,
        };
    }
    serde_json::to_vec(&json!({ "state": state })).map_err(|error| error.to_string())
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    // Fail-closed: a refused registration declines the activation.
    ShellState::try_new(link).map_or(std::ptr::null_mut(), |state| {
        Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
    })
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0 and never dereferences the
    // pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`, which the host never overlaps with a call.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared; the descriptor's listen map stays empty,
    // so the host never routes events here.
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // Reclaim the state; the kernel reverses the registrations LIFO on
    // withdrawal before this runs.
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the fr-token-meter dylib artifact; the host resolves
/// this symbol by name at load time.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests {
    use super::*;
    use fr_wire::content::RawObject;
    use serde_json::json;
    use std::sync::Mutex;

    /// One recorded outbound require.
    #[derive(Debug, Clone)]
    struct Outbound {
        service: String,
        method: u32,
        payload: Value,
    }

    /// A fake host recording every grant and require, with scripted
    /// replies per (service, method).
    struct FakeHost {
        grants: Mutex<Vec<(String, String)>>,
        requires: Mutex<Vec<Outbound>>,
        replies: Mutex<HashMap<u32, Vec<u8>>>,
    }

    impl FakeHost {
        fn new() -> Self {
            Self {
                grants: Mutex::new(Vec::new()),
                requires: Mutex::new(Vec::new()),
                replies: Mutex::new(HashMap::new()),
            }
        }

        fn script(&self, method: u32, reply: Vec<u8>) {
            self.replies.lock().expect("lock").insert(method, reply);
        }

        fn handle(&self) -> *mut std::os::raw::c_void {
            std::ptr::from_ref(self)
                .cast::<std::ffi::c_void>()
                .cast_mut()
        }
    }

    unsafe extern "C" fn fake_grant(
        host: *mut std::os::raw::c_void,
        target: *const u8,
        target_len: usize,
        granted: *const u8,
        granted_len: usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract — the handle is the
        // FakeHost reference the test set.
        let host = unsafe { &*host.cast::<FakeHost>() };
        // SAFETY: the name buffers are valid for their lengths per the
        // vtable contract.
        // SAFETY: the name buffers are valid for their lengths per the
        // vtable contract.
        let target = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(target, target_len)).into_owned()
        };
        // SAFETY: same buffer contract as `target`.
        let granted = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(granted, granted_len))
                .into_owned()
        };
        host.grants.lock().expect("lock").push((target, granted));
        STATUS_OK
    }

    unsafe extern "C" fn fake_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract — the handle is the
        // FakeHost reference the test set.
        let host = unsafe { &*host.cast::<FakeHost>() };
        // SAFETY: the name buffer is valid for `service_len` per the
        // vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                .into_owned()
        };
        let payload: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a non-null pointer, valid for
            // `in_len` bytes.
            serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        host.requires.lock().expect("lock").push(Outbound {
            service,
            method,
            payload,
        });
        let scripted = host.replies.lock().expect("lock").get(&method).cloned();
        let reply = scripted.unwrap_or_else(|| br"{}".to_vec());
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { write_out(&reply, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn noop_emit(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        STATUS_FAILED
    }

    unsafe extern "C" fn noop_dispatch(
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
        STATUS_FAILED
    }

    fn linked_state(scripted: &[(u32, Vec<u8>)]) -> (ShellState, std::sync::Arc<FakeHost>) {
        let host = std::sync::Arc::new(FakeHost::new());
        for (method, reply) in scripted {
            host.script(*method, reply.clone());
        }
        let exports = HostExports {
            host_handle: host.handle(),
            require: fake_require,
            grant: fake_grant,
            emit: noop_emit,
            dispatch: noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::try_new(Some(HostLink::new(exports)))
            .expect("the wiring sequence completes");
        (state, host)
    }

    #[test]
    fn descriptor_declares_service_injects_and_quiet_listen() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor is JSON");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed["provide"], json!(["token-meter"]));
        assert_eq!(
            parsed["inject"],
            json!(["session-persistence", "session-projections", "llm"])
        );
        assert_eq!(parsed["listen"], json!({}));
    }

    #[test]
    fn method_constants_match_the_fr_wire_table() {
        assert_eq!(SERVICE_NAME, fr_wire::services::token_meter::SERVICE_NAME);
        assert_eq!(
            METHOD_DESCRIBE,
            fr_wire::services::token_meter::METHOD_DESCRIBE
        );
        assert_eq!(
            METHOD_MEASURE,
            fr_wire::services::token_meter::METHOD_MEASURE
        );
        assert_eq!(
            METHOD_ESTIMATE_MESSAGE,
            fr_wire::services::token_meter::METHOD_ESTIMATE_MESSAGE
        );
        assert_eq!(
            METHOD_FOLD_TOKEN_USAGE,
            fr_wire::services::token_meter::METHOD_FOLD_TOKEN_USAGE
        );
        assert_eq!(
            METHOD_FOLD_CONTEXT_PRESSURE,
            fr_wire::services::token_meter::METHOD_FOLD_CONTEXT_PRESSURE
        );
        assert_eq!(
            METHOD_FOLD_CONTEXT_BREAKDOWN,
            fr_wire::services::token_meter::METHOD_FOLD_CONTEXT_BREAKDOWN
        );
    }

    /// The setup wiring order: the relay's fold-call grant first, then
    /// the three unit registrations with the dsh keys and state
    /// versions.
    #[test]
    fn setup_grants_then_registers_three_units() {
        let (state, host) = linked_state(&[]);
        let _ = state;
        let grants = host.grants.lock().expect("lock");
        assert_eq!(
            *grants,
            vec![(
                fr_wire::services::session_projections::SERVICE_NAME.to_owned(),
                SERVICE_NAME.to_owned()
            )]
        );
        let requires = host.requires.lock().expect("lock");
        assert_eq!(requires.len(), 3, "exactly three registrations");
        let keys = [
            (
                "tokenUsage",
                2,
                METHOD_FOLD_TOKEN_USAGE,
                METHOD_VIEW_TOKEN_USAGE,
            ),
            (
                "contextPressure",
                5,
                METHOD_FOLD_CONTEXT_PRESSURE,
                METHOD_VIEW_CONTEXT_PRESSURE,
            ),
            (
                "contextBreakdown",
                6,
                METHOD_FOLD_CONTEXT_BREAKDOWN,
                METHOD_VIEW_CONTEXT_BREAKDOWN,
            ),
        ];
        for (outbound, (key, version, fold_method, view_method)) in requires.iter().zip(keys) {
            assert_eq!(outbound.service, "session-projections");
            assert_eq!(
                outbound.method,
                fr_wire::services::session_projections::METHOD_REGISTER
            );
            assert_eq!(outbound.payload["key"], json!(key));
            assert_eq!(outbound.payload["stateVersion"], json!(version));
            assert_eq!(
                outbound.payload["fold"],
                json!({"service": SERVICE_NAME, "method": fold_method})
            );
            assert_eq!(
                outbound.payload["view"],
                json!({"service": SERVICE_NAME, "method": view_method}),
                "each unit carries its wire view"
            );
        }
    }

    /// One `step/start` or `step/end` event.
    fn step_event(seq: u64, kind: &'static str) -> fr_wire::event::SessionEvent {
        let bounds = fr_wire::event::StepBoundsData {
            turn: 1,
            step: 0,
            extra: RawObject::new(),
        };
        let data = if kind == "start" {
            fr_wire::event::SessionEventData::StepStart(bounds)
        } else {
            fr_wire::event::SessionEventData::StepEnd(bounds)
        };
        fr_wire::event::SessionEvent {
            seq: fr_wire::SessionSeq::new(seq).unwrap_or_else(|e| panic!("seq: {e}")),
            time: 1,
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    /// One surface assistant message carrying `text`.
    fn assistant_event(seq: u64, text: &str) -> fr_wire::event::SessionEvent {
        fr_wire::event::SessionEvent {
            seq: fr_wire::SessionSeq::new(seq).unwrap_or_else(|e| panic!("seq: {e}")),
            time: 1,
            data: fr_wire::event::SessionEventData::AssistantMessage(
                fr_wire::event::AssistantMessageData {
                    turn: 1,
                    step: 0,
                    message: fr_wire::message::Message::Known(Box::new(
                        fr_wire::message::KnownMessage::Assistant {
                            id: fr_wire::ids::MessageId::new("a"),
                            content: vec![fr_wire::content::ContentBlock::Known(
                                fr_wire::content::KnownContentBlock::Text {
                                    text: text.to_owned(),
                                },
                            )],
                            source: fr_wire::message::MessageSource::Known(
                                fr_wire::message::KnownMessageSource::Model {
                                    provider: "p".to_owned(),
                                    model: "m".to_owned(),
                                    replay_state: None,
                                    extra: fr_wire::content::RawObject::new(),
                                },
                            ),
                            extra: fr_wire::content::RawObject::new(),
                        },
                    )),
                    stream: Vec::new(),
                    usage: None,
                    interrupted: None,
                    extra: RawObject::new(),
                },
            ),
            ignorable: None,
            surface_op: Some(fr_wire::event::SurfaceOp::Append(fr_wire::event::AppendOp)),
            source_event_seqs: None,
        }
    }

    fn file_event(file: &Value, occurrences: usize) -> Value {
        let content: Vec<Value> = (0..occurrences)
            .map(|_| json!({"type": "file", "attachment": file}))
            .collect();
        json!({
            "type": "user/message", "seq": 1, "time": 0, "surfaceOp": "append",
            "data": {"id": "m1", "role": "user", "content": content,
                     "source": {"kind": "user"}},
        })
    }

    fn file_read_reply(event: &Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "events": [event], "total": 1, "header": null, "inheritedEventCount": 0,
        }))
        .expect("reply")
    }

    fn file_text_calls(host: &FakeHost) -> usize {
        host.requires
            .lock()
            .expect("lock")
            .iter()
            .filter(|outbound| {
                outbound.service == fr_wire::services::llm::SERVICE_NAME
                    && outbound.method == fr_wire::services::llm::METHOD_FILE_REQUEST_TEXT
            })
            .count()
    }

    /// Repeated file occurrences and repeated measurements reuse the exact
    /// request-text answer instead of re-entering the LLM/fs resolution
    /// chain.
    #[test]
    fn measure_caches_file_text_by_reference() {
        let file = json!({"attachmentId": "att-review", "name": "review.md", "bytes": 2048});
        let read_reply = file_read_reply(&file_event(&file, 2));
        let file_reply = serde_json::to_vec(&json!({
            "text": "[File \"review.md\" (2048 bytes, sha256:abc): cached handle]",
            "resolved": true,
        }))
        .expect("file reply");
        let (mut state, host) = linked_state(&[
            (
                fr_wire::services::session_persistence::METHOD_SESSION_READ,
                read_reply,
            ),
            (fr_wire::services::llm::METHOD_FILE_REQUEST_TEXT, file_reply),
        ]);

        let first = state
            .serve(METHOD_MEASURE, json!({ "id": "s1" }).to_string().as_bytes())
            .expect("first measure");
        let first: Value = serde_json::from_slice(&first).expect("json");
        let second = state
            .serve(METHOD_MEASURE, json!({ "id": "s2" }).to_string().as_bytes())
            .expect("second measure");
        let second: Value = serde_json::from_slice(&second).expect("json");
        assert_eq!(first["totalTokens"], second["totalTokens"]);
        assert_eq!(
            file_text_calls(&host),
            1,
            "the two occurrences and the second measurement must share one cached answer"
        );
    }

    /// A no-path fallback answer (the llm resolver refused or the path was
    /// unavailable) is not cached, so a later measurement re-resolves once
    /// the execution-world chain recovers.
    #[test]
    fn measure_does_not_cache_the_no_path_fallback() {
        let file = json!({"attachmentId": "att-review", "name": "review.md", "bytes": 2048});
        let read_reply = file_read_reply(&file_event(&file, 1));
        let file_reply = serde_json::to_vec(&json!({
            "text": "[File \"review.md\" was uploaded, but the current execution environment cannot access a readable path.]",
            "resolved": false,
        }))
        .expect("file reply");
        let (mut state, host) = linked_state(&[
            (
                fr_wire::services::session_persistence::METHOD_SESSION_READ,
                read_reply,
            ),
            (fr_wire::services::llm::METHOD_FILE_REQUEST_TEXT, file_reply),
        ]);

        state
            .serve(METHOD_MEASURE, json!({ "id": "s1" }).to_string().as_bytes())
            .expect("first measure");
        state
            .serve(METHOD_MEASURE, json!({ "id": "s2" }).to_string().as_bytes())
            .expect("second measure");
        assert_eq!(
            file_text_calls(&host),
            2,
            "the degraded no-path answer must not poison the reference cache"
        );
    }

    // A reply without the explicit `resolved` flag is not cached.
    #[test]
    fn measure_does_not_cache_a_reply_without_the_resolved_flag() {
        let file = json!({"attachmentId": "att-review", "name": "review.md", "bytes": 2048});
        let read_reply = file_read_reply(&file_event(&file, 1));
        let file_reply = serde_json::to_vec(&json!({"text": "legacy handle"})).expect("reply");
        let (mut state, host) = linked_state(&[
            (
                fr_wire::services::session_persistence::METHOD_SESSION_READ,
                read_reply,
            ),
            (fr_wire::services::llm::METHOD_FILE_REQUEST_TEXT, file_reply),
        ]);
        for id in ["s1", "s2"] {
            state
                .serve(METHOD_MEASURE, json!({ "id": id }).to_string().as_bytes())
                .expect("measure");
        }
        assert_eq!(file_text_calls(&host), 2, "unflagged reply not cached");
    }

    /// The measure face catches up through the read face incrementally
    /// (from the consumed offset) and answers the measurement.
    #[test]
    fn measure_catches_up_and_answers() {
        let events = vec![
            serde_json::to_value(step_event(1, "start")).expect("step start"),
            serde_json::to_value(assistant_event(2, "abcdefgh")).expect("assistant"),
            serde_json::to_value(step_event(3, "end")).expect("step end"),
        ];
        let read_reply = serde_json::to_vec(&json!({
            "events": events,
            "total": 3,
            "header": null,
            "inheritedEventCount": 0,
        }))
        .expect("reply");
        let (mut state, host) = linked_state(&[(
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            read_reply,
        )]);

        let payload = json!({ "id": "s1" }).to_string();
        let reply = state
            .serve(METHOD_MEASURE, payload.as_bytes())
            .expect("measure");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        let expected = 8_u64.div_ceil(4) + 4 + crate::estimate::ROLE_OVERHEAD;
        assert_eq!(reply["logRevision"], json!(3));
        assert_eq!(reply["totalTokens"], json!(expected));
        assert_eq!(reply["surfaceTokens"], json!(expected));
        assert_eq!(reply["baseline"]["kind"], json!("estimated"));
        assert_eq!(reply["nodes"][0]["seq"], json!(2));
        assert_eq!(reply["nodes"][0]["tokens"], json!(expected));

        // The read rode the from offset (0 on the first catch-up).
        let read = {
            let requires = host.requires.lock().expect("lock");
            requires
                .iter()
                .find(|outbound| {
                    outbound.service == "session-persistence"
                        && outbound.method
                            == fr_wire::services::session_persistence::METHOD_SESSION_READ
                })
                .cloned()
                .expect("the read")
        };
        assert_eq!(read.payload["id"], json!("s1"));
        assert_eq!(read.payload["from"], json!(0));
    }

    /// The fold endpoints answer `{state}` over the full log; the
    /// estimate face prices one message.
    #[test]
    fn fold_endpoints_and_estimate_face_answer() {
        let (mut state, _host) = linked_state(&[]);
        let payload = json!({ "events": [] }).to_string();
        for method in [
            METHOD_FOLD_TOKEN_USAGE,
            METHOD_FOLD_CONTEXT_PRESSURE,
            METHOD_FOLD_CONTEXT_BREAKDOWN,
        ] {
            let reply = state.serve(method, payload.as_bytes()).expect("fold");
            let reply: Value = serde_json::from_slice(&reply).expect("json");
            assert!(reply.get("state").is_some(), "unit state key for {method}");
        }
        let zero = state
            .serve(METHOD_FOLD_TOKEN_USAGE, payload.as_bytes())
            .expect("token usage fold");
        let zero: Value = serde_json::from_slice(&zero).expect("json");
        assert_eq!(
            zero["state"],
            json!({
                "totals": {
                    "uncachedInputTokens": 0,
                    "outputTokens": 0,
                    "cacheReadTokens": 0,
                    "cacheWriteTokens": 0,
                },
                "last": null,
            })
        );

        let message = json!({
            "message": {
                "id": "m",
                "role": "user",
                "content": [{"type": "text", "text": "abcdefgh"}],
                "source": {"kind": "user"},
            },
        })
        .to_string();
        let reply = state
            .serve(METHOD_ESTIMATE_MESSAGE, message.as_bytes())
            .expect("estimate");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            reply["tokens"],
            json!(8_u64.div_ceil(4) + 4 + crate::estimate::ROLE_OVERHEAD)
        );
    }

    /// The estimate-content face prices one block list without role
    /// framing (the dsh `estimateContent` export).
    #[test]
    fn estimate_content_face_prices_blocks() {
        let (mut state, _host) = linked_state(&[]);
        let payload = json!({
            "blocks": [
                {"type": "text", "text": "abcdefgh"},
                {"type": "image", "attachment": {"attachmentId": "att-1", "mediaType": "image/png", "bytes": 12, "width": 4, "height": 4}},
            ],
        })
        .to_string();
        let reply = state
            .serve(METHOD_ESTIMATE_CONTENT, payload.as_bytes())
            .expect("estimate content");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        let expected = crate::estimate::estimate_content(&{
            let blocks: Vec<fr_wire::content::ContentBlock> =
                serde_json::from_value(json!([
                    {"type": "text", "text": "abcdefgh"},
                    {"type": "image", "attachment": {"attachmentId": "att-1", "mediaType": "image/png", "bytes": 12, "width": 4, "height": 4}},
                ]))
                .expect("blocks");
            blocks
        });
        assert_eq!(reply["tokens"], json!(expected));
        assert!(expected > 0);
    }

    #[test]
    fn unknown_methods_fail_with_text() {
        let (mut state, _host) = linked_state(&[]);
        // 9 is the `contextBreakdown` view arm, so the unknown probe sits past it.
        let failure = state.serve(10, b"{}").expect_err("unknown method");
        assert_eq!(failure, "unknown token-meter method 10");
    }

    /// Each unit's wire view crops the host state to its published fields
    /// (dsh `wire.view`).
    #[test]
    fn the_token_views_crop_to_their_published_fields() {
        let views = super::serve_view(
            &serde_json::to_vec(&json!({
                "state": {
                    "totals": { "uncachedInputTokens": 3, "outputTokens": 4,
                                "cacheReadTokens": 0, "cacheWriteTokens": 0 },
                    "last": { "turn": 1, "step": 0, "buckets": {} },
                },
            }))
            .expect("encode"),
            |state| Ok(state.get("totals").cloned().unwrap_or(Value::Null)),
        )
        .expect("tokenUsage view");
        let parsed: Value = serde_json::from_slice(&views).expect("json");
        assert_eq!(parsed["value"]["outputTokens"], json!(4));
        assert!(
            parsed["value"].get("last").is_none(),
            "the sample slot stays behind"
        );

        // contextPressure publishes the derived triple only.
        let pressure = super::serve_view(
            &serde_json::to_vec(&json!({
                "state": {
                    "pressureTokens": 100,
                    "surfaceTokens": 250,
                    "sampledSurfaceTokens": 200,
                    "contextWindow": 8000,
                    "claim": { "start": 1, "end": 2, "tokens": 9 },
                },
            }))
            .expect("encode"),
            |state| {
                let parsed: crate::usage_projection::ContextPressureState =
                    serde_json::from_value(state.clone()).expect("state");
                serde_json::to_value(crate::projection::ContextPressureProjection::view(&parsed))
                    .map_err(|error| format!("encode: {error}"))
            },
        )
        .expect("contextPressure view");
        let parsed: Value = serde_json::from_slice(&pressure).expect("json");
        assert_eq!(parsed["value"]["pressureTokens"], json!(100));
        assert_eq!(parsed["value"]["contextWindow"], json!(8000));
        assert!(
            parsed["value"].get("surfaceTokens").is_none(),
            "host total stays behind"
        );
        assert!(
            parsed["value"].get("claim").is_none(),
            "the armed claim stays behind"
        );

        // contextBreakdown publishes the composition only.
        let breakdown = super::serve_view(
            &serde_json::to_vec(&json!({
                "state": {
                    "systems": [],
                    "surfaceTokens": 12,
                    "breakdown": { "systemTokens": 1, "toolsTokens": 2, "messageTokens": 3 },
                },
            }))
            .expect("encode"),
            |state| Ok(state.get("breakdown").cloned().unwrap_or(Value::Null)),
        )
        .expect("contextBreakdown view");
        let parsed: Value = serde_json::from_slice(&breakdown).expect("json");
        assert_eq!(parsed["value"]["messageTokens"], json!(3));
        assert!(parsed["value"].get("systems").is_none());
    }

    #[test]
    fn read_session_events_chunks_under_the_reply_ceiling() {
        let events: Vec<Value> = (0..20)
            .map(|seq| {
                json!({
                    "type": "x/test", "seq": seq, "time": seq + 1,
                    "data": { "text": "x".repeat(100) }
                })
            })
            .collect();
        let mut calls = Vec::new();
        let result = super::read_session_events(
            |_method, payload| {
                let request: Value = serde_json::from_slice(payload).expect("payload");
                let include_events = request
                    .get("includeEvents")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let total = events.len() as u64;
                let reply = if include_events {
                    let from = request.get("from").and_then(Value::as_u64).unwrap_or(0);
                    let to = request.get("to").and_then(Value::as_u64).unwrap_or(total);
                    calls.push((from, to));
                    json!({
                        "events": events[usize::try_from(from).unwrap_or(0)..usize::try_from(to).unwrap_or(events.len())],
                        "total": total,
                    })
                } else {
                    json!({ "events": [], "total": total })
                };
                let bytes = serde_json::to_vec(&reply).expect("encode");
                if bytes.len() > 900 {
                    return Err(
                        "dylib call(method=9) output exceeds the 16777216 byte ABI reply ceiling"
                            .to_owned(),
                    );
                }
                Ok(bytes)
            },
            "s1",
            0,
        )
        .expect("chunked read");
        assert_eq!(result.len(), 20);
        assert!(calls.len() > 1, "the read must chunk: {calls:?}");
    }
}
