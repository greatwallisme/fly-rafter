use super::{RequestFailure, route_image_target, static_error};
use crate::codes::UNSUPPORTED_REASONING_EFFORT_CODE;
use crate::config::ResolvedRouteProfile;
use crate::models::LevelMapping;
use crate::models::Modality;
use crate::models::ModelDescriptor;
use crate::models::ThinkingLevel;
use fr_attachment::AttachmentRead;
use fr_llm::adapter::AbortSignal;
use fr_llm::adapter::ModelContext;
use fr_llm::adapter::ModelModality;
use fr_llm::adapter::ModelReasoningInfo;
use fr_llm::adapter::ReasoningEffortInfo;
use fr_llm::adapter::RequestMessage;
use fr_llm::adapter::ResolvedModelInfo;
use fr_llm::api_key::ApiKeyRejection;
use fr_llm::api_key::normalize_api_key;
use fr_llm::error::INVALID_CREDENTIAL_CODE;
use fr_llm::error::LlmError;
use fr_llm::error::MISSING_CREDENTIAL_CODE;
use fr_net::http::Fetch;
use fr_wire::AttachmentId;
use fr_wire::ContentBlock;
use fr_wire::ImageAttachmentRef;
use fr_wire::KnownContentBlock;
use fr_wire::ids::ReasoningEffortId;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::Arc;

/// The ambient cache-retention override knob (pi-ai `PI_CACHE_RETENTION`,
/// a provider-side env name kept verbatim by the D10 env-only face).
pub(super) const PI_CACHE_RETENTION_ENV: &str = "PI_CACHE_RETENTION";

/// The current validated profiles by provider route (dsh
/// `PiAiAdapterOptions.profiles`: called once per operation).
pub type ProfilesCallback = Arc<dyn Fn() -> BTreeMap<String, ResolvedRouteProfile> + Send + Sync>;

/// Resolve the credential for one already-resolved profile (dsh
/// `PiAiAdapterOptions.resolveApiKey`): `None` defers to the ambient
/// header face, while a named reference that misses fails loud.
pub type ResolveApiKeyCallback =
    Arc<dyn Fn(&str, &ResolvedRouteProfile) -> Result<Option<String>, LlmError> + Send + Sync>;

/// Bridge one attachment reference into the execution world's access
/// facts (dsh `PiAiAdapterOptions.resolveImageAccess`).
pub type ImageAccessCallback = Arc<
    dyn Fn(&ImageAttachmentRef) -> Option<fr_llm::projection::ImageAttachmentAccess> + Send + Sync,
>;

/// Execution-world path resolution for one durable file reference (the
/// dsh `fileReadPath` closure).
///
/// `None` keeps the no-path handle arm — a failed resolution never
/// fails the request.
pub type FileReadPathCallback =
    Arc<dyn Fn(&fr_wire::FileAttachmentRef) -> Option<String> + Send + Sync>;

/// The adapter's wall clock (request-deadline arithmetic).
pub type NowMsCallback = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Constructor options for [`super::OpenAiAdapter`] (dsh `PiAiAdapterOptions`
/// restricted to the fr M1 face: the credential store and auth context
/// are the env-only seam, D10).
#[derive(Clone)]
pub struct OpenAiAdapterOptions {
    /// Current validated profiles by provider route; called once per
    /// operation and frozen for that operation.
    pub profiles: ProfilesCallback,
    /// The credential resolution, once per stream call.
    pub resolve_api_key: ResolveApiKeyCallback,
    /// The transport seam every provider HTTP call goes through.
    pub fetch: Arc<dyn Fetch>,
    /// The optional durable attachment service, resolved at request time.
    pub attachments: Option<Arc<dyn AttachmentRead + Send + Sync>>,
    /// The offloaded-image access facts for placeholder text.
    pub image_access: Option<ImageAccessCallback>,
    /// Durable file path resolution behind the file-consumption
    /// projection (the dsh `fileReadPath` closure; `None` answers every
    /// reference with the no-path handle arm).
    pub file_read_path: Option<FileReadPathCallback>,
    /// The adapter's wall clock.
    pub now_ms: NowMsCallback,
}

impl std::fmt::Debug for OpenAiAdapterOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiAdapterOptions")
            .field("profiles", &"<callback>")
            .field("resolve_api_key", &"<callback>")
            .field("fetch", &"<Fetch>")
            .field("attachments", &self.attachments.is_some())
            .field("image_access", &self.image_access.is_some())
            .field("file_read_path", &self.file_read_path.is_some())
            .field("now_ms", &"<callback>")
            .finish()
    }
}

/// The env-only credential arm over an injectable environment (D10; dsh
/// `resolveApiKey`, environment face).
///
/// A named reference resolves through the launch environment, a miss
/// fails loud, and a supplied key must pass the shared header-safety
/// check.
///
/// # Errors
/// [`MISSING_CREDENTIAL_CODE`] when a named reference resolves to
/// nothing, and [`INVALID_CREDENTIAL_CODE`] for a blank or header-unsafe
/// key (texts adapted per the Q66-B precedent).
pub fn resolve_env_api_key(
    env: &dyn Fn(&str) -> Option<String>,
    provider: &str,
    profile: &ResolvedRouteProfile,
) -> Result<Option<String>, LlmError> {
    // A profile naming no credential at all defers to the ambient header
    // face (getClientApiKey decides below).
    let Some(reference) = profile.api_key_env.as_deref() else {
        return Ok(None);
    };
    let Some(hit) = env(reference).filter(|value| !value.is_empty()) else {
        return Err(missing_credential(provider, reference));
    };
    assert_usable_api_key(&hit, reference).map(Some)
}

/// `assertUsableApiKey` (dsh dsh-llm `index.ts:151-163`) with the fr
/// adaptation of the writer hints (Q66-B judgment: the web Models page
/// reads as the fly-rafter configuration).
pub(super) fn assert_usable_api_key(raw: &str, reference: &str) -> Result<String, LlmError> {
    normalize_api_key(raw).map_err(|rejection| {
        let message = match rejection {
            ApiKeyRejection::Empty => format!(
                "fr-llm-openai: the API key resolved from {reference} is blank; set {reference} \
                 to the raw key in the fly-rafter configuration, or export it in the launching \
                 environment"
            ),
            ApiKeyRejection::IllegalCharacters => format!(
                "fr-llm-openai: the API key resolved from {reference} contains characters no \
                 HTTP header can carry; set {reference} to the raw key alone in the \
                 fly-rafter configuration"
            ),
        };
        static_error(&message, INVALID_CREDENTIAL_CODE)
    })
}

/// The named-reference miss (dsh `index.ts:205-211` adapted: the
/// credentials-service writer hint reads as the configuration face).
pub(super) fn missing_credential(provider: &str, reference: &str) -> LlmError {
    static_error(
        &format!(
            "fr-llm-openai: no credential for provider route \"{provider}\"; its profile \
             resolves {reference}, which is not set — set {reference} in the fly-rafter \
             configuration, or export it in the launching environment, and remove api-key-env \
             only if this provider should authenticate from the ambient environment"
        ),
        MISSING_CREDENTIAL_CODE,
    )
}

/// Parse one reasoning-effort id into its pi-ai level (the seam's opaque
/// string domain meets the seven-level vocabulary).
pub(super) fn parse_level(raw: &str) -> Option<ThinkingLevel> {
    ThinkingLevel::ALL
        .iter()
        .copied()
        .find(|level| level.as_str() == raw)
}

/// The selectable levels of one model (dsh `getSupportedThinkingLevels`):
/// a pinned-null level is unsupported, a declared-valueless `off` (the
/// fr `SendNothing`, dsh's absent entry) stays selectable, `xhigh`/`max`
/// need an explicit wire spelling, and a non-reasoning model offers
/// `off` alone.
pub(super) fn supported_levels(model: &ModelDescriptor) -> Vec<ThinkingLevel> {
    if !model.reasoning {
        return vec![ThinkingLevel::Off];
    }
    ThinkingLevel::ALL
        .iter()
        .copied()
        .filter(|level| {
            matches!(
                model
                    .thinking_level_map
                    .as_ref()
                    .and_then(|map| map.get(level)),
                Some(LevelMapping::SendNothing | LevelMapping::Wire(_))
            )
        })
        .collect()
}

/// Validate the merged effort without pi-ai's clamp (dsh
/// `resolveReasoningLevel`): the harness effort wins over the profile
/// default, an unsupported or unparseable level refuses with the verbatim
/// message, and `off` maps to the no-reasoning dispatch.
pub(super) fn resolve_reasoning_level(
    model: &ModelDescriptor,
    effort: Option<&ReasoningEffortId>,
    profile_default: Option<ThinkingLevel>,
) -> Result<Option<ThinkingLevel>, LlmError> {
    let merged = effort.map_or(profile_default, |raw| parse_level(raw.as_str()));
    let Some(level) = merged else {
        return Ok(None);
    };
    if !supported_levels(model).contains(&level) {
        return Err(static_error(
            &format!(
                "fr-llm-openai provider \"{}\" model \"{}\" does not support reasoning effort \
                 \"{}\"",
                model.provider,
                model.id,
                effort.map_or(level.as_str(), ReasoningEffortId::as_str)
            ),
            UNSUPPORTED_REASONING_EFFORT_CODE,
        ));
    }
    Ok((level != ThinkingLevel::Off).then_some(level))
}

/// The profile default this exact model can actually take, for
/// describing it (dsh `describableReasoningLevel`: silent `None` instead
/// of the request-path refusal).
pub(super) fn describable_level(
    model: &ModelDescriptor,
    profile_default: Option<ThinkingLevel>,
) -> Option<ThinkingLevel> {
    profile_default.filter(|level| supported_levels(model).contains(level))
}

/// The selectable-efforts metadata (dsh `reasoningInfo`): a non-reasoning
/// model reports no reasoning field at all — offering a lone `off` would
/// advertise a control byte-identical to naming no effort.
pub(super) fn reasoning_info(
    model: &ModelDescriptor,
    default_level: Option<ThinkingLevel>,
) -> Option<ModelReasoningInfo> {
    if !model.reasoning {
        return None;
    }
    let efforts = supported_levels(model)
        .into_iter()
        .map(|level| ReasoningEffortInfo {
            id: ReasoningEffortId::new(level.as_str()),
            name: capitalize(level.as_str()),
            description: None,
        })
        .collect();
    Some(ModelReasoningInfo {
        efforts,
        default_effort: default_level.map(|level| ReasoningEffortId::new(level.as_str())),
    })
}

/// `${word.charAt(0).toUpperCase()}${word.slice(1)}`.
pub(super) fn capitalize(word: &str) -> String {
    let mut characters = word.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + characters.as_str()
    })
}

/// The exact-route metadata (dsh `modelInfo`): the configured output cap
/// alone is a request default, and the update modes are absent (Q74-B
/// baseline folding).
pub(super) fn model_info(
    profile: &ResolvedRouteProfile,
    model: &ModelDescriptor,
) -> ResolvedModelInfo {
    let default_level = describable_level(model, profile.reasoning);
    ResolvedModelInfo {
        provider: model.provider.clone(),
        id: model.id.clone(),
        name: model.name.clone(),
        description: None,
        input_modalities: Some(modality_faces(&model.input)),
        context: Some(ModelContext {
            context_window: model.context_window,
        }),
        default_max_tokens: profile
            .catalog
            .configured_max_tokens
            .get(&model.id)
            .copied(),
        reasoning: reasoning_info(model, default_level),
        system_prompt_update: None,
        tool_update: None,
    }
}

pub(super) fn modality_faces(input: &[Modality]) -> Vec<ModelModality> {
    input
        .iter()
        .map(|modality| match modality {
            Modality::Text => ModelModality::Text,
            Modality::Image => ModelModality::Image,
        })
        .collect()
}

/// Resolve every retained image reference of one request into its
/// deterministic request version under the route target (dsh
/// `prepareRequestImages`).
///
/// # Errors
/// A failed read wraps as the transport failure: dsh propagates the raw
/// `AttachmentError` out of the adapter, which the fr face has no cause
/// chain for (deepseek-crate judgment).
pub(super) fn resolve_versions(
    attachments: &dyn AttachmentRead,
    messages: &[RequestMessage],
    profile: &ResolvedRouteProfile,
    signal: Option<&AbortSignal>,
) -> Result<
    HashMap<AttachmentId, fr_attachment::request_image::RequestImageAttachment>,
    RequestFailure,
> {
    let mut versions = HashMap::new();
    for message in messages {
        for block in message.content_blocks() {
            let ContentBlock::Known(KnownContentBlock::Image { attachment, .. }) = &block else {
                continue;
            };
            if versions.contains_key(&attachment.attachment_id) {
                continue;
            }
            let target = route_image_target(attachment, profile);
            match attachments.read_image_request(attachment, target, signal) {
                Ok(version) => {
                    versions.insert(attachment.attachment_id.clone(), version);
                }
                Err(failed) => {
                    return Err(RequestFailure::Direct(LlmError::from_static(
                        failed.message(),
                        failed.code(),
                    )));
                }
            }
        }
    }
    Ok(versions)
}
