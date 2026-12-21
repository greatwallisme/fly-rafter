// Rust guideline compliant 2026-10-28
//! The B2 generation hub: notify-and-pull stream consumption over the
//! dougong dynamic channel (Q84-B2, PRD decision 46).
//!
//! One [`GenerationService`] hosts the per-generation FIFO buffers of
//! every live model call. `begin` freezes the request snapshot, starts
//! the source's stream on a provider-owned worker thread, and returns a
//! generation id immediately — zero network waits inside the service
//! method. Buffer appends coalesce onto at most one tiny
//! [`CHUNK_READY_EVENT`] notification `{sessionId, generationId}` per
//! `NOTIFY_COALESCE` window, and the terminal settlement always emits
//! one; order, duplication, and loss are all harmless because the
//! semantic content is only "pull now" (decision 46: the next append or
//! the step boundary compensates a lost notification). Coalescing keeps
//! the per-token cross-plugin round trips from dominating a fast stream:
//! the consumer's `drain` still returns every buffered chunk in order. The consumer wakes and drains one batch
//! non-blockingly through `drain`; `abort` flags the generation and the
//! worker settles per the dsh caller-abort semantics (the adapters'
//! existing signal mapping carries the settlement chunks).
//!
//! Fast-path invariant (PRD decision 46): `prepare_call`/`begin`/`drain`/
//! `abort` are memory-level operations; the network flow lives on the
//! source's worker threads. Method numbers and payload shapes are fr
//! fabric naming (`snake_case` Rust, `camelCase` JSON), not protocol wire.
//!
//! The shells hosting this service: the `fr-llm` artifact (the `llm`
//! service face) and each provider artifact (Q85-C: the same helper
//! hooked per provider shell; routing between the two faces is the
//! runtime-registry slice). Adapter registration over the channel is
//! that slice's protocol, so a fresh service starts with an empty source
//! registry and `prepare_call`/`begin` fail `NO_ADAPTER` until sources
//! are registered (tests register in-process adapters through
//! [`AdapterSource`]).

#[cfg(test)]
use crate::adapter::GenerateOptions;
#[cfg(test)]
use crate::error::DEFAULT_RETRYABLE_CODES;

mod wire;
pub use wire::{
    AbortRequest, BeginReply, BeginRequest, BeginRequestRef, ChunkReadyPayload, DrainReply,
    DrainRequest, FileTextRequest, ImagePricingRequest, ListModelsRequest, PrepareCallReply,
    PrepareCallRequest, ResolveModelInfoRequest, WireBackoff, WireEffortInfo, WireGenerateOptions,
    WireGenerateOptionsRef, WireModality, WireModelContext, WireModelInfo, WireModelReasoning,
    WireModelSummary, WireProviderInfo, WireRequestMessage, WireRequestMessageRef, WireRetryPolicy,
    from_wire_call_config, from_wire_retry_policy, to_wire_call_config,
};
mod generation_types;
pub use generation_types::{
    AdapterSource, EmitVtable, FileReadPathResolver, GenerationSource, Notify, PreparedRecord,
    ServiceError, quiet_notify,
};
use generation_types::{prepared_call_error, transport_error};
mod hub;
use hub::{GenerationHub, PreparedBinding, lock, map_len};
mod service;
pub use service::{GenerationService, serve};

/// Method selector: resolve one route and mint a prepared-call binding
/// (`{config}` → [`PrepareCallReply`]).
pub const METHOD_PREPARE_CALL: u32 = 2;

/// Method selector: start one generation (`{request, preparedId?}` →
/// `{generationId}`).
pub const METHOD_BEGIN: u32 = 3;

/// Method selector: pull one buffered batch (`{generationId}` →
/// `{sessionId?, generationId, chunks, done}`).
pub const METHOD_DRAIN: u32 = 4;

/// Method selector: flag one generation cancelled (`{generationId}` →
/// `{}`); the worker settles asynchronously.
pub const METHOD_ABORT: u32 = 5;

/// Method selector: resolve one route's exact model metadata (the dsh
/// `llm.resolveModelInfo`; `{provider, model}` → `WireModelInfo`).
pub const METHOD_RESOLVE_MODEL_INFO: u32 = 6;

/// Method selector: price one ordered image list under one exact route
/// (the dsh `imageRequestPricing` + `priceImages` pair merged into one
/// call; `{provider, model, images}` → `{prices}` or `{prices: null}`).
pub const METHOD_IMAGE_REQUEST_PRICING: u32 = 7;

/// Method selector: resolve the exact file handle text one durable file
/// occurrence contributes to requests (the dsh `fileRequestText`;
/// `{ref}` → `{text}`).
pub const METHOD_FILE_REQUEST_TEXT: u32 = 8;

/// Method selector: list the registered provider routes (the dsh
/// `llm.listProviders`; `{}` → `{"providers": [WireProviderInfo]}`).
pub const METHOD_LIST_PROVIDERS: u32 = 10;

/// Method selector: list one provider's advisory model catalog (the dsh
/// `llm.listModels`; `{provider}` → `{"models": [WireModelSummary]}`).
pub const METHOD_LIST_MODELS: u32 = 11;

/// Method selector: discard one generation's buffer and retire it
/// (`{generationId}` → `{}`).
///
/// The fr carrier for the dsh reference's garbage collection: a consumer
/// that gives up on a stream must say so, because the hub owns the buffer
/// rather than the caller.
pub const METHOD_RELEASE: u32 = 12;

/// Method selector: read the active execution-world filesystem backend
/// (`{}` → `{"backend": "local" | "ssh"}`).
pub const METHOD_FS_BACKEND: u32 = fr_wire::services::llm::METHOD_FS_BACKEND;

/// Method selector: publish the active execution-world filesystem backend
/// (`{backend: "local" | "ssh"}` → `{}`).
pub const METHOD_SET_FS_BACKEND: u32 = fr_wire::services::llm::METHOD_SET_FS_BACKEND;

/// The notification event every buffer append emits (decision 46); the
/// payload is `{sessionId?, generationId}` — tiny by contract.
pub const CHUNK_READY_EVENT: &str = "llm/chunk-ready";

/// The `llm` service name this vocabulary belongs to (the injected seam
/// PRD 8.1 pins for the loop).
pub const SERVICE_NAME: &str = "llm";

/// The unregistered-route failure code (dsh error taxonomy,
/// `no adapter registered for provider "<p>"` index.ts:1018).
const NO_ADAPTER_CODE: &str = "NO_ADAPTER";

/// Generation id prefix (`gen-<n>`, monotonic per service); fr fabric
/// naming, the dsh `call-<index>` fallback id is the naming precedent.
const GENERATION_PREFIX: &str = "gen-";

/// Prepared-call id prefix (`prep-<n>`, monotonic per service).
const PREPARED_PREFIX: &str = "prep-";

/// The minimum spacing between stream notifications. Appends inside the
/// window are still buffered; the next append (or the terminal settlement,
/// which always notifies) pulls them. One 30fps frame's worth of latency is
/// invisible to the TUI's 100ms paint cadence and cuts the per-chunk bus
/// round trips on a fast stream.
const NOTIFY_COALESCE: std::time::Duration = std::time::Duration::from_millis(33);

#[cfg(test)]
mod tests;
