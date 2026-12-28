use super::{
    AbortRequest, BeginReply, BeginRequest, DrainReply, DrainRequest, FileReadPathResolver,
    FileTextRequest, GenerationHub, GenerationSource, ImagePricingRequest, ListModelsRequest,
    METHOD_ABORT, METHOD_BEGIN, METHOD_DRAIN, METHOD_FILE_REQUEST_TEXT,
    METHOD_IMAGE_REQUEST_PRICING, METHOD_LIST_MODELS, METHOD_LIST_PROVIDERS, METHOD_PREPARE_CALL,
    METHOD_RELEASE, METHOD_RESOLVE_MODEL_INFO, NO_ADAPTER_CODE, Notify, PREPARED_PREFIX,
    PrepareCallReply, PrepareCallRequest, PreparedBinding, PreparedRecord, ResolveModelInfoRequest,
    ServiceError, WireModelInfo, WireModelSummary, WireProviderInfo, from_wire_call_config, lock,
    map_len, prepared_call_error, to_wire_call_config,
};
use crate::adapter::AbortSignal;
use crate::adapter::GenerateOptions;
use crate::adapter::LlmCallConfig;
use crate::adapter::ResolvedModelInfo;
use crate::adapter::call_config_equals;
use crate::adapter::call_config_of;
use crate::error::LlmError;
use crate::output_cap::apply_output_cap;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

/// The `'llm'`-face service the shells host: the source registry (the
/// runtime-registry slice owns the channel-side registration protocol),
/// the prepared bindings, and the generation hub.
pub struct GenerationService {
    pub(super) sources: Mutex<HashMap<String, Arc<dyn GenerationSource>>>,
    pub(super) prepared: Arc<Mutex<HashMap<String, Arc<PreparedBinding>>>>,
    pub(super) prepared_counter: AtomicU64,
    pub(super) hub: GenerationHub,
    /// Durable file path resolution behind `file_request_text` (the dsh
    /// `fileReadPath` closure; `None` answers every reference with the
    /// no-path handle arm).
    pub(super) file_read_path: Option<FileReadPathResolver>,
}

impl std::fmt::Debug for GenerationService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenerationService")
            .field("sources", &map_len(&self.sources))
            .field("prepared", &map_len(&self.prepared))
            .finish_non_exhaustive()
    }
}

impl GenerationService {
    /// Builds the service with the notification seam every buffer append
    /// fires.
    #[must_use]
    pub fn new(notify: Notify) -> Self {
        let prepared = Arc::new(Mutex::new(HashMap::new()));
        Self {
            sources: Mutex::new(HashMap::new()),
            prepared: Arc::clone(&prepared),
            prepared_counter: AtomicU64::new(0),
            hub: GenerationHub::new(notify, prepared),
            file_read_path: None,
        }
    }

    /// Installs the durable file path resolver behind `file_request_text`
    /// (the dsh `fileReadPath` closure). The shell installs the wire
    /// chain at activation; tests may install a test double.
    pub fn set_file_read_path(&mut self, resolve: FileReadPathResolver) {
        self.file_read_path = Some(resolve);
    }

    /// Registers one route's source (the channel-side registration
    /// protocol is the runtime-registry slice; in-process registration
    /// is the test and assembly seam).
    pub fn register_source(&self, provider: &str, source: Arc<dyn GenerationSource>) {
        lock(&self.sources).insert(provider.to_owned(), source);
    }

    /// Registers one route's channel source (the runtime-registry
    /// registration arm): duplicate provider keys fail closed.
    ///
    /// # Errors
    ///
    /// A text failure when the provider key already carries a source.
    pub fn register_provider_route(
        &self,
        provider: &str,
        source: Arc<dyn GenerationSource>,
    ) -> Result<(), String> {
        let duplicate = {
            let sources = lock(&self.sources);
            sources.contains_key(provider)
        };
        if duplicate {
            return Err(format!(
                "provider \"{provider}\" already has a registered source"
            ));
        }
        lock(&self.sources).insert(provider.to_owned(), source);
        Ok(())
    }

    /// Resolves one route and mints a prepared-call binding (dsh runtime
    /// `prepareCall`).
    ///
    /// # Errors
    ///
    /// [`LlmError`] `NO_ADAPTER` for an unregistered route (dsh
    /// index.ts:1018 verbatim), or the route's own preparation failure.
    pub fn prepare_call(
        &self,
        config: &LlmCallConfig,
    ) -> Result<(String, PreparedRecord, LlmCallConfig), LlmError> {
        let source = self.source_of(&config.provider)?;
        let (record, resolved_config) = source.prepare(config)?;
        let prepared_id = format!(
            "{PREPARED_PREFIX}{}",
            self.prepared_counter.fetch_add(1, Ordering::Relaxed)
        );
        lock(&self.prepared).insert(
            prepared_id.clone(),
            Arc::new(PreparedBinding {
                source,
                config: resolved_config.clone(),
                dispatched: AtomicBool::new(false),
            }),
        );
        Ok((prepared_id, record, resolved_config))
    }

    /// Resolves one route's exact model metadata without starting a
    /// generation (the Q16b-1A route-gate face; the dsh
    /// `llm.resolveModelInfo`).
    ///
    /// # Errors
    ///
    /// [`LlmError`] `NO_ADAPTER` for an unregistered route (the dsh
    /// index.ts:1018 text), or the route's own resolution failure.
    pub fn resolve_model_info(
        &self,
        provider: &str,
        model: &str,
    ) -> Result<ResolvedModelInfo, LlmError> {
        let source = self.source_of(provider)?;
        source.resolve_model(provider, model)
    }

    /// Lists the registered provider routes in stable id order (the dsh
    /// `llm.listProviders`; the M3 ACP config catalog).
    #[must_use]
    pub fn list_providers(&self) -> Vec<WireProviderInfo> {
        let mut providers: Vec<WireProviderInfo> = {
            let sources = lock(&self.sources);
            sources
                .iter()
                .map(|(provider, source)| WireProviderInfo::from(source.provider_info(provider)))
                .collect()
        };
        providers.sort_by(|left, right| left.id.cmp(&right.id));
        providers
    }

    /// Lists one provider's advisory model catalog (the dsh
    /// `llm.listModels`); an unavailable adapter catalog answers empty.
    ///
    /// # Errors
    ///
    /// [`LlmError`] `NO_ADAPTER` for an unregistered route.
    pub fn list_models(&self, provider: &str) -> Result<Vec<WireModelSummary>, LlmError> {
        let source = self.source_of(provider)?;
        Ok(source
            .list_models(provider)
            .iter()
            .map(WireModelSummary::from)
            .collect())
    }

    /// Resolves one route's request-image pricing and prices the ordered
    /// image list (the dsh `imageRequestPricing` + `priceImages` pair).
    /// `None` when the provider is unregistered or the source declares
    /// no pricing: the meter keeps the fixed heuristic, matching the dsh
    /// soft-get where a missing route answers `undefined`.
    #[must_use]
    pub fn image_request_pricing(
        &self,
        provider: &str,
        model: &str,
        images: &[fr_wire::content::ContentBlock],
    ) -> Option<Vec<crate::adapter::ImageRequestPrice>> {
        let source = lock(&self.sources).get(provider).cloned()?;
        let pricing = source.image_request_pricing(provider, model)?;
        pricing.price_images(images)
    }

    /// Resolves the exact file handle text one durable file occurrence
    /// contributes to requests (the dsh `fileRequestText`). The resolver
    /// is the same execution-world chain the dispatch projection uses
    /// (`file_read_path`): the `attachments` face answers the stored host
    /// path and the pure local mapping (or the remote no-path arm) runs
    /// in-process, so no `fs` require can park on a tool-held lock. A
    /// `None` answer keeps the no-path arm (dsh `fileReadPath`
    /// undefined); resolution capability is the attachments D31 grant
    /// (without it every call is kernel-refused and the face degrades to
    /// the no-path arm).
    #[must_use]
    pub fn file_request_text(&self, reference: &fr_wire::content::FileAttachmentRef) -> String {
        self.file_request_text_resolution(reference).0
    }

    /// Resolves the request-time file handle text together with whether
    /// the execution-world chain produced a readable path. Callers that
    /// cache the answer (the token meter) use the flag to avoid pinning
    /// the no-path fallback after a transient resolution failure.
    #[must_use]
    pub fn file_request_text_resolution(
        &self,
        reference: &fr_wire::content::FileAttachmentRef,
    ) -> (String, bool) {
        let readonly_path = self
            .file_read_path
            .as_ref()
            .and_then(|resolve| resolve(reference));
        let text = crate::projection::file_handle_text(reference, readonly_path.as_deref());
        (text, readonly_path.is_some())
    }

    /// Starts one generation and returns its id.
    ///
    /// # Errors
    ///
    /// [`ServiceError::Llm`] `NO_ADAPTER` for an unprepared,
    /// unregistered route, or `INVALID_PREPARED_CALL` when the binding
    /// was already dispatched or the request config drifted (dsh
    /// index.ts:997-1006 verbatim, ordering included: a config mismatch
    /// leaves the binding consumable for a matching request).
    /// [`ServiceError::Text`] for unknown bindings and the shutting-down
    /// arm.
    pub fn begin(
        &self,
        mut request: GenerateOptions,
        prepared_id: Option<&str>,
    ) -> Result<String, ServiceError> {
        if self.hub.is_stopping() {
            return Err(ServiceError::Text(
                "llm service is shutting down".to_owned(),
            ));
        }
        // The wire carries no signal (B2): the hub mints one, injects it
        // into the request snapshot, and the adapter's existing abort
        // mapping carries the dsh caller-abort settlement.
        let session = request.session_id.as_ref().map(|id| id.as_str().to_owned());
        let signal = AbortSignal::new();
        request.signal = Some(signal.clone());
        // The request's model context window, when the route reports one
        // (dsh `modelInfo.context?.contextWindow`); an unresolvable route
        // leaves the cap alone and lets the adapter's own refusal speak.
        let context_window = self
            .resolve_model_info(&request.provider, &request.model)
            .ok()
            .and_then(|info| info.context.map(|context| context.context_window));
        let mut consumed = None;
        let stream = if let Some(prepared_id) = prepared_id {
            let binding = lock(&self.prepared)
                .get(prepared_id)
                .cloned()
                .ok_or_else(|| {
                    ServiceError::Text(format!("unknown prepared call \"{prepared_id}\""))
                })?;
            if binding
                .dispatched
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Err(ServiceError::Llm(prepared_call_error(
                    "a prepared LLM call can only be dispatched once",
                )));
            }
            if !call_config_equals(&call_config_of(&request), &binding.config) {
                binding.dispatched.store(false, Ordering::SeqCst);
                return Err(ServiceError::Llm(prepared_call_error(
                    "prepared LLM call config changed before adapter dispatch",
                )));
            }
            consumed = Some(prepared_id.to_owned());
            let lowered = apply_output_cap(&mut request, context_window);
            (binding.source.stream(request), lowered)
        } else {
            let source = self
                .source_of(&request.provider)
                .map_err(ServiceError::Llm)?;
            let lowered = apply_output_cap(&mut request, context_window);
            (source.stream(request), lowered)
        };
        let (stream, lowered) = stream;
        Ok(self.hub.spawn(session, signal, consumed, lowered, stream))
    }

    /// Pulls one buffered batch.
    ///
    /// # Errors
    ///
    /// [`ServiceError::Text`] for an unknown generation.
    pub fn drain(&self, generation_id: &str) -> Result<DrainReply, ServiceError> {
        self.hub.drain(generation_id)
    }

    /// Flags one generation cancelled (best effort; the worker settles
    /// asynchronously per the dsh caller-abort semantics).
    pub fn abort(&self, generation_id: &str) {
        self.hub.abort(generation_id);
    }

    /// Discards one generation the caller has given up on (the fr carrier
    /// for the dsh reference's garbage collection; unknown ids are
    /// no-ops).
    pub fn release(&self, generation_id: &str) {
        self.hub.release(generation_id);
    }

    /// Flags every live generation cancelled without joining anything
    /// (the teardown-sequencing face the channel-proxy shells call
    /// before joining their own workers; see [`GenerationService::shutdown`]).
    pub fn cancel_all(&self) {
        self.hub.cancel_all();
    }

    /// Stops the service: no new generations, every live one cancelled,
    /// every worker joined (the teardown discipline the shells call
    /// before returning).
    pub fn shutdown(&self) {
        self.hub.shutdown();
    }

    pub(super) fn source_of(&self, provider: &str) -> Result<Arc<dyn GenerationSource>, LlmError> {
        lock(&self.sources).get(provider).cloned().ok_or_else(|| {
            LlmError::try_new(
                &format!("no adapter registered for provider \"{provider}\""),
                NO_ADAPTER_CODE,
                None,
                None,
                None,
                None,
            )
            .expect("the static no-adapter rejection is impossible")
        })
    }
}

/// Serves one `'llm'`-face method against the service: a pure
/// (JSON-in, JSON-out) function so every hosting shell shares one
/// dispatch table (the fr-llm shell and the three provider shells,
/// Q85-C).
///
/// # Errors
///
/// [`ServiceError::Llm`] carries the dsh taxonomy (the shell replies
/// `STATUS_FAILED` with `{"llmError": <failure>}`); [`ServiceError::Text`]
/// covers fabric protocol failures (unknown method or ids, malformed
/// payloads, the shutting-down arm) replied as `{"error": <text>}`.
pub fn serve(
    service: &GenerationService,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, ServiceError> {
    match method {
        METHOD_PREPARE_CALL => {
            let request: PrepareCallRequest = decode_payload(method, payload)?;
            let (prepared_id, record, resolved) = service
                .prepare_call(&from_wire_call_config(&request.config))
                .map_err(ServiceError::Llm)?;
            encode_reply(&PrepareCallReply {
                prepared_id,
                config: to_wire_call_config(&resolved),
                model: WireModelInfo::from(&record.model),
                adapter_defaults: record.adapter_defaults,
                retry_policy: record.retry_policy.as_ref().map(Into::into),
            })
        }
        METHOD_BEGIN => {
            let request: BeginRequest = decode_payload(method, payload)?;
            let options = GenerateOptions::from(request.request);
            let generation_id = service.begin(options, request.prepared_id.as_deref())?;
            encode_reply(&BeginReply { generation_id })
        }
        METHOD_DRAIN => {
            let request: DrainRequest = decode_payload(method, payload)?;
            encode_reply(&service.drain(&request.generation_id)?)
        }
        METHOD_ABORT => {
            let request: AbortRequest = decode_payload(method, payload)?;
            service.abort(&request.generation_id);
            encode_reply(&serde_json::json!({}))
        }
        METHOD_RELEASE => {
            let request: AbortRequest = decode_payload(method, payload)?;
            service.release(&request.generation_id);
            encode_reply(&serde_json::json!({}))
        }
        METHOD_RESOLVE_MODEL_INFO => {
            let request: ResolveModelInfoRequest = decode_payload(method, payload)?;
            let resolved = service
                .resolve_model_info(&request.provider, &request.model)
                .map_err(ServiceError::Llm)?;
            encode_reply(&WireModelInfo::from(&resolved))
        }
        METHOD_LIST_PROVIDERS => encode_reply(&serde_json::json!({
            "providers": service.list_providers(),
        })),
        METHOD_LIST_MODELS => {
            let request: ListModelsRequest = decode_payload(method, payload)?;
            let models = service
                .list_models(&request.provider)
                .map_err(ServiceError::Llm)?;
            encode_reply(&serde_json::json!({ "models": models }))
        }
        METHOD_IMAGE_REQUEST_PRICING => {
            let request: ImagePricingRequest = decode_payload(method, payload)?;
            let prices =
                service.image_request_pricing(&request.provider, &request.model, &request.images);
            encode_reply(&serde_json::json!({
                "prices": prices.map(|prices| {
                    prices
                        .iter()
                        .map(|price| {
                            serde_json::json!({
                                "visualTokens": price.visual_tokens,
                                "text": price.text,
                            })
                        })
                        .collect::<Vec<_>>()
                }),
            }))
        }
        METHOD_FILE_REQUEST_TEXT => {
            let request: FileTextRequest = decode_payload(method, payload)?;
            let (text, resolved) = service.file_request_text_resolution(&request.reference);
            encode_reply(&serde_json::json!({
                "text": text,
                "resolved": resolved,
            }))
        }
        _ => Err(ServiceError::Text(format!(
            "unknown llm service method {method}"
        ))),
    }
}

pub(super) fn decode_payload<T: serde::de::DeserializeOwned>(
    method: u32,
    payload: &[u8],
) -> Result<T, ServiceError> {
    serde_json::from_slice(payload)
        .map_err(|error| ServiceError::Text(format!("invalid method {method} payload: {error}")))
}

pub(super) fn encode_reply<T: serde::Serialize>(reply: &T) -> Result<Vec<u8>, ServiceError> {
    serde_json::to_vec(reply)
        .map_err(|error| ServiceError::Text(format!("reply encoding failed: {error}")))
}
