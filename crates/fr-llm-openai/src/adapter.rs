//! The `OpenAI`-family provider adapter (dsh `llm-pi-ai` `adapter.ts`):
//! the two wire protocols' execution shell over the hand-declared route
//! profiles.
//!
//! One operation captures the profiles once, refuses what the route
//! cannot serve (the `stop` face, route ownership, the exact model, the
//! reasoning effort, the credential), and runs the full pipeline —
//! history-shape admission, request-image preparation with the base64
//! offload bound, transcript folding, both protocols' conversion, the
//! streaming POST, and SSE translation — on a plugin-owned worker thread
//! (Q69-B) exactly as the dsh generator's async executor does.
//!
//! Error channel (Q73-A): the pi-ai stream delivers failures as terminal
//! error *events*, which settle as one `usage` plus one `finish(kind
//! error|aborted)` chunk pair (the `fail_settle` face); only
//! adapter-level failures (admission refusals, the idle watchdog, caller
//! cancellation) escape as the terminal fr-error record. The outer
//! mapping order mirrors dsh `streamWithSnapshot`'s catch: the watchdog
//! timeout wins, then caller cancellation, then the failure's own face.
//!
//! Branding (Q76-B): the pi-ai diagnostic texts carry the
//! `fr-llm-openai` prefix while every code value stays verbatim.
//!
//! The replay-degrade observation hook of the dsh options is not carried:
//! the fr conversion layers degrade unusable replay state silently (their
//! documented face), so a callback seam here would observe nothing.

use crate::codes::NO_ADAPTER_CODE;
use crate::codes::UNKNOWN_MODEL_CODE;
use crate::codes::UNSUPPORTED_OPTION_CODE;
use crate::config::ResolvedRouteProfile;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::LlmAdapter;
use fr_llm::adapter::LlmCallConfig;
use fr_llm::adapter::LlmModelInfo;
use fr_llm::adapter::PreparedAdapterCall;
use fr_llm::adapter::ProviderInfo;
use fr_llm::adapter::ResolvedModelInfo;
use fr_llm::error::LlmError;
use fr_wire::ImageAttachmentRef;
use fr_wire::StreamChunk;
use futures_core::Stream;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;

mod options;
pub use options::{
    FileReadPathCallback, ImageAccessCallback, NowMsCallback, OpenAiAdapterOptions,
    ProfilesCallback, ResolveApiKeyCallback, resolve_env_api_key,
};
use options::{
    PI_CACHE_RETENTION_ENV, modality_faces, model_info, resolve_reasoning_level, resolve_versions,
};
mod translate;
use translate::{
    ProtocolTranslator, RequestPlan, completions_wire_messages, has_tool_history, image_resolver,
    prepare_history, route_image_target, usage_input_with_cache_read,
};
mod transport;
use transport::{
    RequestFailure, snapshot_of, spawn_generation, static_error, terminal_error_stream,
};

/// The `OpenAI`-family provider adapter over the hand-declared route
/// profiles (dsh `PiAiAdapter`).
pub struct OpenAiAdapter {
    options: OpenAiAdapterOptions,
}

impl OpenAiAdapter {
    /// Bind the adapter's operation seams.
    #[must_use]
    pub const fn new(options: OpenAiAdapterOptions) -> Self {
        Self { options }
    }

    /// One operation's plan from a frozen profiles view (dsh
    /// `profileOf`/`modelOf`/`resolveReasoningLevel`/`resolveApiKey`, in
    /// the dsh order).
    fn plan_of(
        options: &OpenAiAdapterOptions,
        profiles: &BTreeMap<String, ResolvedRouteProfile>,
        request: &GenerateOptions,
    ) -> Result<RequestPlan, LlmError> {
        if request.stop.is_some() {
            return Err(static_error(
                "fr-llm-openai does not support GenerateOptions.stop",
                UNSUPPORTED_OPTION_CODE,
            ));
        }
        let profile = profiles.get(&request.provider).ok_or_else(|| {
            static_error(
                &format!(
                    "fr-llm-openai adapter does not own provider \"{}\"",
                    request.provider
                ),
                NO_ADAPTER_CODE,
            )
        })?;
        // The dsh deferred-mode `modelErrors` face has no fr arm: this
        // crate validates profiles strictly, so the only failure left is
        // the undeclared model itself.
        let model = profile
            .catalog
            .models
            .iter()
            .find(|model| model.id == request.model)
            .ok_or_else(|| {
                static_error(
                    &format!(
                        "fr-llm-openai provider \"{}\" has no configured model \"{}\"",
                        request.provider, request.model
                    ),
                    UNKNOWN_MODEL_CODE,
                )
            })?
            .clone();
        let effort =
            resolve_reasoning_level(&model, request.reasoning_effort.as_ref(), profile.reasoning)?;
        let api_key = (options.resolve_api_key)(&request.provider, profile)?;
        Ok(RequestPlan {
            profile: profile.clone(),
            model,
            effort,
            api_key,
        })
    }

    /// The request-image target of one route (dsh `imageRequestTarget`):
    /// the undeclared-model rejection carries the verbatim message and
    /// code, so the registry slice dispatches through this fallible face.
    ///
    /// # Errors
    /// [`NO_ADAPTER_CODE`] for an unowned route and
    /// [`UNKNOWN_MODEL_CODE`] for an undeclared model.
    pub fn request_image_target(
        &self,
        provider: &str,
        model: &str,
        image: &ImageAttachmentRef,
    ) -> Result<fr_llm::adapter::ImageRequestTarget, LlmError> {
        let profiles = (self.options.profiles)();
        let profile = profiles.get(provider).ok_or_else(|| {
            static_error(
                &format!("fr-llm-openai adapter does not own provider \"{provider}\""),
                NO_ADAPTER_CODE,
            )
        })?;
        if !profile
            .catalog
            .models
            .iter()
            .any(|candidate| candidate.id == model)
        {
            return Err(static_error(
                &format!(
                    "fr-llm-openai provider \"{provider}\" has no configured model \"{model}\""
                ),
                UNKNOWN_MODEL_CODE,
            ));
        }
        Ok(route_image_target(image, profile))
    }
}

impl LlmAdapter for OpenAiAdapter {
    /// Stream one model call: the plan is resolved from the current
    /// profiles once, then the request runs on a plugin-owned worker
    /// thread (dsh `stream` capturing one snapshot per call).
    fn stream(&self, options: GenerateOptions) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
        let profiles = (self.options.profiles)();
        match Self::plan_of(&self.options, &profiles, &options) {
            Ok(plan) => spawn_generation(self.options.clone(), options, plan),
            Err(error) => terminal_error_stream(&error),
        }
    }

    /// The configured display name, not the route key (dsh
    /// `providerInfo`; an unowned route degrades to the key).
    fn provider_info(&self, provider: &str) -> ProviderInfo {
        let name = (self.options.profiles)().get(provider).map_or_else(
            || provider.to_owned(),
            |profile| profile.display_name.clone(),
        );
        ProviderInfo {
            id: provider.to_owned(),
            name,
        }
    }

    /// The route's frozen retry policy (dsh `providerRetryPolicy`).
    fn provider_retry_policy(&self, provider: &str) -> Option<fr_llm::retry_policy::RetryPolicy> {
        (self.options.profiles)()
            .get(provider)
            .map(|profile| profile.retry_policy.clone())
    }

    /// The route's hand-declared catalog (dsh `listModels`): a route
    /// whose named credential misses offers nothing. The dsh throws
    /// (`NO_ADAPTER`, non-credential refusals) cannot cross this trait
    /// face and degrade to the empty list; the registry slice carries
    /// the fallible face.
    fn list_models(&self, provider: &str) -> impl Future<Output = Vec<LlmModelInfo>> {
        let profiles = (self.options.profiles)();
        let models = match profiles.get(provider) {
            Some(profile) if (self.options.resolve_api_key)(provider, profile).is_ok() => profile
                .catalog
                .models
                .iter()
                .map(|model| LlmModelInfo {
                    provider: provider.to_owned(),
                    id: model.id.clone(),
                    name: model.name.clone(),
                    description: None,
                    input_modalities: Some(modality_faces(&model.input)),
                    badge: None,
                })
                .collect(),
            _ => Vec::new(),
        };
        std::future::ready(models)
    }

    /// The exact-route metadata (dsh `resolveModel`); an admission
    /// refusal cannot cross the trait face and degrades to the bare
    /// identity metadata (deepseek-crate judgment).
    fn resolve_model(
        &self,
        provider: &str,
        model: &str,
    ) -> impl Future<Output = ResolvedModelInfo> {
        let profiles = (self.options.profiles)();
        let resolved = match snapshot_of(&profiles, provider, model) {
            Ok((profile, model)) => model_info(profile, model),
            Err(_) => ResolvedModelInfo {
                provider: provider.to_owned(),
                id: model.to_owned(),
                name: model.to_owned(),
                ..ResolvedModelInfo::default()
            },
        };
        std::future::ready(resolved)
    }

    /// Bind exact model metadata and the dispatch to one frozen profiles
    /// generation (dsh `prepareCall`): a settings change between
    /// preparation and dispatch cannot mix generations, and an admission
    /// refusal surfaces at dispatch time as the terminal fr-error record.
    fn prepare_call(
        self: &Arc<Self>,
        provider: &str,
        model: &str,
    ) -> impl Future<Output = PreparedAdapterCall> {
        let profiles = (self.options.profiles)();
        let resolved = match snapshot_of(&profiles, provider, model) {
            Ok((profile, model)) => model_info(profile, model),
            Err(_) => ResolvedModelInfo {
                provider: provider.to_owned(),
                id: model.to_owned(),
                name: model.to_owned(),
                ..ResolvedModelInfo::default()
            },
        };
        let config = LlmCallConfig {
            provider: provider.to_owned(),
            model: model.to_owned(),
            ..LlmCallConfig::default()
        };
        let options = self.options.clone();
        let frozen = profiles;
        std::future::ready(PreparedAdapterCall::new(
            resolved,
            config,
            Arc::new(
                move |request| match Self::plan_of(&options, &frozen, &request) {
                    Ok(plan) => spawn_generation(options.clone(), request, plan),
                    Err(error) => terminal_error_stream(&error),
                },
            ),
        ))
    }
}

impl std::fmt::Debug for OpenAiAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiAdapter")
            .field("options", &self.options)
            .finish()
    }
}

#[cfg(test)]
mod tests;
