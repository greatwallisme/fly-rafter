// Rust guideline compliant 2026-10-27
//! The loop driver body (dsh `agent.ts` `ReactLoopAgent` port).
//!
//! One [`LoopDriver`] owns one session's turn/step control flow. The
//! public entry (`send` and friends, dsh's four entries plus `cancel`)
//! arrive as queued mailbox commands applied by the driver itself — the
//! durable application points (inbox splice, abort latch) live loop-side
//! under Q79-A, unlike dsh's synchronous caller-thread mutations.
//!
//! Every dsh `throwIfAborted` site becomes one `LoopDriver::poll` mailbox
//! poll: drain and apply commands, fold an observed shutdown into a
//! disposed cancel, then surface a latched cause as
//! [`DriverError::Aborted`]. LLM streams consume through the Q84-B2
//! generation face (`begin`, notification wake, non-blocking `drain`);
//! dispatched tool calls settle the same way (decision 46's slow-work
//! invariant applied to the tools face). The seams themselves
//! (`SessionReads`, `SystemPromptFace`, `LlmFace`, `ToolsFace`) are the
//! Q81-A loop-side consumer wrappers, driven in tests by doubles until
//! the real services attach in Phases 14/15/18.
//!
//! Structurally absent dsh faces, each documented where it would have
//! appeared: `deepFreeze`/`WeakSet` request freezing (Rust value
//! semantics already make the derived request immutable),
//! `activityDone`/`whenIdle` awaiting (decision 46 rebuilds it as the
//! `agent/status` event plus the non-blocking status query), and the
//! initiator scope (initiator attribution travels explicitly in
//! payloads).

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fr_llm::adapter::{GenerateOptions, LlmCallConfig, RequestMessage, ResolvedModelInfo};
use fr_llm::error::LlmError;
use fr_llm::retry_policy::RetryPolicy;
use fr_session::repair::{OpenTurnCloseCause, ToolCallRecovery};
use fr_session::session::canonical_header;
use fr_wire::call_config::{
    AdapterDefaults, CallConfig, CallControls, FinishReason, FinishReasonKind, SystemPromptUpdate,
    ToolHistory, ToolSchema,
};
use fr_wire::event::{
    AppendOp, AssistantAttemptData, AssistantMessageData, CancelCause, DeveloperMessageData,
    EpochHeader, RequestContextData, RequestHeaderData, RequestHeaderReason, SessionEvent,
    SessionEventData, StepBoundsData, SurfaceOp, SystemMessageData, ToolCallData, ToolResultData,
    ToolResultError, TurnEndData, TurnEndReason, TurnEndReasonKind, TurnStartData, event_type,
};
use fr_wire::ids::{MessageId, SessionId, ToolCallId};
use fr_wire::message::{
    ContextSnapshotSection, KnownMessage, KnownMessageSource, Message, MessageSource,
};
use fr_wire::stream::StreamChunk;
use fr_wire::{ContentBlock, KnownContentBlock, RawObject, SessionSeq, TrueOnly};

use crate::agent_events::{
    AgentEvents, AssistantStreamPayload, EVENT_PRE_STEP, EVENT_REQUEST_ERROR, ErrorPayload,
    PreStepDecision, PreStepEventPayload, PreStepPayload, RequestErrorEventPayload,
    RequestErrorPayload, RequestPayload, TurnStoppingPayload,
};
use crate::assistant_stream::{
    AssistantStreamAttempt, FrameSink, RevisionAllocator, SettlementType,
};
use crate::inbox::InboxTarget;
use crate::loop_inbox::{InboxError, LoopInbox};
use crate::outbound::{SERIAL_MODE, WATERFALL_MODE};
use crate::phase::{AbortLatch, Phase, PhaseMachine};
use crate::plugin_shell::{InboundCommand, InboxMutateAction, RetryWait, SessionMailbox};
use crate::runtime_context::{
    RuntimeContextProjection, SystemPromptDecisionInput, SystemPromptNode, project_system_prompt,
};
use crate::session_client::{SessionClient, SessionClientError};
use crate::turn_boundary::fold_turn_boundary;

/// The loop's declared agent route (dsh `AgentOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentOptions {
    /// The provider route key; empty means "not declared".
    pub provider: Option<String>,
    /// The model id; empty means "not declared".
    pub model: Option<String>,
    /// The adapter-owned reasoning effort for the exact model.
    pub reasoning_effort: Option<fr_wire::ReasoningEffortId>,
    /// The per-request output cap.
    pub max_tokens: Option<u64>,
}

/// The restored log the driver folds at construction (dsh reads the
/// projections' persisted state through the session service).
#[derive(Debug)]
pub struct RestoreView {
    /// The full event log, oldest first.
    pub events: Vec<SessionEvent>,
    /// The seqs currently on the ordered surface.
    pub surface: HashSet<SessionSeq>,
}

/// The loop-side read face over the session service (Q81-A): the wire
/// shapes the future service extension serves.
///
/// Every read crosses the plugin boundary because the session service
/// owns the authoritative folds — a loop-local fold would miss other
/// writers (compaction replacements in particular).
///
/// Every method is fallible: the service can be temporarily unavailable,
/// and the dsh face (`session.requestHeader()` and friends) throws in
/// exactly that case. The driver contains a read failure at the turn
/// boundary (the `step`/`turn_body` error arm emits `agent/error` and
/// appends `turn/end { reason: error }`), so an unavailable service ends
/// one turn — never the session, and never the driver thread.
pub trait SessionReads: Send {
    /// The committed log and surface for restore folding.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal (the driver constructor
    /// maps it to the create/resume arm's failure).
    fn restore(&mut self) -> Result<RestoreView, SessionClientError>;
    /// The `request/header` fold in force (dsh `session.requestHeader()`).
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn request_header(&mut self) -> Result<Option<EpochHeader>, SessionClientError>;
    /// The last `request/context` data (dsh `session.requestContext()`).
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn request_context(&mut self) -> Result<Option<RequestContextData>, SessionClientError>;
    /// The surface message projection (dsh `session.deriveMessages()`).
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn derive_messages(&mut self) -> Result<Vec<Message>, SessionClientError>;
    /// The session-folded tool declaration history.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn tool_history(&mut self) -> Result<ToolHistory, SessionClientError>;
    /// The surface content generation counter.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn surface_generation(&mut self) -> Result<u64, SessionClientError>;
    /// The `system/message` surface nodes in surface order, as the
    /// system-prompt projection reads them.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn system_prompt_nodes(&mut self) -> Result<Vec<SystemPromptNode>, SessionClientError>;
}

/// One system-prompt assembly (dsh `PromptAssembly` reduced to the faces
/// the driver consumes: the rendered prompt, the context sections with
/// their joined text, and the assembled tool schemas).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptAssembly {
    /// The rendered prompt (dsh `renderPrompt(assembly)`), stable for the
    /// step's whole retry loop.
    pub rendered_prompt: String,
    /// The rendered context sections (dsh `renderContextSections`).
    pub context_sections: Vec<ContextSnapshotSection>,
    /// The joined context text (dsh `joinContextSections(sections)`).
    pub joined_sections: String,
    /// The assembled tool schemas.
    pub tools: Vec<ToolSchema>,
}

/// The loop-side system-prompt face (Q81-A; the real crate is Phase 15).
pub trait SystemPromptFace: Send {
    /// Assembles the prompt for one step boundary (dsh
    /// `systemPrompt.assemble`).
    ///
    /// # Errors
    ///
    /// Returns the assembly failure text.
    fn assemble(&mut self) -> Result<PromptAssembly, String>;
    /// Re-reads the volatile context sections for one attempt (dsh
    /// `systemPrompt.refreshContext`).
    ///
    /// # Errors
    ///
    /// Returns the refresh failure text.
    fn refresh_context(&mut self, assembly: &PromptAssembly) -> Result<PromptAssembly, String>;
}

/// The loop-side workspace-instructions bridge (Q88-A): one compose
/// call per step boundary (dsh `agent-instructions`).
///
/// Each call receives the claimed batch, the pending instruction
/// projection, the fs-tool touch list, and the session surface, and
/// returns the desired instruction message (dsh `compose`,
/// agent-instructions/src/index.ts:110-244).
///
/// Present exactly when the `'system-prompt'` service is wired into the
/// assembly (dsh mounts the plugin unconditionally; a providerless
/// filesystem makes `compose` a no-op — the fr seam injection carries the
/// same judgment).
pub trait InstructionsBridge: Send {
    /// Composes the desired workspace-instruction user message, or none
    /// when nothing is due (dsh `compose` returning `undefined`).
    ///
    /// # Errors
    ///
    /// Returns the compose failure text.
    fn compose(
        &mut self,
        next_id: &dyn Fn() -> MessageId,
        claimed: &[Message],
        pending: &[Message],
        touched: &[String],
        surface: &[Message],
    ) -> Result<Option<Message>, String>;
}

/// The loop-side skills pre-step bridge (16f batch 2): one
/// catalog+gesture transform per step boundary (dsh tool-skill's
/// `agent/pre-step` listeners, composed).
///
/// Present exactly when the `'skills'` service is wired into the
/// assembly. The driver calls it only on an `Enter` waterfall decision
/// (dsh both listeners early-return a `reject` untouched), after the
/// runtime-context tail and before the workspace-instructions fold —
/// the skill injections land last in the batch, right before the
/// instructions insert.
pub trait SkillPreStep: Send {
    /// Transforms one step batch (dsh the catalog pass then the gesture
    /// pass).
    ///
    /// # Errors
    ///
    /// Returns the transform's refusal family text (the driver fails
    /// the step boundary like the dsh listener throw).
    fn pre_step(&mut self, session: &str, messages: Vec<Message>) -> Result<Vec<Message>, String>;
}

/// The driver-visible facts of one prepared call (dsh `PreparedLlmCall`
/// minus the stream closure, which the B2 face carries by generation id).
#[derive(Debug, Clone)]
pub struct PreparedCall {
    /// The service-minted binding id `begin` references (the in-process
    /// stubs carry none).
    pub prepared_id: Option<String>,
    /// The frozen config this generation was prepared with.
    pub config: LlmCallConfig,
    /// The exact-route model metadata (context window, prompt and tool
    /// update handling).
    pub model: ResolvedModelInfo,
    /// The adapter-materialized default flags, when the route supplied any.
    pub adapter_defaults: Option<AdapterDefaults>,
    /// The provider-owned retry policy bound to the route.
    pub retry_policy: Option<RetryPolicy>,
}

/// One drained batch of a generation's FIFO buffer (Q84-B2).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrainedGeneration {
    /// The buffered chunks, in delivery order.
    pub chunks: Vec<StreamChunk>,
    /// Whether the terminal settlement was delivered (the stream ended).
    pub done: bool,
}

/// The loop-side LLM face (Q84-B2): `prepare_call` mirrors dsh
/// `llm.prepareCall`; the generation trio is the notification-and-pull
/// stream consumption.
///
/// Every method is a fast-path memory operation — the network flow
/// lives on the provider's worker threads.
pub trait LlmFace: Send {
    /// Resolves the route and binds one adapter generation (dsh
    /// `llm.prepareCall`).
    ///
    /// # Errors
    ///
    /// Returns the [`LlmError`] the runtime raised (including
    /// `NO_ADAPTER` for unregistered routes).
    fn prepare_call(&mut self, config: &LlmCallConfig) -> Result<PreparedCall, LlmError>;
    /// Starts one generation and returns its id; chunk-ready
    /// notifications for that id wake the driver (dsh
    /// `preparedCall.stream(request) ?? llm.stream(request)`).
    ///
    /// # Errors
    ///
    /// Returns the generation-start failure.
    fn begin(
        &mut self,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
    ) -> Result<String, LlmError>;
    /// Non-blockingly pulls one batch from the generation's buffer.
    ///
    /// # Errors
    ///
    /// Returns the drain failure.
    fn drain(&mut self, generation: &str) -> Result<DrainedGeneration, LlmError>;
    /// Flags the generation cancelled (best effort; the worker settles
    /// asynchronously per the dsh caller-abort semantics).
    ///
    /// # Errors
    ///
    /// Returns the abort-flag failure.
    fn abort(&mut self, generation: &str) -> Result<(), LlmError>;
    /// Discards one generation the driver has given up on: the settlement
    /// below already derives from the delivered prefix, so no terminal
    /// batch is coming. The dsh reference needs no such verb — its stream
    /// dies with the caller's reference — while the fr hub owns the buffer
    /// and must be told.
    ///
    /// # Errors
    ///
    /// Returns the release failure.
    fn release(&mut self, generation: &str) -> Result<(), LlmError>;
}

/// One scheduled tool call as the tools face sees it (dsh
/// `ToolExecutionInput`).
///
/// The initiator travels explicitly in payloads under decision 46, and
/// the abort reach is the settle/abort face of the real tools fabric.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExecution {
    /// The provider-issued call id.
    pub call_id: ToolCallId,
    /// The requested tool name.
    pub name: String,
    /// Parsed arguments: an object, or the raw text when it was not
    /// valid JSON (dsh `parseArguments`).
    pub arguments: serde_json::Value,
    /// The model route the call executes under (the dsh request-header
    /// config twin; the MCP image-admission gate reads it).
    pub route: Option<fr_tools::types::ToolRoute>,
}

/// The live concurrency mode of one tool (dsh `executionMode`): parallel
/// calls share a bounded pool, everything else is an exclusive barrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolExecutionMode {
    /// Safe to overlap with other parallel calls.
    Parallel,
    /// Runs alone; a single-call barrier.
    Exclusive,
}

/// One committed tool result (dsh `ToolExecutionResult`).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolExecutionResult {
    /// The model-facing result content.
    pub content: Vec<ContentBlock>,
    /// Whether the invocation failed.
    pub is_error: bool,
    /// The failure identity recorded outside the model content.
    pub error: Option<ToolResultError>,
    /// Tool-private presentation payload for replay.
    pub meta: Option<serde_json::Value>,
    /// Context messages accepted into the next step boundary's inbox.
    pub additional_contexts: Vec<Message>,
    /// Whether this result concludes the turn.
    pub concludes_turn: bool,
}

/// One prepared dispatch path (dsh the `prepare` ruling).
#[derive(Debug, Clone, PartialEq)]
pub enum ToolPrepared {
    /// Run through the scheduler; the outcome settles asynchronously.
    Dispatch {
        /// The (possibly transformed) execution input.
        exec: ToolExecution,
    },
    /// Settled at prepare; requires finalize before commit.
    PostResult {
        /// The execution input.
        exec: ToolExecution,
        /// The prepared result.
        result: ToolExecutionResult,
    },
    /// Settled at prepare; commits directly.
    FinalResult {
        /// The execution input.
        exec: ToolExecution,
        /// The prepared result.
        result: ToolExecutionResult,
    },
}

/// One settled dispatch (dsh the dispatch outcome).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSettlement {
    /// The dispatch's result.
    pub result: ToolExecutionResult,
    /// Whether the result still requires finalize (dsh
    /// `outcome.kind === 'post-result'`).
    pub needs_post: bool,
}

/// The loop-side tools face (Q81-A; the interface shape pinned here for
/// Phase 14): fast-path enqueue plus settle polling, mirroring the B2
/// pattern the decision-46 slow-work invariant prescribes.
pub trait ToolsFace: Send {
    /// The live concurrency mode of one call.
    fn execution_mode(&mut self, exec: &ToolExecution) -> ToolExecutionMode;
    /// Prepares one call (dsh `TOOL_RUNTIME_SCHEDULER.prepare`).
    ///
    /// # Errors
    ///
    /// Returns the scheduler failure text.
    fn prepare(&mut self, exec: &ToolExecution) -> Result<ToolPrepared, String>;
    /// Enqueues one dispatch; the outcome arrives later through
    /// [`ToolsFace::settled`] after a tool-settle notification wakes the
    /// driver.
    ///
    /// # Errors
    ///
    /// Returns the scheduler failure text.
    fn dispatch(&mut self, exec: &ToolExecution) -> Result<(), String>;
    /// Takes the settlements that have arrived, in settle order.
    ///
    /// # Errors
    ///
    /// Returns the settle-pull transport or decode failure. The driver
    /// surfaces it through the step error arm (the turn fails visibly,
    /// the session survives) instead of parking with no error surface —
    /// silently returning an empty pull would hang the loop.
    fn settled(&mut self) -> Result<Vec<(ToolCallId, ToolSettlement)>, String>;
    /// Finalizes one post-result settlement (dsh
    /// `TOOL_RUNTIME_SCHEDULER.finalize`).
    ///
    /// # Errors
    ///
    /// Returns the scheduler failure text.
    fn finalize(
        &mut self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, String>;
    /// Synchronously finishes one settlement (dsh
    /// `TOOL_RUNTIME_SCHEDULER.finish`).
    ///
    /// # Errors
    ///
    /// Returns the finish transport, decode, or bookkeeping failure
    /// text.
    fn finish(
        &mut self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, String>;
    /// Aborts the registry caller signal of every currently in-flight call
    /// (the loop-side cancellation propagation; default no-op for doubles).
    fn cancel_in_flight(&mut self) {}
}

/// One failure traveling through the driver's control flow.
#[derive(Debug)]
pub enum DriverError {
    /// A cancel latched at a poll point (the dsh abort throw).
    Aborted(CancelCause),
    /// A durable append failed.
    Session(SessionClientError),
    /// An inbox mutation failed.
    Inbox(InboxError),
    /// A structured LLM failure.
    Llm(LlmError),
    /// A system-prompt seam failure.
    Prompt(String),
    /// A skills pre-step seam failure (the 16f batch-2 service band;
    /// the dsh pre-step listener throw).
    Skills(String),
    /// A tools seam failure.
    Tool(String),
    /// A turn-stopping listener failed (dsh serial rejection).
    Listener(Box<dyn Error + Send + Sync>),
    /// A stream settlement's durable append failed after the stream
    /// itself failed (dsh `AggregateError` 'Assistant stream failed and
    /// its durable settlement was rejected').
    Settlement {
        /// The failure that ended the stream.
        source: Box<Self>,
        /// The failure that rejected the settlement.
        settlement: Box<Self>,
    },
    /// A step failed and its recovery results could not be recorded (dsh
    /// `AggregateError` 'Step failed and its pending tool results could
    /// not be recorded').
    StepRecovery {
        /// The step failure.
        step: Box<Self>,
        /// The recovery-append failure.
        recovery: Box<Self>,
    },
    /// A kernel event dispatch failed (the dsh waterfall listener-throw
    /// face: a chain listener's rejection propagates to the dispatcher,
    /// which the dsh step body surfaces as its thrown error).
    Dispatch(String),
    /// Any other failure (verbatim dsh error texts live here).
    Text(String),
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aborted(cause) => write!(f, "agent loop cancelled: {cause:?}"),
            Self::Session(error) => write!(f, "{error}"),
            Self::Inbox(error) => write!(f, "{error}"),
            Self::Llm(error) => write!(f, "{error}"),
            Self::Prompt(text)
            | Self::Skills(text)
            | Self::Tool(text)
            | Self::Dispatch(text)
            | Self::Text(text) => f.write_str(text),
            Self::Listener(error) => write!(f, "{error}"),
            Self::Settlement { .. } => {
                f.write_str("Assistant stream failed and its durable settlement was rejected")
            }
            Self::StepRecovery { .. } => {
                f.write_str("Step failed and its pending tool results could not be recorded")
            }
        }
    }
}

impl Error for DriverError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Session(error) => Some(error),
            Self::Inbox(error) => Some(error),
            Self::Llm(error) => Some(error),
            Self::Listener(error) => Some(error.as_ref()),
            Self::Settlement { source, .. } | Self::StepRecovery { step: source, .. } => {
                Some(source.as_ref())
            }
            Self::Aborted(_)
            | Self::Prompt(_)
            | Self::Skills(_)
            | Self::Tool(_)
            | Self::Dispatch(_)
            | Self::Text(_) => None,
        }
    }
}

impl From<SessionClientError> for DriverError {
    fn from(error: SessionClientError) -> Self {
        Self::Session(error)
    }
}

impl From<InboxError> for DriverError {
    fn from(error: InboxError) -> Self {
        Self::Inbox(error)
    }
}

/// Rebuilds the [`LlmError`] a failed finish throws (dsh `new
/// LlmError(message, code, failure)`): the failure already passed the
/// constructor's validation when the adapter produced it.
pub(crate) fn llm_error(failure: &fr_wire::Failure) -> LlmError {
    LlmError::try_new(
        &failure.message,
        &failure.code,
        failure.status,
        failure.provider_retry_after_ms,
        failure
            .request_id
            .as_ref()
            .map(fr_wire::ProviderRequestId::as_str),
        failure.offload_images,
    )
    .expect("a stream failure re-passes the constructor validation it was born under")
}

/// Joins one error's display chain with `": "` (dsh `errorChain`).
fn error_chain(error: &dyn Error) -> String {
    let mut parts = vec![error.to_string()];
    let mut source = error.source();
    while let Some(error) = source {
        parts.push(error.to_string());
        source = error.source();
    }
    parts.join(": ")
}

/// The structured turn-end failure for one driver error (dsh turn catch:
/// an `LlmError` keeps its facts, anything else flattens under `UNKNOWN`).
fn turn_failure(error: &DriverError) -> fr_wire::Failure {
    match error {
        DriverError::Llm(llm) => llm.failure().clone(),
        other => fr_wire::Failure {
            message: error_chain(other),
            code: "UNKNOWN".to_owned(),
            status: None,
            provider_retry_after_ms: None,
            request_id: None,
            offload_images: None,
        },
    }
}

/// The step-end reasons a step can return (dsh `StepEndReason`).
type StepEndReason = TurnEndReasonKind;

/// One pre-step ruling with its assembly (dsh `PreparedStep`).
enum PreparedStep {
    /// The input was refused; the turn ends blocked.
    Reject,
    /// The step runs with this batch.
    Enter(EnterStep),
}

/// One attempt's admission decision inputs (dsh the system-prompt
/// project and context-admission parameters).
struct AdmissionInputs<'a> {
    rendered_prompt: &'a str,
    context: Option<&'a Message>,
    in_history: bool,
    starts_series: bool,
    first_attempt: bool,
    turn: u64,
    step: u64,
}

/// One `build_request` call's assembled inputs (the driver owns the mutable
/// state separately so the helper does not take eight arguments).
#[derive(Clone, Copy)]
struct RequestBuild<'a> {
    config: &'a LlmCallConfig,
    prepared: Option<&'a PreparedCall>,
    tools: &'a [ToolSchema],
    turn: u64,
    step: u64,
    starts_request_series: bool,
    baseline: Option<&'a EpochHeader>,
}

/// The enter ruling's payload.
struct EnterStep {
    messages: Vec<Message>,
    starts_request_series: bool,
    assembly: PromptAssembly,
}

/// How one `turn()` invocation ended for the outer loop (dsh `return
/// false` inside the try versus reaching the epilogue after a break).
enum TurnFlow {
    /// An early `return false`: the epilogue is skipped.
    EarlyFalse,
    /// The while loop broke: the epilogue decides whether to continue.
    Epilogue,
}

/// One scheduler group outcome (dsh `GroupOutcome`).
#[derive(Debug)]
struct GroupOutcome {
    consumed: usize,
    aborted: bool,
    concluded: bool,
}

/// One settled slot awaiting model-order finalization (dsh `Slot`).
struct ToolSlot {
    exec: ToolExecution,
    result: ToolExecutionResult,
    needs_post: bool,
}

/// The mutable scheduler state of one group (dsh runGroup locals).
struct GroupState {
    slots: Vec<Option<ToolSlot>>,
    call_seqs: Vec<Option<SessionSeq>>,
    in_flight: Vec<usize>,
    next_to_start: usize,
    committed: usize,
    started: usize,
    aborted: bool,
    cancelled: bool,
    concluded: bool,
}

/// One planned tool call (dsh `PlannedCall`).
struct PlannedCall {
    id: ToolCallId,
    name: String,
    raw_arguments: String,
    /// The model route the call executes under.
    route: Option<fr_tools::types::ToolRoute>,
}

impl PlannedCall {
    fn exec(&self) -> ToolExecution {
        ToolExecution {
            call_id: self.id.clone(),
            name: self.name.clone(),
            arguments: parse_arguments(&self.raw_arguments),
            route: self.route.clone(),
        }
    }
}

/// Parses model arguments, preserving invalid JSON as text and mapping
/// empty input to `{}` (dsh `parseArguments`).
fn parse_arguments(raw: &str) -> serde_json::Value {
    if raw.is_empty() {
        return serde_json::json!({});
    }
    serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()))
}

/// Removes adapter-derived values before plugins propose the next
/// request config (dsh `requestProposal`).
fn request_proposal(header: &EpochHeader) -> LlmCallConfig {
    let mut config = from_wire_config(&header.config);
    if let Some(defaults) = &header.adapter_defaults {
        if defaults.reasoning_effort.is_some() {
            config.controls.reasoning_effort = None;
        }
        if defaults.max_tokens.is_some() {
            config.controls.max_tokens = None;
        }
    }
    config
}

fn to_wire_config(config: &LlmCallConfig) -> CallConfig {
    CallConfig {
        provider: config.provider.clone(),
        model: config.model.clone(),
        controls: config.controls.clone(),
    }
}

fn from_wire_config(config: &CallConfig) -> LlmCallConfig {
    LlmCallConfig {
        provider: config.provider.clone(),
        model: config.model.clone(),
        controls: config.controls.clone(),
        agent_loop: false,
    }
}

/// The stable machine-routing code for a call cancelled before dispatch
/// (dsh-tools `TOOL_ABORTED_BEFORE_DISPATCH`).
pub const TOOL_ABORTED_BEFORE_DISPATCH: &str = "TOOL_ABORTED_BEFORE_DISPATCH";

/// The injected seams and clocks one driver consumes (Q81-A doubles in
/// tests; the real services attach in Phases 14/15/18).
pub struct DriverDeps {
    /// The session read face.
    pub reads: Box<dyn SessionReads>,
    /// The system-prompt face.
    pub prompt: Box<dyn SystemPromptFace>,
    /// The LLM generation face.
    pub llm: Box<dyn LlmFace>,
    /// The tools scheduling face.
    pub tools: Box<dyn ToolsFace>,
    /// The workspace-instructions bridge, when the assembly wires the
    /// `'system-prompt'` service (dsh mounts `agent-instructions`; absent
    /// here means the compose endpoint is not wired).
    pub instructions: Option<Box<dyn InstructionsBridge>>,
    /// The skills pre-step bridge, when the assembly wires the
    /// `'skills'` service (dsh mounts `tool-skill`; absent here means
    /// the catalog+gesture transform is not wired).
    pub skills: Option<Box<dyn SkillPreStep>>,
    /// The wall clock for stream chunk timestamps.
    pub clock: Box<dyn Fn() -> i64 + Send>,
    /// The stable identity source for created messages.
    pub next_id: Box<dyn Fn() -> MessageId + Send>,
    /// The volatile parallel-tool-call pool window (read per group).
    pub max_parallel_tool_calls: Box<dyn Fn() -> usize + Send>,
    /// Emits the `agent/user-admitted` notification (Q102′A) when an
    /// admitted step batch carries a user-source message; the argument
    /// is the session's agent id, the same value tool calls carry (the
    /// repeat-reminder guard keys its chains on it). The assembly wires
    /// this to the outbound `emit` copy the loop thread owns.
    pub emit_user_admitted: Box<dyn Fn(&str) + Send>,
}

impl fmt::Debug for DriverDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The injected seams are not debug-printable.
        f.debug_struct("DriverDeps").finish_non_exhaustive()
    }
}

/// The one-session loop driver. Construct through [`LoopDriver::new`]
/// (which restores the durable state), then hand it to a thread running
/// [`LoopDriver::run`].
pub struct LoopDriver {
    session_id: SessionId,
    options: AgentOptions,
    mailbox: Arc<SessionMailbox>,
    machine: PhaseMachine,
    events: Arc<AgentEvents>,
    client: SessionClient,
    inbox: LoopInbox,
    runtime_context: RuntimeContextProjection,
    reads: Box<dyn SessionReads>,
    prompt: Box<dyn SystemPromptFace>,
    llm: Box<dyn LlmFace>,
    tools: Box<dyn ToolsFace>,
    instructions: Option<Box<dyn InstructionsBridge>>,
    /// The skills pre-step bridge (the `'skills'` service seam; absent
    /// = the transform is not wired).
    skills: Option<Box<dyn SkillPreStep>>,
    /// Paths the fs tools touched since the last compose (dsh
    /// `executionTouches` collapsed into the pre-step call; the
    /// asynchronous projection tail is a structural absence under the
    /// single-threaded loop — the next pre-step recomposes over the same
    /// paths either way).
    touched_paths: Vec<String>,
    clock: Box<dyn Fn() -> i64 + Send>,
    next_id: Box<dyn Fn() -> MessageId + Send>,
    max_parallel_tool_calls: Box<dyn Fn() -> usize + Send>,
    emit_user_admitted: Box<dyn Fn(&str) + Send>,
    request_header_logged: bool,
    request_surface_generation: u64,
    assistant_attempt_counter: u64,
    assistant_stream_revision: Arc<AtomicU64>,
    /// The session's log seq at the last committed append (the Q4B
    /// `agent/error` `seq` fact: the consumer's `atOffset` at the failure
    /// moment; restored from the log tail, advanced by every commit).
    last_seq: u64,
    /// The step-scoped tool recovery (dsh registers a `session/event`
    /// observer around each step; the driver observes its own committed
    /// appends at the same boundary).
    step_recovery: Option<ToolCallRecovery>,
    /// Whether a woken driver must run its kick (the in-thread stand-in
    /// for dsh `wakeDriver`'s async spawn).
    kick_pending: bool,
    /// The current attempt's model route (set per request in `step`;
    /// the tool executions stamp it so wire consumers like the MCP
    /// image-admission gate can resolve the route, the dsh
    /// request-header config twin).
    current_route: Option<fr_tools::types::ToolRoute>,
}

impl fmt::Debug for LoopDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The injected seams are not debug-printable; the identity and
        // request faces carry the useful state.
        f.debug_struct("LoopDriver")
            .field("session_id", &self.session_id)
            .field("options", &self.options)
            .field("machine", &self.machine)
            .field("request_header_logged", &self.request_header_logged)
            .field(
                "request_surface_generation",
                &self.request_surface_generation,
            )
            .field("assistant_attempt_counter", &self.assistant_attempt_counter)
            .field("kick_pending", &self.kick_pending)
            .finish_non_exhaustive()
    }
}

impl LoopDriver {
    /// Restores the driver over the session's committed log: turn
    /// boundary, inbox, and runtime-context retention all fold from the
    /// same events the live mutations write.
    ///
    /// # Errors
    ///
    /// Returns the first restore fold failure.
    pub fn new(
        session_id: &str,
        options: AgentOptions,
        mailbox: Arc<SessionMailbox>,
        events: Arc<AgentEvents>,
        mut deps: DriverDeps,
    ) -> Result<Self, DriverError> {
        let view = deps.reads.restore().map_err(DriverError::Session)?;
        let mut boundary = crate::turn_boundary::init();
        for event in &view.events {
            boundary = fold_turn_boundary(boundary, event);
        }
        let session_id = SessionId::new(session_id.to_owned());
        // Publish the declared route (the dsh `agent.options` face; the
        // query route fields are the summarizer's third target fallback)
        // and seed the live-update cell the M3 ACP `SET_OPTIONS` face
        // mutates.
        mailbox.set_route(options.provider.clone(), options.model.clone());
        mailbox.set_declared_options(options.clone());
        let client = SessionClient::new(mailbox.outbound(), session_id.as_str());
        let mut inbox = LoopInbox::restored(client.clone(), Arc::clone(&events), &view.events)?;
        inbox.set_pending_sink(mailbox.pending_inbox_handle());
        let runtime_context =
            RuntimeContextProjection::restore(view.events.iter().rev(), &view.surface);
        let request_surface_generation = deps
            .reads
            .surface_generation()
            .map_err(DriverError::Session)?;
        let last_seq = view.events.last().map_or(0, |event| event.seq.get());
        let machine = PhaseMachine::new(
            session_id.as_str(),
            Phase::Idle {
                last_turn: boundary.last_turn,
            },
            Arc::clone(&events),
            mailbox.status_cell(),
        );
        let DriverDeps {
            reads,
            prompt,
            llm,
            tools,
            instructions,
            skills,
            clock,
            next_id,
            max_parallel_tool_calls,
            emit_user_admitted,
        } = deps;
        // The config contract (`dsh maxParallelToolCalls` zod `min(1)`,
        // agent-loop/src/index.ts:346) holds at construction too: reject
        // a zero cap loudly here, where the assembling face can map it,
        // instead of discovering it as a silent no-progress group later.
        if (max_parallel_tool_calls)() == 0 {
            return Err(DriverError::Text(
                "max-parallel-tool-calls must be at least 1".to_owned(),
            ));
        }
        Ok(Self {
            session_id,
            options,
            mailbox,
            machine,
            events,
            client,
            inbox,
            runtime_context,
            reads,
            prompt,
            llm,
            tools,
            instructions,
            skills,
            touched_paths: Vec::new(),
            clock,
            next_id,
            max_parallel_tool_calls,
            emit_user_admitted,
            request_header_logged: false,
            request_surface_generation,
            assistant_attempt_counter: 0,
            assistant_stream_revision: Arc::new(AtomicU64::new(0)),
            last_seq,
            step_recovery: None,
            kick_pending: false,
            current_route: None,
        })
    }

    /// The drive loop (the thread body): park, apply queued commands,
    /// and run woken kicks until shutdown. A kick's convergence can
    /// re-request a wake, so the inner loop drains the flag before
    /// parking again.
    ///
    /// # Panics
    ///
    /// Panics if a mailbox lock is poisoned (a holder panicked).
    pub fn run(&mut self) {
        loop {
            self.events.flush_stream_mirror();
            self.mailbox.wait_idle();
            if self.mailbox.is_shutdown() {
                return;
            }
            // An idle driver consumes no notifications; absorbing the
            // wake here keeps the next step's first park honest (Q84-B2
            // loss is harmless).
            self.mailbox.absorb_wake();
            self.sync_window();
            self.apply_commands();
            while self.kick_pending {
                self.kick_pending = false;
                self.kick();
                if self.mailbox.is_shutdown() {
                    return;
                }
            }
        }
    }

    /// Runs one structured job under the maintenance phase (dsh
    /// `runMaintenance`): new steps refuse while it runs, and a wake
    /// latched during the job replays once it converges. The job runs on
    /// the driver's own thread, so a cancel queued mid-job lands at its
    /// completion — the dsh synchronous signal face is structurally gone
    /// (Q79-A) and the latch the job observes stays live for future
    /// arms.
    ///
    /// # Errors
    ///
    /// Returns the job's failure, or the active-work rejection when the
    /// loop is not idle.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn run_maintenance<T>(
        &mut self,
        job: impl FnOnce(&AbortLatch) -> Result<T, DriverError>,
    ) -> Result<T, DriverError> {
        if !matches!(self.machine.phase(), Phase::Idle { .. }) {
            return Err(DriverError::Text(format!(
                "agent \"{}\" already has active work",
                self.session_id
            )));
        }
        // The window marker is the single maintenance fact both forms
        // share: an open remote window means a remote job owns the loop,
        // and this in-process form must refuse just like the wire face.
        if self.mailbox.window_active() {
            return Err(DriverError::Text(format!(
                "agent \"{}\" already has active work",
                self.session_id
            )));
        }
        let Phase::Idle { last_turn } = *self.machine.phase() else {
            unreachable!("the idle check above holds");
        };
        // Register a local window so a concurrent wire `begin` (and the
        // poll/end faces) sees this job as the active maintenance; the
        // token is never observed outside this call.
        let token = self
            .mailbox
            .maintenance_begin(self.session_id.as_str())
            .expect("the idle checks above hold");
        self.machine.commit(Phase::Maintenance {
            abort: AbortLatch::new(),
            last_turn,
            wake_requested: false,
        });
        // The entry doubles as a command application point: a wake queued
        // before the job latches behind the maintenance phase exactly as
        // dsh's synchronous send would.
        self.apply_commands();
        let result = {
            let Phase::Maintenance { abort, .. } = self.machine.phase_mut() else {
                unreachable!("committed above");
            };
            job(abort)
        };
        let (cause, wake_requested, last_turn) = match self.machine.phase() {
            Phase::Maintenance {
                abort,
                last_turn,
                wake_requested,
            } => (abort.aborted_cause().cloned(), *wake_requested, *last_turn),
            _ => unreachable!("the job cannot leave the maintenance phase"),
        };
        let disposed = matches!(cause, Some(CancelCause::Disposed));
        if !disposed && wake_requested && self.inbox.has_pending() {
            self.machine.commit_handoff(Phase::Idle { last_turn });
            let _ = self.mailbox.maintenance_end(&token);
            self.wake_driver(false);
            return result;
        }
        self.machine.commit(Phase::Idle { last_turn });
        // Drop the local window; the phase is already converged, so the
        // convergence rider is not needed.
        let _ = self.mailbox.maintenance_end(&token);
        result
    }

    /// Applies every queued inbound command in enqueue order, one at a
    /// time: the popped command stays visible to the status query face
    /// until its durable effect commits (the mailbox's in-flight
    /// counter), so the whenIdle fence never sees scheduled work as
    /// drained mid-handoff (the settlement-notice teardown race). A
    /// failed durable application reports through the loop's failure
    /// face: dsh surfaces these throws to the synchronous caller, which
    /// the queued-application architecture structurally cannot (the
    /// entry already returned "queued").
    fn apply_commands(&mut self) {
        while let Some(command) = self.mailbox.pop_command() {
            self.apply_one_command(command);
            self.mailbox.command_applied();
        }
    }

    /// Applies one popped inbound command (the per-command body of
    /// [`Self::apply_commands`]).
    fn apply_one_command(&mut self, command: InboundCommand) {
        match command {
            InboundCommand::Input {
                target,
                message,
                wakeup,
            } => {
                let result = self.send(target, message, wakeup);
                if let Err(error) = result {
                    drop(self.throw_error(error));
                }
            }
            InboundCommand::Cancel { cause, keep_inbox } => {
                let result = self.cancel(cause, keep_inbox);
                if let Err(error) = result {
                    drop(self.throw_error(error));
                }
            }
            // The remote window's convergence rider: the window is
            // already closed shell-side; commit the idle phase and
            // replay a latched wake (the dsh `runMaintenance`
            // `finally`). A no-op when the phase never mirrored the
            // window (it closed before the driver parked again).
            InboundCommand::MaintenanceEnd => self.converge_maintenance(),
            // A queued-occurrence mutation (the dsh
            // `agent.inbox.replace` / `remove` closure face): the loop
            // thread owns the folded inbox, so the durable splice happens
            // here, not on the shell's caller.
            InboundCommand::Mutate { item_id, action } => {
                let result = self.mutate_inbox(&item_id, action);
                if let Err(error) = result {
                    drop(self.throw_error(error));
                }
            }
        }
    }

    /// Applies one queued-occurrence mutation to the folded inbox (the
    /// dsh `agent.inbox.replace` / `remove` closure face): an edit swaps
    /// the pending message's content, a remove drops it out of the queue.
    /// A stale id (already claimed or removed) is a no-op, matching the
    /// shell's `found` check winning the race.
    fn mutate_inbox(
        &mut self,
        item_id: &fr_wire::ids::MessageId,
        action: InboxMutateAction,
    ) -> Result<(), DriverError> {
        match action {
            InboxMutateAction::Edit { content } => {
                let Some(existing) = self.pending_message(item_id) else {
                    return Ok(());
                };
                self.inbox
                    .replace(item_id, rewrite_content(existing, &content))
                    .map_err(DriverError::Inbox)?;
            }
            InboxMutateAction::Remove => {
                self.inbox.remove(item_id).map_err(DriverError::Inbox)?;
            }
            InboxMutateAction::Steer => {
                let Some(existing) = self.pending_message(item_id).cloned() else {
                    return Ok(());
                };
                if self.machine.status() != crate::phase::AgentStatus::Running
                    || !self
                        .inbox
                        .next_turn()
                        .iter()
                        .any(|message| crate::inbox::message_id(message) == Some(item_id))
                {
                    return Ok(());
                }
                let events = self
                    .inbox
                    .steer(item_id, &existing)
                    .map_err(DriverError::Inbox)?;
                self.inbox.apply_committed(&events)?;
            }
        }
        Ok(())
    }

    /// The pending message the folded inbox holds for one id, if any.
    fn pending_message(&self, item_id: &fr_wire::ids::MessageId) -> Option<&Message> {
        self.inbox
            .next_turn()
            .iter()
            .chain(self.inbox.next_step().iter())
            .find(|message| crate::inbox::message_id(message) == Some(item_id))
    }

    /// Mirrors an open remote maintenance window into the driver's phase
    /// machine (the idle arm only): the window and the `Running` commit
    /// serialize on the shell's window marker, so a window opened during
    /// the begin/running race still lands the maintenance phase before
    /// any queued command applies.
    fn sync_window(&mut self) {
        if !self.mailbox.window_active() {
            return;
        }
        if let Phase::Idle { last_turn } = *self.machine.phase() {
            self.machine.commit(Phase::Maintenance {
                abort: AbortLatch::new(),
                last_turn,
                wake_requested: false,
            });
        }
    }

    /// Converges the maintenance phase (the dsh `runMaintenance`
    /// `finally`): commit idle, then replay a latched wake unless the
    /// window was disposed.
    fn converge_maintenance(&mut self) {
        let Phase::Maintenance {
            abort: ref latch,
            last_turn,
            wake_requested,
        } = *self.machine.phase()
        else {
            return;
        };
        let cause = latch.aborted_cause().cloned();
        let disposed = matches!(cause, Some(CancelCause::Disposed));
        if !disposed && wake_requested && self.inbox.has_pending() {
            self.machine.commit_handoff(Phase::Idle { last_turn });
            self.wake_driver(false);
            return;
        }
        self.machine.commit(Phase::Idle { last_turn });
    }

    /// Queues one input (dsh `send`): waking input that cannot join an
    /// aborted activity starts the next turn instead — classified
    /// before the insertion so a reentrant cancel from a splice observer
    /// cannot reclassify it.
    fn send(
        &mut self,
        target: InboxTarget,
        message: Message,
        wakeup: bool,
    ) -> Result<(), DriverError> {
        let waking_after_abort = wakeup && self.non_idle_aborted();
        let resolved = if waking_after_abort {
            InboxTarget::NextTurn
        } else {
            target
        };
        self.inbox
            .splice(resolved, i64::MAX, 0, vec![message])
            .map_err(DriverError::Inbox)?;
        if wakeup {
            self.wake_driver(waking_after_abort);
        }
        Ok(())
    }

    /// Requests cancellation (dsh `cancel`): without `keep_inbox` the
    /// pending input is durably cleared and a latched wake forgotten;
    /// a non-idle loop's latch takes the cause (first cause wins).
    fn cancel(&mut self, cause: CancelCause, keep_inbox: bool) -> Result<(), DriverError> {
        // The queued-cancel marker belongs to the command application, not
        // to the durable clear's outcome: a failed inbox clear must not leave
        // the automatic-compaction probe permanently cancelled.
        self.mailbox.clear_cancel_pending();
        if !keep_inbox {
            self.inbox.clear().map_err(DriverError::Inbox)?;
            self.set_wake_requested(false);
        }
        self.arm_latch(cause);
        // A cancel during a maintenance window arms the window's shared
        // abort flag (the dsh job signal's wire face): the remote job's
        // poll observes it and aborts its in-flight summarization. The
        // flag arms whether or not the driver has mirrored the window
        // into the phase machine yet.
        if self.mailbox.window_active() {
            self.mailbox.mark_window_aborted();
        }
        Ok(())
    }

    /// Starts one driver, or latches its wake behind maintenance or an
    /// aborted activity (dsh `wakeDriver`): disposal never latches, so
    /// a tearing down driver waits on no model turn. The idle arm opens
    /// the running phase under the transition mutex — the same
    /// serialization domain as `SessionMailbox::maintenance_begin`, so
    /// "mirror the window, then commit running" is atomic against
    /// "check the status, then open the window" and the two admission
    /// checks can never interleave into a running turn beside an open
    /// window.
    fn wake_driver(&mut self, wake_after_abort: bool) {
        // An owned clone: the closure borrows `self` mutably, so the
        // mailbox must not be reached through `self` inside the call.
        let mailbox = Arc::clone(&self.mailbox);
        mailbox.with_turn_transition(|| {
            // Mirror a fresh remote window before the idle arm runs, so a
            // send racing the window latches behind maintenance instead of
            // opening a running phase beside it.
            self.sync_window();
            if !matches!(self.machine.phase(), Phase::Idle { .. }) {
                let disposed = matches!(self.abort_cause(), Some(CancelCause::Disposed));
                let latching = matches!(self.machine.phase(), Phase::Maintenance { .. });
                if !disposed && (latching || wake_after_abort) {
                    self.set_wake_requested(true);
                }
                return;
            }
            self.kick_pending = true;
            let Phase::Idle { last_turn } = *self.machine.phase() else {
                unreachable!("the idle check above holds");
            };
            self.machine.commit(Phase::Running {
                abort: AbortLatch::new(),
                turn: last_turn,
                step: 0,
                wake_requested: false,
            });
        });
    }

    /// Runs turns until one ends without queued work (dsh `kick`):
    /// reported failures and cancellation are contained at this
    /// boundary; convergence replays a latched wake.
    fn kick(&mut self) {
        while matches!(self.turn(), Ok(true)) {}
        if let Phase::Running {
            turn,
            wake_requested,
            ..
        } = self.machine.phase()
        {
            let (turn, wake_requested) = (*turn, *wake_requested);
            if wake_requested && self.inbox.has_pending() {
                // The wake handoff: publish no transient Idle — the
                // queued turn re-enters Running immediately, so the
                // whenIdle mirror cannot settle between the turns (the
                // settlement-notice turn must run to its end).
                self.machine.commit_handoff(Phase::Idle { last_turn: turn });
                self.wake_driver(false);
                return;
            }
            self.machine.commit(Phase::Idle { last_turn: turn });
        }
    }

    /// One dsh `throwIfAborted` site: apply queued commands, fold an
    /// observed shutdown into a disposed cancel (the in-thread stand-in
    /// for dsh's factory-ownership abort), then surface a latched cause.
    fn poll(&mut self) -> Result<(), DriverError> {
        self.apply_commands();
        if self.mailbox.is_shutdown() {
            self.arm_latch(CancelCause::Disposed);
        }
        if let Some(cause) = self.abort_cause() {
            return Err(DriverError::Aborted(cause));
        }
        Ok(())
    }

    /// Reports one failure at its live boundary (dsh `throwError` emits
    /// then rethrows; the returned error is the rethrow).
    fn throw_error(&self, error: DriverError) -> DriverError {
        self.emit_error(&error);
        error
    }

    /// The emit half of dsh `throwError` (the position comes from the
    /// live phase).
    fn emit_error(&self, error: &DriverError) {
        let (turn, step) = match self.machine.phase() {
            Phase::Running { turn, step, .. } => (*turn, *step),
            Phase::Idle { last_turn } | Phase::Maintenance { last_turn, .. } => (*last_turn, 0),
        };
        // The emission-time log tail is the max of the two in-thread
        // writers (the driver's committed turns/steps and the inbox
        // splices) — the Q4B `seq` fact the consumer anchors atOffset on.
        self.events.emit_error(&ErrorPayload {
            session_id: self.session_id.as_str().to_owned(),
            turn,
            step,
            error: turn_failure(error),
            seq: self.last_seq.max(self.inbox.last_seq()),
        });
    }

    fn non_idle_aborted(&self) -> bool {
        self.abort_cause().is_some()
    }

    fn abort_cause(&self) -> Option<CancelCause> {
        match self.machine.phase() {
            Phase::Idle { .. } => None,
            Phase::Maintenance { abort, .. } | Phase::Running { abort, .. } => {
                abort.aborted_cause().cloned()
            }
        }
    }

    fn arm_latch(&mut self, cause: CancelCause) {
        match self.machine.phase_mut() {
            Phase::Idle { .. } => {}
            Phase::Maintenance { abort, .. } | Phase::Running { abort, .. } => abort.abort(cause),
        }
    }

    fn set_wake_requested(&mut self, value: bool) {
        if let Some(wake_requested) = self.wake_requested_slot() {
            *wake_requested = value;
        }
    }

    #[expect(
        clippy::missing_const_for_fn,
        reason = "phase_mut is not const-callable; the compiler is the source of truth"
    )]
    fn wake_requested_slot(&mut self) -> Option<&mut bool> {
        match self.machine.phase_mut() {
            Phase::Idle { .. } => None,
            Phase::Maintenance { wake_requested, .. } | Phase::Running { wake_requested, .. } => {
                Some(wake_requested)
            }
        }
    }

    /// The running position, with dsh's verbatim refusal for the caller
    /// that supplied one.
    fn running_position(&self, refusal: &str) -> Result<(u64, u64), DriverError> {
        match self.machine.phase() {
            Phase::Running { turn, step, .. } => Ok((*turn, *step)),
            _ => Err(DriverError::Text(format!(
                "agent \"{}\": {refusal}",
                self.session_id
            ))),
        }
    }

    /// Commits one typed event and feeds it to the observers (dsh's
    /// `session/event` observer: runtime-context retention always, the
    /// step's tool recovery while a step runs; the driver's own appends
    /// are the whole observable stream in this slice — cross-writer
    /// observation attaches with the Phase 18 fabric).
    fn commit<T: serde::Serialize>(
        &mut self,
        type_name: &str,
        data: &T,
        surface_op: Option<&SurfaceOp>,
        source_event_seqs: Option<&[SessionSeq]>,
    ) -> Result<SessionEvent, DriverError> {
        let value =
            serde_json::to_value(data).map_err(|error| DriverError::Text(error.to_string()))?;
        let event = self
            .client
            .append(type_name, &value, surface_op, source_event_seqs)?;
        self.last_seq = event.seq.get();
        self.runtime_context.observe(&event);
        if let Some(recovery) = &mut self.step_recovery {
            recovery.observe(&event);
        }
        Ok(event)
    }

    /// Opens one turn before claiming its first proposed step (dsh
    /// `turn`): the early poll escapes before any durable write; every
    /// later exit assigns a turn ending and appends `turn/end`.
    fn turn(&mut self) -> Result<bool, DriverError> {
        if !matches!(self.machine.phase(), Phase::Running { .. }) {
            return Err(self.throw_error(DriverError::Text(format!(
                "agent \"{}\": turn without driver reservation",
                self.session_id
            ))));
        }
        let (mut turn_number, _) = self.running_position("turn without driver reservation")?;
        self.poll()?;
        turn_number += 1;
        let turn = turn_number;
        self.commit(
            event_type::TURN_START,
            &TurnStartData {
                turn,
                extra: RawObject::new(),
            },
            None,
            None,
        )
        .map_err(|error| self.throw_error(error))?;
        if let Phase::Running { turn: current, .. } = self.machine.phase_mut() {
            *current = turn;
        }

        let mut turn_ends: Option<TurnEndReason> = None;
        let result = self.turn_body(turn, &mut turn_ends);
        let reason = match &result {
            Ok(_) => turn_ends
                .take()
                .expect("every completed turn assigns an ending"),
            Err(error) => {
                let reason = match error {
                    DriverError::Aborted(cause) => {
                        TurnEndReason::Known(TurnEndReasonKind::Aborted {
                            reason: cause.clone(),
                        })
                    }
                    other => TurnEndReason::Known(TurnEndReasonKind::Error {
                        error: turn_failure(other),
                    }),
                };
                self.emit_error(error);
                reason
            }
        };
        // finally: every exit appends the turn ending and releases the
        // turn's pinned selection (dsh `releaseTurn`).
        let end = self.commit(
            event_type::TURN_END,
            &TurnEndData {
                turn,
                reason,
                extra: RawObject::new(),
            },
            None,
            None,
        );
        self.mailbox.release_turn_selection(turn);
        match (result, end) {
            (_, Err(error)) => Err(self.throw_error(error)),
            (Err(error), Ok(_)) => Err(error),
            (Ok(TurnFlow::EarlyFalse), Ok(_)) => Ok(false),
            (Ok(TurnFlow::Epilogue), Ok(_)) => {
                if !self.inbox.has_pending() {
                    return Ok(false);
                }
                // A fresh latch makes a wake latched on the old one
                // stale: the live driver claims the queue itself.
                self.arm_fresh_running_latch();
                Ok(true)
            }
        }
    }

    /// Re-arms the running phase for the next turn (dsh `turn`'s fresh
    /// `AbortController` epilogue, in place).
    fn arm_fresh_running_latch(&mut self) {
        if let Phase::Running {
            abort,
            wake_requested,
            step,
            ..
        } = self.machine.phase_mut()
        {
            *abort = AbortLatch::new();
            *wake_requested = false;
            *step = 0;
        }
        self.mailbox.clear_cancel_pending();
    }

    /// The turn's step loop (dsh `turn`'s try block).
    fn turn_body(
        &mut self,
        turn: u64,
        turn_ends: &mut Option<TurnEndReason>,
    ) -> Result<TurnFlow, DriverError> {
        let mut target = InboxTarget::NextTurn;
        loop {
            self.poll()?;
            let step = match self.machine.phase() {
                Phase::Running { step, .. } => step + 1,
                _ => unreachable!("the running phase holds across the turn"),
            };
            let decision = self.pre_step(target, turn, step)?;
            let enter = match decision {
                PreparedStep::Reject => {
                    *turn_ends = Some(TurnEndReason::Known(TurnEndReasonKind::Blocked));
                    return Ok(TurnFlow::EarlyFalse);
                }
                PreparedStep::Enter(enter) => enter,
            };
            if turn_ends.is_some() && enter.messages.is_empty() {
                // A removed waking message or an enter decision rewritten
                // to empty still owns the boundary but spends no model
                // call: silently keep the recorded ending.
                return Ok(TurnFlow::Epilogue);
            }
            if matches!(self.machine.phase(), Phase::Running { step: 0, .. })
                && enter.messages.is_empty()
            {
                *turn_ends = Some(TurnEndReason::Known(TurnEndReasonKind::Completed));
                return Ok(TurnFlow::EarlyFalse);
            }
            self.poll()?;
            self.commit(
                event_type::STEP_START,
                &StepBoundsData {
                    turn,
                    step,
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            if let Phase::Running { step: current, .. } = self.machine.phase_mut() {
                *current = step;
            }
            self.step_recovery = Some(ToolCallRecovery::new(OpenTurnCloseCause::Interrupted));
            let step_result = self.step(&enter);
            let step_result = match step_result {
                Ok(end) => Ok(end),
                Err(error) => match self.recover_step_results() {
                    Ok(()) => Err(error),
                    Err(recovery_error) => Err(DriverError::StepRecovery {
                        step: Box::new(error),
                        recovery: Box::new(recovery_error),
                    }),
                },
            };
            // finally: stop the recovery observer, then close the step.
            self.step_recovery = None;
            if let Err(end_error) = self.commit(
                event_type::STEP_END,
                &StepBoundsData {
                    turn,
                    step,
                    extra: RawObject::new(),
                },
                None,
                None,
            ) {
                return Err(self.throw_error(end_error));
            }
            let step_end = step_result?;
            // max-tokens stays sticky: a later completed step must not
            // downgrade the turn outcome.
            if !matches!(
                turn_ends,
                Some(TurnEndReason::Known(TurnEndReasonKind::MaxTokens))
            ) {
                *turn_ends = step_end.map(TurnEndReason::Known);
            }
            self.poll()?;
            if turn_ends.is_some() && self.inbox.next_step().is_empty() {
                self.events
                    .serial_turn_stopping(TurnStoppingPayload { turn })
                    .map_err(DriverError::Listener)?;
                self.dispatch_turn_stopping(turn)?;
                self.poll()?;
            }
            if turn_ends.is_some() && self.inbox.next_step().is_empty() {
                return Ok(TurnFlow::Epilogue);
            }
            target = InboxTarget::NextStep;
        }
    }

    /// Appends the recovery results for a failed step's unanswered tool
    /// calls (dsh the catch-block `toolRecovery.results()` loop).
    fn recover_step_results(&mut self) -> Result<(), DriverError> {
        let Some(recovery) = self.step_recovery.take() else {
            return Ok(());
        };
        for event in recovery
            .results()
            .map_err(|error| DriverError::Text(error.to_string()))?
        {
            let data = match &event.data {
                SessionEventData::ToolResult(data) => serde_json::to_value(data)
                    .map_err(|error| DriverError::Text(error.to_string()))?,
                _ => continue,
            };
            let seqs = event.source_event_seqs.clone();
            self.commit(
                event_type::TOOL_RESULT,
                &data,
                Some(&SurfaceOp::Append(AppendOp)),
                seqs.as_deref(),
            )?;
        }
        Ok(())
    }

    /// Decodes a short-circuited `agent/pre-step` chain value (the dsh
    /// Inserts the runtime-context snapshot where dsh's innermost tail puts
    /// it when a kernel listener short-circuited the chain.
    ///
    /// The in-process `waterfall_pre_step` tail runs only on the identity
    /// continuation (`reply == bytes`). A short-circuiting dylib listener
    /// receives the batch, appends its own messages, and settles the
    /// decision; the tail never ran, so the snapshot is missing from the
    /// decision. `admit_step_inputs` would then commit it after the whole
    /// batch, which reverses dsh's order (`[...claimed, context,
    /// append...]`) because dsh's prepended listener appends to a batch
    /// whose tail already carries the snapshot.
    ///
    /// The claimed prefix is the batch the listener received; every
    /// message past it is a post-context append (a reading, a skill, an
    /// instructions fold), so the snapshot lands between them.
    fn insert_runtime_context_after_batch(
        &self,
        decision: PreStepDecision,
        claimed: &[Message],
        joined_sections: &str,
        context_sections: &[fr_wire::message::ContextSnapshotSection],
    ) -> PreStepDecision {
        let PreStepDecision::Enter {
            mut messages,
            starts_request_series,
        } = decision
        else {
            return decision;
        };
        // The identity-continuation chain is the only other route into this
        // arm, and it already ran the tail, so an existing snapshot takes no
        // second insertion.
        if messages.iter().any(is_runtime_context_message) {
            return PreStepDecision::Enter {
                messages,
                starts_request_series,
            };
        }
        let Some(context) =
            self.runtime_context
                .project(joined_sections, context_sections, &self.next_id)
        else {
            return PreStepDecision::Enter {
                messages,
                starts_request_series,
            };
        };
        // A listener append follows the batch it received; a listener may
        // also prepend context before the claimed batch (the hooks
        // SessionStart carrier). Locate the claimed slice so the snapshot
        // lands after the batch in both shapes.
        let split = split_after_claimed_batch(&messages, claimed);
        messages.insert(split, context);
        PreStepDecision::Enter {
            messages,
            starts_request_series,
        }
    }

    /// `PreStepDecision` wire form: `{"kind":"reject"}` or
    /// `{"kind":"enter","messages":[...],"startsRequestSeries"?}`).
    fn decode_pre_step_decision(bytes: &[u8]) -> Result<PreStepDecision, DriverError> {
        #[derive(serde::Deserialize)]
        #[serde(tag = "kind", rename_all = "kebab-case")]
        enum WireDecision {
            Reject,
            Enter {
                messages: Vec<Message>,
                #[serde(default)]
                starts_request_series: bool,
            },
        }
        let decision: WireDecision = serde_json::from_slice(bytes).map_err(|error| {
            DriverError::Dispatch(format!("pre-step chain value is not a decision: {error}"))
        })?;
        Ok(match decision {
            WireDecision::Reject => PreStepDecision::Reject,
            WireDecision::Enter {
                messages,
                starts_request_series,
            } => PreStepDecision::Enter {
                messages,
                starts_request_series,
            },
        })
    }

    /// Publishes the serial `agent/turn-stopping` event to the kernel bus
    /// (the dsh in-process serial face has its cross-plugin twin here).
    ///
    /// The loop thread is plugin-owned, so the await-mode dispatch is legal.
    /// Listeners may steer through the agent service; the caller's following
    /// `poll()` drains that command before the next inbox check.
    fn dispatch_turn_stopping(&self, turn: u64) -> Result<(), DriverError> {
        let payload = serde_json::to_vec(&serde_json::json!({
            "sessionId": self.session_id.as_str(),
            "turn": turn,
        }))
        .map_err(|error| DriverError::Dispatch(format!("turn-stopping payload: {error}")))?;
        self.events
            .outbound()
            .dispatch(
                fr_wire::services::events::EVENT_TURN_STOPPING,
                SERIAL_MODE,
                &payload,
            )
            .map(|_reply| ())
            .map_err(|error| DriverError::Dispatch(error.to_string()))
    }

    /// Proposes one step boundary (dsh `preStep`): claim, assemble,
    /// waterfall, with abort checks around the assembled prompt.
    fn pre_step(
        &mut self,
        target: InboxTarget,
        turn: u64,
        step: u64,
    ) -> Result<PreparedStep, DriverError> {
        self.running_position("pre-step outside running phase")?;
        let claimed = self.inbox.claim(target, turn).map_err(DriverError::Inbox)?;
        // The admitted follow-up selection pins this turn (dsh
        // `onInboxClaimed` + `pinTurn`); a later `SET_OPTIONS` only
        // affects the next turn.
        self.mailbox.pin_selection(turn, &claimed);
        let assembly = self.prompt.assemble().map_err(DriverError::Prompt)?;
        self.poll()?;
        // The kernel chain runs the bus listeners first (dsh: one kernel
        // waterfall wraps every listener and the default tail; the fr port
        // keeps the in-process registry as the middle layer and the
        // runtime-context tail as the innermost). An untouched chain
        // reports the original payload bytes (the identity continuation);
        // a short-circuiting listener's chain value is the decision JSON.
        let wire = PreStepEventPayload {
            session_id: self.session_id.as_str().to_owned(),
            messages: claimed,
            turn,
            step,
        };
        let bytes = serde_json::to_vec(&wire).map_err(|error| {
            DriverError::Dispatch(format!("pre-step payload encode failed: {error}"))
        })?;
        // The instructions fold needs the claimed batch after the
        // waterfall consumed it (dsh's listener closes over `messages`).
        let claimed_copy = self.instructions.is_some().then(|| wire.messages.clone());
        let reply = self
            .events
            .outbound()
            .dispatch(EVENT_PRE_STEP, WATERFALL_MODE, &bytes)
            .map_err(|error| DriverError::Dispatch(error.to_string()))?;
        let decision = if reply == bytes {
            let runtime_context = &self.runtime_context;
            let next_id = &self.next_id;
            let joined = assembly.joined_sections.clone();
            let sections = assembly.context_sections.clone();
            self.events.waterfall_pre_step(
                PreStepPayload {
                    messages: wire.messages,
                    turn,
                    step,
                },
                Box::new(move |payload| {
                    let context = runtime_context.project(&joined, &sections, next_id);
                    let mut messages = payload.messages;
                    if let Some(context) = context {
                        messages.push(context);
                    }
                    PreStepDecision::Enter {
                        messages,
                        starts_request_series: false,
                    }
                }),
            )
        } else {
            let decision = Self::decode_pre_step_decision(&reply)?;
            // The kernel chain short-circuited, so the in-process
            // runtime-context tail (the innermost continuation in dsh's
            // single waterfall) never ran. dsh's order is
            // `[...claimed, context, reading]`: the prepended listener
            // appends after a tail that has already put the snapshot in
            // the batch. A short-circuiting listener appends its own
            // messages after the batch it received, so every message past
            // the claimed prefix is a post-context append and the snapshot
            // belongs before them.
            self.insert_runtime_context_after_batch(
                decision,
                &wire.messages,
                &assembly.joined_sections,
                &assembly.context_sections,
            )
        };
        self.poll()?;
        // The skills pre-step transform (the 16f batch-2 service band):
        // called only on an `Enter` decision (dsh both pre-step
        // listeners early-return a reject untouched), after the
        // runtime-context tail and before the workspace-instructions
        // fold — the skill injections land last in the batch.
        let decision = match self.skills.as_mut() {
            None => decision,
            Some(bridge) => match decision {
                PreStepDecision::Reject => decision,
                PreStepDecision::Enter {
                    messages,
                    starts_request_series,
                } => {
                    let messages = bridge
                        .pre_step(self.session_id.as_str(), messages)
                        .map_err(DriverError::Skills)?;
                    PreStepDecision::Enter {
                        messages,
                        starts_request_series,
                    }
                }
            },
        };
        let decision = match self.instructions.take() {
            None => decision,
            Some(mut bridge) => {
                let folded = self.instructions_fold(
                    bridge.as_mut(),
                    claimed_copy.as_deref().unwrap_or_default(),
                    decision,
                    step,
                );
                self.instructions = Some(bridge);
                folded?
            }
        };
        Ok(match decision {
            PreStepDecision::Reject => PreparedStep::Reject,
            PreStepDecision::Enter {
                messages,
                starts_request_series,
            } => PreparedStep::Enter(EnterStep {
                messages,
                starts_request_series,
                assembly,
            }),
        })
    }

    /// The workspace-instructions pre-step fold (dsh the
    /// `agent/pre-step` listener, agent-instructions/src/index.ts:334-360):
    /// compose against the claimed batch and the pending projection, then
    /// either keep the context pending (reject or an empty first entry) or
    /// settle it — removed from the inbox, and folded right after the
    /// claimed batch so the direct prompt precedes it and the
    /// driver-appended runtime context follows it.
    fn instructions_fold(
        &mut self,
        bridge: &mut dyn InstructionsBridge,
        claimed: &[Message],
        decision: PreStepDecision,
        step: u64,
    ) -> Result<PreStepDecision, DriverError> {
        let pending = pending_instructions(&self.inbox);
        let surface: Vec<Message> = self
            .reads
            .derive_messages()
            .map_err(DriverError::Session)?
            .into_iter()
            .filter(|message| message_role(message).is_some_and(|role| role == "user"))
            .collect();
        let touched = std::mem::take(&mut self.touched_paths);
        let desired = bridge
            .compose(&self.next_id, claimed, &pending, &touched, &surface)
            .map_err(DriverError::Prompt)?;
        let keep_pending = matches!(decision, PreStepDecision::Reject)
            || (matches!(
                decision,
                PreStepDecision::Enter { ref messages, .. } if messages.is_empty()
            ) && step == 1);
        if keep_pending {
            self.sync_instructions(claimed, &surface, desired)?;
            return Ok(decision);
        }
        for message in &pending {
            // dsh removes by id without checking the result; a miss means
            // the batch mutated concurrently, which the single-threaded
            // loop never does.
            self.inbox
                .remove(instruction_id(message))
                .map_err(DriverError::Inbox)?;
        }
        let PreStepDecision::Enter {
            mut messages,
            starts_request_series,
        } = decision
        else {
            return Ok(decision);
        };
        let Some(desired) = desired else {
            return Ok(PreStepDecision::Enter {
                messages,
                starts_request_series,
            });
        };
        if messages
            .iter()
            .any(|message| same_instruction_payload(message, &desired))
        {
            return Ok(PreStepDecision::Enter {
                messages,
                starts_request_series,
            });
        }
        let claimed_ids: Vec<&MessageId> = claimed
            .iter()
            .filter_map(crate::inbox::message_id)
            .collect();
        let insert_at = messages
            .iter()
            .rposition(|message| {
                crate::inbox::message_id(message).is_some_and(|id| claimed_ids.contains(&id))
            })
            .map_or(0, |index| index + 1);
        messages.insert(insert_at, desired);
        Ok(PreStepDecision::Enter {
            messages,
            starts_request_series,
        })
    }

    /// Settles the pending instruction projection against one composed
    /// desired message (dsh `syncInbox`, agent-instructions/src/index.ts:246-271):
    /// already-supplied or no-longer-due contexts clear the pending
    /// entries, a still-due one keeps a reusable twin and otherwise
    /// replaces the first pending entry in place.
    fn sync_instructions(
        &mut self,
        claimed: &[Message],
        surface: &[Message],
        desired: Option<Message>,
    ) -> Result<(), DriverError> {
        let pending = pending_instructions(&self.inbox);
        let already_supplied = desired.as_ref().is_some_and(|desired| {
            claimed
                .iter()
                .chain(surface)
                .any(|message| same_instruction_payload(message, desired))
        });
        let Some(desired) = desired else {
            for message in &pending {
                self.inbox
                    .remove(instruction_id(message))
                    .map_err(DriverError::Inbox)?;
            }
            return Ok(());
        };
        if already_supplied {
            for message in &pending {
                self.inbox
                    .remove(instruction_id(message))
                    .map_err(DriverError::Inbox)?;
            }
            return Ok(());
        }
        let reusable = pending
            .iter()
            .find(|message| same_instruction_payload(message, &desired));
        if let Some(kept) = reusable {
            for message in &pending {
                if !std::ptr::eq(message, kept) {
                    self.inbox
                        .remove(instruction_id(message))
                        .map_err(DriverError::Inbox)?;
                }
            }
        } else {
            match pending.first() {
                None => self
                    .inbox
                    .prepend(InboxTarget::NextStep, desired)
                    .map_err(DriverError::Inbox)?,
                Some(replaced) => {
                    self.inbox
                        .replace(instruction_id(replaced), desired)
                        .map_err(DriverError::Inbox)?;
                }
            }
            for message in pending.iter().skip(1) {
                self.inbox
                    .remove(instruction_id(message))
                    .map_err(DriverError::Inbox)?;
            }
        }
        Ok(())
    }

    /// Whether the assembled tool schemas differ from the logged request
    /// header's (dsh `toolsChanged`, agent.ts:294: the canonical header
    /// with the assembled tools fails `headerEquals` against the logged
    /// baseline — the schema compare is the order-sensitive wire JSON).
    ///
    /// # Errors
    ///
    /// Returns the request-header read failure.
    fn tools_changed(baseline: Option<&EpochHeader>, tools: &[ToolSchema]) -> bool {
        let Some(baseline) = baseline else {
            return false;
        };
        !fr_session::session::header_tools_equal(baseline.tools.as_deref(), tools)
    }

    /// Executes one admitted step (dsh `step`): render once, then retry
    /// the request loop until one attempt settles.
    fn step(&mut self, enter: &EnterStep) -> Result<Option<StepEndReason>, DriverError> {
        self.running_position("step outside running phase")?;
        let (turn, step) = self.running_position("step outside running phase")?;
        self.poll()?;
        let rendered_prompt = enter.assembly.rendered_prompt.clone();
        let mut first_attempt = true;
        loop {
            let (config, prepared, persisted_header) = self.prepare_request(turn, step)?;
            self.current_route = Some(fr_tools::types::ToolRoute {
                provider: config.provider.clone(),
                model: config.model.clone(),
            });
            let current = self
                .prompt
                .refresh_context(&enter.assembly)
                .map_err(DriverError::Prompt)?;
            let context = self.runtime_context.project(
                &current.joined_sections,
                &current.context_sections,
                || (self.next_id)(),
            );
            self.poll()?;
            let starts_request_series = first_attempt && enter.starts_request_series;
            let prepared_ref = prepared.as_ref();
            let in_history = prepared_ref.is_some_and(|p| {
                p.model.system_prompt_update == Some(SystemPromptUpdate::InHistory)
            });
            let surface_generation = self
                .reads
                .surface_generation()
                .map_err(DriverError::Session)?;
            let starts_series = starts_request_series
                || self.request_surface_generation != surface_generation
                || (prepared_ref.is_none_or(|p| p.model.tool_update.is_none())
                    && Self::tools_changed(persisted_header.as_ref(), &enter.assembly.tools));
            self.admit_step_inputs(
                enter,
                &AdmissionInputs {
                    rendered_prompt: &rendered_prompt,
                    context: context.as_ref(),
                    in_history,
                    starts_series,
                    first_attempt,
                    turn,
                    step,
                },
            )?;
            first_attempt = false;
            let request = self.build_request(RequestBuild {
                config: &config,
                prepared: prepared_ref,
                tools: &enter.assembly.tools,
                turn,
                step,
                starts_request_series,
                baseline: persisted_header.as_ref(),
            })?;

            let mut live = self.begin_attempt(turn, step);
            let mut started = false;
            let stream_result =
                self.consume_stream(&request, prepared_ref, &mut live, &mut started);
            match stream_result {
                Ok(()) => {}
                Err(error) => {
                    if !started {
                        return Err(error);
                    }
                    let settled = self.settle_interrupted(turn, step, &request, &mut live);
                    if let Err(settlement_error) = settled {
                        return Err(DriverError::Settlement {
                            source: Box::new(error),
                            settlement: Box::new(settlement_error),
                        });
                    }
                    return Err(error);
                }
            }
            let attempt = self.finish_attempt(turn, step, &request, prepared_ref, &mut live);
            match attempt {
                Ok(AttemptEnd::Retry) => {}
                Ok(AttemptEnd::Done(end)) => return Ok(end),
                Err(error) => {
                    if !live.ended() {
                        live.abandon();
                    }
                    return Err(error);
                }
            }
        }
    }

    /// Commits one attempt's model-visible input (dsh step's admission
    /// block): the system-prompt projection's commits, then the claimed
    /// batch with the runtime-context snapshot admitted exactly once.
    fn admit_step_inputs(
        &mut self,
        enter: &EnterStep,
        admission: &AdmissionInputs<'_>,
    ) -> Result<(), DriverError> {
        let AdmissionInputs {
            rendered_prompt,
            context,
            in_history,
            starts_series,
            first_attempt,
            turn,
            step,
        } = *admission;
        let nodes = self
            .reads
            .system_prompt_nodes()
            .map_err(DriverError::Session)?;
        let commits = project_system_prompt(
            &nodes,
            rendered_prompt,
            SystemPromptDecisionInput {
                in_history,
                starts_series,
            },
            || (self.next_id)(),
        );
        for commit in commits {
            self.commit(
                event_type::SYSTEM_MESSAGE,
                &SystemMessageData {
                    turn,
                    step,
                    message: commit.message.clone(),
                    extra: RawObject::new(),
                },
                Some(&commit.intent.surface_op),
                commit.intent.source_event_seqs.as_deref(),
            )?;
        }
        // The runtime-context snapshot is admitted exactly once per step:
        // at the first owned slot, or failing that after the loop
        // (retries never re-admit it).
        let mut context_admitted = false;
        if first_attempt {
            for message in &enter.messages {
                if is_runtime_context_message(message) {
                    if let (true, Some(snapshot)) = (!context_admitted, context) {
                        self.commit(
                            event_type::USER_MESSAGE,
                            snapshot,
                            Some(&SurfaceOp::Append(AppendOp)),
                            None,
                        )?;
                        context_admitted = true;
                    }
                } else {
                    self.commit(
                        event_type::USER_MESSAGE,
                        message,
                        Some(&SurfaceOp::Append(AppendOp)),
                        None,
                    )?;
                }
            }
        }
        if let (false, Some(snapshot)) = (context_admitted, context) {
            self.commit(
                event_type::USER_MESSAGE,
                snapshot,
                Some(&SurfaceOp::Append(AppendOp)),
                None,
            )?;
        }
        // The user-interjection mirror (Q102′A): fire-and-forget once per
        // admitted batch that carries a user-source message (the dsh
        // `agent/pre-step` reset predicate), after the batch committed.
        if first_attempt && enter.messages.iter().any(is_user_message) {
            (self.emit_user_admitted)(self.session_id.as_str());
        }
        Ok(())
    }

    /// Resolves the request config and binds its adapter (dsh
    /// `prepareRequest`), tolerating `NO_ADAPTER` for middleware-proposed
    /// routes.
    fn prepare_request(
        &mut self,
        turn: u64,
        step: u64,
    ) -> Result<(LlmCallConfig, Option<PreparedCall>, Option<EpochHeader>), DriverError> {
        let persisted = self.reads.request_header().map_err(DriverError::Session)?;
        // The effective route: the turn-pinned selection first, then the
        // live declared options (the M3 ACP model-control face).
        let options = self
            .mailbox
            .pinned_selection(turn)
            .unwrap_or_else(|| self.mailbox.declared_options());
        let route = LlmCallConfig {
            provider: options.provider.clone().unwrap_or_default(),
            model: options.model.clone().unwrap_or_default(),
            controls: CallControls::default(),
            agent_loop: false,
        };
        // A loop instance starts from its declared route, restoring only
        // an explicit effort owned by that exact model.
        let persisted_effort = persisted
            .as_ref()
            .filter(|header| {
                header.config.provider == route.provider && header.config.model == route.model
            })
            .filter(|header| {
                header
                    .adapter_defaults
                    .as_ref()
                    .is_none_or(|defaults| defaults.reasoning_effort.is_none())
            })
            .and_then(|header| header.config.controls.reasoning_effort.clone());
        let effort = options.reasoning_effort.clone().or(persisted_effort);
        let seed = if self.request_header_logged {
            request_proposal(
                persisted
                    .as_ref()
                    .expect("the instance logged the header it now folds"),
            )
        } else {
            let mut seed = route;
            seed.controls.reasoning_effort = effort;
            seed.controls.max_tokens = options.max_tokens;
            seed
        };
        let proposed = self
            .events
            .waterfall_request(RequestPayload { turn, step }, Box::new(move |_| seed));
        self.poll()?;
        if proposed.provider.is_empty() || proposed.model.is_empty() {
            return Err(DriverError::Text(format!(
                "agent \"{}\" has no provider/model: set AgentOptions.provider and AgentOptions.model or supply both via the agent/request waterfall",
                self.session_id
            )));
        }
        match self.llm.prepare_call(&proposed) {
            Ok(prepared) => Ok((prepared.config.clone(), Some(prepared), persisted)),
            Err(error) if error.code() == "NO_ADAPTER" => Ok((proposed, None, persisted)),
            Err(error) => Err(DriverError::Llm(error)),
        }
    }

    /// Logs the resolved header snapshot (dsh buildRequest's three-state
    /// publication): the first request is `initial`/`resume`, a changed
    /// canonical header is `change` with the tool delta, and an unchanged
    /// header on a series boundary is `series` alone. The change test is
    /// the dsh `headerEquals` (order-sensitive wire-JSON schema compare).
    fn log_request_header(
        &mut self,
        header: &EpochHeader,
        baseline: Option<&EpochHeader>,
        starts_series: bool,
    ) -> Result<Option<SessionSeq>, DriverError> {
        if !self.request_header_logged {
            let reason = if baseline.is_none() {
                RequestHeaderReason::Initial
            } else {
                RequestHeaderReason::Resume
            };
            let event = self.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason,
                    starts_series: starts_series.then_some(TrueOnly),
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            self.request_header_logged = true;
            return Ok(Some(event.seq));
        }
        if baseline.is_none_or(|logged| !fr_session::session::header_equals(logged, header)) {
            let event = self.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason: RequestHeaderReason::Change,
                    starts_series: starts_series.then_some(TrueOnly),
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            return Ok(Some(event.seq));
        }
        if starts_series {
            self.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason: RequestHeaderReason::Series,
                    starts_series: None,
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
        }
        Ok(None)
    }

    /// Appends the `developer/message` describing tool additions and removals
    /// against the baseline header (dsh the tool-delta developer turn). The
    /// `headerSeq` is carried exactly when an addition is present.
    fn commit_tool_delta(
        &mut self,
        baseline: &EpochHeader,
        tools: &[ToolSchema],
        turn: u64,
        step: u64,
        header_seq: SessionSeq,
    ) -> Result<(), DriverError> {
        let previous: HashSet<&str> = baseline
            .tools
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        let current: HashSet<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        let additions: Vec<ContentBlock> = tools
            .iter()
            .filter(|tool| !previous.contains(tool.name.as_str()))
            .map(|tool| {
                ContentBlock::Known(KnownContentBlock::ToolAddition {
                    tool_name: tool.name.clone(),
                })
            })
            .collect();
        let mut content = additions.clone();
        content.extend(
            baseline
                .tools
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|tool| !current.contains(tool.name.as_str()))
                .map(|tool| {
                    ContentBlock::Known(KnownContentBlock::ToolRemoval {
                        tool_name: tool.name.clone(),
                    })
                }),
        );
        if content.is_empty() {
            return Ok(());
        }
        let message = developer_message((self.next_id)(), content);
        self.commit(
            event_type::DEVELOPER_MESSAGE,
            &DeveloperMessageData {
                turn,
                step,
                message,
                header_seq: (!additions.is_empty()).then_some(header_seq),
                extra: RawObject::new(),
            },
            Some(&SurfaceOp::Append(AppendOp)),
            None,
        )?;
        Ok(())
    }

    /// Logs the resolved envelope and derives the request from the
    /// admitted surface (dsh `buildRequest`). The derived messages are
    /// freshly read values; Rust ownership is the freeze.
    fn build_request(&mut self, input: RequestBuild<'_>) -> Result<GenerateOptions, DriverError> {
        let RequestBuild {
            config,
            prepared,
            tools,
            turn,
            step,
            starts_request_series,
            baseline,
        } = input;
        let surface_generation = self
            .reads
            .surface_generation()
            .map_err(DriverError::Session)?;
        let header = canonical_header(&EpochHeader {
            config: to_wire_config(config),
            adapter_defaults: prepared.and_then(|p| p.adapter_defaults),
            tools: (!tools.is_empty()).then(|| tools.to_vec()),
        });
        let starts_series =
            starts_request_series || self.request_surface_generation != surface_generation;
        let header_seq = self.log_request_header(&header, baseline, starts_series)?;
        if let (Some(baseline), Some(header_seq)) = (baseline, header_seq) {
            self.commit_tool_delta(baseline, tools, turn, step, header_seq)?;
        }
        self.request_surface_generation = surface_generation;

        let request_context = RequestContextData {
            provider: config.provider.clone(),
            model: config.model.clone(),
            context_window: prepared.and_then(|p| p.model.context.map(|c| c.context_window)),
            system_prompt_update: prepared.and_then(|p| p.model.system_prompt_update),
            extra: RawObject::new(),
        };
        if self
            .reads
            .request_context()
            .map_err(DriverError::Session)?
            .as_ref()
            != Some(&request_context)
        {
            self.commit(event_type::REQUEST_CONTEXT, &request_context, None, None)?;
        }
        self.poll()?;
        let messages = self
            .reads
            .derive_messages()
            .map_err(DriverError::Session)?
            .into_iter()
            .map(RequestMessage::Durable)
            .collect();
        Ok(GenerateOptions {
            provider: config.provider.clone(),
            model: config.model.clone(),
            reasoning_effort: config.controls.reasoning_effort.clone(),
            messages,
            system: None,
            tools: header.tools,
            tool_history: Some(self.reads.tool_history().map_err(DriverError::Session)?),
            temperature: config.controls.temperature,
            max_tokens: config.controls.max_tokens,
            stop: config.controls.stop.clone(),
            signal: None,
            session_id: Some(self.session_id.clone()),
            purpose: None,
        })
    }

    /// Builds one attempt frame publisher bound to this driver's counters
    /// (dsh the `AssistantStreamAttempt` construction).
    fn begin_attempt(&mut self, turn: u64, step: u64) -> AssistantStreamAttempt {
        self.assistant_attempt_counter += 1;
        let attempt = self.assistant_attempt_counter;
        let revision = Arc::clone(&self.assistant_stream_revision);
        let events = Arc::clone(&self.events);
        let session_id = self.session_id.as_str().to_owned();
        let next_revision: RevisionAllocator =
            Box::new(move || revision.fetch_add(1, Ordering::Relaxed) + 1);
        let emit: FrameSink = Box::new(move |frame| {
            events.emit_assistant_stream(&AssistantStreamPayload {
                session_id: session_id.clone(),
                frame: frame.clone(),
            });
        });
        AssistantStreamAttempt::new(&self.session_id, attempt, turn, step, next_revision, emit)
    }

    /// Consumes one generation (dsh the stream for-await): begin, start,
    /// then poll-drain-park until the terminal batch lands. On any
    /// failure the generation is best-effort aborted; the settlement
    /// below derives from the delivered prefix.
    fn consume_stream(
        &mut self,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        live: &mut AssistantStreamAttempt,
        started: &mut bool,
    ) -> Result<(), DriverError> {
        let generation = self
            .llm
            .begin(request, prepared)
            .map_err(DriverError::Llm)?;
        let result = self.pump_generation(&generation, live, started);
        if result.is_err() {
            // Best effort: flag the worker cancelled, then discard the
            // buffered tail — the interrupted settlement below already
            // derives from the delivered prefix, so nothing will drain
            // again and the buffer would otherwise outlive the attempt.
            drop(self.llm.abort(&generation));
            drop(self.llm.release(&generation));
        }
        result
    }

    fn pump_generation(
        &mut self,
        generation: &str,
        live: &mut AssistantStreamAttempt,
        started: &mut bool,
    ) -> Result<(), DriverError> {
        self.poll()?;
        live.start();
        *started = true;
        loop {
            self.poll()?;
            let drained = self.llm.drain(generation).map_err(DriverError::Llm)?;
            let time = (self.clock)();
            for chunk in drained.chunks {
                live.push(time, chunk)
                    .map_err(|rejection| DriverError::Text(rejection.to_string()))?;
            }
            if drained.done {
                // dsh checks the signal once more after the loop ends.
                return self.poll();
            }
            // No frame waits on a parked loop (PRD 22 batching).
            self.events.flush_stream_mirror();
            self.mailbox.wait_step();
        }
    }

    /// Settles one interrupted or failed stream (dsh the catch arm):
    /// aborted with visible content commits an interrupted
    /// `assistant/message`, otherwise an `assistant/attempt`.
    fn settle_interrupted(
        &mut self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        live: &mut AssistantStreamAttempt,
    ) -> Result<(), DriverError> {
        let aborted = self.abort_cause().is_some();
        if aborted {
            let content = live.interrupted_blocks();
            if !content.is_empty() {
                let message = assistant_message(
                    (self.next_id)(),
                    content,
                    &request.provider,
                    &request.model,
                    live,
                )?;
                let stream = live.stream();
                let usage = live.usage();
                let driver = &mut *self;
                live.settle(SettlementType::AssistantMessage, move || {
                    driver
                        .commit(
                            event_type::ASSISTANT_MESSAGE,
                            &AssistantMessageData {
                                turn,
                                step,
                                message,
                                stream,
                                usage,
                                interrupted: Some(TrueOnly),
                                extra: RawObject::new(),
                            },
                            Some(&SurfaceOp::Append(AppendOp)),
                            None,
                        )
                        .map(|event| event.seq)
                })?;
                return Ok(());
            }
        }
        let stream = live.stream();
        let driver = &mut *self;
        live.settle(SettlementType::AssistantAttempt, move || {
            driver
                .commit(
                    event_type::ASSISTANT_ATTEMPT,
                    &AssistantAttemptData {
                        turn,
                        step,
                        stream,
                        extra: RawObject::new(),
                    },
                    None,
                    None,
                )
                .map(|event| event.seq)
        })?;
        Ok(())
    }

    /// Rules one failed attempt's retry through the kernel chain first
    /// (the 17f outbound wiring): bus listeners rule before the
    /// in-process registry; an untouched chain keeps the no-retry
    /// default. A listener's ruling carries the full retry identity
    /// (delay, chain id, retry number — the 18c Q1A two-stage carrier);
    /// a listener failure or a malformed ruling is contained to the
    /// in-process default (the dsh waterfall's listener-rejection
    /// containment).
    fn retry_ruling(
        &self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        failure: &fr_wire::Failure,
    ) -> Result<Option<RetryRuling>, DriverError> {
        let wire = RequestErrorEventPayload {
            session_id: self.session_id.as_str().to_owned(),
            turn,
            step,
            provider: request.provider.clone(),
            failure: failure.clone(),
            retry_policy: prepared
                .and_then(|p| p.retry_policy.as_ref())
                .map(fr_llm::generation::WireRetryPolicy::from),
        };
        let bytes = serde_json::to_vec(&wire).map_err(|error| {
            DriverError::Dispatch(format!("request-error payload encode failed: {error}"))
        })?;
        let in_process = || {
            Ok(self
                .events
                .waterfall_request_error(
                    RequestErrorPayload {
                        turn,
                        step,
                        provider: request.provider.clone(),
                        failure: failure.clone(),
                        retry_policy: prepared.and_then(|p| p.retry_policy.clone()),
                    },
                    Box::new(|_| None),
                )
                .map(|_| RetryRuling::InProcess))
        };
        // The dsh waterfall contains a listener failure to the
        // default: the loop survives and the classification reads
        // the original attempt's failure.
        let Ok(reply) =
            self.events
                .outbound()
                .dispatch(EVENT_REQUEST_ERROR, WATERFALL_MODE, &bytes)
        else {
            return in_process();
        };
        if reply == bytes {
            return in_process();
        }
        match fr_llm_retry::wire::decode_retry_decision(&reply) {
            Some(fr_llm_retry::wire::RetryDecision {
                delay_ms,
                retry_id,
                retry,
            }) => Ok(Some(RetryRuling::Scheduled {
                delay_ms,
                retry_id,
                retry,
            })),
            // A malformed ruling is contained to the default.
            None => in_process(),
        }
    }

    /// Runs the scheduled retry's loop-side half (the 18c Q1A carrier):
    /// the cancellable park for the delay (cancel and shutdown break
    /// through immediately — the dsh `cancellableDelay` on its own
    /// thread), then the durable transition after the wait. The
    /// in-process face carries no identity and skips the append.
    fn settle_retry_wait(
        &mut self,
        turn: u64,
        step: u64,
        failure: &fr_wire::Failure,
        delay_ms: f64,
        wire_retry_id: Option<&str>,
        wire_retry: Option<u64>,
    ) -> Result<(), DriverError> {
        if delay_ms > 0.0 {
            // The ruling carries milliseconds; `from_secs_f64` takes
            // seconds (the 511s park bug the e2e caught).
            match self.mailbox.wait_retry_backoff(
                std::time::Instant::now()
                    + std::time::Duration::from_secs_f64(delay_ms.max(0.0) / 1000.0),
            ) {
                RetryWait::Deadline => {}
                // The dsh cancelled wait returns undefined: no
                // `llm/retry-started`, and the original failure
                // propagates for the run loop's classification.
                RetryWait::Aborted | RetryWait::Shutdown => {
                    return Err(DriverError::Llm(llm_error(failure)));
                }
            }
        }
        if let (Some(retry_id), Some(retry)) = (wire_retry_id, wire_retry) {
            self.commit(
                fr_llm_retry::wire::EVENT_LLM_RETRY_STARTED,
                &fr_llm_retry::wire::LlmRetryStartedEventData {
                    retry_id: retry_id.to_owned(),
                    turn,
                    step,
                    retry,
                },
                None,
                None,
            )?;
        }
        Ok(())
    }

    /// Settles one completed stream (dsh the post-stream block): failed
    /// finishes settle an attempt and consult the retry waterfall;
    /// successful ones commit the message and continue into tools.
    fn finish_attempt(
        &mut self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        live: &mut AssistantStreamAttempt,
    ) -> Result<AttemptEnd, DriverError> {
        let finish = live.finish();
        let failure = match &finish {
            FinishReason::Known(
                FinishReasonKind::Error { failure } | FinishReasonKind::Aborted { failure },
            ) => Some(failure.clone()),
            _ => None,
        };
        if let Some(failure) = failure {
            {
                let stream = live.stream();
                let driver = &mut *self;
                live.settle(SettlementType::AssistantAttempt, move || {
                    driver
                        .commit(
                            event_type::ASSISTANT_ATTEMPT,
                            &AssistantAttemptData {
                                turn,
                                step,
                                stream,
                                extra: RawObject::new(),
                            },
                            None,
                            None,
                        )
                        .map(|event| event.seq)
                })?;
            }
            let ruling = self.retry_ruling(turn, step, request, prepared, &failure)?;
            self.poll()?;
            let Some(ruling) = ruling else {
                return Err(DriverError::Llm(llm_error(&failure)));
            };
            let (delay_ms, wire_retry_id, wire_retry) = match ruling {
                RetryRuling::InProcess => (0.0, None, None),
                RetryRuling::Scheduled {
                    delay_ms,
                    retry_id,
                    retry,
                } => (delay_ms, retry_id, retry),
            };
            self.settle_retry_wait(
                turn,
                step,
                &failure,
                delay_ms,
                wire_retry_id.as_deref(),
                wire_retry,
            )?;
            return Ok(AttemptEnd::Retry);
        }
        let message = assistant_message(
            (self.next_id)(),
            live.blocks()
                .map_err(|error| DriverError::Text(error.to_string()))?,
            &request.provider,
            &request.model,
            live,
        )?;
        {
            let settle_message = message.clone();
            let stream = live.stream();
            let usage = live.usage();
            let driver = &mut *self;
            live.settle(SettlementType::AssistantMessage, move || {
                driver
                    .commit(
                        event_type::ASSISTANT_MESSAGE,
                        &AssistantMessageData {
                            turn,
                            step,
                            message: settle_message,
                            stream,
                            usage,
                            interrupted: None,
                            extra: RawObject::new(),
                        },
                        Some(&SurfaceOp::Append(AppendOp)),
                        None,
                    )
                    .map(|event| event.seq)
            })?;
        }
        if matches!(finish, FinishReason::Known(FinishReasonKind::MaxTokens)) {
            return Ok(AttemptEnd::Done(Some(TurnEndReasonKind::MaxTokens)));
        }
        let tool_calls = tool_call_views(&message);
        if tool_calls.is_empty() {
            return Ok(AttemptEnd::Done(Some(TurnEndReasonKind::Completed)));
        }
        let concluded = self.execute_tool_calls(turn, step, &tool_calls)?;
        Ok(AttemptEnd::Done(
            concluded.then_some(TurnEndReasonKind::Completed),
        ))
    }
}

/// The decoded retry ruling handed to the step loop (the 18c Q1A
/// carrier): `InProcess` is the middleware face (no retry identity —
/// the durable `llm/retry-started` pair belongs to the provider chain),
/// `Scheduled` is the wire ruling with its full identity.
#[derive(Debug, Clone, PartialEq)]
enum RetryRuling {
    /// The in-process middleware face (the registry returned `Retry`;
    /// the only variant that face carries).
    InProcess,
    Scheduled {
        delay_ms: f64,
        retry_id: Option<String>,
        retry: Option<u64>,
    },
}

/// How one attempt ended for the step's retry loop.
enum AttemptEnd {
    /// The retry waterfall ruled a retry.
    Retry,
    /// The attempt settled; the step ends with this reason.
    Done(Option<StepEndReason>),
}

/// Whether one message carries a user source (the dsh `source.kind ===
/// "user"` predicate of the repeat-chain reset; runtime-context snapshots
/// ride `Other` and never count).
fn is_user_message(message: &Message) -> bool {
    match message {
        Message::Known(known) => matches!(
            known.source(),
            fr_wire::message::MessageSource::Known(
                fr_wire::message::KnownMessageSource::User { .. }
            )
        ),
        Message::Other(_) => false,
    }
}

/// Whether one message is a runtime-context snapshot (the dsh source
/// kind rides `MessageSource::Other`).
fn is_runtime_context_message(message: &Message) -> bool {
    match message {
        Message::Known(known) => matches!(
            known.source(),
            MessageSource::Other(map) if map.get("kind").and_then(|v| v.as_str()) == Some(crate::runtime_context::SOURCE_KIND)
        ),
        Message::Other(_) => false,
    }
}

/// Returns the index right after the claimed batch inside `messages`.
///
/// The exact slice is preferred (a listener that appended after the batch
/// it received); when the batch was rewritten in place (content edits keep
/// the message ids) after a listener prepended context, the last message
/// carrying a claimed id anchors the split so the runtime-context snapshot
/// still follows the batch instead of landing between the prepended
/// context and the prompt. The old prefix-length bound stays the fallback
/// when neither anchor survives.
fn split_after_claimed_batch(messages: &[Message], claimed: &[Message]) -> usize {
    if claimed.is_empty() {
        return 0;
    }
    if let Some(start) = messages
        .windows(claimed.len())
        .position(|window| window == claimed)
    {
        return start + claimed.len();
    }
    let claimed_ids: Vec<&MessageId> = claimed
        .iter()
        .filter_map(crate::inbox::message_id)
        .collect();
    messages
        .iter()
        .rposition(|message| {
            crate::inbox::message_id(message).is_some_and(|id| claimed_ids.contains(&id))
        })
        .map_or_else(|| claimed.len().min(messages.len()), |index| index + 1)
}

/// The workspace-instructions source kind (dsh
/// `agent-instructions/src/state.ts:122`; the provider crate's wire
/// vocabulary checks the same literal).
const INSTRUCTIONS_SOURCE_KIND: &str = "agent-instructions";

/// The fs tools whose successful results touch workspace instructions
/// (dsh `FILE_TOUCH_TOOL_NAMES`).
const FILE_TOUCH_TOOLS: [&str; 3] = ["read", "write", "edit"];

/// The instruction-relevant view of one message: its source document and
/// content, the pair dsh `sameContextPayload` deep-compares.
fn instruction_view(message: &Message) -> Option<(serde_json::Value, serde_json::Value)> {
    let value = serde_json::to_value(message).ok()?;
    let object = value.as_object()?;
    Some((
        object
            .get("source")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
        object
            .get("content")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    ))
}

/// Whether one message carries the workspace-instructions source (dsh
/// `isAgentInstructionsMessage`).
fn is_agent_instructions_message(message: &Message) -> bool {
    match message {
        Message::Known(known) => matches!(
            known.source(),
            MessageSource::Other(map) if map.get("kind").and_then(|v| v.as_str()) == Some(INSTRUCTIONS_SOURCE_KIND)
        ),
        Message::Other(_) => false,
    }
}

/// Whether two messages share the instruction payload (dsh
/// `sameContextPayload`: deep-equal content and source; the id is not
/// part of the identity).
fn same_instruction_payload(left: &Message, right: &Message) -> bool {
    match (instruction_view(left), instruction_view(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// The pending workspace-instruction messages of the next-step queue, in
/// order (dsh `agent.inbox.nextStep.filter(isAgentInstructionsMessage)`).
fn pending_instructions(inbox: &LoopInbox) -> Vec<Message> {
    inbox
        .next_step()
        .iter()
        .filter(|message| is_agent_instructions_message(message))
        .cloned()
        .collect()
}

/// One pending instruction message's id (every inbox message carries a
/// readable identity by the splice contract).
fn instruction_id(message: &Message) -> &MessageId {
    crate::inbox::message_id(message)
        .expect("an inbox-resident message carries a readable id by the splice contract")
}

/// The wire `role` tag of one message, when the shape carries one.
fn message_role(message: &Message) -> Option<&'static str> {
    match message {
        Message::Known(known) => Some(known.role_name()),
        Message::Other(_) => None,
    }
}

/// The path one successful fs-tool execution touched, when its arguments
/// carry one (dsh `filePathFromExecution`: read/write/edit only, a
/// trimmed non-empty string `file_path`).
fn touched_path(exec: &ToolExecution) -> Option<String> {
    if !FILE_TOUCH_TOOLS.contains(&exec.name.as_str()) {
        return None;
    }
    let path = exec.arguments.get("file_path")?.as_str()?.trim();
    (!path.is_empty()).then(|| path.to_owned())
}

/// Builds one assistant message from assembled blocks (dsh
/// `createAssistantMessage`): the source carries the producing route and
/// the replay envelope when one survived assembly.
fn assistant_message(
    id: MessageId,
    content: Vec<ContentBlock>,
    provider: &str,
    model: &str,
    live: &AssistantStreamAttempt,
) -> Result<Message, DriverError> {
    let replay_state = live
        .replay_state()
        .map_err(|error| DriverError::Text(error.to_string()))?;
    Ok(Message::Known(Box::new(KnownMessage::Assistant {
        id,
        content,
        source: MessageSource::Known(KnownMessageSource::Model {
            provider: provider.to_owned(),
            model: model.to_owned(),
            replay_state: replay_state
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| DriverError::Text(error.to_string()))?,
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    })))
}

/// Builds one developer message for the tool-registry source (dsh
/// `createDeveloperMessage`).
fn developer_message(id: MessageId, content: Vec<ContentBlock>) -> Message {
    let mut source = RawObject::new();
    source.insert("kind".to_owned(), serde_json::json!("tool-registry"));
    Message::Known(Box::new(KnownMessage::Developer {
        id,
        content,
        source: MessageSource::Other(source),
        extra: RawObject::new(),
    }))
}

/// Returns a copy of one pending message with its content replaced (the
/// dsh `agent.inbox.replace` edit arm: identity and source survive, only
/// the blocks change).
fn rewrite_content(message: &Message, content: &[ContentBlock]) -> Message {
    let Message::Known(known) = message else {
        return message.clone();
    };
    let replaced = match known.as_ref() {
        KnownMessage::User {
            id, source, extra, ..
        } => KnownMessage::User {
            id: id.clone(),
            content: content.to_vec(),
            source: source.clone(),
            extra: extra.clone(),
        },
        KnownMessage::System {
            id, source, extra, ..
        } => KnownMessage::System {
            id: id.clone(),
            content: content.to_vec(),
            source: source.clone(),
            extra: extra.clone(),
        },
        KnownMessage::Developer {
            id, source, extra, ..
        } => KnownMessage::Developer {
            id: id.clone(),
            content: content.to_vec(),
            source: source.clone(),
            extra: extra.clone(),
        },
        // A queued assistant or tool message is not an editable prompt; keep
        // it verbatim (the shell gates edits to text-only queue occurrences).
        KnownMessage::Assistant { .. } | KnownMessage::Tool { .. } => return message.clone(),
    };
    Message::Known(Box::new(replaced))
}

/// Builds one tool-role result message (dsh `createToolResultMessage`).
fn tool_result_message(id: MessageId, call: &PlannedCall, result: &ToolExecutionResult) -> Message {
    Message::Known(Box::new(KnownMessage::Tool {
        id,
        content: result.content.clone(),
        source: MessageSource::Known(KnownMessageSource::Tool {
            call_id: call.id.clone(),
            extra: RawObject::new(),
        }),
        tool_call_id: call.id.clone(),
        is_error: Some(result.is_error),
        extra: RawObject::new(),
    }))
}

/// One tool-call block view extracted from assembled assistant content.
struct ToolCallView {
    id: ToolCallId,
    name: String,
    raw_arguments: String,
}

fn tool_call_views(message: &Message) -> Vec<ToolCallView> {
    let Message::Known(known) = message else {
        return Vec::new();
    };
    known
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Known(KnownContentBlock::ToolCall {
                id,
                name,
                arguments,
            }) => Some(ToolCallView {
                id: id.clone(),
                name: name.clone(),
                raw_arguments: arguments.clone(),
            }),
            _ => None,
        })
        .collect()
}

impl LoopDriver {
    /// Schedules one assistant step's tool calls (dsh
    /// `executeToolCalls`): exclusive calls form barriers, parallel
    /// calls use a bounded rolling pool and are reclassified before
    /// start; abort records synthetic results for skipped calls.
    fn execute_tool_calls(
        &mut self,
        turn: u64,
        step: u64,
        tool_calls: &[ToolCallView],
    ) -> Result<bool, DriverError> {
        let planned: Vec<PlannedCall> = tool_calls
            .iter()
            .map(|view| PlannedCall {
                id: view.id.clone(),
                name: view.name.clone(),
                raw_arguments: view.raw_arguments.clone(),
                route: self.current_route.clone(),
            })
            .collect();
        let mut next = 0;
        let mut concluded = false;
        while next < planned.len() {
            // Commit before classifying again so registry changes affect
            // unstarted calls.
            let mode = self.tools.execution_mode(&planned[next].exec());
            let group_end = if mode == ToolExecutionMode::Parallel {
                planned.len()
            } else {
                next + 1
            };
            let outcome = self.run_group(turn, step, &planned[next..group_end], mode)?;
            next += outcome.consumed;
            if outcome.concluded {
                concluded = true;
            }
            if outcome.aborted {
                for call in &planned[next..] {
                    self.append_skipped_tool_call(turn, step, call)?;
                }
                return Ok(concluded);
            }
        }
        Ok(concluded)
    }

    /// Runs one exclusive barrier or parallel pool (dsh `runGroup`).
    fn run_group(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        mode: ToolExecutionMode,
    ) -> Result<GroupOutcome, DriverError> {
        let max_parallel = (self.max_parallel_tool_calls)();
        // The config contract (`dsh maxParallelToolCalls` zod `min(1)`,
        // agent-loop/src/index.ts:346) is enforced loudly at every read:
        // a zero cap would start no call ever and the group would
        // conclude with nothing consumed.
        if max_parallel == 0 {
            return Err(DriverError::Text(
                "max-parallel-tool-calls must be at least 1".to_owned(),
            ));
        }
        let mut state = GroupState {
            slots: group.iter().map(|_| None).collect(),
            call_seqs: group.iter().map(|_| None).collect(),
            in_flight: Vec::new(),
            next_to_start: 0,
            committed: 0,
            started: 0,
            aborted: self.abort_cause().is_some(),
            cancelled: false,
            concluded: false,
        };
        self.group_fill(turn, step, group, mode, max_parallel, &mut state)?;
        while !state.in_flight.is_empty() {
            self.events.flush_stream_mirror();
            self.mailbox.wait_step();
            self.apply_commands();
            if self.abort_cause().is_some() {
                state.aborted = true;
                // Cancel every started call's registry signal before the
                // settle drain: tools bodies (PTC run_code, shell waits)
                // must not keep running for their natural duration.
                self.cancel_group_calls(&mut state);
            }
            for (call_id, settlement) in self.tools.settled().map_err(DriverError::Tool)? {
                let Some(position) = state
                    .in_flight
                    .iter()
                    .position(|index| group[*index].id == call_id)
                else {
                    // A stale settle from an abandoned group: nothing
                    // consumes it here.
                    continue;
                };
                let index = state.in_flight.swap_remove(position);
                let exec = group[index].exec();
                state.slots[index] = Some(ToolSlot {
                    exec,
                    result: settlement.result,
                    needs_post: settlement.needs_post,
                });
            }
            self.group_commit_ready(turn, step, group, &mut state)?;
            if self.abort_cause().is_some() {
                state.aborted = true;
                self.cancel_group_calls(&mut state);
            }
            self.group_fill(turn, step, group, mode, max_parallel, &mut state)?;
        }
        if state.aborted {
            // Started calls and accepted context settle first; every
            // remaining model call then receives an ordered synthetic
            // result before the turn aborts.
            for call in &group[state.started..] {
                self.append_skipped_tool_call(turn, step, call)?;
            }
            return Ok(GroupOutcome {
                consumed: group.len(),
                aborted: true,
                concluded: state.concluded,
            });
        }
        if state.committed != state.started {
            return Err(DriverError::Text(
                "tool-call scheduler: uncommitted settled calls".to_owned(),
            ));
        }
        Ok(GroupOutcome {
            consumed: state.started,
            aborted: false,
            concluded: state.concluded,
        })
    }

    /// Starts calls while the pool window allows (dsh `fillPool`),
    /// reclassifying later calls after ordered commits so registry
    /// changes can create a barrier.
    fn group_fill(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        mode: ToolExecutionMode,
        max_parallel: usize,
        state: &mut GroupState,
    ) -> Result<(), DriverError> {
        while !state.aborted
            && state.next_to_start < group.len()
            && state.in_flight.len() < max_parallel
        {
            let index = state.next_to_start;
            if index > 0
                && mode == ToolExecutionMode::Parallel
                && self.tools.execution_mode(&group[index].exec()) != ToolExecutionMode::Parallel
            {
                break;
            }
            // The durable call is appended before prepare so its result
            // can cite the seq.
            state.call_seqs[index] = Some(self.append_tool_call(turn, step, &group[index])?);
            state.started += 1;
            let exec = group[index].exec();
            match self.tools.prepare(&exec).map_err(DriverError::Tool)? {
                ToolPrepared::Dispatch { exec } => {
                    self.tools.dispatch(&exec).map_err(DriverError::Tool)?;
                    state.in_flight.push(index);
                }
                ToolPrepared::PostResult { exec, result } => {
                    state.slots[index] = Some(ToolSlot {
                        exec,
                        result,
                        needs_post: true,
                    });
                }
                ToolPrepared::FinalResult { exec, result } => {
                    state.slots[index] = Some(ToolSlot {
                        exec,
                        result,
                        needs_post: false,
                    });
                }
            }
            state.next_to_start += 1;
            self.group_commit_ready(turn, step, group, state)?;
            // Abort may arrive while pre-execute awaits.
            if self.abort_cause().is_some() {
                state.aborted = true;
                self.cancel_group_calls(state);
            }
        }
        Ok(())
    }

    /// Propagates the latched abort once to every in-flight tools call.
    fn cancel_group_calls(&mut self, state: &mut GroupState) {
        if !state.cancelled {
            state.cancelled = true;
            self.tools.cancel_in_flight();
        }
    }

    /// Commits settled results along the contiguous model-order prefix
    /// (dsh `commitReady`): post-result settlements finalize first, then
    /// the durable result lands with its call seq and any accepted
    /// context joins the next step boundary's inbox.
    fn group_commit_ready(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        state: &mut GroupState,
    ) -> Result<(), DriverError> {
        while state.committed < group.len() {
            let Some(slot) = state.slots[state.committed].take() else {
                break;
            };
            let call = &group[state.committed];
            let result = if slot.needs_post {
                self.tools
                    .finalize(&slot.exec, slot.result)
                    .map_err(DriverError::Tool)?
            } else {
                self.tools
                    .finish(&slot.exec, slot.result)
                    .map_err(DriverError::Tool)?
            };
            // A successful, un-aborted fs-tool touch feeds the next
            // compose (dsh the `tools/result` listener; the nested
            // execution ancestry is a Phase 18 structural absence — the
            // M1 tools face carries no parent chain to float).
            if !result.is_error
                && self.abort_cause().is_none()
                && let Some(path) = touched_path(&slot.exec)
            {
                self.touched_paths.push(path);
            }
            let call_seq =
                state.call_seqs[state.committed].expect("a started slot carries its tool/call seq");
            self.append_tool_result(turn, step, call, &result, call_seq)?;
            for context in result.additional_contexts {
                let len = i64::try_from(self.inbox.next_step().len())
                    .expect("an in-memory list length fits i64 on every supported target");
                self.inbox
                    .splice(InboxTarget::NextStep, len, 0, vec![context])
                    .map_err(DriverError::Inbox)?;
            }
            if result.concludes_turn {
                state.concluded = true;
            }
            state.committed += 1;
        }
        Ok(())
    }

    /// Appends the durable call/result pair for a model call skipped
    /// after cancellation (dsh `appendSkippedToolCall`).
    fn append_skipped_tool_call(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
    ) -> Result<(), DriverError> {
        let call_seq = self.append_tool_call(turn, step, call)?;
        let result = ToolExecutionResult {
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "Error: tool call aborted before dispatch".to_owned(),
            })],
            is_error: true,
            error: Some(ToolResultError {
                name: "AbortError".to_owned(),
                code: TOOL_ABORTED_BEFORE_DISPATCH.to_owned(),
                reason: None,
            }),
            meta: None,
            additional_contexts: Vec::new(),
            concludes_turn: false,
        };
        self.append_tool_result(turn, step, call, &result, call_seq)
    }

    /// Appends one `tool/call` and returns the seq its result must cite.
    fn append_tool_call(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
    ) -> Result<SessionSeq, DriverError> {
        let event = self.commit(
            event_type::TOOL_CALL,
            &ToolCallData {
                turn,
                step,
                call_id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.raw_arguments.clone(),
                extra: RawObject::new(),
            },
            None,
            None,
        )?;
        Ok(event.seq)
    }

    /// Appends one model-ordered result linked to its call event (dsh
    /// `appendToolResult`).
    fn append_tool_result(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
        result: &ToolExecutionResult,
        call_seq: SessionSeq,
    ) -> Result<(), DriverError> {
        let message = tool_result_message((self.next_id)(), call, result);
        self.commit(
            event_type::TOOL_RESULT,
            &ToolResultData {
                turn,
                step,
                message,
                error: result.error.clone(),
                meta: result.meta.clone(),
                extra: RawObject::new(),
            },
            Some(&SurfaceOp::Append(AppendOp)),
            Some(&[call_seq]),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests_loop;

#[cfg(test)]
mod tests_instructions;

#[cfg(test)]
mod tests_dispatch_retry;
