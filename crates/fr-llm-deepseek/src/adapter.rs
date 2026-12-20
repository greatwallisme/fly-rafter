//! The `DeepSeek` provider adapter (dsh `adapter.ts`) plus the host
//! first-occurrence warning coordinators of `host.ts` that stay on the
//! library face.
//!
//! The public [`DeepSeekAdapter`] implements
//! [`fr_llm::adapter::LlmAdapter`] over the [`crate::types::Dependencies`]
//! callback bag: one operation reads the connection snapshot once, admits
//! the model, then runs the full request pipeline — image preparation,
//! credential resolution, the Files inline-fallback loop, serialization,
//! request extensions, the beta opt-ins, and the streaming POST — as the
//! dsh generator does.
//!
//! Error channel (Q73-A, PRD decision 41 tail): dsh throws `LlmError`
//! out of the generator for the runtime to catch, while the fr trait
//! face's stream carries chunks only. The internal execution therefore
//! keeps a full `Result` channel, and the public stream emits one final
//! `StreamChunk::Other` record `{"type":"fr-error","message":...,
//! "code":...}` before closing on every failure.
//!
//! Blocking face (Q69-B): the execution runs on a plugin-owned worker
//! thread feeding an `std::sync::mpsc` channel; the stream polls the
//! receiver and shares its waker so any executor sleeps correctly. The
//! idle watchdog is re-checked at every read window, so an abort observed
//! mid-read settles at window granularity — the same nature dsh's undici
//! body reads have.

use crate::codes::UNKNOWN_MODEL_CODE;
use crate::model_info::model_info;
use crate::request_pricing::resolve_request_image_target;
use crate::types::ConnectionOptions;
use crate::types::Dependencies;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::ImageRequestPricing;
use fr_llm::adapter::ImageRequestTarget;
use fr_llm::adapter::LlmAdapter;
use fr_llm::adapter::LlmCallConfig;
use fr_llm::adapter::LlmModelInfo;
use fr_llm::adapter::PreparedAdapterCall;
use fr_llm::adapter::ProviderInfo;
use fr_llm::adapter::ResolvedModelInfo;
use fr_llm::error::LlmError;
use fr_llm::retry_policy::RetryPolicy;
use fr_wire::ImageAttachmentRef;
use fr_wire::StreamChunk;
use fr_wire::call_config::CallControls;
use futures_core::Stream;
use std::collections::HashSet;
use std::pin::Pin;
use std::sync::Arc;

#[cfg(test)]
use transport::FR_ERROR_TYPE;

mod options;
use options::{RoutePricing, image_access_view};
mod translate;
use translate::{RequestFailure, consume_response, prepare_extensions};
mod transport;
use transport::{
    PROVIDER_FAMILY_NAME, READ_WINDOW_BYTES, caller_aborted, spawn_generation, sse_failure,
    static_error, terminal_error_stream,
};

/// `DeepSeek` provider adapter using Messages content and native thinking
/// replay (dsh `DeepSeekAdapter`).
pub struct DeepSeekAdapter {
    dependencies: Dependencies,
}

impl DeepSeekAdapter {
    /// Bind the adapter's operation-local resolution hooks.
    #[must_use]
    pub const fn new(dependencies: Dependencies) -> Self {
        Self { dependencies }
    }

    /// Resolve the connection for one exact-model lookup or prepared call
    /// (dsh `connection(signal)`); `connect` wins over the options
    /// snapshot.
    fn connection(&self) -> Result<ConnectionOptions, LlmError> {
        self.dependencies
            .connect
            .as_ref()
            .map_or_else(|| Ok((self.dependencies.options)()), |connect| connect())
    }

    /// Refuse a model before any network I/O (dsh `admit`).
    fn admit(&self, connection: &ConnectionOptions, model: &str) -> Result<(), LlmError> {
        self.dependencies
            .admit
            .as_ref()
            .map_or(Ok(()), |admit| admit(connection, model))
    }

    /// The image dimensions and byte target one `DeepSeek` model route
    /// applies to every request image (dsh `imageRequestTarget`). The
    /// undeclared-model rejection carries the dsh message and the
    /// `UNKNOWN_MODEL` code verbatim; the trait face has no error channel,
    /// so the registry slice dispatches through this fallible method.
    ///
    /// # Errors
    /// [`UNKNOWN_MODEL_CODE`] when the connection's advisory catalog does
    /// not declare the model.
    pub fn request_image_target(
        &self,
        _provider: &str,
        model: &str,
        image: &ImageAttachmentRef,
    ) -> Result<ImageRequestTarget, LlmError> {
        let connection = (self.dependencies.options)();
        let Some(entry) = connection.model(model) else {
            return Err(static_error(
                &format!("DeepSeek model \"{model}\" has no declared image projection"),
                UNKNOWN_MODEL_CODE,
            ));
        };
        Ok(resolve_request_image_target(entry, image))
    }
}

impl LlmAdapter for DeepSeekAdapter {
    /// Stream one model call: the connection snapshot is read once, the
    /// model is admitted, and the request runs to completion on a
    /// plugin-owned worker thread (dsh `stream`).
    fn stream(&self, options: GenerateOptions) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
        let connection = (self.dependencies.options)();
        if let Err(error) = self.admit(&connection, &options.model) {
            return terminal_error_stream(&error);
        }
        spawn_generation(self.dependencies.clone(), options, connection)
    }

    /// The route description with the configured provider label (dsh
    /// `providerInfo`).
    fn provider_info(&self, provider: &str) -> ProviderInfo {
        ProviderInfo {
            id: provider.to_owned(),
            name: self
                .dependencies
                .provider_name
                .clone()
                .unwrap_or_else(|| PROVIDER_FAMILY_NAME.to_owned()),
        }
    }

    /// The live provider-owned retry policy read from the current
    /// connection snapshot (dsh `providerRetryPolicy`).
    fn provider_retry_policy(&self, _provider: &str) -> Option<RetryPolicy> {
        Some((self.dependencies.options)().retry_policy)
    }

    /// The request-image pricing of one route built from the current
    /// snapshot (dsh `imageRequestPricing`).
    fn image_request_pricing(
        &self,
        _provider: &str,
        model: &str,
    ) -> Option<Arc<dyn ImageRequestPricing>> {
        let connection = (self.dependencies.options)();
        Some(Arc::new(RoutePricing {
            connection,
            model: model.to_owned(),
            access: self.dependencies.image_access.clone(),
        }))
    }

    /// Provider-owned catalog availability (dsh `listModels`).
    fn list_models(&self, provider: &str) -> impl Future<Output = Vec<LlmModelInfo>> {
        std::future::ready(
            self.dependencies
                .discover_models
                .as_ref()
                .map_or_else(Vec::new, |discover| discover(provider)),
        )
    }

    /// Resolve all metadata available for one exact model (dsh
    /// `resolveModel`). A `connect` rejection cannot cross the fixed trait
    /// face; it degrades to the options snapshot there, while the
    /// registry slice's dispatch carries the error through the fallible
    /// private `connection` resolution.
    fn resolve_model(
        &self,
        provider: &str,
        model: &str,
    ) -> impl Future<Output = ResolvedModelInfo> {
        let connection = self
            .connection()
            .unwrap_or_else(|_| (self.dependencies.options)());
        std::future::ready(model_info(&connection, provider, model))
    }

    /// Bind exact model metadata and the eventual dispatch to one adapter
    /// generation (dsh `prepareCall`). An admission refusal cannot reject
    /// the trait face, so it surfaces at dispatch time as the terminal
    /// fr-error record of the bound generation's stream.
    fn prepare_call(
        self: &Arc<Self>,
        provider: &str,
        model: &str,
    ) -> impl Future<Output = PreparedAdapterCall> {
        let connection = self
            .connection()
            .unwrap_or_else(|_| (self.dependencies.options)());
        let admission = self.admit(&connection, model);
        let resolved = model_info(&connection, provider, model);
        let config = LlmCallConfig {
            provider: provider.to_owned(),
            model: model.to_owned(),
            controls: CallControls::default(),
            agent_loop: false,
        };
        let dependencies = self.dependencies.clone();
        std::future::ready(PreparedAdapterCall::new(
            resolved,
            config,
            Arc::new(move |options| match &admission {
                Ok(()) => spawn_generation(dependencies.clone(), options, connection.clone()),
                Err(error) => terminal_error_stream(error),
            }),
        ))
    }
}

impl std::fmt::Debug for DeepSeekAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepSeekAdapter")
            .field("dependencies", &self.dependencies)
            .finish()
    }
}

/// The three first-occurrence warning coordinators of the dsh host wiring
/// (dsh `host.ts` `registerDeepSeekProvider`).
///
/// The same condition repeats on every request of a route, so each route
/// logs each condition class only once.
///
/// The host assembly logs the returned text; `None` is the deduplicated
/// repeat.
///
/// The dedupe keys follow the dsh sets: a degraded replay keys on
/// `provider/model\0reason`, the two extension conditions key on
/// `provider/model` alone.
#[derive(Debug, Default)]
pub struct HostWarnings {
    degraded_replays: HashSet<String>,
    omitted_routes: HashSet<String>,
    unaccepted_routes: HashSet<String>,
}

impl HostWarnings {
    /// Record one unusable native Messages replay report (dsh
    /// `onReplayDegrade`); `Some` carries the dsh warn text on the first
    /// occurrence of the provider/model/reason triple.
    pub fn replay_degrade(&mut self, provider: &str, model: &str, reason: &str) -> Option<String> {
        let key = format!("{provider}/{model}\0{reason}");
        self.degraded_replays.insert(key).then(|| {
            format!(
                "llm-deepseek: unusable Messages replay state on assistant history for route \
                 \"{provider}/{model}\"; sending provider-neutral content ({reason})"
            )
        })
    }

    /// Record one request sent without extension fields (dsh
    /// `onExtensionsOmitted`); `Some` carries the dsh warn text on the
    /// first occurrence for the route.
    pub fn extensions_omitted(
        &mut self,
        provider: &str,
        model: &str,
        fields: &[String],
        error: &str,
    ) -> Option<String> {
        let route = format!("{provider}/{model}");
        self.omitted_routes.insert(route.clone()).then(|| {
            format!(
                "llm-deepseek: sending route \"{route}\" without request extension fields {} \
                 because they failed to serialize: {error}",
                fields.join(", ")
            )
        })
    }

    /// Record one post-2xx extension acceptance failure (dsh
    /// `onExtensionsUnaccepted`); `Some` carries the dsh warn text on the
    /// first occurrence for the route.
    pub fn extensions_unaccepted(
        &mut self,
        provider: &str,
        model: &str,
        error: &str,
    ) -> Option<String> {
        let route = format!("{provider}/{model}");
        self.unaccepted_routes.insert(route.clone()).then(|| {
            format!(
                "llm-deepseek: route \"{route}\" request extension acceptance failed; \
                 contributors resend on a later request: {error}"
            )
        })
    }
}

#[cfg(test)]
mod tests;
