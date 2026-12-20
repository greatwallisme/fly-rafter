use crate::adapter::CallPurpose;
use crate::adapter::GenerateOptions;
use crate::adapter::LlmCallConfig;
use crate::adapter::ModelModality;
use crate::adapter::RequestMessage;
use crate::adapter::ResolvedModelInfo;
use crate::error::DEFAULT_RETRYABLE_CODES;
use crate::retry_policy::Backoff;
use crate::retry_policy::RetryPolicy;
use fr_wire::AdapterDefaults;
use fr_wire::StreamChunk;

// ---------------------------------------------------------------------------
// Wire payloads (camelCase JSON; the signal field is structurally absent —
// cancellation travels through METHOD_ABORT, never the request snapshot).
// ---------------------------------------------------------------------------

/// The wire face of [`GenerateOptions`] (`signal` structurally absent:
/// the hub owns the abort signal and injects it before dispatch).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireGenerateOptions {
    /// Provider route key.
    pub provider: String,
    /// Model id.
    pub model: String,
    /// Adapter-owned reasoning effort for the exact model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<fr_wire::ReasoningEffortId>,
    /// Complete request history.
    pub messages: Vec<WireRequestMessage>,
    /// One-shot caller system prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Complete active tool declarations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<fr_wire::ToolSchema>>,
    /// Session-folded declaration history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_history: Option<fr_wire::ToolHistory>,
    /// Sampling temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Per-request output cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Stop sequences.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<Vec<String>>,
    /// Session identity for replay cursor separation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<fr_wire::SessionId>,
    /// What this call is for (`compaction` | `session-title`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
}

/// The wire face of [`RequestMessage`]: internally tagged by `kind`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum WireRequestMessage {
    /// A durable conversation message.
    Durable {
        /// The message itself.
        message: fr_wire::Message,
    },
    /// A request-only user input without durable identity.
    UserInput {
        /// The model-facing blocks.
        content: Vec<fr_wire::ContentBlock>,
    },
}

/// Borrowed serialization face of one [`RequestMessage`] (same wire JSON as
/// [`WireRequestMessage`], without cloning the full conversation).
#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum WireRequestMessageRef<'a> {
    /// A durable conversation message.
    Durable {
        /// The message itself.
        message: &'a fr_wire::Message,
    },
    /// A request-only user input without durable identity.
    UserInput {
        /// The model-facing blocks.
        content: &'a [fr_wire::ContentBlock],
    },
}

/// Borrowed serialization face of [`GenerateOptions`] (byte-identical JSON
/// to [`WireGenerateOptions`], so callers crossing the service boundary do
/// not clone the whole conversation before encoding).
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireGenerateOptionsRef<'a> {
    /// Provider route key.
    pub provider: &'a str,
    /// Model id.
    pub model: &'a str,
    /// Adapter-owned reasoning effort for the exact model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<&'a fr_wire::ReasoningEffortId>,
    /// Complete request history.
    pub messages: Vec<WireRequestMessageRef<'a>>,
    /// One-shot caller system prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<&'a str>,
    /// Complete active tool declarations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<&'a Vec<fr_wire::ToolSchema>>,
    /// Session-folded declaration history.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_history: Option<&'a fr_wire::ToolHistory>,
    /// Sampling temperature.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Per-request output cap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Stop sequences.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<&'a Vec<String>>,
    /// Session identity for replay cursor separation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<&'a fr_wire::SessionId>,
    /// What this call is for (`compaction` | `session-title`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purpose: Option<&'a str>,
}

impl<'a> WireGenerateOptionsRef<'a> {
    /// Borrows one assembled request as its wire serialization face.
    #[must_use]
    pub fn from_options(options: &'a GenerateOptions) -> Self {
        Self {
            provider: &options.provider,
            model: &options.model,
            reasoning_effort: options.reasoning_effort.as_ref(),
            messages: options
                .messages
                .iter()
                .map(|message| match message {
                    RequestMessage::Durable(message) => WireRequestMessageRef::Durable { message },
                    RequestMessage::UserInput { content } => {
                        WireRequestMessageRef::UserInput { content }
                    }
                })
                .collect(),
            system: options.system.as_deref(),
            tools: options.tools.as_ref(),
            tool_history: options.tool_history.as_ref(),
            temperature: options.temperature,
            max_tokens: options.max_tokens,
            stop: options.stop.as_ref(),
            session_id: options.session_id.as_ref(),
            purpose: options.purpose.as_ref().map(|purpose| purpose.as_str()),
        }
    }
}

/// Borrowed `begin` request body (byte-identical JSON to [`BeginRequest`]).
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginRequestRef<'a> {
    /// The frozen request snapshot (no signal on the wire).
    pub request: WireGenerateOptionsRef<'a>,
    /// The prepared-call binding to dispatch through, when prepared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepared_id: Option<&'a str>,
}

/// The wire face of [`ResolvedModelInfo`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireModelInfo {
    /// Provider route that owns this model.
    pub provider: String,
    /// Model id.
    pub id: String,
    /// Human-readable model name.
    pub name: String,
    /// Optional user-facing distinction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Accepted request modalities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_modalities: Option<Vec<WireModality>>,
    /// Context capacity, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<WireModelContext>,
    /// Output cap materialized when callers omit one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_tokens: Option<u64>,
    /// Selectable reasoning efforts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<WireModelReasoning>,
    /// Mid-conversation system prompt handling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt_update: Option<fr_wire::call_config::SystemPromptUpdate>,
    /// Mid-conversation tool declaration handling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_update: Option<fr_wire::call_config::ToolUpdate>,
}

/// The wire face of one registered provider route (the dsh
/// `listProviders` entry).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WireProviderInfo {
    /// Provider route key.
    pub id: String,
    /// Human-readable provider name.
    pub name: String,
}

/// The wire face of one advisory model-catalog entry (the dsh
/// `listModels` entry): only the display fields cross the channel.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireModelSummary {
    /// Model id passed to a request.
    pub id: String,
    /// Human-readable model name.
    pub name: String,
    /// Optional user-facing distinction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The `listModels` request body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ListModelsRequest {
    /// The provider route to enumerate.
    pub provider: String,
}

impl From<crate::adapter::ProviderInfo> for WireProviderInfo {
    fn from(info: crate::adapter::ProviderInfo) -> Self {
        Self {
            id: info.id,
            name: info.name,
        }
    }
}

impl From<&crate::adapter::LlmModelInfo> for WireModelSummary {
    fn from(info: &crate::adapter::LlmModelInfo) -> Self {
        Self {
            id: info.id.clone(),
            name: info.name.clone(),
            description: info.description.clone(),
        }
    }
}

/// The wire face of [`ModelModality`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WireModality {
    /// Text input.
    Text,
    /// Image input.
    Image,
    /// An adapter-declared modality beyond the shared vocabulary.
    Other(String),
}

/// The wire face of the context capacity (`{contextWindow}`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireModelContext {
    /// Maximum combined request and response context in tokens.
    pub context_window: u64,
}

/// The wire face of the selectable reasoning efforts.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireModelReasoning {
    /// Supported efforts, least to greatest.
    pub efforts: Vec<WireEffortInfo>,
    /// Default materialized when callers omit an effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<fr_wire::ReasoningEffortId>,
}

/// The wire face of one selectable reasoning effort.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireEffortInfo {
    /// Opaque stable value.
    pub id: fr_wire::ReasoningEffortId,
    /// Human-readable effort name.
    pub name: String,
    /// Optional user-facing distinction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The wire face of [`RetryPolicy`] (always explicit on the wire; the
/// values were validated when the policy was resolved).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRetryPolicy {
    /// `normal` (bounded) or `always`.
    pub mode: String,
    /// Maximum retries per step (`normal` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_retries: Option<u64>,
    /// Retryable codes (`normal` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable_codes: Option<Vec<String>>,
    /// Validated backoff facts.
    pub backoff: WireBackoff,
}

/// The wire face of [`Backoff`].
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireBackoff {
    /// Initial delay.
    pub initial_delay_ms: u64,
    /// Delay ceiling.
    pub max_delay_ms: u64,
    /// Symmetric jitter ratio.
    pub jitter_ratio: f64,
}

/// The `prepare_call` request body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareCallRequest {
    /// Provider route key and optional controls.
    pub config: fr_wire::CallConfig,
}

/// The `prepare_call` reply body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareCallReply {
    /// The minted binding id `begin` references.
    pub prepared_id: String,
    /// The resolved config (defaults materialized, frozen).
    pub config: fr_wire::CallConfig,
    /// Exact-route model metadata.
    pub model: WireModelInfo,
    /// Effective fields the adapter resolution supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_defaults: Option<AdapterDefaults>,
    /// The route's frozen retry policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_policy: Option<WireRetryPolicy>,
}

/// The `begin` request body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginRequest {
    /// The frozen request snapshot (no signal on the wire).
    pub request: WireGenerateOptions,
    /// The prepared-call binding to dispatch through, when prepared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared_id: Option<String>,
}

/// The `begin` reply body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginReply {
    /// The started generation's id.
    pub generation_id: String,
}

/// The `drain` request body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrainRequest {
    /// The generation to pull.
    pub generation_id: String,
}

/// The `drain` reply body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrainReply {
    /// The session the generation was started for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The generation these chunks belong to.
    pub generation_id: String,
    /// The buffered chunks, in delivery order.
    pub chunks: Vec<StreamChunk>,
    /// Whether the terminal settlement was delivered.
    pub done: bool,
}

/// The `resolve-model-info` request body.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveModelInfoRequest {
    /// Registered provider route.
    pub provider: String,
    /// Provider-owned model id.
    pub model: String,
}

/// The `abort` request body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AbortRequest {
    /// The generation to flag cancelled (or, on the release arm, discard).
    pub generation_id: String,
}

/// The `image-request-pricing` request body: one route plus the ordered
/// image occurrences (surface blocks, `offloaded` marks included).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagePricingRequest {
    /// Registered provider route.
    pub provider: String,
    /// Provider-owned model id.
    pub model: String,
    /// The image blocks in request order, one entry per occurrence.
    pub images: Vec<fr_wire::content::ContentBlock>,
}

/// The `file-request-text` request body.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct FileTextRequest {
    /// The durable verbatim file reference.
    #[serde(rename = "ref")]
    pub reference: fr_wire::content::FileAttachmentRef,
}

/// The `llm/chunk-ready` notification payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkReadyPayload {
    /// The session the generation was started for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The provider face service that minted the generation. Generation
    /// ids are per service instance (`gen-0`, ...), so two provider
    /// instances can mint the same id; the service disambiguates the
    /// proxy wake key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// The generation that has buffered output.
    pub generation_id: String,
}

// ---------------------------------------------------------------------------
// Conversions between the seam types and the wire faces.
// ---------------------------------------------------------------------------

impl From<RequestMessage> for WireRequestMessage {
    fn from(message: RequestMessage) -> Self {
        match message {
            RequestMessage::Durable(message) => Self::Durable { message },
            RequestMessage::UserInput { content } => Self::UserInput { content },
        }
    }
}

impl From<WireRequestMessage> for RequestMessage {
    fn from(message: WireRequestMessage) -> Self {
        match message {
            WireRequestMessage::Durable { message } => Self::Durable(message),
            WireRequestMessage::UserInput { content } => Self::UserInput { content },
        }
    }
}

impl From<GenerateOptions> for WireGenerateOptions {
    fn from(options: GenerateOptions) -> Self {
        Self {
            provider: options.provider,
            model: options.model,
            reasoning_effort: options.reasoning_effort,
            messages: options.messages.into_iter().map(Into::into).collect(),
            system: options.system,
            tools: options.tools,
            tool_history: options.tool_history,
            temperature: options.temperature,
            max_tokens: options.max_tokens,
            stop: options.stop,
            // `signal` never crosses the wire: the hub mints the abort
            // signal and injects it before dispatch (B2).
            session_id: options.session_id,
            purpose: options.purpose.map(|purpose| purpose.as_str().to_owned()),
        }
    }
}

impl From<WireGenerateOptions> for GenerateOptions {
    fn from(options: WireGenerateOptions) -> Self {
        Self {
            provider: options.provider,
            model: options.model,
            reasoning_effort: options.reasoning_effort,
            messages: options.messages.into_iter().map(Into::into).collect(),
            system: options.system,
            tools: options.tools,
            tool_history: options.tool_history,
            temperature: options.temperature,
            max_tokens: options.max_tokens,
            stop: options.stop,
            signal: None,
            session_id: options.session_id,
            purpose: options.purpose.and_then(|purpose| match purpose.as_str() {
                "compaction" => Some(CallPurpose::Compaction),
                "session-title" => Some(CallPurpose::SessionTitle),
                _ => None,
            }),
        }
    }
}

impl From<ModelModality> for WireModality {
    fn from(modality: ModelModality) -> Self {
        match modality {
            ModelModality::Text => Self::Text,
            ModelModality::Image => Self::Image,
            ModelModality::Other(value) => Self::Other(value),
        }
    }
}

impl From<WireModality> for ModelModality {
    fn from(modality: WireModality) -> Self {
        match modality {
            WireModality::Text => Self::Text,
            WireModality::Image => Self::Image,
            WireModality::Other(value) => Self::Other(value),
        }
    }
}

impl From<&ResolvedModelInfo> for WireModelInfo {
    fn from(model: &ResolvedModelInfo) -> Self {
        Self {
            provider: model.provider.clone(),
            id: model.id.clone(),
            name: model.name.clone(),
            description: model.description.clone(),
            input_modalities: model
                .input_modalities
                .as_ref()
                .map(|modalities| modalities.iter().cloned().map(Into::into).collect()),
            context: model.context.map(|context| WireModelContext {
                context_window: context.context_window,
            }),
            default_max_tokens: model.default_max_tokens,
            reasoning: model
                .reasoning
                .as_ref()
                .map(|reasoning| WireModelReasoning {
                    efforts: reasoning
                        .efforts
                        .iter()
                        .map(|effort| WireEffortInfo {
                            id: effort.id.clone(),
                            name: effort.name.clone(),
                            description: effort.description.clone(),
                        })
                        .collect(),
                    default_effort: reasoning.default_effort.clone(),
                }),
            system_prompt_update: model.system_prompt_update,
            tool_update: model.tool_update,
        }
    }
}

impl From<WireModelInfo> for ResolvedModelInfo {
    fn from(model: WireModelInfo) -> Self {
        Self {
            provider: model.provider,
            id: model.id,
            name: model.name,
            description: model.description,
            input_modalities: model
                .input_modalities
                .map(|modalities| modalities.into_iter().map(Into::into).collect()),
            context: model.context.map(|context| crate::adapter::ModelContext {
                context_window: context.context_window,
            }),
            default_max_tokens: model.default_max_tokens,
            reasoning: model
                .reasoning
                .map(|reasoning| crate::adapter::ModelReasoningInfo {
                    efforts: reasoning
                        .efforts
                        .into_iter()
                        .map(|effort| crate::adapter::ReasoningEffortInfo {
                            id: effort.id,
                            name: effort.name,
                            description: effort.description,
                        })
                        .collect(),
                    default_effort: reasoning.default_effort,
                }),
            system_prompt_update: model.system_prompt_update,
            tool_update: model.tool_update,
        }
    }
}

impl From<&RetryPolicy> for WireRetryPolicy {
    fn from(policy: &RetryPolicy) -> Self {
        match policy {
            RetryPolicy::Normal {
                max_retries,
                retryable_codes,
                backoff,
            } => Self {
                mode: "normal".to_owned(),
                max_retries: Some(*max_retries),
                retryable_codes: Some(retryable_codes.clone()),
                backoff: backoff.into(),
            },
            RetryPolicy::Always { backoff } => Self {
                mode: "always".to_owned(),
                max_retries: None,
                retryable_codes: None,
                backoff: backoff.into(),
            },
        }
    }
}

impl From<&Backoff> for WireBackoff {
    fn from(backoff: &Backoff) -> Self {
        Self {
            initial_delay_ms: backoff.initial_delay_ms,
            max_delay_ms: backoff.max_delay_ms,
            jitter_ratio: backoff.jitter_ratio,
        }
    }
}

/// Converts one wire policy back to the seam face. The values were
/// validated when the policy was first resolved; the round trip trusts a
/// first-party service reply.
///
/// One field is not "already validated": `retryable_codes` is optional on
/// the wire (`skip_serializing_if = "Option::is_none"`). An absent list
/// means "the default set", exactly as
/// [`crate::retry_policy::resolve_retry_policy`] reads it — reducing it to
/// an empty list would silently make every error non-retryable on any
/// peer that trims the field (the two functions must agree on one
/// default).
#[must_use]
pub fn from_wire_retry_policy(policy: &WireRetryPolicy) -> RetryPolicy {
    let backoff = Backoff {
        initial_delay_ms: policy.backoff.initial_delay_ms,
        max_delay_ms: policy.backoff.max_delay_ms,
        jitter_ratio: policy.backoff.jitter_ratio,
    };
    if policy.mode == "always" {
        RetryPolicy::Always { backoff }
    } else {
        RetryPolicy::Normal {
            max_retries: policy.max_retries.unwrap_or(5),
            retryable_codes: policy.retryable_codes.clone().unwrap_or_else(|| {
                DEFAULT_RETRYABLE_CODES
                    .iter()
                    .map(|code| (*code).to_owned())
                    .collect()
            }),
            backoff,
        }
    }
}

// ---------------------------------------------------------------------------
// The shell-facing dispatch: one pure function over the service.
// ---------------------------------------------------------------------------

/// Converts one config to its wire face (the agent-loop mark is identity
/// and never crosses the wire).
#[must_use]
pub fn to_wire_call_config(config: &LlmCallConfig) -> fr_wire::CallConfig {
    fr_wire::CallConfig {
        provider: config.provider.clone(),
        model: config.model.clone(),
        controls: config.controls.clone(),
    }
}

/// Converts one wire config to the seam face (no mark on the wire).
#[must_use]
pub fn from_wire_call_config(config: &fr_wire::CallConfig) -> LlmCallConfig {
    LlmCallConfig {
        provider: config.provider.clone(),
        model: config.model.clone(),
        controls: config.controls.clone(),
        agent_loop: false,
    }
}
