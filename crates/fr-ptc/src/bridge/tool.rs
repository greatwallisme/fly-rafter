// Rust guideline compliant 2026-11-08
//! The `run_code` tool definition and execute orchestration (dsh
//! `tools/src/ptc.ts` 1:1: `createRunCodeTool`, the `execute` body,
//! `renderValue`, `presentCall`, and the bridge option closures).
//!
//! The language flavor is always TypeScript scoped-REPL; the scoped-REPL
//! instructions always join the description, and state retention follows
//! the explicit state owner. Every model-facing string is verbatim dsh 0.4.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::calls::PtcCalls;
use crate::config::PtcConfig;
use crate::escalation::{self, ApprovalResponder, EscalationRequest};
use crate::kernels::InMemoryExecution;
use crate::lane::{DriverLane, LaneEffects, LaneScheduler, Mode, OuterFacts, Prepared, Settle};
use crate::ledger::OutputEntry;
use crate::runtime::{BindingNamespace, Cancellation, ExecSeams, PolicyRequest, RunOutcome};

/// The model-facing name of the PTC mode tool (dsh `RUN_CODE_NAME`).
pub const RUN_CODE_NAME: &str = "run_code";

/// The TypeScript scoped-REPL flavor description (dsh
/// `TYPESCRIPT_FLAVOR.description`).
const TS_DESCRIPTION: &str = "Execute a TypeScript program against the available tools. \
Takes two required arguments: `code`, the program to execute, and `description`, a short summary of \
what the program does. Call tools as `await tools.name(args)` per the declarations in the system \
prompt. Show selected text and images with inspect(...values).";

/// The TypeScript scoped-REPL `code` parameter description.
const TS_CODE_DESCRIPTION: &str =
    "The TypeScript program to execute, following this tool's execution instructions.";

/// The scoped-REPL syntax and output instructions prefix.
const SCOPED_REPL_PREFIX: &str = "The program contains TypeScript REPL statements; only erasable \
syntax is accepted, with no enum or namespaces. Type annotations are advisory. Top-level \
declarations and await are supported; top-level return is not supported. Use inspect(...values) \
to display output. Do not use console. Use the raw form of a template literal only for short \
text whose backslashes must stay exactly as written, such as a regular expression; write other \
text, in particular file contents and commands, as ordinary strings. Write file contents as an \
array of quoted strings, one line each, joined with newlines; never as one template literal. The \
program runs in strict mode: assigning an undeclared name throws, so use globalThis for \
intentional globals; eval and new Function are unavailable. Variables, functions, and imported \
modules remain in memory for this Agent across calls. Each call runs one program in its own \
top-level scope. Its top-level let, const, var, class, and function declarations, and the names \
it received from earlier programs, are copied into the top-level scope of later programs: later \
programs receive copies of these variables, not references to them, so an object they hold is \
still shared. In one program, either use a copied name or declare it again; do not declare a name \
and also use its copied value. Assigning to a copied name, even one declared with const, changes \
only this program's copy, which later programs receive. Do not declare var inside blocks; a \
block-level var changes which value later programs copy. Functions and still-running code from \
earlier programs keep the values they captured, and assignments they make later are not copied; \
keep shared mutable state in objects. If a program fails before a declaration of an existing name \
finishes, later programs keep that name's earlier value. ";

/// The environment guidance when Node APIs are available.
const ENV_GUIDANCE_NODE: &str = "Use await import(...) for modules; require and module are \
unavailable. Relative import specifiers resolve from the working directory of this environment's \
first program, while process.cwd() and relative file paths follow each program's working \
directory. Direct filesystem access follows the environment's launch-time sandbox policy; \
process.env starts empty.";

/// The environment guidance when Node APIs are disabled.
const ENV_GUIDANCE_DISABLED: &str = "Module loading (import, require, and module), WebAssembly, \
Web/network APIs (including fetch), and Node APIs (including process and Buffer) are unavailable.";

/// The scoped-REPL recovery and cleanup instructions suffix.
const SCOPED_REPL_SUFFIX: &str = " Timeout and cancellation results say whether retained variables \
were preserved or cleared. Restart, sandbox changes, or process failure clears them. Recreate \
missing variables and resources; conversation history does not restore state. Earlier mutations \
and tool effects are not rolled back. Approved sandbox escalations use a fresh environment and \
discard its variables afterward. Await tools and cleanup before the program ends; unfinished \
tools reject. After completion, timeout, or cancellation, new tool calls are rejected and \
captured output is discarded; background work may still change state. Await child-process \
completion before the program ends; raw output belongs to the active evaluation.";

/// Builds the full runtime execution instructions for one config.
fn scoped_instructions(config: &PtcConfig) -> String {
    let environment = if config.disable_node_api {
        ENV_GUIDANCE_DISABLED
    } else {
        ENV_GUIDANCE_NODE
    };
    format!("{SCOPED_REPL_PREFIX}{environment}{SCOPED_REPL_SUFFIX}")
}

/// The `description` parameter's model-facing description (dsh
/// `RUN_CODE_DESCRIPTION_PARAM_DESCRIPTION`, ptc.ts lines 95-99).
const DESCRIPTION_PARAM_DESCRIPTION: &str = "Clear, concise description of what this program \
does in active voice, 5-10 words (shown in the UI). Examples: \"Count TODO markers across \
packages\"; \"Read failing test and its fixture\"; \"Rename config key in every cordis.yml\".";

/// The session-directory sentence every mounted runtime appends (dsh
/// `createRunCodeTool`'s description getter).
const SESSION_DIRECTORY_SENTENCE: &str = " Each program starts in the Session's current \
directory. Running programs keep their initial directory.";

/// The escalation guidance appended to the description and the denied
/// render line (dsh `escalationGuidance`).
const ESCALATION_GUIDANCE: &str = " A sandbox escalation approves this complete program and its \
nested tool calls for one execution only. Request wider access only after evidence of a denial. \
Earlier effects may already have completed: inspect them before explicitly retrying. Programs \
are never replayed automatically.";

/// The `run_code` output schema (dsh `output.schema`, ptc.ts
/// lines 353-369 verbatim).
const OUTPUT_SCHEMA: &str = r#"{
  "type": "object",
  "additionalProperties": false,
  "properties": {
    "logs": { "type": "array", "required": true, "items": { "type": "string" } },
    "outputTruncated": { "type": "boolean" },
    "sandbox": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "mode": { "type": "string", "required": true, "enum": ["read-only", "workspace-write", "danger-full-access"] },
        "denied": { "type": "boolean", "required": true },
        "enforcement": { "type": "string", "enum": ["full", "partial"] }
      }
    }
  }
}"#;

/// The empty-output sentence (dsh `render`'s fallback).
const EMPTY_OUTPUT: &str = "(run_code completed with no output)";

/// The partial-enforcement render line.
const PARTIAL_ENFORCEMENT_LINE: &str = "File sandbox enforcement is partial on this host.";

/// The denied-operation render sentence prefix.
const DENIED_LINE_PREFIX: &str = "The ";

/// The tool `description` for the deployment (dsh description getter:
/// flavor, persistent instructions, directory sentence, guidance).
#[must_use]
pub fn tool_description(config: &PtcConfig) -> String {
    let mut description = String::from(TS_DESCRIPTION);
    description.push(' ');
    description.push_str(&scoped_instructions(config));
    description.push_str(SESSION_DIRECTORY_SENTENCE);
    description.push_str(ESCALATION_GUIDANCE);
    description
}

/// The tool `parameters` JSON Schema (dsh parameters getter:
/// `parameterSchemaSpecToJsonSchema` over the flavor and controls).
#[must_use]
pub fn tool_parameters(config: &PtcConfig) -> Value {
    let timeout_description = format!(
        "Positive elapsed-time budget in milliseconds, including nested tool and approval \
         waits. Default {}; capped at {}. Zero does not disable the deadline.",
        config.default_deadline_ms(),
        config.max_timeout_ms
    );
    json!({
        "type": "object",
        "properties": {
            "code": {
                "type": "string",
                "description": TS_CODE_DESCRIPTION,
            },
            "description": {
                "type": "string",
                "description": DESCRIPTION_PARAM_DESCRIPTION,
            },
            "timeoutMs": {
                "type": "number",
                "description": timeout_description,
            },
            "sandbox_permissions": {
                "type": "string",
                "enum": escalation::ESCALATION_TARGETS,
                "description": "Wider sandbox mode for this complete program execution; requires justification and approval.",
            },
            "justification": {
                "type": "string",
                "description": "Reason this complete program needs wider access, shown to the user for approval. Use the language of the user’s current request.",
            },
        },
        "required": ["code", "description"],
    })
}

/// The tool `output` schema projection (dsh `output.schema`).
#[must_use]
pub fn output_schema() -> Value {
    serde_json::from_str(OUTPUT_SCHEMA).unwrap_or(Value::Null)
}

/// The `set-ptc-transport` registration body (dsh definition over the
/// fr-tools `WireToolRegistration` wire shape); the endpoint selectors
/// name this plugin's `ptc` service methods.
#[must_use]
pub fn tool_registration(config: &PtcConfig) -> Value {
    json!({
        "name": RUN_CODE_NAME,
        "description": tool_description(config),
        "parameters": tool_parameters(config),
        "output": {
            "schema": output_schema(),
            "render": { "service": "ptc", "method": 2 },
        },
        "execute": { "service": "ptc", "method": 1 },
        "presentCall": { "service": "ptc", "method": 3 },
        "projectContent": { "service": "ptc", "method": 6 },
    })
}

/// The denied render sentence suffix (dsh `render`'s denied arm).
fn denied_line(mode: &str) -> String {
    format!("{DENIED_LINE_PREFIX}{mode} file sandbox denied an operation.{ESCALATION_GUIDANCE}")
}

/// The render endpoint body (dsh `output.render`, ptc.ts lines
/// 370-377).
///
/// Logs, the rendered completion value, the partial-enforcement
/// notice, and the denied notice with the escalation guidance; the
/// empty-output sentence when nothing else printed.
#[must_use]
pub fn render_result(value: &Value) -> Vec<Value> {
    let logs = value
        .get("logs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let text: String = logs
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("");
    let mut details: Vec<String> = Vec::new();
    if value.get("outputTruncated").and_then(Value::as_bool) == Some(true) {
        details.push(
            "Program completed. Output was truncated; read current state for missing information without repeating completed actions."
                .to_owned(),
        );
    }
    let sandbox = value.get("sandbox");
    if sandbox
        .and_then(|sandbox| sandbox.get("enforcement"))
        .and_then(Value::as_str)
        == Some("partial")
    {
        details.push(PARTIAL_ENFORCEMENT_LINE.to_owned());
    }
    if sandbox
        .and_then(|sandbox| sandbox.get("denied"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        let mode = sandbox
            .and_then(|sandbox| sandbox.get("mode"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        details.push(denied_line(mode));
    }
    let mut parts: Vec<String> = Vec::new();
    if !text.is_empty() {
        parts.push(text);
    }
    let detail = details.join("\n");
    if !detail.is_empty() {
        parts.push(detail);
    }
    let text = if parts.is_empty() {
        EMPTY_OUTPUT.to_owned()
    } else {
        parts.join("\n")
    };
    vec![json!({ "type": "text", "text": text })]
}

/// The present-call projection (dsh `presentCall`, ptc.ts lines
/// 756-761): the model-authored description is the visible title; the
/// program itself rides raw input.
#[must_use]
pub fn present_call(args: &Value) -> Value {
    json!({
        "card": "generic",
        "title": args.get("description").and_then(Value::as_str).unwrap_or_default(),
        "kind": "execute",
        "rawInput": args.get("code").and_then(Value::as_str).unwrap_or_default(),
    })
}

/// One bounded wait slice for `tools` dispatch-wait. The tools instance lock
/// spans each call, so short slices release it for cancellation and the
/// outer-token probe.
pub const DISPATCH_WAIT_SLICE_MS: u64 = 50;

/// The host capability face the bridge consumes (the dsh
/// `RunCodeBridgeOptions` closures and the registry scheduler faces;
/// the plugin shell bridges it over the dynamic channel, unit tests
/// script it).
pub trait BridgeHost: Send + Sync {
    /// Stage 1: mint the execution and run the pre-dispatch gate
    /// (the `tools` wire `prepare`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn prepare(&self, call: &Value) -> Result<Value, String>;
    /// The body stage, run synchronously to its settle (the `tools`
    /// wire `dispatch-wait`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn dispatch_wait(&self, token: u64) -> Result<Value, String>;
    /// Stage 4 for a post-result settle (the `tools` wire `finalize`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn finalize(&self, token: u64, result: &Value) -> Result<Value, String>;
    /// Stage 4 for a final-result settle (the `tools` wire `finish`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn finish(&self, token: u64, result: &Value) -> Result<Value, String>;
    /// The lazy per-start reclassification (the `tools` wire
    /// `execution-mode`); fail-closed exclusive on any refusal.
    fn execution_mode(
        &self,
        agent: Option<&str>,
        name: &str,
        arguments: &Value,
        tool_step: Option<u64>,
    ) -> Mode;
    /// Aborts one in-flight sub-execution (the `tools` wire `cancel`).
    fn cancel(&self, token: u64);
    /// Reads one in-flight execution's caller cancellation state (the
    /// `tools` wire `abort-state`); the outer-token watcher polls this.
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn abort_state(&self, token: u64) -> Result<bool, String>;
    /// Appends one durable session event (the `session-persistence`
    /// wire `session-append`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn append_event(&self, session_id: &str, event_type: &str, data: Value) -> Result<(), String>;
    /// Runs the `tools/ptc-dispatch-log` chain over one settled
    /// sub-dispatch (the `tools` wire `shape-dispatch-log`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn shape_dispatch_log(&self, dispatch: &Value) -> Result<Vec<Value>, String>;
    /// Defers contexts and a turn conclusion onto the outer execution
    /// (the `tools` wire `defer-contexts`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn defer_contexts(
        &self,
        token: u64,
        contexts: Vec<Value>,
        concludes_turn: bool,
    ) -> Result<(), String>;
    /// Resolves the standing sandbox policy (the `sandbox-policy` wire
    /// `resolve`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn resolve_policy(&self, session: Option<&str>) -> Result<PolicyRequest, String>;
    /// Reads the session working directory (the `working-directory`
    /// wire `ensure`); `None` falls back to the policy workspace root.
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn working_directory(&self, agent: Option<&str>) -> Result<Option<std::path::PathBuf>, String>;
    /// Asks the turn-enclosed approval question (the `approval` wire
    /// `request`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn ask_approval(
        &self,
        ask: &escalation::ApprovalAsk,
    ) -> Result<escalation::EscalationOutcome, String>;
    /// Whether the agent session is still live (the `agent` wire
    /// `live` probe).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn agent_live(&self, agent: &str) -> Result<bool, String>;
    /// The global-layer tool listing (the `tools` wire `list-all`),
    /// pinned to a model step's captured bindings when one is supplied.
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn list_tools(&self, agent: Option<&str>, tool_step: Option<u64>)
    -> Result<Vec<Value>, String>;
    /// Resolves one stored image's readable path in the program filesystem
    /// (the `attachments` `image-host-path` wire face).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn image_path(&self, reference: &Value) -> Result<String, String>;
}

/// The parsed execute inputs threaded into the admitted run body.
struct RunInputs {
    /// The calling agent, when bound.
    agent: Option<String>,
    /// The model-issued call id.
    call_id: String,
    /// The outer model step whose declarations admit this call.
    tool_step: Option<u64>,
    /// The raw TypeScript program.
    program: String,
    /// The caller's timeout hint.
    timeout_ms: Option<f64>,
    /// The escalation target mode, when requested.
    sandbox_permissions: Option<String>,
    /// The escalation justification, when requested.
    justification: Option<String>,
}

/// The resolved run handed to the execution-mode dispatch.
struct RunPlan<'a> {
    /// The raw TypeScript program.
    program: &'a str,
    /// The run-scoped binding namespaces.
    bindings: Vec<BindingNamespace>,
    /// The session working directory.
    cwd: &'a std::path::Path,
    /// The caller's timeout hint.
    timeout_ms: Option<f64>,
    /// The resolved file-effect policy.
    policy: &'a PolicyRequest,
    /// The fused cancellation the run observes.
    fused: &'a Cancellation,
    /// The calling agent, when bound.
    agent: Option<&'a str>,
    /// Whether the retained state owner binds (no escalation).
    owner_allowed: bool,
}

/// The bridge outcome over the execute endpoint: the canonical value
/// or the coded failure (dsh `Result<Value, ToolError>`; the run
/// failure carries `CODE_RUN_FAILED`, argument refusals carry no
/// code).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecuteReply {
    /// The canonical run output (`{logs, sandbox, result?}`).
    Value(Value),
    /// The body failure.
    Error {
        /// The harness error code, when coded.
        code: Option<&'static str>,
        /// The model-facing message.
        message: String,
    },
}

/// Maps one finished run outcome to the `run_code` tool reply (success
/// payload or the structured `CODE_RUN_FAILED` error).
/// The run's nested-call attempt budget: one minute of runtime timeout
/// grants `max_sub_calls_per_minute` attempts; an absent timeout is
/// unbounded (dsh `maxSubCalls`).
pub(super) fn max_sub_calls(timeout_ms: Option<f64>, per_minute: f64) -> u64 {
    let Some(timeout_ms) = timeout_ms else {
        return u64::MAX;
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the validated timeout and per-minute rate are non-negative finite numbers"
    )]
    {
        ((timeout_ms.max(0.0) / 60_000.0) * per_minute).floor() as u64
    }
}

pub(super) fn map_run_outcome(
    outcome: RunOutcome,
    caller_cancelled: bool,
) -> Result<Value, ExecuteReply> {
    let Some(failure) = outcome.error else {
        let mut value = json!({
            "logs": outcome.logs,
            "sandbox": {
                "mode": outcome.sandbox.mode,
                "denied": outcome.sandbox.denied,
            },
        });
        if outcome.output_truncated {
            value["outputTruncated"] = json!(true);
        }
        if let Some(enforcement) = outcome.sandbox.enforcement {
            value["sandbox"]["enforcement"] = json!(enforcement);
        }
        return Ok(value);
    };
    if failure.kind == crate::ledger::LedgerFailureKind::Abort && caller_cancelled {
        let mut message = format!("tool call aborted: {}", failure.message);
        if outcome.output_truncated {
            message.push_str("\nOutput was truncated.");
        }
        return Err(ExecuteReply::Error {
            code: Some("ABORTED"),
            message,
        });
    }
    let has_images = outcome
        .output
        .iter()
        .any(|entry| matches!(entry, OutputEntry::Image(_)));
    let logs_text = if outcome.logs.is_empty() || has_images {
        String::new()
    } else {
        format!("\nCaptured output:\n{}", outcome.logs.join(""))
    };
    let enforcement_text = outcome
        .sandbox
        .enforcement
        .as_ref()
        .map_or_else(String::new, |enforcement| {
            format!("; enforcement: {enforcement}")
        });
    let denied_text = if outcome.sandbox.denied {
        "; operation denied"
    } else {
        ""
    };
    let separator = if logs_text.ends_with('\n') { "" } else { "\n" };
    let sandbox_text = format!(
        "{separator}File sandbox: {}{enforcement_text}{denied_text}.",
        outcome.sandbox.mode
    );
    let guidance = if outcome.sandbox.denied {
        ESCALATION_GUIDANCE
    } else {
        ""
    };
    let truncation = if outcome.output_truncated {
        "\nOutput was truncated."
    } else {
        ""
    };
    Err(ExecuteReply::Error {
        code: Some("CODE_RUN_FAILED"),
        message: format!(
            "code run failed ({}): {}{}{}{guidance}{truncation}",
            failure.kind.as_str(),
            failure.message,
            logs_text,
            sandbox_text
        ),
    })
}

/// The outer-token cancellation watcher spawned for one admitted run: it
/// polls the tools execution's abort state at the scheduler slice cadence
/// and cancels both the run lane and its fused handle when the caller's
/// signal is set. It joins on drop/stop so no watcher outlives the run.
struct AbortWatch {
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl AbortWatch {
    fn start(
        host: Arc<dyn BridgeHost>,
        lane: Arc<DriverLane>,
        fused: Cancellation,
        caller: Cancellation,
        token: u64,
    ) -> Result<Self, String> {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("fr-ptc-abort-watch".to_owned())
            .spawn(move || {
                while !thread_stop.load(std::sync::atomic::Ordering::Acquire) {
                    if host.abort_state(token).unwrap_or(false) {
                        let reason = "run_code aborted";
                        lane.abort(reason);
                        fused.cancel(reason);
                        caller.cancel(reason);
                        break;
                    }
                    let _outcome = fr_timeout::WaitToken::new()
                        .wait_for(std::time::Duration::from_millis(DISPATCH_WAIT_SLICE_MS));
                }
            })
            .map_err(|error| format!("run_code abort watcher refused to start: {error}"))?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    fn stop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AbortWatch {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The `run_code` execution bridge (dsh `createRunCodeTool`'s closure
/// group, reified with the run-scoped state).
pub struct Bridge {
    config: PtcConfig,
    seams: Arc<dyn ExecSeams>,
    in_memory: Arc<InMemoryExecution>,
    calls: Arc<PtcCalls>,
    host: Arc<dyn BridgeHost>,
    /// The run's sub-call overlap cap (dsh `maxParallelSubCalls`).
    max_parallel: usize,
    /// Per-call output projections for `projectContent` (dsh `inspections`).
    outputs: std::sync::Mutex<std::collections::HashMap<u64, StoredOutput>>,
}

/// One run's stored output projection, keyed by the outer call token.
#[derive(Debug, Clone)]
struct StoredOutput {
    /// The successful canonical value, when the run succeeded.
    value: Option<Value>,
    /// The failure message, when the run failed.
    error_message: Option<String>,
    /// The ordered output entries.
    output: Vec<OutputEntry>,
    /// Whether output or the diagnostic was truncated.
    output_truncated: bool,
    /// The sandbox facts.
    sandbox: crate::runtime::RunSandbox,
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("config", &self.config)
            .field("max_parallel", &self.max_parallel)
            .finish_non_exhaustive()
    }
}

impl Bridge {
    /// Opens one bridge over the given faces.
    #[must_use]
    pub fn new(
        config: PtcConfig,
        seams: Arc<dyn ExecSeams>,
        in_memory: Arc<InMemoryExecution>,
        calls: Arc<PtcCalls>,
        host: Arc<dyn BridgeHost>,
        max_parallel: usize,
    ) -> Self {
        Self {
            config,
            seams,
            in_memory,
            calls,
            host,
            max_parallel: max_parallel.max(1),
            outputs: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// The execute endpoint body: validates, admits, resolves
    /// authority, runs the program through the selected execution mode,
    /// and maps the outcome (dsh `execute`).
    #[must_use]
    pub fn execute(&self, frame: &Value) -> ExecuteReply {
        match self.try_execute(frame) {
            Ok(value) => ExecuteReply::Value(value),
            Err(error) => error,
        }
    }

    fn try_execute(&self, frame: &Value) -> Result<Value, ExecuteReply> {
        let call = frame.get("call").cloned().unwrap_or_else(|| frame.clone());
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        let agent = call.get("agent").and_then(Value::as_str).map(str::to_owned);
        let call_id = call
            .get("call_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let description = arguments
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if description.trim().is_empty() {
            return Err(ExecuteReply::Error {
                code: None,
                message: "invalid description: expected a non-empty string".to_owned(),
            });
        }
        let program = arguments
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let timeout_ms = arguments.get("timeoutMs").and_then(Value::as_f64);
        let sandbox_permissions = arguments
            .get("sandbox_permissions")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let justification = arguments
            .get("justification")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let tool_step = call
            .get("tool_step")
            .or_else(|| call.get("toolStep"))
            .and_then(Value::as_u64);

        let caller = Cancellation::new();
        let inputs = RunInputs {
            agent,
            call_id,
            tool_step,
            program,
            timeout_ms,
            sandbox_permissions,
            justification,
        };
        let run = |fused: &Cancellation| self.run_admitted(&inputs, fused, &call, &caller);
        inputs.agent.as_ref().map_or_else(
            || run(&caller),
            |agent| match self.calls.admit(agent, &caller, "read-only") {
                Ok(guard) => {
                    let fused = guard.fuse(&caller);
                    let result = run(&fused);
                    drop(guard);
                    result
                }
                Err(error) => Err(ExecuteReply::Error {
                    code: None,
                    message: error.to_string(),
                }),
            },
        )
    }

    /// Resolves the run's file-effect authority: the argument
    /// validation, the standing policy, an approved escalation when
    /// requested, and the session working directory (dsh `execute`'s
    /// prologue through `resolveWorkingDirectory`).
    fn resolve_authority(
        &self,
        inputs: &RunInputs,
        fused: &Cancellation,
    ) -> Result<(PolicyRequest, std::path::PathBuf, bool), ExecuteReply> {
        let agent = inputs.agent.as_deref();
        let timeout_ms = inputs.timeout_ms;
        let sandbox_permissions = inputs.sandbox_permissions.as_deref();
        let justification = inputs.justification.as_deref();
        escalation::validate_escalation_args(sandbox_permissions, justification).map_err(
            |message| ExecuteReply::Error {
                code: None,
                message,
            },
        )?;
        if let Some(timeout) = timeout_ms
            && (!timeout.is_finite() || timeout <= 0.0)
        {
            return Err(ExecuteReply::Error {
                code: None,
                message: "invalid timeoutMs: expected a positive finite number".to_owned(),
            });
        }
        let standing = self
            .host
            .resolve_policy(agent)
            .map_err(|message| ExecuteReply::Error {
                code: None,
                message,
            })?;
        let mut policy = standing.clone();
        if let (Some(requested), Some(why)) = (sandbox_permissions, justification) {
            let responder = BridgeResponder { host: &*self.host };
            let granted = escalation::approve_escalation(
                &EscalationRequest {
                    requested_mode: requested.to_owned(),
                    justification: why.to_owned(),
                    effective_mode: standing.mode.clone(),
                },
                Some(&responder),
                agent,
                RUN_CODE_NAME,
                inputs.call_id.as_str(),
            )
            .map_err(|message| ExecuteReply::Error {
                code: None,
                message,
            })?;
            policy.mode = granted;
        }
        // Wait for the invalidated processes of this session before
        // the launch (dsh `PolicyProcesses.wait`).
        self.in_memory.watch().wait(policy.session_id.as_deref());
        let cwd =
            match self
                .host
                .working_directory(agent)
                .map_err(|message| ExecuteReply::Error {
                    code: None,
                    message,
                })? {
                Some(cwd) => cwd,
                None => std::path::PathBuf::from(&policy.workspace_root),
            };
        if fused.is_cancelled() {
            return Err(ExecuteReply::Error {
                code: None,
                message: fused
                    .cancellation_reason()
                    .unwrap_or_else(|| "aborted".to_owned()),
            });
        }
        // The retained state owner binds only when no escalation
        // widened this run (dsh `stateOwner` arm).
        let owner_allowed = standing.mode == policy.mode;
        Ok((policy, cwd, owner_allowed))
    }

    /// The admitted run body (dsh `execute`'s `run` closure): the
    /// lane-driven program and the outcome mapping.
    #[expect(
        clippy::too_many_lines,
        reason = "the admission, run, and output projection sequence reads as one flow"
    )]
    fn run_admitted(
        &self,
        inputs: &RunInputs,
        fused: &Cancellation,
        call: &Value,
        caller: &Cancellation,
    ) -> Result<Value, ExecuteReply> {
        let agent = inputs.agent.as_deref();
        let call_id = inputs.call_id.as_str();
        let program = inputs.program.as_str();
        let timeout_ms = inputs.timeout_ms;
        let (policy, cwd, owner_allowed) = self.resolve_authority(inputs, fused)?;
        let token = call.get("token").and_then(Value::as_u64).unwrap_or(0);
        let root_call_id = call
            .get("root_call_id")
            .or_else(|| call.get("rootCallId"))
            .and_then(Value::as_str)
            .map_or_else(|| call_id.to_owned(), str::to_owned);
        let lane = DriverLane::open(
            Arc::new(BridgeScheduler {
                host: Arc::clone(&self.host),
            }),
            Arc::new(BridgeEffects {
                host: Arc::clone(&self.host),
                session_id: agent.map(str::to_owned),
                token,
            }),
            self.max_parallel,
            OuterFacts {
                token,
                root_call_id,
                call_id: call_id.to_owned(),
                agent: agent.map(str::to_owned),
                tool_step: inputs.tool_step,
            },
        );
        let max_calls = max_sub_calls(timeout_ms, self.config.max_sub_calls_per_minute);
        let bindings = self.bindings(&lane, agent, inputs.tool_step, token, max_calls, fused);
        let plan = RunPlan {
            program,
            bindings,
            cwd: &cwd,
            timeout_ms,
            policy: &policy,
            fused,
            agent,
            owner_allowed,
        };
        let abort_watch = if token != 0 {
            match AbortWatch::start(
                Arc::clone(&self.host),
                Arc::clone(&lane),
                fused.clone(),
                caller.clone(),
                token,
            ) {
                Ok(watch) => Some(watch),
                Err(error) => {
                    lane.finish("run_code settled");
                    return Err(ExecuteReply::Error {
                        code: None,
                        message: error,
                    });
                }
            }
        } else {
            None
        };
        let outcome = self.run_program(&plan);
        drop(abort_watch);
        lane.finish("run_code settled");
        let outcome = outcome.map_err(|message| ExecuteReply::Error {
            code: None,
            message,
        })?;
        let has_images = outcome
            .output
            .iter()
            .any(|entry| matches!(entry, OutputEntry::Image(_)));
        let stored_output = outcome.output.clone();
        let stored_truncated = outcome.output_truncated;
        let stored_sandbox = outcome.sandbox.clone();
        let reply = map_run_outcome(outcome, caller.is_cancelled());
        if has_images {
            let stored = match &reply {
                Ok(value) => StoredOutput {
                    value: Some(value.clone()),
                    error_message: None,
                    output: stored_output,
                    output_truncated: stored_truncated,
                    sandbox: stored_sandbox,
                },
                Err(ExecuteReply::Error { message, .. }) => StoredOutput {
                    value: None,
                    error_message: Some(message.clone()),
                    output: stored_output,
                    output_truncated: stored_truncated,
                    sandbox: stored_sandbox,
                },
                Err(ExecuteReply::Value(_)) => StoredOutput {
                    value: None,
                    error_message: Some("run_code returned an invalid reply".to_owned()),
                    output: stored_output,
                    output_truncated: stored_truncated,
                    sandbox: stored_sandbox,
                },
            };
            if let Ok(mut outputs) = self.outputs.lock() {
                outputs.insert(token, stored);
            }
        }
        reply
    }

    /// Builds the run-scoped `tools` binding namespace (dsh
    /// `createRunCodeTool`'s `functions` table: the calling agent's
    /// visible set minus the reserved transport, under the
    /// `ToolCallError` contract).
    fn bindings(
        &self,
        lane: &Arc<DriverLane>,
        agent: Option<&str>,
        tool_step: Option<u64>,
        token: u64,
        max_calls: u64,
        fused: &Cancellation,
    ) -> Vec<BindingNamespace> {
        let attempts = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let per_minute = crate::runtime::config_u64(self.config.max_sub_calls_per_minute);
        let schemas = self.host.list_tools(agent, tool_step).unwrap_or_default();
        let functions = schemas
            .iter()
            .filter_map(|schema| {
                let name = schema.get("name").and_then(Value::as_str)?;
                if name == RUN_CODE_NAME {
                    return None;
                }
                let raw = lane.bind(name, schema.get("schema").cloned());
                let host = Arc::clone(&self.host);
                let tool_name = name.to_owned();
                let attempts = Arc::clone(&attempts);
                let fused = fused.clone();
                let binding: crate::runtime::BindingFn = Arc::new(move |id, args| {
                    let call_number = attempts
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                        .saturating_add(1);
                    if call_number > max_calls {
                        let message = format!(
                            "{RUN_CODE_NAME} exceeded its limit of {max_calls} tool calls ({per_minute} per minute of its timeout); call {call_number} was not dispatched. The {RUN_CODE_NAME} program may contain an infinite loop. Check loop termination or split the work into smaller {RUN_CODE_NAME} calls."
                        );
                        fused.cancel(message.clone());
                        return Err(message);
                    }
                    let outcome = raw(id, args)?;
                    let content = outcome.content.clone().unwrap_or_default();
                    Self::program_binding_value(&*host, &tool_name, &outcome.value, &content, token)
                });
                Some((name.to_owned(), binding))
            })
            .collect();
        vec![BindingNamespace {
            decl: crate::bindings::NamespaceDecl {
                global: "tools".to_owned(),
                names: schemas
                    .iter()
                    .filter_map(|schema| schema.get("name").and_then(Value::as_str))
                    .filter(|name| *name != RUN_CODE_NAME)
                    .map(str::to_owned)
                    .collect(),
                error_class: Some(crate::bindings::ErrorClassDecl {
                    name: "ToolCallError".to_owned(),
                    member_name_property: "toolName".to_owned(),
                }),
            },
            functions,
        }]
    }

    /// Adapts one settled tool result for the program: text-only objects gain
    /// inspection text; image-bearing results become `Image` values or keep
    /// raw data and defer the full content to model context.
    fn program_binding_value(
        host: &dyn BridgeHost,
        name: &str,
        value: &Value,
        content: &[Value],
        token: u64,
    ) -> Result<crate::runtime::BindingValue, String> {
        let images: Vec<Value> = content
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("image"))
            .filter_map(|block| block.get("attachment").cloned())
            .collect();
        if !images.is_empty() {
            if name == "read_image" || name == "cua" {
                if images.len() != 1 {
                    return Err("Image-producing tools must return exactly one image".to_owned());
                }
                let marker = Self::image_marker(host, &images[0]).ok_or_else(|| {
                    "Image storage must expose a readable path in the program filesystem".to_owned()
                })?;
                return Ok(crate::runtime::BindingValue::new(marker));
            }
            if let Some(substituted) = Self::substitute_program_images(host, value, &images) {
                return Ok(crate::runtime::BindingValue::new(substituted));
            }
            // Unbound images keep the raw value and reach the model as context.
            if token != 0 {
                let _ = host.defer_contexts(
                    token,
                    vec![json!({
                        "role": "user",
                        "content": content,
                        "source": { "kind": "ptc-mode" },
                    })],
                    false,
                );
            }
            return Ok(crate::runtime::BindingValue::new(value.clone()));
        }
        let all_text = content
            .iter()
            .all(|block| block.get("type").and_then(Value::as_str) == Some("text"));
        let inspection = (all_text && (value.is_object() || value.is_array())).then(|| {
            content
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        });
        Ok(crate::runtime::BindingValue {
            value: value.clone(),
            inspection,
            content: None,
        })
    }

    /// Builds the host image marker carrying the readable path and attachment
    /// reference; `None` when the attachment store cannot expose a path.
    fn image_marker(host: &dyn BridgeHost, attachment: &Value) -> Option<Value> {
        let path = host.image_path(attachment).ok()?;
        let attachment_id = attachment.get("attachmentId").and_then(Value::as_str)?;
        let width = attachment.get("width").and_then(Value::as_u64)?;
        let height = attachment.get("height").and_then(Value::as_u64)?;
        if width == 0 || height == 0 {
            return None;
        }
        Some(json!({
            "__fr_ptc_image": true,
            "id": uuid::Uuid::new_v4().to_string(),
            "attachmentId": attachment_id,
            "path": path,
            "width": width,
            "height": height,
            "attachment": attachment,
        }))
    }

    /// Replaces every value image block whose attachment matches a finalized
    /// result image (dsh `substituteProgramImages`), all-or-nothing.
    fn substitute_program_images(
        host: &dyn BridgeHost,
        value: &Value,
        images: &[Value],
    ) -> Option<Value> {
        let mut refs = std::collections::HashMap::new();
        for image in images {
            let id = image.get("attachmentId").and_then(Value::as_str)?;
            refs.insert(id.to_owned(), image.clone());
        }
        let mut substituted = std::collections::HashSet::new();
        let mut unreadable = false;
        let replaced = Self::map_image_entries(value, &mut |attachment_id| {
            let reference = refs.get(attachment_id)?;
            Self::image_marker(host, reference).map_or_else(
                || {
                    unreadable = true;
                    None
                },
                |marker| {
                    substituted.insert(attachment_id.to_owned());
                    Some(marker)
                },
            )
        });
        if !unreadable && substituted.len() == refs.len() {
            return Some(replaced);
        }
        // fr's MCP value keeps raw image blocks in `content`; map them by order
        // when they carry no attachment reference yet.
        if substituted.is_empty()
            && let Some(content) = value.get("content").and_then(Value::as_array)
        {
            let mut image_index = 0;
            let mut blocks = Vec::with_capacity(content.len());
            let mut ok = true;
            for block in content {
                if block.get("type").and_then(Value::as_str) == Some("image") {
                    let Some(reference) = images.get(image_index) else {
                        ok = false;
                        break;
                    };
                    image_index += 1;
                    if let Some(marker) = Self::image_marker(host, reference) {
                        blocks.push(marker);
                    } else {
                        ok = false;
                        break;
                    }
                } else {
                    blocks.push(block.clone());
                }
            }
            if ok && image_index == images.len() {
                let mut replaced = value.clone();
                replaced["content"] = Value::Array(blocks);
                return Some(replaced);
            }
        }
        None
    }

    fn map_image_entries(value: &Value, replace: &mut dyn FnMut(&str) -> Option<Value>) -> Value {
        match value {
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| Self::map_image_entries(item, replace))
                    .collect(),
            ),
            Value::Object(entries) => {
                if entries.get("type").and_then(Value::as_str) == Some("image")
                    && let Some(id) = entries
                        .get("attachment")
                        .and_then(|attachment| attachment.get("attachmentId"))
                        .and_then(Value::as_str)
                    && let Some(replaced) = replace(id)
                {
                    return replaced;
                }
                Value::Object(
                    entries
                        .iter()
                        .map(|(key, item)| (key.clone(), Self::map_image_entries(item, replace)))
                        .collect(),
                )
            }
            _ => value.clone(),
        }
    }

    /// Serves the `projectContent` endpoint: replaces the rendered result with
    /// ordered text/image output when the settled result still matches.
    #[must_use]
    pub fn project_content(&self, frame: &Value) -> Value {
        let Some(token) = frame
            .get("call")
            .and_then(|call| call.get("token"))
            .and_then(Value::as_u64)
        else {
            return Value::Null;
        };
        let stored = self
            .outputs
            .lock()
            .ok()
            .and_then(|mut outputs| outputs.remove(&token));
        let Some(stored) = stored else {
            return Value::Null;
        };
        let result = frame.get("result").cloned().unwrap_or(Value::Null);
        let is_error = result.get("kind").and_then(Value::as_str) != Some("success");
        if is_error {
            let message = result
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str);
            if message != stored.error_message.as_deref() {
                return Value::Null;
            }
            let mut blocks = result
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            blocks.extend(Self::render_output_blocks(
                &stored.output,
                false,
                &crate::runtime::RunSandbox {
                    mode: String::new(),
                    denied: false,
                    enforcement: None,
                },
                RUN_CODE_NAME,
            ));
            return Value::Array(blocks);
        }
        if result.get("value") != stored.value.as_ref() {
            return Value::Null;
        }
        Value::Array(Self::render_output_blocks(
            &stored.output,
            stored.output_truncated,
            &stored.sandbox,
            RUN_CODE_NAME,
        ))
    }

    fn render_output_blocks(
        output: &[OutputEntry],
        truncated: bool,
        sandbox: &crate::runtime::RunSandbox,
        tool_name: &str,
    ) -> Vec<Value> {
        let mut blocks = Vec::new();
        let mut text = String::new();
        let flush = |blocks: &mut Vec<Value>, text: &mut String| {
            if !text.is_empty() {
                blocks.push(json!({ "type": "text", "text": std::mem::take(text) }));
            }
        };
        for entry in output {
            match entry {
                OutputEntry::Text(chunk) => text.push_str(chunk),
                OutputEntry::Image(attachment) => {
                    flush(&mut blocks, &mut text);
                    blocks.push(json!({ "type": "image", "attachment": attachment }));
                }
            }
        }
        flush(&mut blocks, &mut text);
        let mut details = Vec::new();
        if truncated {
            details.push(
                "Program completed. Output was truncated; read current state for missing information without repeating completed actions."
                    .to_owned(),
            );
        }
        if sandbox.enforcement.as_deref() == Some("partial") {
            details.push(PARTIAL_ENFORCEMENT_LINE.to_owned());
        }
        if sandbox.denied {
            details.push(denied_line(&sandbox.mode));
        }
        if !details.is_empty() {
            blocks.push(json!({ "type": "text", "text": details.join("\n") }));
        }
        if blocks.is_empty() {
            blocks.push(json!({
                "type": "text",
                "text": format!("({tool_name} completed with no output)"),
            }));
        }
        blocks
    }

    /// Runs the resolved program under the configured execution mode
    /// (dsh `runtime.run(runtime.resolve(...))`).
    fn run_program(&self, plan: &RunPlan<'_>) -> Result<RunOutcome, String> {
        let program = plan.program;
        let bindings = plan.bindings.clone();
        let timeout_ms = plan.timeout_ms;
        let policy = plan.policy;
        let fused = plan.fused;
        let agent = plan.agent;
        let cwd = plan.cwd;
        if agent.is_some() && plan.owner_allowed {
            let mut spec = crate::kernels::resolve_persistent(
                program.to_owned(),
                bindings,
                Some(cwd.to_path_buf()),
                timeout_ms,
                policy.clone(),
                fused.clone(),
                &self.config,
            )?;
            spec.discard_completion = true;
            let owner = agent;
            let live = |id: &str| self.host.agent_live(id).unwrap_or(false);
            self.in_memory
                .run(&spec, owner, Some(&live))
                .map_err(|error| error.to_string())
        } else {
            let mut spec = crate::runtime::resolve(
                program.to_owned(),
                bindings,
                Some(cwd.to_path_buf()),
                timeout_ms,
                policy.clone(),
                fused.clone(),
                &self.config,
            )?;
            spec.discard_completion = true;
            Ok(crate::runtime::execute(&spec, &self.config, &*self.seams))
        }
    }
}

/// The approval responder bridging the `approval` service (the
/// `peekApprover` closure).
struct BridgeResponder<'a> {
    host: &'a dyn BridgeHost,
}

impl ApprovalResponder for BridgeResponder<'_> {
    fn ask(&self, ask: &escalation::ApprovalAsk) -> escalation::EscalationOutcome {
        self.host
            .ask_approval(ask)
            .unwrap_or(escalation::EscalationOutcome::Unavailable)
    }
}

/// The lane's ordered scheduler face over the host wire.
struct BridgeScheduler {
    host: Arc<dyn BridgeHost>,
}

impl LaneScheduler for BridgeScheduler {
    fn prepare(&self, call: &Value) -> Result<Prepared, String> {
        let reply = self.host.prepare(call)?;
        parse_preparation(&reply)
    }

    fn dispatch_wait(&self, token: u64) -> Result<Settle, String> {
        let reply = self.host.dispatch_wait(token)?;
        Ok(parse_settle(&reply))
    }

    fn finalize(&self, token: u64, result: &Value) -> Result<Value, String> {
        self.host.finalize(token, result)
    }

    fn finish(&self, token: u64, result: &Value) -> Result<Value, String> {
        self.host.finish(token, result)
    }

    fn execution_mode(
        &self,
        agent: Option<&str>,
        name: &str,
        arguments: &Value,
        tool_step: Option<u64>,
    ) -> Mode {
        self.host.execution_mode(agent, name, arguments, tool_step)
    }

    fn cancel(&self, token: u64) {
        self.host.cancel(token);
    }
}

/// The lane's side-effect face over the host wire.
struct BridgeEffects {
    host: Arc<dyn BridgeHost>,
    session_id: Option<String>,
    token: u64,
}

impl LaneEffects for BridgeEffects {
    fn append_event(&self, event_type: &str, data: Value) {
        let Some(session_id) = &self.session_id else {
            return;
        };
        let _ = self.host.append_event(session_id, event_type, data);
    }

    fn shape_dispatch_log(&self, dispatch: &Value) -> Result<Vec<Value>, String> {
        self.host.shape_dispatch_log(dispatch)
    }

    fn defer_contexts(&self, contexts: Vec<Value>, concludes_turn: bool) {
        let _ = self
            .host
            .defer_contexts(self.token, contexts, concludes_turn);
    }
}

/// Parses the `tools` wire `prepare` reply onto the lane vocabulary.
fn parse_preparation(reply: &Value) -> Result<Prepared, String> {
    let exec = reply.get("exec").cloned().unwrap_or(Value::Null);
    match reply
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "dispatch" => Ok(Prepared::Dispatch { exec }),
        "post-result" => Ok(Prepared::PostResult {
            exec,
            result: reply.get("result").cloned().unwrap_or(Value::Null),
        }),
        "final-result" => Ok(Prepared::FinalResult {
            exec,
            result: reply.get("result").cloned().unwrap_or(Value::Null),
        }),
        other => Err(format!("unknown preparation kind {other:?}")),
    }
}

/// Parses the `tools` wire `dispatch-wait` settle reply.
fn parse_settle(reply: &Value) -> Settle {
    let needs_post = reply.get("kind").and_then(Value::as_str) == Some("post-result");
    Settle {
        needs_post,
        result: reply.get("result").cloned().unwrap_or(Value::Null),
    }
}
