// Rust guideline compliant 2026-12-18
//! The `ptcRuntime` service face (dsh `ctx.ptcRuntime` projected onto the
//! fr dynamic channel).
//!
//! The service exposes the generic PTC execution seam the workflow engine
//! consumes: synchronous validation (`parse`), non-blocking run starts and
//! polls, cancellation, and endpoint-backed bindings. Binding endpoint calls
//! carry `{runTag, args}` so one provider can serve concurrent runs; an
//! endpoint marked `wait` polls while its reply is `{"pending": true}`
//! (the fr carrier for the dsh in-process promise returned by a binding
//! function).

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_wire::services::ptc_runtime as wire;
use serde_json::{Value, json};

use crate::bindings::NamespaceDecl;
use crate::config::{LaunchKind, PtcConfig};
use crate::kernels::InMemoryExecution;
use crate::ledger::LedgerFailure;
use crate::outbound::Outbound;
use crate::runtime;
use crate::runtime::{
    BindingFn, BindingNamespace, Cancellation, ExecSeams, PolicyRequest, RunOutcome,
};

/// The poll interval for endpoint bindings that opt into `wait` polling.
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// One live or settled run's handle state.
#[derive(Debug)]
struct RunState {
    /// The run's cancellation handle (shared with the runtime).
    cancel: Cancellation,
    /// The calling session id (sandbox/mode invalidation key).
    session_id: Option<String>,
    /// The sandbox mode the run was admitted under: a `sandbox/mode` event
    /// with the same mode is not a change and must not cancel the run.
    mode: String,
    /// The settled outcome JSON, once available.
    outcome: Mutex<Option<Value>>,
}

impl RunState {
    const fn new(cancel: Cancellation, session_id: Option<String>, mode: String) -> Self {
        Self {
            cancel,
            session_id,
            mode,
            outcome: Mutex::new(None),
        }
    }
}

/// The generic PTC runtime service over the active plugin's config.
pub struct PtcRuntimeService {
    config: PtcConfig,
    seams: Arc<dyn ExecSeams>,
    in_memory: Arc<InMemoryExecution>,
    outbound: Outbound,
    runs: Mutex<HashMap<String, Arc<RunState>>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    closed: AtomicBool,
}

impl std::fmt::Debug for PtcRuntimeService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PtcRuntimeService")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl PtcRuntimeService {
    /// Builds the service over the activation's runtime faces.
    #[must_use]
    pub fn new(
        config: PtcConfig,
        seams: Arc<dyn ExecSeams>,
        in_memory: Arc<InMemoryExecution>,
        outbound: Outbound,
    ) -> Self {
        Self {
            config,
            seams,
            in_memory,
            outbound,
            runs: Mutex::new(HashMap::new()),
            threads: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
        }
    }

    /// Serves one `ptcRuntime` method (the fr-wire 100+ band).
    ///
    /// # Errors
    ///
    /// The request validation, runtime, or unknown-method refusal.
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("ptcRuntime payload must be JSON: {error}"))?
        };
        let reply = match method {
            wire::METHOD_DESCRIBE => self.describe(),
            wire::METHOD_START => self.start(&request)?,
            wire::METHOD_POLL => self.poll(&request)?,
            wire::METHOD_CANCEL => self.cancel(&request)?,
            wire::METHOD_PARSE => self.parse(&request)?,
            other => return Err(format!("fr-ptc ptcRuntime provides no method {other}")),
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("ptcRuntime reply encode failed: {error}"))
    }

    /// The runtime descriptor the workflow engine reads before starting.
    fn describe(&self) -> Value {
        let program_format = "scoped-repl";
        let sandbox_mode = self
            .outbound
            .require_json(
                "sandbox-policy",
                fr_wire::services::sandbox_policy::METHOD_SANDBOX_MODE,
                &json!({}),
            )
            .ok()
            .and_then(|reply| reply.get("mode").and_then(Value::as_str).map(str::to_owned));
        json!({
            "language": "typescript",
            "isolation": "process",
            "programFormat": program_format,
            "retainsState": true,
            "sandboxMode": sandbox_mode,
        })
    }

    /// Validates and starts one generic program run, returning its id.
    #[expect(
        clippy::too_many_lines,
        reason = "the start path mirrors the dsh runtime launch sequence"
    )]
    fn start(&self, request: &Value) -> Result<Value, String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("ptc-runtime-node: run after disposal".to_owned());
        }
        let program = request
            .get("program")
            .and_then(Value::as_str)
            .ok_or_else(|| "ptcRuntime start payload requires program".to_owned())?
            .to_owned();
        let run_tag = request
            .get("runTag")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let cwd = request
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let timeout_ms = match request.get("timeout_ms") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_f64()
                    .ok_or_else(|| "ptcRuntime timeout_ms must be a number or null".to_owned())?,
            ),
        };
        let policy = parse_policy(
            request
                .get("policy")
                .ok_or_else(|| "ptcRuntime start payload requires policy".to_owned())?,
        )?;
        let cancel = Cancellation::new();
        let bindings = self.parse_bindings(request, run_tag.as_deref(), &cancel)?;
        let run_id = uuid::Uuid::new_v4().to_string();
        let requested_format = request
            .get("programFormat")
            .and_then(Value::as_str)
            .unwrap_or("scoped-repl");
        let format = match requested_format {
            "function-body" => crate::runtime::ProgramFormat::FunctionBody,
            "scoped-repl" => crate::runtime::ProgramFormat::ScopedRepl,
            other => {
                return Err(format!(
                    "ptc-runtime-node: unsupported program format {other:?}"
                ));
            }
        };
        let mut spec = crate::kernels::resolve_persistent(
            program,
            bindings,
            cwd,
            timeout_ms,
            policy.clone(),
            cancel.clone(),
            &self.config,
        )?;
        spec.program_format = format;
        let state = Arc::new(RunState::new(cancel, policy.session_id, policy.mode));
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(run_id.clone(), Arc::clone(&state));
        let config = self.config.clone();
        let seams = Arc::clone(&self.seams);
        let in_memory = Arc::clone(&self.in_memory);
        let entry = Arc::clone(&state);
        let handle = match std::thread::Builder::new()
            .name("fr-ptc-runtime-run".to_owned())
            .spawn(move || {
                in_memory.watch().wait(spec.policy.session_id.as_deref());
                let outcome = if spec.cancel.is_cancelled() {
                    abort_outcome(&spec.policy.mode)
                } else if spec.program_format == crate::runtime::ProgramFormat::FunctionBody {
                    runtime::execute(&spec, &config, &*seams)
                } else {
                    match in_memory.run(&spec, None, None) {
                        Ok(outcome) => outcome,
                        Err(error) => RunOutcome {
                            logs: Vec::new(),
                            output: Vec::new(),
                            output_truncated: false,
                            value: None,
                            error: Some(LedgerFailure {
                                kind: crate::ledger::LedgerFailureKind::WorkerExit,
                                message: error.to_string(),
                            }),
                            sandbox: crate::runtime::RunSandbox {
                                mode: spec.policy.mode.clone(),
                                denied: false,
                                enforcement: None,
                            },
                        },
                    }
                };
                *entry
                    .outcome
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(outcome_json(&outcome));
            }) {
            Ok(handle) => handle,
            Err(error) => {
                self.runs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&run_id);
                return Err(format!("ptcRuntime run thread spawn failed: {error}"));
            }
        };
        {
            let mut threads = self
                .threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            threads.retain(|thread| !thread.is_finished());
            threads.push(handle);
        }
        Ok(json!({ "run_id": run_id }))
    }

    /// Parses the endpoint-backed binding declaration.
    fn parse_bindings(
        &self,
        request: &Value,
        run_tag: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<Vec<BindingNamespace>, String> {
        let mut namespaces = Vec::new();
        let Some(raw_bindings) = request.get("bindings") else {
            return Ok(Vec::new());
        };
        let Some(entries) = raw_bindings.as_array() else {
            return Err("ptcRuntime bindings must be an array".to_owned());
        };
        for entry in entries {
            let global = entry
                .get("global")
                .and_then(Value::as_str)
                .ok_or_else(|| "ptcRuntime binding namespace requires global".to_owned())?;
            let functions = entry
                .get("functions")
                .and_then(Value::as_object)
                .ok_or_else(|| "ptcRuntime binding namespace requires functions".to_owned())?;
            let mut names = Vec::with_capacity(functions.len());
            let mut table = BTreeMap::new();
            for (name, descriptor) in functions {
                let service = descriptor
                    .get("service")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("ptcRuntime binding {global}.{name} requires service"))?
                    .to_owned();
                let method = descriptor
                    .get("method")
                    .and_then(Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| format!("ptcRuntime binding {global}.{name} requires method"))?;
                let wait = descriptor
                    .get("wait")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                names.push(name.clone());
                table.insert(
                    name.clone(),
                    endpoint_binding(
                        self.outbound,
                        service,
                        method,
                        run_tag.map(str::to_owned),
                        wait,
                        cancel.clone(),
                    ),
                );
            }
            namespaces.push(BindingNamespace {
                decl: NamespaceDecl {
                    global: global.to_owned(),
                    names,
                    error_class: None,
                },
                functions: table,
            });
        }
        Ok(namespaces)
    }

    /// Returns a pending marker or the settled outcome (consumed once).
    fn poll(&self, request: &Value) -> Result<Value, String> {
        let run_id = request
            .get("run_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "ptcRuntime poll payload requires run_id".to_owned())?;
        let state = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_id)
            .cloned()
            .ok_or_else(|| format!("ptcRuntime: unknown run {run_id}"))?;
        let outcome = {
            let mut slot = state
                .outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.take()
        };
        let Some(outcome) = outcome else {
            return Ok(json!({ "status": "pending" }));
        };
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(run_id);
        Ok(json!({ "status": "done", "outcome": outcome }))
    }

    /// Cancels one run (idempotent; first reason wins inside the handle).
    fn cancel(&self, request: &Value) -> Result<Value, String> {
        let run_id = request
            .get("run_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "ptcRuntime cancel payload requires run_id".to_owned())?;
        let reason = request
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("execution canceled")
            .to_owned();
        let state = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_id)
            .cloned();
        if let Some(state) = state {
            state.cancel.cancel(reason);
        }
        Ok(json!({}))
    }

    /// Synchronously parses a workflow script body (the host-side
    /// `new vm.Script` check). The embedded launch carrier has no Node
    /// executable to run the parse helper, so it accepts here and lets
    /// the guest parse report the failure during execution.
    #[expect(
        clippy::too_many_lines,
        reason = "the parse child write/read/wait/timeout/kill lifecycle reads as one bounded flow"
    )]
    fn parse(&self, request: &Value) -> Result<Value, String> {
        let body = request
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| "ptcRuntime parse payload requires body".to_owned())?;
        let name = request
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("workflow");
        if self.config.launch.kind == LaunchKind::Embedded {
            return Ok(json!({}));
        }
        let executable = self
            .seams
            .resolve_executable(&self.config.launch.executable)
            .map_err(|error| format!("ptcRuntime parse: {error}"))?;
        let name_json = serde_json::to_string(name)
            .map_err(|error| format!("ptcRuntime parse name encode failed: {error}"))?;
        let script = format!(
            "import {{ Script }} from 'node:vm';\n\
             const chunks = [];\n\
             for await (const chunk of process.stdin) chunks.push(chunk);\n\
             const source = Buffer.concat(chunks).toString('utf8');\n\
             try {{\n\
               new Script('(async () => {{\\n' + source + '\\n}})()', {{ filename: 'workflow:' + {name_json}, lineOffset: -1 }});\n\
             }} catch (error) {{\n\
               process.stdout.write(String(error));\n\
               process.exit(2);\n\
             }}\n"
        );
        let mut child = std::process::Command::new(&executable)
            .args(["--input-type=module", "--eval", &script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("ptcRuntime parse spawn failed: {error}"))?;
        let input = body.as_bytes().to_vec();
        let stdin = child.stdin.take();
        let writer = std::thread::spawn(move || -> std::io::Result<()> {
            use std::io::Write as _;
            if let Some(mut stdin) = stdin {
                stdin.write_all(&input)?;
            }
            Ok(())
        });
        let stdout = read_stream(child.stdout.take());
        let stderr = read_stream(child.stderr.take());
        // A hung or misconfigured executable must not block the caller's
        // service call forever: bound the parse child by the configured
        // run deadline (the out-of-range fallbacks are defensive).
        let max_ms = if self.config.max_timeout_ms.is_finite() {
            self.config.max_timeout_ms.clamp(1.0, 600_000.0)
        } else {
            600_000.0
        };
        let budget_ms = if self.config.timeout_ms.is_finite() {
            self.config.timeout_ms.clamp(1.0, max_ms)
        } else {
            30_000.0
        };
        let deadline = Instant::now() + Duration::from_secs_f64(budget_ms / 1000.0);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(WAIT_POLL_INTERVAL);
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = writer.join();
                    let _ = stdout.join();
                    let _ = stderr.join();
                    return Err(format!("ptcRuntime parse wait failed: {error}"));
                }
            }
        };
        let written = writer.join().unwrap_or(Ok(()));
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        let Some(status) = status else {
            return Err("ptcRuntime parse timed out".to_owned());
        };
        if status.success() {
            if let Err(error) = written {
                return Err(format!("ptcRuntime parse stdin write failed: {error}"));
            }
            return Ok(json!({}));
        }
        let detail = if stdout.trim().is_empty() {
            stderr.trim().to_owned()
        } else {
            stdout.trim().to_owned()
        };
        if !detail.is_empty() {
            return Err(detail);
        }
        if let Err(error) = written {
            return Err(format!("ptcRuntime parse stdin write failed: {error}"));
        }
        Err(format!("ptcRuntime parse failed with status {status}"))
    }

    /// Cancels runs bound to one session whose sandbox mode changed (dsh
    /// `PolicyProcesses` invalidation).
    pub fn cancel_session(&self, session_id: &str, mode: &str) {
        let reason = format!("sandbox mode changed to {mode}");
        let states: Vec<Arc<RunState>> = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|state| state.session_id.as_deref() == Some(session_id) && state.mode != mode)
            .cloned()
            .collect();
        for state in states {
            state.cancel.cancel(reason.clone());
        }
    }

    /// Cancels every live run and joins every run thread (teardown).
    pub fn dispose(&self) {
        self.closed.store(true, Ordering::Release);
        let states: Vec<Arc<RunState>> = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for state in states {
            state.cancel.cancel("PTC runtime disposed");
        }
        let threads: Vec<std::thread::JoinHandle<()>> = {
            let mut threads = self
                .threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *threads)
        };
        for thread in threads {
            let _joined = thread.join();
        }
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

/// Builds one endpoint-backed binding function.
fn endpoint_binding(
    outbound: Outbound,
    service: String,
    method: u32,
    run_tag: Option<String>,
    wait: bool,
    cancel: Cancellation,
) -> BindingFn {
    Arc::new(move |_id, args| {
        let payload = json!({
            "runTag": run_tag,
            "args": args,
        });
        loop {
            if cancel.is_cancelled() {
                return Err(cancel
                    .cancellation_reason()
                    .unwrap_or_else(|| "aborted".to_owned()));
            }
            let reply = outbound.require_json(&service, method, &payload)?;
            if wait && reply.get("pending").and_then(Value::as_bool) == Some(true) {
                let _outcome = fr_timeout::WaitToken::new().wait_for(WAIT_POLL_INTERVAL);
                continue;
            }
            return Ok(crate::runtime::BindingValue::new(reply));
        }
    })
}

/// Reads one piped child stream to a lossy UTF-8 string on its own thread so
/// the parse wait never blocks on a full pipe.
fn read_stream<R: Read + Send + 'static>(stream: Option<R>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let Some(mut stream) = stream else {
            return String::new();
        };
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Parses the run's file-effect policy wire shape.
fn parse_policy(value: &Value) -> Result<PolicyRequest, String> {
    let mode = value
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| "ptcRuntime policy requires mode".to_owned())?
        .to_owned();
    let workspace_root = value
        .get("workspace_root")
        .and_then(Value::as_str)
        .ok_or_else(|| "ptcRuntime policy requires workspace_root".to_owned())?
        .to_owned();
    let session_id = value
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(PolicyRequest {
        mode,
        workspace_root,
        session_id,
    })
}

/// Shapes an aborted run outcome (pre-launch cancellation).
fn abort_outcome(mode: &str) -> RunOutcome {
    RunOutcome {
        logs: Vec::new(),
        output: Vec::new(),
        output_truncated: false,
        value: None,
        error: Some(LedgerFailure {
            kind: crate::ledger::LedgerFailureKind::Abort,
            message: "execution canceled".to_owned(),
        }),
        sandbox: crate::runtime::RunSandbox {
            mode: mode.to_owned(),
            denied: false,
            enforcement: None,
        },
    }
}

/// Serializes one run outcome onto the wire shape.
fn outcome_json(outcome: &RunOutcome) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("logs".to_owned(), json!(outcome.logs));
    if outcome.output_truncated {
        object.insert("outputTruncated".to_owned(), json!(true));
    }
    if let Some(value) = &outcome.value {
        object.insert("value".to_owned(), value.clone());
    }
    if let Some(error) = &outcome.error {
        object.insert(
            "error".to_owned(),
            json!({
                "kind": error.kind.as_str(),
                "message": error.message,
            }),
        );
    }
    let mut sandbox = serde_json::Map::new();
    sandbox.insert("mode".to_owned(), json!(outcome.sandbox.mode));
    sandbox.insert("denied".to_owned(), json!(outcome.sandbox.denied));
    if let Some(enforcement) = &outcome.sandbox.enforcement {
        sandbox.insert("enforcement".to_owned(), json!(enforcement));
    }
    object.insert("sandbox".to_owned(), Value::Object(sandbox));
    Value::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ScriptedSeams;

    fn test_service(config: PtcConfig, seams: Arc<ScriptedSeams>) -> PtcRuntimeService {
        let seams: Arc<dyn ExecSeams> = seams;
        let in_memory = Arc::new(InMemoryExecution::new(
            config.clone(),
            Arc::clone(&seams),
            Arc::new(crate::kernels::PolicyWatch::new()),
        ));
        PtcRuntimeService::new(
            config,
            seams,
            in_memory,
            crate::outbound::Outbound::new(fr_wire::vtable::inert_host_exports()),
        )
    }

    /// A `sandbox/mode` event with the run's own mode is not a change and
    /// must not cancel the run; a different mode cancels it.
    #[test]
    fn cancel_session_ignores_a_same_mode_event_and_cancels_a_changed_one() {
        let service = test_service(PtcConfig::default(), Arc::new(ScriptedSeams::default()));
        let same = Cancellation::new();
        let changed = Cancellation::new();
        {
            let mut runs = service
                .runs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            runs.insert(
                "same".to_owned(),
                Arc::new(RunState::new(
                    same.clone(),
                    Some("s1".to_owned()),
                    "danger-full-access".to_owned(),
                )),
            );
            runs.insert(
                "changed".to_owned(),
                Arc::new(RunState::new(
                    changed.clone(),
                    Some("s1".to_owned()),
                    "workspace-write".to_owned(),
                )),
            );
        }
        service.cancel_session("s1", "danger-full-access");
        assert!(!same.is_cancelled(), "the same-mode event is not a change");
        assert!(changed.is_cancelled(), "the changed-mode run is cancelled");
    }

    #[test]
    fn start_rejects_non_array_bindings() {
        let service = test_service(
            PtcConfig::default(),
            Arc::new(ScriptedSeams {
                node: Some(Ok(PathBuf::from("/usr/bin/node"))),
                ..ScriptedSeams::default()
            }),
        );
        let error = service
            .start(&json!({
                "program": "return 1",
                "bindings": "oops",
                "policy": {"mode": "workspace-write", "workspace_root": "/ws"},
            }))
            .expect_err("non-array bindings must refuse start");
        assert_eq!(error, "ptcRuntime bindings must be an array");
    }

    #[test]
    fn parse_times_out_a_hung_executable() {
        let dir = std::env::temp_dir().join(format!("fr-ptc-parse-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let executable = dir.join("hang.sh");
        std::fs::write(&executable, "#!/bin/sh\nexec sleep 30\n").expect("script write");
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }
        let config = PtcConfig {
            timeout_ms: 50.0,
            ..PtcConfig::default()
        };
        let service = test_service(
            config,
            Arc::new(ScriptedSeams {
                node: Some(Ok(executable)),
                ..ScriptedSeams::default()
            }),
        );
        let error = service
            .parse(&json!({"body": "return 1", "name": "hang"}))
            .expect_err("a hung parse child must be killed and refused");
        assert_eq!(error, "ptcRuntime parse timed out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn policy_requires_mode_and_root() {
        let policy = parse_policy(&json!({
            "mode": "workspace-write",
            "workspace_root": "/ws",
            "session_id": "s1",
        }))
        .expect("policy");
        assert_eq!(policy.mode, "workspace-write");
        assert_eq!(policy.session_id.as_deref(), Some("s1"));
        let _error = parse_policy(&json!({"mode": "workspace-write"}))
            .expect_err("policy without root must be rejected");
    }

    #[test]
    fn outcome_json_preserves_error_and_sandbox() {
        let outcome = RunOutcome {
            logs: vec!["log".to_owned()],
            output: vec![crate::ledger::OutputEntry::Text("log".to_owned())],
            output_truncated: false,
            value: None,
            error: Some(LedgerFailure {
                kind: crate::ledger::LedgerFailureKind::Timeout,
                message: "deadline".to_owned(),
            }),
            sandbox: crate::runtime::RunSandbox {
                mode: "read-only".to_owned(),
                denied: false,
                enforcement: Some("full".to_owned()),
            },
        };
        let value = outcome_json(&outcome);
        assert_eq!(value["error"]["kind"], json!("timeout"));
        assert_eq!(value["sandbox"]["enforcement"], json!("full"));
        assert_eq!(value["logs"], json!(["log"]));
    }
}
