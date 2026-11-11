//! Shared execution policy for model-backed session-title providers: route
//! resolution, input/token/time bounds, exact auxiliary request logging,
//! and stream assembly (the dsh `session-title-llm` package 1:1). Title
//! wording, length targets, reasoning selection, and output interpretation
//! belong to each provider.
//!
//! The dsh module runs on the cordis context directly; the fr carrier is
//! two caller-implemented seams — the LLM generation pull trio (the
//! fr-compaction `SummarizeStream` judgment) plus the session-log append —
//! so this crate stays a pure library with no dougong-abi dependency.

use std::time::Instant;

use fr_llm::adapter::CallPurpose;
use fr_llm::assembler::BlockAssembler;
use fr_llm::generation::{DrainReply, WireGenerateOptions, WireModelInfo, WireRequestMessage};
use fr_wire::ContentBlock;
use fr_wire::call_config::{FinishReason, FinishReasonKind};

/// Capability-owned timeout reason code for auxiliary title requests
/// (the dsh `SESSION_TITLE_TIMEOUT_CODE` verbatim).
pub const SESSION_TITLE_TIMEOUT_CODE: &str = "SESSION_TITLE_TIMEOUT";

/// Required execution controls for one model-backed title request (the
/// dsh `SessionTitleLlmConfig`; the fr keys are the kebab-case forms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTitleLlmConfig {
    /// Maximum UTF-8 bytes in the provider-prepared user input.
    pub max_input_bytes: u64,
    /// Output-token cap for the title request, independent of conversation
    /// requests.
    pub max_output_tokens: u64,
    /// End-to-end auxiliary request deadline in milliseconds.
    pub timeout_ms: u64,
    /// Optional explicit provider route; must be paired with `model`.
    pub provider: Option<String>,
    /// Optional explicit model id; must be paired with `provider`.
    pub model: Option<String>,
}

/// The LLM generation seam one title request consumes (the dsh
/// `ctx.llm.prepareCall` + `call.stream` face collapsed to the resolve and
/// pull trio the llm service serves; the fr-compaction judgment).
pub trait TitleLlmStream {
    /// Resolves one route's model metadata (the dsh model info the
    /// provider-owned reasoning selector reads).
    ///
    /// # Errors
    ///
    /// Returns the service diagnostic verbatim.
    fn resolve_model_info(&mut self, provider: &str, model: &str) -> Result<WireModelInfo, String>;

    /// Begins one generation (the dsh stream start).
    ///
    /// # Errors
    ///
    /// Returns the service diagnostic verbatim.
    fn begin(&mut self, request: WireGenerateOptions) -> Result<String, String>;

    /// Pulls one buffered batch (the dsh async iterator's next).
    ///
    /// # Errors
    ///
    /// Returns the service diagnostic verbatim.
    fn drain(&mut self, generation: &str) -> Result<DrainReply, String>;

    /// Flags one generation cancelled (the dsh `signal` forwarding).
    ///
    /// # Errors
    ///
    /// Returns the service diagnostic verbatim.
    fn abort(&mut self, generation: &str) -> Result<(), String>;
}

/// The session-log seam the exact auxiliary request record rides (the dsh
/// `session.append('session/title-llm-request', ...)`).
pub trait TitleLog {
    /// Appends one typed durable event.
    ///
    /// # Errors
    ///
    /// Returns the persistence diagnostic verbatim.
    fn append(&self, event_type: &str, data: serde_json::Value) -> Result<(), String>;
}

/// Provider-prepared model input, source-message attribution, and the
/// provider-owned reasoning selector (the dsh
/// `SessionTitleLlmPreparedRequest`).
#[derive(Debug)]
pub struct PreparedRequest {
    /// Exact system prompt supplied by the provider.
    pub system: String,
    /// Exact user message text supplied by the provider, including any
    /// framing.
    pub input: String,
    /// Exact human `user/message` seqs represented by `input`, in log
    /// order.
    pub message_seqs: Vec<u64>,
    /// Provider-owned reasoning selection for the resolved route: the
    /// dsh `selectReasoningEffort` closure — `None` keeps the route's
    /// normal default.
    pub select_reasoning_effort: fn(&WireModelInfo) -> Option<fr_wire::ReasoningEffortId>,
}

/// Terminal finish kinds forwarded to a provider for its own
/// interpretation (the dsh `SessionTitleLlmFinish`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitleFinish {
    /// Natural stop.
    Stop,
    /// The model requested tool invocations.
    ToolCalls,
    /// The response hit the output-token ceiling.
    MaxTokens,
}

/// Assembled auxiliary model response for one provider to interpret (the
/// dsh `SessionTitleLlmResponse`).
#[derive(Debug)]
pub struct SessionTitleLlmResponse {
    /// Assembled content blocks in stream order; the provider rejects
    /// unwanted block types.
    pub blocks: Vec<ContentBlock>,
    /// Terminal finish reason forwarded without title-output
    /// interpretation.
    pub finish: TitleFinish,
    /// Exact auxiliary model route that produced the response.
    pub model: SessionTitleModelIdentity,
}

/// Exact auxiliary model route (the dsh `SessionTitleModelIdentity`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTitleModelIdentity {
    /// Registered LLM provider route.
    pub provider: String,
    /// Provider model id.
    pub model: String,
}

/// Validate one positive integer limit (the dsh `assertPositiveInteger`
/// diagnostic verbatim).
fn assert_positive_integer(name: &str, value: i64) -> Result<u64, String> {
    if value <= 0 {
        return Err(format!(
            "session-title-llm: {name} must be a positive integer"
        ));
    }
    u64::try_from(value)
        .map_err(|_error| format!("session-title-llm: {name} must be a positive integer"))
}

/// Validate and detach the required execution controls from their kebab
/// JSON form (the dsh `resolveSessionTitleLlmConfig`; unknown keys and the
/// pairing rule carry the dsh diagnostics verbatim).
///
/// # Errors
///
/// Returns the dsh refusal for a non-object config, an unknown key, a
/// non-positive limit, a ceiling overrun, or an unpaired/empty route
/// override.
pub fn resolve_session_title_llm_config(
    value: &serde_json::Value,
) -> Result<SessionTitleLlmConfig, String> {
    const CONFIG_KEYS: [&str; 5] = [
        "max-input-bytes",
        "max-output-tokens",
        "timeout-ms",
        "provider",
        "model",
    ];
    let Some(map) = value.as_object() else {
        return Err("session-title-llm: configuration is required".to_owned());
    };
    for key in map.keys() {
        if !CONFIG_KEYS.contains(&key.as_str()) {
            return Err(format!("session-title-llm: unknown config key \"{key}\""));
        }
    }
    let read_limit = |key: &str| -> Result<u64, String> {
        let value = map
            .get(key)
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| format!("session-title-llm: {key} must be a positive integer"))?;
        assert_positive_integer(key, value)
    };
    let max_input_bytes = read_limit("max-input-bytes")?;
    let max_output_tokens = read_limit("max-output-tokens")?;
    let timeout_ms = read_limit("timeout-ms")?;
    let ceiling = 2_147_483_647_u64;
    if timeout_ms > ceiling {
        return Err(format!(
            "session-title-llm: timeoutMs must not exceed {ceiling}"
        ));
    }
    let provider = map.get("provider").and_then(serde_json::Value::as_str);
    let model = map.get("model").and_then(serde_json::Value::as_str);
    let has_provider = provider.is_some();
    let has_model = model.is_some();
    if has_provider != has_model {
        return Err("session-title-llm: provider and model must be supplied together".to_owned());
    }
    if has_provider && (provider.is_some_and(str::is_empty) || model.is_some_and(str::is_empty)) {
        return Err(
            "session-title-llm: provider and model overrides must be non-empty strings".to_owned(),
        );
    }
    Ok(SessionTitleLlmConfig {
        max_input_bytes,
        max_output_tokens,
        timeout_ms,
        provider: provider.map(str::to_owned),
        model: model.map(str::to_owned),
    })
}

/// Resolve the explicit pair or the exact route captured from
/// `request/header` (the dsh `resolveRoute`; the fallback diagnostic
/// verbatim).
///
/// # Errors
///
/// Returns the dsh refusal when neither an explicit pair nor a logged
/// route exists.
pub fn resolve_route(
    config: &SessionTitleLlmConfig,
    logged_route: Option<&SessionTitleModelIdentity>,
) -> Result<SessionTitleModelIdentity, String> {
    if let (Some(provider), Some(model)) = (&config.provider, &config.model) {
        return Ok(SessionTitleModelIdentity {
            provider: provider.clone(),
            model: model.clone(),
        });
    }
    logged_route.cloned().ok_or_else(|| {
        "session-title-llm: no logged request route is available; configure provider and model together"
            .to_owned()
    })
}

/// Classify one terminal finish reason (the dsh `terminalFinish`):
/// operational failures carry the failure facts verbatim; every other
/// terminal kind is returned for the provider to accept or reject.
fn terminal_finish(finish: FinishReason) -> Result<TitleFinish, TitleLlmError> {
    match finish {
        FinishReason::Known(FinishReasonKind::Stop) => Ok(TitleFinish::Stop),
        FinishReason::Known(FinishReasonKind::ToolCalls) => Ok(TitleFinish::ToolCalls),
        FinishReason::Known(FinishReasonKind::MaxTokens) => Ok(TitleFinish::MaxTokens),
        FinishReason::Known(
            FinishReasonKind::Aborted { failure } | FinishReasonKind::Error { failure },
        ) => Err(TitleLlmError {
            message: failure.message,
            code: Some(failure.code),
        }),
        FinishReason::Other(_) => Err(TitleLlmError {
            message: "session-title-llm: unknown terminal finish reason".to_owned(),
            code: None,
        }),
    }
}

/// One operational failure of an auxiliary title request (the dsh thrown
/// `Error` with its `code` side channel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleLlmError {
    /// The failure message (the dsh error message verbatim).
    pub message: String,
    /// The capability reason code when the failure carries one.
    pub code: Option<String>,
}

/// The drain loop body (the dsh for-await): every drain result re-checks
/// the clock, chunks fold into the assembler until the terminal
/// settlement.
fn drain_into(
    stream: &mut dyn TitleLlmStream,
    generation: &str,
    assembler: &mut BlockAssembler,
    expired: &dyn Fn(&mut dyn TitleLlmStream, &str) -> Option<TitleLlmError>,
) -> Result<(), TitleLlmError> {
    loop {
        if let Some(error) = expired(stream, generation) {
            return Err(error);
        }
        let reply = stream.drain(generation).map_err(|message| TitleLlmError {
            message,
            code: None,
        })?;
        for chunk in &reply.chunks {
            assembler.push(chunk);
        }
        if reply.done {
            return Ok(());
        }
    }
}

/// Execute one prepared auxiliary title request (the dsh
/// `executeSessionTitleLlm` 1:1).
///
/// Owns route resolution, the final input byte limit, the output-token
/// cap, the end-to-end deadline, the exact `session/title-llm-request`
/// record, and stream assembly. The provider owns the system prompt,
/// user input, reasoning selection, and output interpretation. The byte
/// limit refuses before the log record and the dispatch (the dsh pre-log
/// bound). The deadline poll rides the drain loop: every drain result
/// re-checks the clock, and a deadline overrun flags the generation
/// cancelled through the `abort` face before refusing (the dsh deadline
/// signal composition).
///
/// # Errors
///
/// Returns [`TitleLlmError`] when input bounds, route resolution, the
/// deadline, or an operational finish failure occurs; service
/// diagnostics return verbatim.
pub fn execute_session_title_llm(
    stream: &mut dyn TitleLlmStream,
    log: &dyn TitleLog,
    config: &SessionTitleLlmConfig,
    logged_route: Option<&SessionTitleModelIdentity>,
    session_id: &str,
    title_provider: &str,
    prepared: &PreparedRequest,
) -> Result<SessionTitleLlmResponse, TitleLlmError> {
    if prepared.message_seqs.is_empty() {
        return Err(TitleLlmError {
            message: "session-title-llm: at least one source message is required".to_owned(),
            code: None,
        });
    }
    let input_bytes = prepared.input.len();
    let cap = usize::try_from(config.max_input_bytes).unwrap_or(usize::MAX);
    if input_bytes > cap {
        return Err(TitleLlmError {
            message: format!(
                "session-title-llm: input is {input_bytes} bytes, exceeding maxInputBytes {}",
                config.max_input_bytes
            ),
            code: None,
        });
    }
    let route = resolve_route(config, logged_route).map_err(|message| TitleLlmError {
        message,
        code: None,
    })?;
    let model_info = stream
        .resolve_model_info(&route.provider, &route.model)
        .map_err(|message| TitleLlmError {
            message,
            code: None,
        })?;
    let mut options = WireGenerateOptions {
        provider: route.provider.clone(),
        model: route.model.clone(),
        reasoning_effort: None,
        messages: vec![WireRequestMessage::UserInput {
            content: vec![ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                text: prepared.input.clone(),
            })],
        }],
        system: Some(prepared.system.clone()),
        tools: None,
        tool_history: None,
        temperature: None,
        max_tokens: Some(config.max_output_tokens),
        stop: None,
        session_id: Some(fr_wire::SessionId::new(session_id.to_owned())),
        purpose: Some(CallPurpose::SessionTitle.as_str().to_owned()),
    };
    if let Some(effort) = (prepared.select_reasoning_effort)(&model_info) {
        options.reasoning_effort = Some(effort);
    }
    let mut record = serde_json::json!({
        "titleProvider": title_provider,
        "messageSeqs": prepared.message_seqs,
        "route": route,
        "system": prepared.system,
        "maxTokens": config.max_output_tokens,
    });
    record["messages"] = serde_json::json!([{
        "role": "user",
        "content": [{ "type": "text", "text": prepared.input }],
        "source": { "kind": "dsh-session-title-llm" },
    }]);
    if let Some(effort) = &options.reasoning_effort {
        record["reasoningEffort"] = serde_json::json!(effort);
    }
    log.append("session/title-llm-request", record)
        .map_err(|message| TitleLlmError {
            message,
            code: None,
        })?;
    let started = Instant::now();
    let deadline = started + std::time::Duration::from_millis(config.timeout_ms);
    let expired = |stream: &mut dyn TitleLlmStream, generation: &str| -> Option<TitleLlmError> {
        if Instant::now() >= deadline {
            let _ = stream.abort(generation);
            return Some(TitleLlmError {
                message: format!(
                    "session-title-llm: title request timed out after {}ms",
                    config.timeout_ms
                ),
                code: Some(SESSION_TITLE_TIMEOUT_CODE.to_owned()),
            });
        }
        None
    };
    let generation = stream.begin(options).map_err(|message| TitleLlmError {
        message,
        code: None,
    })?;
    let mut assembler = BlockAssembler::default();
    drain_into(stream, &generation, &mut assembler, &expired)?;
    expired(stream, &generation).map_or(Ok(()), Err)?;
    let finish = assembler.finish();
    let blocks = assembler.blocks().map_err(|error| TitleLlmError {
        message: error.to_string(),
        code: None,
    })?;
    let finish = terminal_finish(finish)?;
    Ok(SessionTitleLlmResponse {
        blocks,
        finish,
        model: route,
    })
}
