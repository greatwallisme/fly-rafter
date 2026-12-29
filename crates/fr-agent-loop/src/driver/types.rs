use crate::loop_inbox::InboxError;
use crate::runtime_context::SystemNodesView;
use crate::session_client::SessionClientError;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::LlmCallConfig;
use fr_llm::adapter::ResolvedModelInfo;
use fr_llm::error::LlmError;
use fr_llm::retry_policy::RetryPolicy;
use fr_system_prompt::admission::{RenderedSection, SectionAdmissions};
use fr_wire::ContentBlock;
use fr_wire::SessionSeq;
use fr_wire::call_config::AdapterDefaults;
use fr_wire::call_config::CallConfig;
use fr_wire::call_config::ToolHistory;
use fr_wire::call_config::ToolSchema;
use fr_wire::event::CancelCause;
use fr_wire::event::EpochHeader;
use fr_wire::event::RequestContextData;
use fr_wire::event::SessionEvent;
use fr_wire::event::ToolResultError;
use fr_wire::event::TurnEndReasonKind;
use fr_wire::ids::MessageId;
use fr_wire::ids::ToolCallId;
use fr_wire::message::ContextSnapshotSection;
use fr_wire::message::Message;
use fr_wire::stream::StreamChunk;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;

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
    /// The `system/message` surface nodes in surface order, plus whether
    /// the whole surface is empty, as the system-prompt admission reads
    /// them.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn system_prompt_nodes(&mut self) -> Result<SystemNodesView, SessionClientError>;
    /// The Session's committed system-prompt section state (the
    /// `systemSections` projection).
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    fn system_sections(&mut self) -> Result<SectionAdmissions, SessionClientError>;
}

/// One system-prompt assembly (dsh `PromptAssembly` reduced to the faces
/// the driver consumes).
///
/// The reduced faces are the rendered prompt, the rendered section
/// admissions, the context sections with their joined text, and the
/// assembled tool schemas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptAssembly {
    /// The rendered prompt (dsh `renderPrompt(assembly)`), stable for the
    /// step's whole retry loop.
    pub rendered_prompt: String,
    /// The rendered section admissions (dsh `assemble`'s
    /// `renderedSections`), stable for the step's whole retry loop.
    pub system_sections: Vec<RenderedSection>,
    /// The rendered context sections (dsh `renderContextSections`).
    pub context_sections: Vec<ContextSnapshotSection>,
    /// The joined context text (dsh `joinContextSections(sections)`).
    pub joined_sections: String,
    /// The assembled tool schemas.
    pub tools: Vec<ToolSchema>,
}

/// The per-assembly caller facts the system-prompt service reads (dsh
/// `AssembleContext`: the captured step selection and the Session's
/// committed section names).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssembleFacts {
    /// The captured step selection's provider.
    pub provider: Option<String>,
    /// The captured step selection's model.
    pub model: Option<String>,
    /// The captured step selection's reasoning effort.
    pub reasoning_effort: Option<String>,
    /// The Session's committed section names (retirement eligibility).
    pub committed_sections: Option<Vec<String>>,
    /// The model step whose declared entries the assembly lists (dsh
    /// `AssembleContext.toolStep`); absent when inspecting the root's
    /// current entries.
    pub tool_step: Option<u64>,
}

/// The loop-side system-prompt face (Q81-A; the real crate is Phase 15).
pub trait SystemPromptFace: Send {
    /// Assembles the prompt for one step boundary (dsh
    /// `systemPrompt.assemble`).
    ///
    /// # Errors
    ///
    /// Returns the assembly failure text.
    fn assemble(&mut self, facts: &AssembleFacts) -> Result<PromptAssembly, String>;
    /// Re-reads the volatile context sections for one attempt (dsh
    /// `systemPrompt.refreshContext`).
    ///
    /// # Errors
    ///
    /// Returns the refresh failure text.
    fn refresh_context(
        &mut self,
        assembly: &PromptAssembly,
        facts: &AssembleFacts,
    ) -> Result<PromptAssembly, String>;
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
    /// The model step whose declarations admit this call (dsh `ToolStep`).
    pub tool_step: Option<u64>,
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
    /// Captures the entries the registry offers the Agent now (dsh
    /// `ToolStep.capture`); the step's declarations are the exact
    /// definitions its model step sees.
    ///
    /// # Errors
    ///
    /// Returns the capture failure text.
    fn capture_step(&mut self) -> Result<u64, String> {
        Ok(0)
    }
    /// Releases one captured model step (dsh `ToolStep` lifetime).
    fn release_step(&mut self, _step: u64) {}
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
pub fn llm_error(failure: &fr_wire::Failure) -> LlmError {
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
pub(super) fn error_chain(error: &dyn Error) -> String {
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
pub(super) fn turn_failure(error: &DriverError) -> fr_wire::Failure {
    match error {
        DriverError::Llm(llm) => llm.failure().clone(),
        other => fr_wire::Failure {
            message: error_chain(other),
            code: "UNKNOWN".to_owned(),
            status: None,
            provider_retry_after_ms: None,
            request_id: None,
            offload_images: None,
            trace_id: None,
        },
    }
}

/// The step-end reasons a step can return (dsh `StepEndReason`).
pub(super) type StepEndReason = TurnEndReasonKind;

/// One pre-step ruling with its assembly (dsh `PreparedStep`).
pub(super) enum PreparedStep {
    /// The input was refused; the turn ends blocked.
    Reject,
    /// The step runs with this batch.
    Enter(EnterStep),
}

/// One attempt's admission decision inputs (dsh the system-prompt
/// project and context-admission parameters).
pub(super) struct AdmissionInputs<'a> {
    pub(super) context: Option<&'a Message>,
    pub(super) first_attempt: bool,
    pub(super) turn: u64,
    pub(super) step: u64,
}

/// One `build_request` call's assembled inputs (the driver owns the mutable
/// state separately so the helper does not take eight arguments).
#[derive(Clone, Copy)]
pub(super) struct RequestBuild<'a> {
    pub(super) config: &'a LlmCallConfig,
    pub(super) prepared: Option<&'a PreparedCall>,
    pub(super) tools: &'a [ToolSchema],
    pub(super) turn: u64,
    pub(super) step: u64,
    pub(super) starts_request_series: bool,
}

/// The enter ruling's payload.
pub(super) struct EnterStep {
    pub(super) messages: Vec<Message>,
    pub(super) starts_request_series: bool,
    pub(super) assembly: PromptAssembly,
    /// The captured model step whose declarations this step's calls admit
    /// (dsh `ToolStep`).
    pub(super) tool_step: Option<u64>,
}

/// How one `turn()` invocation ended for the outer loop (dsh `return
/// false` inside the try versus reaching the epilogue after a break).
pub(super) enum TurnFlow {
    /// An early `return false`: the epilogue is skipped.
    EarlyFalse,
    /// The while loop broke: the epilogue decides whether to continue.
    Epilogue,
}

/// One scheduler group outcome (dsh `GroupOutcome`).
#[derive(Debug)]
pub(super) struct GroupOutcome {
    pub(super) consumed: usize,
    pub(super) aborted: bool,
    pub(super) concluded: bool,
}

/// One settled slot awaiting model-order finalization (dsh `Slot`).
pub(super) struct ToolSlot {
    pub(super) exec: ToolExecution,
    pub(super) result: ToolExecutionResult,
    pub(super) needs_post: bool,
}

/// The mutable scheduler state of one group (dsh runGroup locals).
pub(super) struct GroupState {
    pub(super) slots: Vec<Option<ToolSlot>>,
    pub(super) call_seqs: Vec<Option<SessionSeq>>,
    pub(super) in_flight: Vec<usize>,
    pub(super) next_to_start: usize,
    pub(super) committed: usize,
    pub(super) started: usize,
    pub(super) aborted: bool,
    pub(super) cancelled: bool,
    pub(super) concluded: bool,
}

/// One planned tool call (dsh `PlannedCall`).
pub(super) struct PlannedCall {
    pub(super) id: ToolCallId,
    pub(super) name: String,
    pub(super) raw_arguments: String,
    /// The model route the call executes under.
    pub(super) route: Option<fr_tools::types::ToolRoute>,
    /// The model step whose declarations admit this call.
    pub(super) tool_step: Option<u64>,
}

impl PlannedCall {
    pub(super) fn exec(&self) -> ToolExecution {
        ToolExecution {
            call_id: self.id.clone(),
            name: self.name.clone(),
            arguments: parse_arguments(&self.raw_arguments),
            route: self.route.clone(),
            tool_step: self.tool_step,
        }
    }
}

/// Parses model arguments, preserving invalid JSON as text and mapping
/// empty input to `{}` (dsh `parseArguments`).
pub(super) fn parse_arguments(raw: &str) -> serde_json::Value {
    if raw.is_empty() {
        return serde_json::json!({});
    }
    serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()))
}

/// Removes adapter-derived values before plugins propose the next
/// request config (dsh `requestProposal`).
pub(super) fn request_proposal(header: &EpochHeader) -> LlmCallConfig {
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

pub(super) fn to_wire_config(config: &LlmCallConfig) -> CallConfig {
    CallConfig {
        provider: config.provider.clone(),
        model: config.model.clone(),
        controls: config.controls.clone(),
    }
}

pub(super) fn from_wire_config(config: &CallConfig) -> LlmCallConfig {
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

/// The narrow event-append seam consumed by driver concern modules.
///
/// The journal owns the durable append plus the runtime-context and
/// step-recovery observers; concern modules only hand it one encoded event.
pub(super) trait EventSink {
    /// Appends one encoded event and advances the observed projections.
    ///
    /// # Errors
    ///
    /// Returns the session-client append failure.
    fn append_event(
        &mut self,
        type_name: &str,
        data: &serde_json::Value,
        surface_op: Option<&fr_wire::event::SurfaceOp>,
        source_event_seqs: Option<&[SessionSeq]>,
    ) -> Result<SessionEvent, DriverError>;
}

/// Encodes one typed event payload and hands it to an [`EventSink`].
///
/// # Errors
///
/// Returns the payload encode or durable append failure.
pub(super) fn append_typed_event<T: serde::Serialize>(
    sink: &mut dyn EventSink,
    type_name: &str,
    data: &T,
    surface_op: Option<&fr_wire::event::SurfaceOp>,
    source_event_seqs: Option<&[SessionSeq]>,
) -> Result<SessionEvent, DriverError> {
    let value = serde_json::to_value(data).map_err(|error| DriverError::Text(error.to_string()))?;
    sink.append_event(type_name, &value, surface_op, source_event_seqs)
}
