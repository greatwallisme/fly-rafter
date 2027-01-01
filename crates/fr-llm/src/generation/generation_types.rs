use super::{CHUNK_READY_EVENT, ChunkReadyPayload};
use crate::adapter::GenerateOptions;
use crate::adapter::LlmAdapter;
use crate::adapter::LlmCallConfig;
use crate::adapter::ResolvedModelInfo;
use crate::error::LlmError;
use crate::error::TRANSPORT_CODE;
use crate::retry_policy::RetryPolicy;
use fr_wire::AdapterDefaults;
use fr_wire::CallControls;
use fr_wire::StreamChunk;
use fr_wire::content::TrueOnly;
use futures_core::Stream;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;

// ---------------------------------------------------------------------------
// Service error face.
// ---------------------------------------------------------------------------

/// One failed `'llm'`-service method call.
///
/// `Llm` failures carry the dsh taxonomy over the channel (the shell
/// replies `STATUS_FAILED` + `{"llmError": <failure>}`); `Text` failures
/// are fabric protocol errors (unknown ids, malformed payloads, shutting
/// down) replied as `{"error": <text>}`.
#[derive(Debug)]
pub enum ServiceError {
    /// A provider-neutral failure with the stable code taxonomy.
    Llm(LlmError),
    /// A fabric protocol failure.
    Text(String),
}

impl From<LlmError> for ServiceError {
    fn from(error: LlmError) -> Self {
        Self::Llm(error)
    }
}

/// Builds one `INVALID_PREPARED_CALL` failure (dsh message verbatim).
pub(super) fn prepared_call_error(message: &str) -> LlmError {
    LlmError::try_new(
        message,
        crate::error::INVALID_PREPARED_CALL_CODE,
        None,
        None,
        None,
        None,
    )
    .expect("the static prepared-call rejection is impossible")
}

/// Builds the validated transport-arm failure for an outbound host
/// rejection the taxonomy has no finer mapping for.
pub(super) fn transport_error(message: &str) -> LlmError {
    LlmError::try_new(message, TRANSPORT_CODE, None, None, None, None)
        .expect("the static transport rejection is impossible")
}

// ---------------------------------------------------------------------------
// The notification seam.
// ---------------------------------------------------------------------------

/// Emits one chunk-ready notification; `(session, generation)`. The
/// notifications are lossy by contract, so implementations never fail
/// the caller (Q84-B2: order, duplication, and loss are all harmless).
pub type Notify = Arc<dyn Fn(Option<&str>, &str) + Send + Sync>;

/// Execution-world path resolution for one durable file reference (the
/// dsh `fileReadPath` closure behind `file_request_text` and the
/// dispatch projection; `None` keeps the no-path handle arm).
pub type FileReadPathResolver =
    Arc<dyn Fn(&fr_wire::content::FileAttachmentRef) -> Option<String> + Send + Sync>;

/// A notification sink that drops every notification (tests and the
/// no-vtable arm).
#[must_use]
pub fn quiet_notify() -> Notify {
    Arc::new(|_session: Option<&str>, _generation: &str| {})
}

/// The emit-only view of one copied `HostExports` vtable.
///
/// Publishes [`CHUNK_READY_EVENT`] from any plugin thread (the ABI
/// contract allows concurrent vtable calls; the copy is valid until this
/// activation's `teardown` returns, and the shell joins every worker
/// thread holding a copy before then).
#[derive(Debug, Clone, Copy)]
pub struct EmitVtable {
    pub(super) host: dougong_abi::HostExports,
}

// SAFETY: the ABI vtable contract states both entries are callable from
// any plugin thread, concurrently; the copy stays valid until this
// activation's `teardown` returns, which the hosting shell guarantees by
// joining the hub's workers first.
unsafe impl Send for EmitVtable {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for EmitVtable {}

impl EmitVtable {
    /// Wraps a vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: dougong_abi::HostExports) -> Self {
        Self { host }
    }

    /// The copied vtable verbatim (the channel registry's require link
    /// shares this copy; the copy contract is the emit seam's).
    #[must_use]
    pub const fn raw_host(&self) -> dougong_abi::HostExports {
        self.host
    }

    /// Builds the notification seam publishing [`CHUNK_READY_EVENT`].
    ///
    /// Notification failures are dropped by design: the payload is
    /// advisory ("pull now") and the next append or the step boundary
    /// compensates for any loss.
    #[must_use]
    pub fn notify_seam(&self) -> Notify {
        self.notify_seam_with_event(CHUNK_READY_EVENT)
    }

    /// Builds the notification seam publishing one given event name (the
    /// provider generation faces publish the
    /// `llm/provider-chunk-ready` carrier through this parameterization;
    /// the payload shape stays the Q84-B2 twin).
    #[must_use]
    pub fn notify_seam_with_event(&self, event: &'static str) -> Notify {
        let emit = *self;
        Arc::new(move |session: Option<&str>, generation: &str| {
            emit.publish(event, session, generation, None);
        })
    }

    /// Builds the notification seam for one provider face service: the
    /// payload carries the service so two provider instances that both
    /// mint `gen-0` cannot cross wires.
    #[must_use]
    pub fn notify_seam_for_service(&self, event: &'static str, service: &'static str) -> Notify {
        let emit = *self;
        Arc::new(move |session: Option<&str>, generation: &str| {
            emit.publish(event, session, generation, Some(service));
        })
    }

    /// Publishes one event with a caller-encoded JSON payload through the
    /// copied vtable and returns the raw host status.
    ///
    /// Failure is advisory (the emit is fire-and-forget); callers that care
    /// log the status. The vtable copy stays valid until the activation's
    /// `teardown` returns, so callers must finish joining any plugin-owned
    /// thread that may emit before then.
    #[must_use]
    pub fn emit_event(&self, event: &str, payload: &[u8]) -> i32 {
        let event = event.as_bytes();
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns (the emit seam contract); both byte ranges are
        // caller-owned and readable for their stated lengths.
        unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        }
    }

    pub(super) fn publish(
        &self,
        event: &'static str,
        session: Option<&str>,
        generation: &str,
        service: Option<&str>,
    ) {
        let payload = ChunkReadyPayload {
            session_id: session.map(str::to_owned),
            service: service.map(str::to_owned),
            generation_id: generation.to_owned(),
        };
        let Ok(body) = serde_json::to_vec(&payload) else {
            return;
        };
        let event = event.as_bytes();
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; the shell joins every worker holding a copy
        // before then (dylib thread discipline).
        let _status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                body.as_ptr(),
                body.len(),
            )
        };
    }
}

// ---------------------------------------------------------------------------
// The source seam (the adapter face the service dispatches through).
// ---------------------------------------------------------------------------

/// What one prepared call resolved (dsh `PreparedLlmCall`'s metadata
/// fields).
#[derive(Debug, Clone)]
pub struct PreparedRecord {
    /// Exact-route model metadata from the preparing generation.
    pub model: ResolvedModelInfo,
    /// Effective fields adapter resolution supplied rather than the
    /// caller's proposal.
    pub adapter_defaults: Option<AdapterDefaults>,
    /// The route's frozen retry policy.
    pub retry_policy: Option<RetryPolicy>,
}

/// The chunk-production seam one registered route serves: both methods
/// are memory-level operations — `stream` starts the provider-owned
/// worker (the adapters' `spawn_generation`) and returns immediately.
pub trait GenerationSource: Send + Sync {
    /// Resolves the route for one config (the adapter's `prepare_call`):
    /// exact model metadata plus the adapter-defaults rule.
    ///
    /// # Errors
    ///
    /// Returns the [`LlmError`] the route raised.
    fn prepare(&self, config: &LlmCallConfig) -> Result<(PreparedRecord, LlmCallConfig), LlmError>;

    /// Starts one model call and returns its stream (the network flow
    /// runs on the source's worker threads; implementations must honor
    /// `options.signal`).
    fn stream(&self, options: GenerateOptions) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>>;

    /// Resolves one route's exact model metadata (the dsh
    /// `llm.resolveModelInfo` face): the default routes the plain
    /// config through `prepare` and takes its model record.
    ///
    /// # Errors
    ///
    /// The route's own resolution failure.
    fn resolve_model(&self, provider: &str, model: &str) -> Result<ResolvedModelInfo, LlmError> {
        let config = LlmCallConfig {
            provider: provider.to_owned(),
            model: model.to_owned(),
            controls: CallControls::default(),
            agent_loop: false,
        };
        self.prepare(&config).map(|(record, _)| record.model)
    }

    /// Provider-side request-image pricing for one exact route (the dsh
    /// base-adapter default); `None` declares none — the token meter
    /// keeps the fixed heuristic. Synchronous, no I/O.
    fn image_request_pricing(
        &self,
        _provider: &str,
        _model: &str,
    ) -> Option<Arc<dyn crate::adapter::ImageRequestPricing>> {
        None
    }

    /// Describes one provider route owned by this source (the dsh
    /// `llm.listProviders` entry).
    fn provider_info(&self, provider: &str) -> crate::adapter::ProviderInfo {
        crate::adapter::ProviderInfo {
            id: provider.to_owned(),
            name: provider.to_owned(),
        }
    }

    /// The adapter's advisory model catalog for one owned provider (the
    /// dsh `llm.listModels`); an unresolved future answers the empty
    /// catalog (the dsh catalog-unavailability arm).
    fn list_models(&self, _provider: &str) -> Vec<crate::adapter::LlmModelInfo> {
        Vec::new()
    }

    /// The face's model-discovery offer, keyed by the settings namespace
    /// the directory entry declared (the dsh `registerModelDiscovery`
    /// offer; the fr shape routes the interrogation back to the owning
    /// provider face — the in-process closure cannot cross the dylib
    /// boundary, PRD 19.2 条 53). The default arm refuses with the dsh
    /// `NO_DISCOVERY` text: a source that declares no offer answers the
    /// same refusal the dsh registry answers for an unregistered
    /// namespace.
    ///
    /// # Errors
    ///
    /// [`LlmError`] `NO_DISCOVERY` (default) or the face's own discovery
    /// refusal.
    fn discover_models(
        &self,
        _settings_ns: &str,
        _request: &serde_json::Value,
    ) -> Result<Vec<serde_json::Value>, LlmError> {
        Err(LlmError::try_new(
            "no model discovery is registered for this provider route",
            "NO_DISCOVERY",
            None,
            None,
            None,
            None,
        )
        .expect("static valid error"))
    }
}

/// The dsh runtime `prepareCall` default-fill arm (index.ts:976-986):
/// proposed controls the caller left empty are materialized from the
/// model's defaults, and each materialization flags the matching
/// `adapterDefaults` entry. The full `resolveCallWithInfo` validation
/// arm lands with the runtime-registry slice; the adapters' own
/// stream-time validation covers the failure surface meanwhile.
pub(super) fn materialize_defaults(
    config: &LlmCallConfig,
    model: &ResolvedModelInfo,
) -> (LlmCallConfig, AdapterDefaults) {
    let mut controls = config.controls.clone();
    let mut adapter_defaults = AdapterDefaults::default();
    if controls.reasoning_effort.is_none()
        && let Some(effort) = model
            .reasoning
            .as_ref()
            .and_then(|reasoning| reasoning.default_effort.clone())
    {
        controls.reasoning_effort = Some(effort);
        adapter_defaults.reasoning_effort = Some(TrueOnly);
    }
    if controls.max_tokens.is_none()
        && let Some(cap) = model.default_max_tokens
    {
        controls.max_tokens = Some(cap);
        adapter_defaults.max_tokens = Some(TrueOnly);
    }
    (
        LlmCallConfig {
            provider: config.provider.clone(),
            model: config.model.clone(),
            controls,
            agent_loop: config.agent_loop,
        },
        adapter_defaults,
    )
}

/// The [`GenerationSource`] over any [`LlmAdapter`].
///
/// `prepare` polls the AFIT `prepare_call` future once with the noop
/// waker — the three first-party adapters resolve immediately (local
/// reads, Q62B) — and `stream` delegates to the adapter's trait stream.
pub struct AdapterSource<A: LlmAdapter> {
    pub(super) adapter: Arc<A>,
}

impl<A: LlmAdapter> AdapterSource<A> {
    /// Wraps one shared adapter.
    #[must_use]
    pub const fn new(adapter: Arc<A>) -> Self {
        Self { adapter }
    }
}

impl<A: LlmAdapter> std::fmt::Debug for AdapterSource<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The adapter face carries no Debug bound; the source identity is
        // the type name plus the shared-pointer address.
        f.debug_struct("AdapterSource")
            .field("adapter", &Arc::as_ptr(&self.adapter))
            .finish()
    }
}

impl<A: LlmAdapter> GenerationSource for AdapterSource<A> {
    fn prepare(&self, config: &LlmCallConfig) -> Result<(PreparedRecord, LlmCallConfig), LlmError> {
        let mut future = std::pin::pin!(self.adapter.prepare_call(&config.provider, &config.model));
        let prepared = match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(prepared) => prepared,
            Poll::Pending => {
                return Err(transport_error(
                    "adapter prepare_call did not resolve synchronously",
                ));
            }
        };
        let model = prepared.model().clone();
        let (resolved_config, adapter_defaults) = materialize_defaults(config, &model);
        Ok((
            PreparedRecord {
                model,
                adapter_defaults: Some(adapter_defaults),
                retry_policy: self.adapter.provider_retry_policy(&config.provider),
            },
            resolved_config,
        ))
    }

    fn stream(&self, options: GenerateOptions) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
        self.adapter.stream(options)
    }

    fn image_request_pricing(
        &self,
        provider: &str,
        model: &str,
    ) -> Option<Arc<dyn crate::adapter::ImageRequestPricing>> {
        self.adapter.image_request_pricing(provider, model)
    }

    fn provider_info(&self, provider: &str) -> crate::adapter::ProviderInfo {
        self.adapter.provider_info(provider)
    }

    fn list_models(&self, provider: &str) -> Vec<crate::adapter::LlmModelInfo> {
        let mut future = std::pin::pin!(self.adapter.list_models(provider));
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(models) => models,
            Poll::Pending => Vec::new(),
        }
    }
}
