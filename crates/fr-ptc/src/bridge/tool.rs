// Rust guideline compliant 2026-11-08
//! The `run_code` tool definition and execute orchestration (dsh
//! `tools/src/ptc.ts` 1:1: `createRunCodeTool`, the `execute` body,
//! `renderValue`, `presentCall`, and the bridge option closures).
//!
//! The language flavor is always TypeScript function-body (decision D1
//! and the sole shipped runtime); the persistent REPL instructions join
//! the description when the deployment selects
//! `execution-mode: persistent-in-memory`. Every model-facing string is
//! verbatim dsh.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::calls::PtcCalls;
use crate::config::{ExecutionMode, PtcConfig};
use crate::escalation::{self, ApprovalResponder, EscalationRequest};
use crate::kernels::InMemoryExecution;
use crate::lane::{DriverLane, LaneEffects, LaneScheduler, Mode, OuterFacts, Prepared, Settle};
use crate::runtime::{BindingNamespace, Cancellation, ExecSeams, PolicyRequest, RunOutcome};

/// The model-facing name of the PTC mode tool (dsh `RUN_CODE_NAME`).
pub const RUN_CODE_NAME: &str = "run_code";

/// The TypeScript function-body flavor description (dsh
/// `TYPESCRIPT_FUNCTION_FLAVOR`, ptc.ts lines 65-69).
const TS_FUNCTION_DESCRIPTION: &str = "Execute a TypeScript program against the available tools. \
Takes two required arguments: `code`, the BODY of an async function (erasable syntax only; \
top-level `await` and `return` work), and `description`, a short summary of what the program \
does. Call tools as `await tools.name(args)` per the declarations in the system prompt. Only \
what you print or return is program output — curate it. Image-bearing subtool results are \
attached after the run.";

/// The TypeScript function-body `code` parameter description (dsh
/// `TYPESCRIPT_FUNCTION_FLAVOR.codeDescription`).
const TS_FUNCTION_CODE_DESCRIPTION: &str = "The program: the body of an async TypeScript function.";

/// The `description` parameter's model-facing description (dsh
/// `RUN_CODE_DESCRIPTION_PARAM_DESCRIPTION`, ptc.ts lines 95-99).
const DESCRIPTION_PARAM_DESCRIPTION: &str = "Clear, concise description of what this program \
does in active voice, 5-10 words (shown in the UI). Examples: \"Count TODO markers across \
packages\"; \"Read failing test and its fixture\"; \"Rename config key in every cordis.yml\".";

/// The persistent REPL usage guidance (dsh
/// `InMemoryExecution.executionInstructions`, persistent.ts lines
/// 288-289 verbatim).
const REPL_INSTRUCTIONS: &str = "The program contains TypeScript REPL statements; only erasable \
syntax is accepted, with no enum or namespaces. Type annotations are advisory. Top-level \
declarations and await are supported; top-level return is not supported. Emit output with \
console.log(...) or a final lossless JSON expression. Only printed values and that final \
expression become program output. Variables, functions, and imported modules remain in memory \
for this Agent across calls. Use await import(...) for modules. Direct filesystem access \
follows this execution's sandbox policy; process.env starts empty. Changing the session \
sandbox mode clears retained variables. An approved sandbox escalation runs in a separate \
temporary environment: it cannot access retained variables, and its declarations are \
discarded afterward. Restart, Agent disposal, cancellation, timeout, output overflow, or \
process failure clears the environment. If a variable is undefined, recreate it and reacquire \
its resources. State is not restored from the conversation, and failed evaluations can leave \
earlier mutations in memory. Redeclaring an existing let, const, or class name fails; assign \
to a mutable binding or use a new name. Await all tool calls; background callbacks cannot call \
tools after their evaluation ends. Await child-process completion before ending an \
evaluation; raw subprocess output belongs to whichever evaluation is active when it arrives.";

/// The session-directory sentence every mounted runtime appends (dsh
/// `createRunCodeTool`'s description getter).
const SESSION_DIRECTORY_SENTENCE: &str = " Each program starts in the Session's current \
directory. Running programs keep their initial directory.";

/// The escalation guidance appended to the description and the denied
/// render line (dsh `escalationGuidance`, ptc.ts lines 122-125).
const ESCALATION_GUIDANCE: &str = " A sandbox escalation approves this complete program for one \
execution only. Nested tools retain their own policies and approvals. Request wider access \
only after evidence of a denial. Earlier effects may already have completed: inspect them \
before explicitly retrying. Programs are never replayed automatically.";

/// The `run_code` output schema (dsh `output.schema`, ptc.ts
/// lines 353-369 verbatim).
const OUTPUT_SCHEMA: &str = r#"{
  "type": "object",
  "additionalProperties": false,
  "properties": {
    "logs": { "type": "array", "required": true, "items": { "type": "string" } },
    "result": { "type": "json" },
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

/// Two-space JSON presentation (dsh `JSON_INDENT`).
const JSON_INDENT: &str = "  ";

/// ECMAScript caps `JSON.stringify`'s `space` at ten characters (dsh
/// `MAX_JSON_INDENT_CHARS`).
const MAX_JSON_INDENT_CHARS: usize = 10;

/// The tool `description` for the deployment (dsh description getter:
/// flavor, persistent instructions, directory sentence, guidance).
#[must_use]
pub fn tool_description(config: &PtcConfig) -> String {
    let mut description = String::from(TS_FUNCTION_DESCRIPTION);
    if config.execution_mode == ExecutionMode::PersistentInMemory {
        description.push(' ');
        description.push_str(REPL_INSTRUCTIONS);
    }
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
        config.timeout_ms, config.max_timeout_ms
    );
    json!({
        "type": "object",
        "properties": {
            "code": {
                "type": "string",
                "description": TS_FUNCTION_CODE_DESCRIPTION,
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
    })
}

/// Renders one JSON value iteratively (dsh `renderJsonValue`, ptc.ts
/// lines 214-281).
///
/// The total indentation caps at ten characters, deeper subtrees go
/// compact, and the traversal never recurses. The
/// task stack mirrors the dsh push order exactly — the closing bracket
/// first, then each element's value/separator pair in reverse index
/// order with the separator pushed after its value (the stack pops it
/// first).
fn render_json_value(value: &Value) -> String {
    enum Task<'a> {
        /// One literal chunk (separator, key spellings, brackets).
        Text(String),
        /// One value at its depth under the compact flag.
        Value(&'a Value, usize, bool),
    }
    let mut chunks = String::new();
    let mut tasks = vec![Task::Value(value, 0, false)];
    while let Some(task) = tasks.pop() {
        match task {
            Task::Text(text) => chunks.push_str(&text),
            Task::Value(current, depth, compact) => match current {
                Value::Null => chunks.push_str("null"),
                Value::Bool(flag) => chunks.push_str(if *flag { "true" } else { "false" }),
                Value::Number(number) => chunks.push_str(&number.to_string()),
                Value::String(text) => chunks.push_str(&json!(text).to_string()),
                Value::Array(items) => {
                    chunks.push('[');
                    if items.is_empty() {
                        chunks.push(']');
                        continue;
                    }
                    let child_compact =
                        compact || (depth + 1) * JSON_INDENT.len() > MAX_JSON_INDENT_CHARS;
                    let child_depth = depth + 1;
                    // The dsh closing text carries the trailing
                    // bracket; the non-compact spelling starts with a
                    // newline and the parent indentation.
                    tasks.push(Task::Text(if child_compact {
                        "]".to_owned()
                    } else {
                        format!("\n{}]", JSON_INDENT.repeat(depth))
                    }));
                    for (index, item) in items.iter().enumerate().rev() {
                        tasks.push(Task::Value(item, child_depth, child_compact));
                        let separator = if child_compact {
                            if index == 0 {
                                String::new()
                            } else {
                                ",".to_owned()
                            }
                        } else {
                            let mut text = String::new();
                            text.push(if index == 0 { '\n' } else { ',' });
                            if index != 0 {
                                text.push('\n');
                            }
                            for _ in 0..child_depth {
                                text.push_str(JSON_INDENT);
                            }
                            text
                        };
                        tasks.push(Task::Text(separator));
                    }
                }
                Value::Object(entries) => {
                    chunks.push('{');
                    if entries.is_empty() {
                        chunks.push('}');
                        continue;
                    }
                    let child_compact =
                        compact || (depth + 1) * JSON_INDENT.len() > MAX_JSON_INDENT_CHARS;
                    let child_depth = depth + 1;
                    tasks.push(Task::Text(if child_compact {
                        "}".to_owned()
                    } else {
                        format!("\n{}}}", JSON_INDENT.repeat(depth))
                    }));
                    for (index, key) in entries.keys().enumerate().rev() {
                        tasks.push(Task::Value(&entries[key], child_depth, child_compact));
                        let mut text = String::new();
                        if index != 0 {
                            text.push(',');
                        }
                        if child_compact {
                            text.push_str(&json!(key).to_string());
                            text.push(':');
                        } else {
                            text.push('\n');
                            for _ in 0..child_depth {
                                text.push_str(JSON_INDENT);
                            }
                            text.push_str(&json!(key).to_string());
                            text.push_str(": ");
                        }
                        tasks.push(Task::Text(text));
                    }
                }
            },
        }
    }
    chunks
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
    let rendered = match value.get("result") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => render_json_value(other),
        None => String::new(),
    };
    let logs = value
        .get("logs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut parts: Vec<String> = vec![
        logs.iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        rendered,
    ];
    parts.retain(|part| !part.is_empty());
    let sandbox = value.get("sandbox");
    if sandbox
        .and_then(|sandbox| sandbox.get("enforcement"))
        .and_then(Value::as_str)
        == Some("partial")
    {
        parts.push(PARTIAL_ENFORCEMENT_LINE.to_owned());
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
        parts.push(denied_line(mode));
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
    fn execution_mode(&self, name: &str, arguments: &Value) -> Mode;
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
    /// The global-layer tool listing (the `tools` wire `list-all`).
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn list_tools(&self, agent: Option<&str>) -> Result<Vec<Value>, String>;
}

/// The parsed execute inputs threaded into the admitted run body.
struct RunInputs {
    /// The calling agent, when bound.
    agent: Option<String>,
    /// The model-issued call id.
    call_id: String,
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
fn map_run_outcome(outcome: RunOutcome) -> Result<Value, ExecuteReply> {
    let Some(failure) = outcome.error else {
        let mut value = json!({
            "logs": outcome.logs,
            "sandbox": {
                "mode": outcome.sandbox.mode,
                "denied": outcome.sandbox.denied,
            },
        });
        if let Some(enforcement) = outcome.sandbox.enforcement {
            value["sandbox"]["enforcement"] = json!(enforcement);
        }
        if let Some(result) = outcome.value {
            value["result"] = result;
        }
        return Ok(value);
    };
    let logs_text = if outcome.logs.is_empty() {
        String::new()
    } else {
        format!("\nCaptured output:\n{}", outcome.logs.join("\n"))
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
    let sandbox_text = format!(
        "\nFile sandbox: {}{enforcement_text}{denied_text}.",
        outcome.sandbox.mode
    );
    let guidance = if outcome.sandbox.denied {
        ESCALATION_GUIDANCE
    } else {
        ""
    };
    Err(ExecuteReply::Error {
        code: Some("CODE_RUN_FAILED"),
        message: format!(
            "code run failed ({}): {}{}{}{guidance}",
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

        let caller = Cancellation::new();
        let inputs = RunInputs {
            agent,
            call_id,
            program,
            timeout_ms,
            sandbox_permissions,
            justification,
        };
        let run = |fused: &Cancellation| self.run_admitted(&inputs, fused, &call);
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
    fn run_admitted(
        &self,
        inputs: &RunInputs,
        fused: &Cancellation,
        call: &Value,
    ) -> Result<Value, ExecuteReply> {
        let agent = inputs.agent.as_deref();
        let call_id = inputs.call_id.as_str();
        let program = inputs.program.as_str();
        let timeout_ms = inputs.timeout_ms;
        let (policy, cwd, owner_allowed) = self.resolve_authority(inputs, fused)?;
        let token = call.get("token").and_then(Value::as_u64).unwrap_or(0);
        let root_call_id = call
            .get("rootCallId")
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
            },
        );
        let bindings = self.bindings(&lane, agent);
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
        map_run_outcome(outcome.map_err(|message| ExecuteReply::Error {
            code: None,
            message,
        })?)
    }

    /// Builds the run-scoped `tools` binding namespace (dsh
    /// `createRunCodeTool`'s `functions` table: the calling agent's
    /// visible set minus the reserved transport, under the
    /// `ToolCallError` contract).
    fn bindings(&self, lane: &Arc<DriverLane>, agent: Option<&str>) -> Vec<BindingNamespace> {
        let schemas = self.host.list_tools(agent).unwrap_or_default();
        let functions = schemas
            .iter()
            .filter_map(|schema| {
                let name = schema.get("name").and_then(Value::as_str)?;
                if name == RUN_CODE_NAME {
                    return None;
                }
                let binding = lane.bind(name, schema.get("schema").cloned());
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
        match self.config.execution_mode {
            ExecutionMode::PersistentInMemory => {
                let spec = crate::kernels::resolve_persistent(
                    program.to_owned(),
                    bindings,
                    Some(cwd.to_path_buf()),
                    timeout_ms,
                    policy.clone(),
                    fused.clone(),
                    &self.config,
                )?;
                let owner = agent.filter(|_| plan.owner_allowed);
                let live = |id: &str| self.host.agent_live(id).unwrap_or(false);
                self.in_memory
                    .run(&spec, owner, Some(&live))
                    .map_err(|error| error.to_string())
            }
            ExecutionMode::PerCall => {
                let spec = crate::runtime::resolve(
                    program.to_owned(),
                    bindings,
                    Some(cwd.to_path_buf()),
                    timeout_ms,
                    policy.clone(),
                    fused.clone(),
                    &self.config,
                )?;
                Ok(crate::runtime::execute(&spec, &self.config, &*self.seams))
            }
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

    fn execution_mode(&self, name: &str, arguments: &Value) -> Mode {
        self.host.execution_mode(name, arguments)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{ChildDouble, ScriptedExit, ScriptedReader, ScriptedSeams};
    use std::sync::Mutex;

    /// The scripted host face: canned replies plus the recorded calls.
    #[derive(Debug, Default)]
    struct FakeHost {
        policy: Mutex<Option<PolicyRequest>>,
        tools: Mutex<Vec<Value>>,
        prepared: Mutex<Vec<Value>>,
        appended: Mutex<Vec<(String, Value)>>,
    }

    impl BridgeHost for FakeHost {
        fn prepare(&self, call: &Value) -> Result<Value, String> {
            self.prepared
                .lock()
                .expect("prepared lock")
                .push(call.clone());
            Ok(
                json!({ "kind": "final-result", "exec": { "token": 1 }, "result": {
                "kind": "success", "value": "ok", "content": [], "additionalContexts": [],
            } }),
            )
        }
        fn dispatch_wait(&self, _token: u64) -> Result<Value, String> {
            Err("unused".to_owned())
        }
        fn finalize(&self, _token: u64, result: &Value) -> Result<Value, String> {
            Ok(result.clone())
        }
        fn finish(&self, _token: u64, result: &Value) -> Result<Value, String> {
            Ok(result.clone())
        }
        fn execution_mode(&self, _name: &str, _arguments: &Value) -> Mode {
            Mode::Exclusive
        }
        fn cancel(&self, _token: u64) {}
        fn abort_state(&self, _token: u64) -> Result<bool, String> {
            Ok(false)
        }
        fn append_event(
            &self,
            session_id: &str,
            event_type: &str,
            data: Value,
        ) -> Result<(), String> {
            self.appended
                .lock()
                .expect("appended lock")
                .push((format!("{session_id}/{event_type}"), data));
            Ok(())
        }
        fn shape_dispatch_log(&self, _dispatch: &Value) -> Result<Vec<Value>, String> {
            Ok(Vec::new())
        }
        fn defer_contexts(
            &self,
            _token: u64,
            _contexts: Vec<Value>,
            _concludes_turn: bool,
        ) -> Result<(), String> {
            Ok(())
        }
        fn resolve_policy(&self, session: Option<&str>) -> Result<PolicyRequest, String> {
            Ok(self
                .policy
                .lock()
                .expect("policy lock")
                .clone()
                .map_or_else(
                    || PolicyRequest {
                        mode: "workspace-write".to_owned(),
                        workspace_root: "/ws".to_owned(),
                        session_id: session.map(str::to_owned),
                    },
                    |policy| PolicyRequest {
                        session_id: session.map(str::to_owned).or(policy.session_id),
                        ..policy
                    },
                ))
        }
        fn working_directory(
            &self,
            _agent: Option<&str>,
        ) -> Result<Option<std::path::PathBuf>, String> {
            Ok(Some(std::path::PathBuf::from("/ws")))
        }
        fn ask_approval(
            &self,
            _ask: &escalation::ApprovalAsk,
        ) -> Result<escalation::EscalationOutcome, String> {
            Ok(escalation::EscalationOutcome::Unavailable)
        }
        fn agent_live(&self, _agent: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn list_tools(&self, _agent: Option<&str>) -> Result<Vec<Value>, String> {
            Ok(self.tools.lock().expect("tools lock").clone())
        }
    }

    /// One scripted child plus the seams and host over it.
    fn rig() -> (ChildDouble, Arc<ScriptedSeams>, Arc<FakeHost>, Bridge) {
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        let seams = ScriptedSeams::with_child(halves);
        let concrete: Arc<ScriptedSeams> = Arc::clone(&seams);
        let dyn_seams: Arc<dyn ExecSeams> = concrete;
        let host = Arc::new(FakeHost::default());
        let bridge = Bridge::new(
            PtcConfig::default(),
            dyn_seams,
            Arc::new(InMemoryExecution::new(
                PtcConfig::default(),
                Arc::new(LocalSeamsStub),
                Arc::new(crate::kernels::PolicyWatch::new()),
            )),
            Arc::new(PtcCalls::new()),
            Arc::clone(&host) as Arc<dyn BridgeHost>,
            10,
        );
        (child, seams, host, bridge)
    }

    /// The in-memory table's seams never spawn in these tests.
    struct LocalSeamsStub;
    impl ExecSeams for LocalSeamsStub {
        fn resolve_executable(
            &self,
            name: &str,
        ) -> Result<std::path::PathBuf, crate::runtime::ResolveExecutableError> {
            Err(crate::runtime::ResolveExecutableError::NotFound(
                name.to_owned(),
            ))
        }
        fn spawn(
            &self,
            _request: &crate::runtime::SpawnRequest,
        ) -> Result<crate::runtime::SpawnedChild, std::io::Error> {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn confine(
            &self,
            _argv: Vec<String>,
            _policy: &PolicyRequest,
        ) -> Result<crate::runtime::ConfinedArgv, crate::runtime::ConfineError> {
            Err(crate::runtime::ConfineError::Other("unused".to_owned()))
        }
        fn classify_runner_failure(
            &self,
            _exit_code: Option<i32>,
            _stderr_tail: &str,
            _rules: &[crate::runtime::RunnerFailureRule],
        ) -> Option<String> {
            None
        }
        fn is_spawn_failure(
            &self,
            _error: &std::io::Error,
            _runner: Option<&str>,
            _workdir: &std::path::Path,
        ) -> bool {
            false
        }
    }

    fn exec_frame(code: &str, description: &str) -> Value {
        json!({
            "call": {
                "token": 7,
                "callId": "call-1",
                "rootCallId": "root-1",
                "name": "run_code",
                "agent": "agent-1",
                "arguments": { "code": code, "description": description },
            }
        })
    }

    #[test]
    fn registration_carries_the_verbatim_definition() {
        let registration = tool_registration(&PtcConfig::default());
        assert_eq!(registration["name"], json!("run_code"));
        let description = registration["description"].as_str().unwrap_or_default();
        assert!(
            description.starts_with("Execute a TypeScript program against the available tools."),
            "the TS function-body flavor: {description}"
        );
        assert!(
            description.contains("Each program starts in the Session's current directory."),
            "the directory sentence: {description}"
        );
        assert!(
            description.contains("A sandbox escalation approves this complete program"),
            "the guidance: {description}"
        );
        assert!(
            !description.contains("TypeScript REPL statements"),
            "per-call mode keeps the REPL instructions out: {description}"
        );
        let parameters = &registration["parameters"];
        assert_eq!(
            parameters["required"],
            json!(["code", "description"]),
            "the two required arguments"
        );
        // Every parameter row pins against the dsh catalog entry
        // (docs/tool-catalog.md `run_code`): type, model-facing
        // description text, and the escalation enum (the bt contract's
        // 形状/约束 scenario pairs).
        let properties = &parameters["properties"];
        assert_eq!(
            properties["code"],
            json!({
                "type": "string",
                "description": "The program: the body of an async TypeScript function.",
            })
        );
        assert_eq!(
            properties["description"],
            json!({
                "type": "string",
                "description": "Clear, concise description of what this program does in active voice, 5-10 words (shown in the UI). Examples: \"Count TODO markers across packages\"; \"Read failing test and its fixture\"; \"Rename config key in every cordis.yml\".",
            })
        );
        assert_eq!(properties["timeoutMs"]["type"], json!("number"));
        assert_eq!(
            properties["sandbox_permissions"],
            json!({
                "type": "string",
                "enum": ["workspace-write", "danger-full-access"],
                "description": "Wider sandbox mode for this complete program execution; requires justification and approval.",
            })
        );
        assert_eq!(
            properties["justification"],
            json!({
                "type": "string",
                "description": "Reason this complete program needs wider access, shown to the user for approval. Use the language of the user’s current request.",
            })
        );
        for optional in ["timeoutMs", "sandbox_permissions", "justification"] {
            assert!(
                !parameters["required"]
                    .as_array()
                    .is_some_and(|required| required.iter().any(|name| name == optional)),
                "{optional} stays optional"
            );
        }
        assert_eq!(
            parameters["properties"]["timeoutMs"]["description"],
            json!(
                "Positive elapsed-time budget in milliseconds, including nested tool and approval waits. Default 120000; capped at 600000. Zero does not disable the deadline."
            )
        );
        assert_eq!(
            registration["output"]["schema"]["properties"]["sandbox"]["properties"]["mode"]["enum"],
            json!(["read-only", "workspace-write", "danger-full-access"])
        );
        assert_eq!(
            registration["execute"],
            json!({ "service": "ptc", "method": 1 })
        );
        assert_eq!(
            registration["output"]["render"],
            json!({ "service": "ptc", "method": 2 })
        );
        assert_eq!(
            registration["presentCall"],
            json!({ "service": "ptc", "method": 3 })
        );

        // The persistent flavor joins the REPL instructions.
        let persistent = tool_registration(&PtcConfig {
            execution_mode: ExecutionMode::PersistentInMemory,
            ..PtcConfig::default()
        });
        assert!(
            persistent["description"]
                .as_str()
                .unwrap_or_default()
                .contains("TypeScript REPL statements"),
            "the persistent flavor appends the REPL guidance"
        );
    }

    #[test]
    fn render_covers_the_value_and_notice_arms() {
        // String results render verbatim; logs join above.
        let blocks = render_result(&json!({
            "logs": ["line1", "line2"],
            "result": "done",
            "sandbox": { "mode": "workspace-write", "denied": false },
        }));
        assert_eq!(
            blocks,
            vec![json!({ "type": "text", "text": "line1\nline2\ndone" })]
        );

        // Non-string results take the iterative JSON presentation.
        let blocks = render_result(&json!({
            "logs": [],
            "result": [1, { "a": true }],
            "sandbox": { "mode": "workspace-write", "denied": false },
        }));
        assert_eq!(
            blocks[0]["text"],
            json!("[\n  1,\n  {\n    \"a\": true\n  }\n]")
        );

        // Partial enforcement and denial notices append; the denied arm
        // carries the escalation guidance.
        let blocks = render_result(&json!({
            "logs": [],
            "result": "x",
            "sandbox": { "mode": "workspace-write", "denied": true, "enforcement": "partial" },
        }));
        let text = blocks[0]["text"].as_str().unwrap_or_default();
        assert!(text.contains("File sandbox enforcement is partial on this host."));
        assert!(text.contains("The workspace-write file sandbox denied an operation."));
        assert!(text.contains("A sandbox escalation approves this complete program"));

        // Nothing at all prints the fixed empty-output sentence.
        let blocks = render_result(&json!({
            "logs": [],
            "sandbox": { "mode": "read-only", "denied": false },
        }));
        assert_eq!(
            blocks,
            vec![json!({ "type": "text", "text": "(run_code completed with no output)" })]
        );
    }

    #[test]
    fn present_call_titles_the_description() {
        let view = present_call(&json!({
            "code": "return 1",
            "description": "Add two numbers",
        }));
        assert_eq!(view["card"], json!("generic"));
        assert_eq!(view["title"], json!("Add two numbers"));
        assert_eq!(view["kind"], json!("execute"));
        assert_eq!(view["rawInput"], json!("return 1"));
    }

    #[test]
    fn execute_refuses_bad_arguments_before_anything_runs() {
        let (_child, _seams, _host, bridge) = rig();
        let reply = bridge.execute(&exec_frame("return 1", "   "));
        match reply {
            ExecuteReply::Error { code, message } => {
                assert!(code.is_none(), "argument refusals carry no code");
                assert_eq!(message, "invalid description: expected a non-empty string");
            }
            other @ ExecuteReply::Value(_) => {
                panic!("expected the description refusal, got {other:?}")
            }
        }
        let frame = json!({ "call": {
            "token": 7, "callId": "call-1", "name": "run_code", "agent": "agent-1",
            "arguments": { "code": "return 1", "description": "ok", "timeoutMs": -1 },
        }});
        match bridge.execute(&frame) {
            ExecuteReply::Error { message, .. } => {
                assert_eq!(
                    message,
                    "invalid timeoutMs: expected a positive finite number"
                );
            }
            other @ ExecuteReply::Value(_) => panic!("expected the timeout refusal, got {other:?}"),
        }
        let frame = json!({ "call": {
            "token": 7, "callId": "call-1", "name": "run_code", "agent": "agent-1",
            "arguments": { "code": "return 1", "description": "ok", "sandbox_permissions": "workspace-write" },
        }});
        match bridge.execute(&frame) {
            ExecuteReply::Error { message, .. } => {
                assert_eq!(
                    message,
                    "invalid escalation: sandbox_permissions requires a justification"
                );
            }
            other @ ExecuteReply::Value(_) => panic!("expected the pairing refusal, got {other:?}"),
        }
    }

    #[test]
    fn execute_happy_path_runs_the_program_and_shapes_the_output() {
        let (child, _seams, _host, bridge) = rig();
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "log", "text": "hello" }));
        child.send(&json!({ "type": "done", "value": ["ok"] }));
        let reply = bridge.execute(&exec_frame("return 1", "Add two numbers"));
        let value = match reply {
            ExecuteReply::Value(value) => value,
            other @ ExecuteReply::Error { .. } => {
                panic!("expected the canonical value, got {other:?}")
            }
        };
        assert_eq!(value["logs"], json!(["hello"]));
        assert_eq!(value["result"], json!("ok"));
        assert_eq!(
            value["sandbox"],
            json!({ "mode": "workspace-write", "denied": false })
        );
    }

    #[test]
    fn execute_failure_carries_the_code_run_failed_text() {
        let (child, _seams, _host, bridge) = rig();
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "log", "text": "partial" }));
        child.send(&json!({
            "type": "done",
            "error": { "kind": "exception", "message": "boom" },
        }));
        let reply = bridge.execute(&exec_frame("throw new Error('boom')", "Fail on purpose"));
        match reply {
            ExecuteReply::Error { code, message } => {
                assert_eq!(code, Some("CODE_RUN_FAILED"));
                assert!(
                    message.starts_with(
                        "code run failed (exception): boom\nCaptured output:\npartial"
                    ),
                    "the failure text: {message}"
                );
                assert!(
                    message.contains("\nFile sandbox: workspace-write."),
                    "the sandbox line: {message}"
                );
                assert!(
                    !message.contains("A sandbox escalation approves"),
                    "no guidance without a denial: {message}"
                );
            }
            other @ ExecuteReply::Value(_) => panic!("expected the coded failure, got {other:?}"),
        }
    }
}
