//! Shared execution policy for model-backed session-title providers: slot
//! route resolution, input/token/time bounds, exact auxiliary request
//! logging, and stream assembly (the dsh `session-title-llm` package 1:1).
//! Title wording, length targets, and output interpretation belong to each
//! provider; route and reasoning-effort selection belong to the
//! `auxiliaryModel` slot.
//!
//! The dsh module runs on the cordis context directly; the fr carrier is
//! two caller-implemented seams — the LLM generation pull trio (the
//! fr-compaction `SummarizeStream` judgment) plus the session-log append —
//! so this crate stays a pure library with no dougong-abi dependency.

use std::time::Instant;

use serde_json::Value;

use fr_llm::assembler::BlockAssembler;
use fr_llm::generation::{DrainReply, WireGenerateOptions, WireRequestMessage};
use fr_wire::ContentBlock;
use fr_wire::call_config::{FinishReason, FinishReasonKind};

/// The auxiliary request purpose this producer declares (dsh
/// `LlmRequestPurposeMap` declaration in `session-title-llm`).
pub const SESSION_TITLE_PURPOSE: &str = "session-title";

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
}

/// One resolved auxiliary-model route and its selected reasoning effort
/// (the dsh slot `resolve` result plus the `prepareCall` configure
/// outcome).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleRoute {
    /// The resolved provider route.
    pub provider: String,
    /// The resolved model id.
    pub model: String,
    /// The selected reasoning effort, when one applies.
    pub reasoning_effort: Option<fr_wire::ReasoningEffortId>,
}

/// The LLM generation seam one title request consumes (the dsh
/// `ctx.llm.prepareCall` + `call.stream` face collapsed to the resolve and
/// pull trio the llm service serves; the fr-compaction judgment).
pub trait TitleLlmStream {
    /// Resolves the task's auxiliary-model slot against the conversation's
    /// primary route (the dsh `prepared.slot.resolve(request.route,
    /// signal)` + `prepareCall` configure outcome).
    ///
    /// # Errors
    ///
    /// The slot's coded refusal (auxiliary model unavailable, unsupported
    /// reasoning effort, or a model-catalog failure).
    fn resolve_route(
        &mut self,
        primary: Option<&SessionTitleModelIdentity>,
    ) -> Result<TitleRoute, TitleLlmError>;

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
    const CONFIG_KEYS: [&str; 3] = ["max-input-bytes", "max-output-tokens", "timeout-ms"];
    let Some(map) = value.as_object() else {
        return Err("session-title-llm: configuration is required".to_owned());
    };
    for key in map.keys() {
        if key == "provider" || key == "model" {
            return Err(
                "Move provider and model into config.model in the auxiliary-model-session-title entry."
                    .to_owned(),
            );
        }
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
    Ok(SessionTitleLlmConfig {
        max_input_bytes,
        max_output_tokens,
        timeout_ms,
    })
}

/// Classify one terminal finish reason (the dsh `terminalFinish`):
/// operational failures carry the failure facts verbatim; every other
/// terminal kind is returned for the provider to accept or reject.
fn terminal_finish(finish: FinishReason) -> Result<TitleFinish, TitleLlmError> {
    match finish {
        FinishReason::Known(FinishReasonKind::Stop) => Ok(TitleFinish::Stop),
        FinishReason::Known(FinishReasonKind::ToolCalls) => Ok(TitleFinish::ToolCalls),
        FinishReason::Known(FinishReasonKind::MaxTokens { .. }) => Ok(TitleFinish::MaxTokens),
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

/// Assembles the exact `session/title-llm-request` record body (the dsh
/// record literal; the wire keys are camelCase verbatim).
fn title_llm_request_record(
    title_provider: &str,
    message_seqs: &[u64],
    route: &SessionTitleModelIdentity,
    system: &str,
    input: &str,
    max_tokens: u64,
    reasoning_effort: Option<&fr_wire::ReasoningEffortId>,
) -> Value {
    let mut record = serde_json::json!({
        "titleProvider": title_provider,
        "messageSeqs": message_seqs,
        "route": route,
        "system": system,
        "maxTokens": max_tokens,
    });
    // The auxiliary request message carries a fresh identity (the dsh
    // createUserMessage shape: every message gets a random id).
    record["messages"] = serde_json::json!([{
        "id": uuid::Uuid::new_v4().to_string(),
        "role": "user",
        "content": [{ "type": "text", "text": input }],
        "source": { "kind": "dsh-session-title-llm" },
    }]);
    if let Some(effort) = reasoning_effort {
        record["reasoningEffort"] = serde_json::json!(effort);
    }
    record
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
    let route = stream.resolve_route(logged_route)?;
    let identity = SessionTitleModelIdentity {
        provider: route.provider.clone(),
        model: route.model.clone(),
    };
    let options = WireGenerateOptions {
        provider: route.provider,
        model: route.model,
        reasoning_effort: route.reasoning_effort,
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
        purpose: Some(SESSION_TITLE_PURPOSE.to_owned()),
    };
    let record = title_llm_request_record(
        title_provider,
        &prepared.message_seqs,
        &identity,
        &prepared.system,
        &prepared.input,
        config.max_output_tokens,
        options.reasoning_effort.as_ref(),
    );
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
        model: identity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use fr_wire::KnownContentBlock;
    use fr_wire::stream::{KnownStreamChunk, StreamChunk};

    fn config() -> SessionTitleLlmConfig {
        SessionTitleLlmConfig {
            max_input_bytes: 4096,
            max_output_tokens: 256,
            timeout_ms: 60_000,
        }
    }

    fn title_route() -> TitleRoute {
        TitleRoute {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            reasoning_effort: None,
        }
    }

    fn logged_route() -> SessionTitleModelIdentity {
        SessionTitleModelIdentity {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        }
    }

    fn prepared(input: &str) -> PreparedRequest {
        PreparedRequest {
            system: "SYS".to_owned(),
            input: input.to_owned(),
            message_seqs: vec![1],
        }
    }

    /// Shared call-order log for the log-before-stream ordering pin.
    type Trace = Arc<Mutex<Vec<&'static str>>>;

    fn trace() -> Trace {
        Arc::new(Mutex::new(Vec::new()))
    }

    fn push_op(trace: &Trace, op: &'static str) {
        trace.lock().expect("trace lock").push(op);
    }

    fn trace_ops(trace: &Trace) -> Vec<&'static str> {
        trace.lock().expect("trace lock").clone()
    }

    struct VecLog {
        records: Mutex<Vec<(String, Value)>>,
        trace: Trace,
    }

    impl VecLog {
        fn records(&self) -> Vec<(String, Value)> {
            self.records.lock().expect("records lock").clone()
        }
    }

    impl TitleLog for VecLog {
        fn append(&self, event_type: &str, data: Value) -> Result<(), String> {
            push_op(&self.trace, "log");
            self.records
                .lock()
                .expect("records lock")
                .push((event_type.to_owned(), data));
            Ok(())
        }
    }

    /// One scripted drain step: optional pre-drain delay, chunks, and the
    /// done flag; an Err fails that drain call.
    struct Step {
        delay: Option<Duration>,
        outcome: Result<(Vec<StreamChunk>, bool), String>,
    }

    fn step(chunks: Vec<StreamChunk>, done: bool) -> Step {
        Step {
            delay: None,
            outcome: Ok((chunks, done)),
        }
    }

    struct FakeStream {
        script: VecDeque<Step>,
        trace: Trace,
        begins: Vec<Value>,
        aborts: u32,
        route: TitleRoute,
        resolve_error: Option<TitleLlmError>,
        resolved_primary: Vec<Option<SessionTitleModelIdentity>>,
        begin_error: Option<String>,
    }

    impl FakeStream {
        fn new(trace: Trace, route: TitleRoute) -> Self {
            Self {
                script: VecDeque::new(),
                trace,
                begins: Vec::new(),
                aborts: 0,
                route,
                resolve_error: None,
                resolved_primary: Vec::new(),
                begin_error: None,
            }
        }
    }

    impl TitleLlmStream for FakeStream {
        fn resolve_route(
            &mut self,
            primary: Option<&SessionTitleModelIdentity>,
        ) -> Result<TitleRoute, TitleLlmError> {
            self.resolved_primary.push(primary.cloned());
            if let Some(error) = self.resolve_error.clone() {
                return Err(error);
            }
            Ok(self.route.clone())
        }

        fn begin(&mut self, request: WireGenerateOptions) -> Result<String, String> {
            push_op(&self.trace, "begin");
            if let Some(error) = self.begin_error.take() {
                return Err(error);
            }
            self.begins
                .push(serde_json::to_value(&request).expect("options serialize"));
            Ok("g1".to_owned())
        }

        fn drain(&mut self, _generation: &str) -> Result<DrainReply, String> {
            match self.script.pop_front() {
                Some(Step { delay, outcome }) => {
                    if let Some(delay) = delay {
                        std::thread::sleep(delay);
                    }
                    let (chunks, done) = outcome?;
                    Ok(DrainReply {
                        session_id: None,
                        generation_id: "g1".to_owned(),
                        chunks,
                        done,
                    })
                }
                None => Ok(DrainReply {
                    session_id: None,
                    generation_id: "g1".to_owned(),
                    chunks: Vec::new(),
                    done: true,
                }),
            }
        }

        fn abort(&mut self, _generation: &str) -> Result<(), String> {
            self.aborts += 1;
            Ok(())
        }
    }

    fn text_then_finish(text: &str, reason: FinishReason) -> Vec<StreamChunk> {
        vec![
            StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: text.to_owned(),
            }),
            StreamChunk::Known(KnownStreamChunk::Finish {
                reason,
                replay_state: None,
                request_id: None,
                trace_id: None,
            }),
        ]
    }

    fn stop_finish() -> FinishReason {
        FinishReason::Known(FinishReasonKind::Stop)
    }

    /// One failure-tagged finish built from its wire shape (the Failure
    /// struct carries adapter-owned fields the wire defaults).
    fn failure_finish(kind: &str, message: &str, code: &str) -> FinishReason {
        serde_json::from_value(serde_json::json!({
            "kind": kind,
            "failure": { "message": message, "code": code },
        }))
        .expect("finish reason fixture")
    }

    fn run(
        stream: &mut FakeStream,
        log: &VecLog,
        config: &SessionTitleLlmConfig,
        prepared: &PreparedRequest,
    ) -> Result<SessionTitleLlmResponse, TitleLlmError> {
        let route = logged_route();
        execute_session_title_llm(stream, log, config, Some(&route), "s1", "prov", prepared)
    }

    // The kebab config resolves its three required limits, refuses unknown
    // keys and non-positive values with the dsh diagnostics verbatim.
    #[test]
    fn resolve_config_rejects_unknown_keys_and_bad_limits() {
        assert_eq!(
            resolve_session_title_llm_config(&serde_json::json!(3)),
            Err("session-title-llm: configuration is required".to_owned())
        );
        assert_eq!(
            resolve_session_title_llm_config(&serde_json::json!({
                "max-input-bytes": 1,
                "max-output-tokens": 1,
                "timeout-ms": 1,
                "nope": true,
            })),
            Err("session-title-llm: unknown config key \"nope\"".to_owned())
        );
        assert_eq!(
            resolve_session_title_llm_config(&serde_json::json!({
                "max-input-bytes": 1,
                "timeout-ms": 1,
            })),
            Err("session-title-llm: max-output-tokens must be a positive integer".to_owned())
        );
        assert_eq!(
            resolve_session_title_llm_config(&serde_json::json!({
                "max-input-bytes": 1,
                "max-output-tokens": 1,
                "timeout-ms": 0,
            })),
            Err("session-title-llm: timeout-ms must be a positive integer".to_owned())
        );
    }

    // The route keys moved into the auxiliary-model-session-title row, and
    // the timeout ceiling is the shared timer bound (2^31-1).
    #[test]
    fn resolve_config_moves_route_keys_and_checks_the_timeout_ceiling() {
        let shared = |pair: Value, timeout: Value| {
            let mut map = serde_json::json!({
                "max-input-bytes": 1,
                "max-output-tokens": 1,
                "timeout-ms": timeout,
            });
            map.as_object_mut()
                .expect("object fixture")
                .extend(pair.as_object().expect("pair fixture").clone());
            resolve_session_title_llm_config(&map)
        };
        for pair in [
            serde_json::json!({ "provider": "x" }),
            serde_json::json!({ "model": "m" }),
            serde_json::json!({ "provider": "x", "model": "m" }),
        ] {
            assert_eq!(
                shared(pair, serde_json::json!(1)),
                Err(
                    "Move provider and model into config.model in the auxiliary-model-session-title entry."
                        .to_owned()
                )
            );
        }
        assert_eq!(
            shared(serde_json::json!({}), serde_json::json!(2_147_483_648_u64)),
            Err("session-title-llm: timeoutMs must not exceed 2147483647".to_owned())
        );
        assert_eq!(
            shared(serde_json::json!({}), serde_json::json!(2_147_483_647_u64)),
            Ok(SessionTitleLlmConfig {
                max_input_bytes: 1,
                max_output_tokens: 1,
                timeout_ms: 2_147_483_647,
            })
        );
    }

    // The slot receives the conversation's logged route as the primary
    // fallback, and its coded refusal propagates before the log record.
    #[test]
    fn execute_resolves_the_slot_with_the_logged_primary_route() {
        let first_trace = trace();
        let mut stream = FakeStream::new(Arc::clone(&first_trace), title_route());
        stream
            .script
            .push_back(step(text_then_finish("T", stop_finish()), true));
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&first_trace),
        };
        run(&mut stream, &log, &config(), &prepared("IN")).expect("runs");
        assert_eq!(
            stream.resolved_primary,
            vec![Some(logged_route())],
            "the logged route rides the slot as the primary fallback"
        );

        let failing_trace = trace();
        let mut failing = FakeStream::new(Arc::clone(&failing_trace), title_route());
        failing.resolve_error = Some(TitleLlmError {
            message: "Select a primary model or set an auxiliary model.".to_owned(),
            code: Some("AUXILIARY_MODEL_UNAVAILABLE".to_owned()),
        });
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&failing_trace),
        };
        let error = run(&mut failing, &log, &config(), &prepared("IN")).expect_err("refused");
        assert_eq!(
            error,
            TitleLlmError {
                message: "Select a primary model or set an auxiliary model.".to_owned(),
                code: Some("AUXILIARY_MODEL_UNAVAILABLE".to_owned()),
            }
        );
        assert!(
            log.records().is_empty(),
            "no record before a resolved route"
        );
    }

    // The input byte cap refuses before the log record and before any
    // dispatch; a request with no source messages refuses the same way.
    #[test]
    fn execute_refuses_oversized_input_before_logging() {
        let trace = trace();
        let mut stream = FakeStream::new(Arc::clone(&trace), title_route());
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&trace),
        };
        let mut capped = config();
        capped.max_input_bytes = 4;
        let error = run(&mut stream, &log, &capped, &prepared("123456")).expect_err("capped");
        assert_eq!(
            error.message,
            "session-title-llm: input is 6 bytes, exceeding maxInputBytes 4"
        );
        assert_eq!(error.code, None);
        assert!(log.records().is_empty(), "no record before the cap");
        assert!(stream.begins.is_empty(), "no dispatch before the cap");
        let mut no_source = prepared("tiny");
        no_source.message_seqs = Vec::new();
        let error = run(&mut stream, &log, &config(), &no_source).expect_err("no source");
        assert_eq!(
            error.message,
            "session-title-llm: at least one source message is required"
        );
        assert_eq!(log.records(), Vec::<(String, Value)>::new());
        assert_eq!(trace_ops(&trace), Vec::<&str>::new());
    }

    // The exact record appends before the dispatch and carries the
    // provider identity, seqs, route, system prompt, and token cap.
    #[test]
    fn execute_logs_the_record_before_dispatch() {
        let trace = trace();
        let mut stream = FakeStream::new(Arc::clone(&trace), title_route());
        stream
            .script
            .push_back(step(text_then_finish("T", stop_finish()), true));
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&trace),
        };
        let response = run(&mut stream, &log, &config(), &prepared("IN")).expect("runs");
        assert_eq!(response.finish, TitleFinish::Stop);
        assert_eq!(response.model.provider, "p");
        assert_eq!(
            response.blocks,
            vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "T".to_owned(),
            })]
        );
        assert_eq!(trace_ops(&trace), vec!["log", "begin"]);
        let records = log.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].0, "session/title-llm-request");
        let record = &records[0].1;
        assert_eq!(
            record.get("titleProvider"),
            Some(&serde_json::json!("prov"))
        );
        assert_eq!(record.get("messageSeqs"), Some(&serde_json::json!([1])));
        assert_eq!(
            record.get("route"),
            Some(&serde_json::json!({ "provider": "p", "model": "m" }))
        );
        assert_eq!(record.get("system"), Some(&serde_json::json!("SYS")));
        assert_eq!(record.get("maxTokens"), Some(&serde_json::json!(256)));
        let recorded = record
            .get("messages")
            .and_then(Value::as_array)
            .and_then(|messages| messages.first())
            .expect("one recorded message");
        assert_eq!(recorded.get("role"), Some(&serde_json::json!("user")));
        assert_eq!(
            recorded.get("source"),
            Some(&serde_json::json!({ "kind": "dsh-session-title-llm" }))
        );
        assert!(
            recorded
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty()),
            "the recorded message carries a fresh identity"
        );
        assert!(record.get("reasoningEffort").is_none());
        assert_eq!(stream.begins.len(), 1);
        let begin = &stream.begins[0];
        assert_eq!(begin.get("provider"), Some(&serde_json::json!("p")));
        assert_eq!(begin.get("model"), Some(&serde_json::json!("m")));
        assert_eq!(begin.get("maxTokens"), Some(&serde_json::json!(256)));
        assert_eq!(
            begin.get("purpose"),
            Some(&serde_json::json!("session-title"))
        );
        assert_eq!(begin.get("system"), Some(&serde_json::json!("SYS")));
    }

    // A failed dispatch leaves the exact record in the log (the record is
    // written before the stream starts).
    #[test]
    fn execute_keeps_the_record_when_dispatch_fails() {
        let trace = trace();
        let mut stream = FakeStream::new(Arc::clone(&trace), title_route());
        stream.begin_error = Some("boom".to_owned());
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&trace),
        };
        let error = run(&mut stream, &log, &config(), &prepared("IN")).expect_err("fails");
        assert_eq!(error.message, "boom");
        // The record precedes the (failed) dispatch attempt and survives it.
        assert_eq!(trace_ops(&trace), vec!["log", "begin"]);
        assert_eq!(log.records().len(), 1);
    }

    // The deadline fires at the first drain-loop check: the generation
    // aborts through the abort face and the refusal carries the
    // capability code.
    #[test]
    fn execute_enforces_the_deadline() {
        let trace = trace();
        let mut stream = FakeStream::new(Arc::clone(&trace), title_route());
        stream
            .script
            .push_back(step(text_then_finish("T", stop_finish()), true));
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&trace),
        };
        let mut expired = config();
        expired.timeout_ms = 0;
        let error = run(&mut stream, &log, &expired, &prepared("IN")).expect_err("expires");
        assert_eq!(error.code, Some(SESSION_TITLE_TIMEOUT_CODE.to_owned()));
        assert_eq!(
            error.message,
            "session-title-llm: title request timed out after 0ms"
        );
        assert_eq!(stream.aborts, 1);
        assert_eq!(trace_ops(&trace), vec!["log", "begin"]);
    }

    // A success that settles only after the deadline is still refused:
    // the post-drain clock re-check rejects the assembled text.
    #[test]
    fn execute_refuses_a_late_success() {
        let trace = trace();
        let mut stream = FakeStream::new(Arc::clone(&trace), title_route());
        stream.script.push_back(Step {
            delay: Some(Duration::from_millis(30)),
            outcome: Ok((text_then_finish("Late", stop_finish()), true)),
        });
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&trace),
        };
        let mut short = config();
        short.timeout_ms = 5;
        let error = run(&mut stream, &log, &short, &prepared("IN")).expect_err("late");
        assert_eq!(error.code, Some(SESSION_TITLE_TIMEOUT_CODE.to_owned()));
        assert_eq!(stream.aborts, 1);
    }

    // Terminal finishes classify: the three non-operational kinds return
    // for the provider to accept or reject; error and aborted carry the
    // failure facts verbatim; an unknown kind refuses.
    #[test]
    fn execute_classifies_terminal_finishes() {
        let cases: Vec<(FinishReason, Result<TitleFinish, TitleLlmError>)> = vec![
            (
                FinishReason::Known(FinishReasonKind::Stop),
                Ok(TitleFinish::Stop),
            ),
            (
                FinishReason::Known(FinishReasonKind::ToolCalls),
                Ok(TitleFinish::ToolCalls),
            ),
            (
                FinishReason::Known(FinishReasonKind::MaxTokens { max_tokens: None }),
                Ok(TitleFinish::MaxTokens),
            ),
            (
                failure_finish("error", "boom", "E1"),
                Err(TitleLlmError {
                    message: "boom".to_owned(),
                    code: Some("E1".to_owned()),
                }),
            ),
            (
                failure_finish("aborted", "cancelled", "CANCEL"),
                Err(TitleLlmError {
                    message: "cancelled".to_owned(),
                    code: Some("CANCEL".to_owned()),
                }),
            ),
            (
                FinishReason::Other(serde_json::Map::new()),
                Err(TitleLlmError {
                    message: "session-title-llm: unknown terminal finish reason".to_owned(),
                    code: None,
                }),
            ),
        ];
        for (reason, expected) in cases {
            let trace = trace();
            let mut stream = FakeStream::new(Arc::clone(&trace), title_route());
            stream
                .script
                .push_back(step(text_then_finish("T", reason), true));
            let log = VecLog {
                records: Mutex::new(Vec::new()),
                trace: Arc::clone(&trace),
            };
            let outcome =
                run(&mut stream, &log, &config(), &prepared("IN")).map(|response| response.finish);
            assert_eq!(outcome, expected);
        }
    }

    // The slot-selected reasoning effort rides the request options and the
    // durable record; an absent selection leaves both untouched.
    #[test]
    fn execute_carries_the_slot_reasoning_selection() {
        let trace = trace();
        let mut stream = FakeStream::new(Arc::clone(&trace), title_route());
        stream.route.reasoning_effort = Some(fr_wire::ReasoningEffortId::new("low".to_owned()));
        stream
            .script
            .push_back(step(text_then_finish("T", stop_finish()), true));
        let log = VecLog {
            records: Mutex::new(Vec::new()),
            trace: Arc::clone(&trace),
        };
        let response = run(&mut stream, &log, &config(), &prepared("IN")).expect("runs");
        assert_eq!(response.finish, TitleFinish::Stop);
        assert_eq!(
            log.records()[0].1.get("reasoningEffort"),
            Some(&serde_json::json!("low"))
        );
        assert_eq!(
            stream.begins[0].get("reasoningEffort"),
            Some(&serde_json::json!("low"))
        );
    }
}
