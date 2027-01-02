use super::{
    JobOutcomeSlot, ShellService, StartedJob, WireRunResult, WireStart, require_str, shell_kind,
};
use crate::executors;
use crate::executors::LocalExecutor;
use crate::executors::PolicyResolve;
use crate::executors::ProcSlot;
use crate::executors::SandboxConfine;
use crate::executors::SandboxExecutor;
use crate::executors::ShellExecRequest;
use crate::executors::ShellExecSpec;
use crate::executors::ShellExecutorFace;
use crate::executors::ShellKind;
use crate::executors::ShellRunResult;
use crate::executors::process_sources;
use crate::jobs_local::JobHooks;
use crate::jobs_local::JobSpec;
use crate::jobs_local::LocalJobRegistry;
use crate::jobs_types::JobToolCall;
use crate::recover;
use crate::remote::RemoteSubprocess;
use crate::shell_types::AbortSignal;
use crate::subprocess::SubprocessHandle;
use crate::terminal_registry::TerminalRegistry;
use fr_sandbox::seam::SandboxMode;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

/// Resolves the working directory for a low-level sidebar spawn without
/// an explicit `cwd`: the optional `working-directory` service's
/// committed directory first (it observes runtime `set`/host changes),
/// then the persisted Session header's `cwd`, then the process launch
/// directory. The terminal tools always pass the resolved cwd
/// themselves, so this seam only backs direct low-level spawns.
///
/// # Errors
///
/// The persistence refusal text or a current-directory read failure.
pub(super) fn panel_working_directory(
    link: Option<&crate::plugin_shell::HostLink>,
    owner: &str,
) -> Result<String, String> {
    let Some(link) = link else {
        return std::env::current_dir()
            .map(|path| path.to_string_lossy().into_owned())
            .map_err(|error| format!("working directory read failed: {error}"));
    };
    if let Ok(payload) = serde_json::to_vec(&json!({ "agent": owner }))
        && let Ok(reply) = link.require(
            fr_wire::services::working_directory::SERVICE_NAME,
            fr_wire::services::working_directory::METHOD_GET,
            &payload,
        )
        && let Ok(document) = serde_json::from_slice::<Value>(&reply)
        && let Some(cwd) = document.get("cwd").and_then(Value::as_str)
    {
        return Ok(cwd.to_owned());
    }
    let reply = link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        b"{}",
    )?;
    let reply: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("persisted list reply decode failed: {error}"))?;
    if let Some(cwd) = reply
        .get("sessions")
        .and_then(Value::as_array)
        .and_then(|sessions| {
            sessions.iter().find_map(|row| {
                (row.pointer("/header/id").and_then(Value::as_str) == Some(owner))
                    .then(|| {
                        row.pointer("/header/cwd")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .flatten()
            })
        })
    {
        return Ok(cwd);
    }
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|error| format!("working directory read failed: {error}"))
}

impl ShellService {
    /// Assembles the service over the registry and the cross-plugin
    /// seams, mounting the sandbox executor variant for both kinds (the
    /// dsh bundle's standing mount; the local variants are the batch-2
    /// bundle-row override). The per-kind configurations ride the dsh
    /// bundle rows: bash carries `timeoutMs: 60000`, pwsh the package
    /// default. The PTY registry mounts with the caller's owner-liveness
    /// closure; the shell backend rides the row's `terminal-backend`
    /// flag.
    ///
    /// # Errors
    ///
    /// The default-mode read failure, or the backend configuration
    /// failure under the mounted opt-in.
    #[expect(
        clippy::too_many_arguments,
        reason = "the owning constructor carries the service's full seam roster (the existing pattern)"
    )]
    pub fn new(
        registry: Arc<LocalJobRegistry>,
        confine: Arc<dyn SandboxConfine>,
        policy: Arc<dyn PolicyResolve>,
        configs: executors::ExecutorConfigs,
        terminals: Arc<TerminalRegistry>,
        backend: &crate::terminal_bash::RawBackendConfig,
        mount_terminal: bool,
        link: Option<crate::plugin_shell::HostLink>,
    ) -> Result<Self, String> {
        Self::new_with_remote(
            registry,
            confine,
            policy,
            configs,
            terminals,
            backend,
            mount_terminal,
            link,
            None,
        )
    }
    /// Assembles the service with an optional remote subprocess provider
    /// bridge (`execution-backend: ssh`).
    ///
    /// # Errors
    ///
    /// Returns the default-mode read or backend configuration failures.
    #[expect(
        clippy::too_many_arguments,
        reason = "the owning constructor carries the service's full seam roster plus the remote bridge"
    )]
    pub fn new_with_remote(
        registry: Arc<LocalJobRegistry>,
        confine: Arc<dyn SandboxConfine>,
        policy: Arc<dyn PolicyResolve>,
        configs: executors::ExecutorConfigs,
        terminals: Arc<TerminalRegistry>,
        backend: &crate::terminal_bash::RawBackendConfig,
        mount_terminal: bool,
        link: Option<crate::plugin_shell::HostLink>,
        remote: Option<Arc<dyn RemoteSubprocess>>,
    ) -> Result<Self, String> {
        // The backend row reaches the resolver here; the row's
        // `terminal-backend` flag decides whether the terminal family
        // mounts at all (the dsh base bundle assembles no terminal rows;
        // the web bundle mounts the controller family).
        if mount_terminal {
            let resolved = crate::terminal_bash::resolve_config(backend)?;
            let backend: Arc<dyn crate::terminal_registry::TerminalBackend> =
                if let Some(remote) = &remote {
                    Arc::new(crate::remote::RemoteTerminalBackend::new(
                        resolved,
                        Arc::clone(&confine),
                        Arc::clone(&policy),
                        Arc::clone(&terminals),
                        Arc::clone(remote),
                    ))
                } else {
                    Arc::new(crate::terminal_bash::BashTerminalBackend::new(
                        resolved,
                        Arc::clone(&confine),
                        Arc::clone(&policy),
                        Arc::clone(&terminals),
                    ))
                };
            terminals
                .register_backend(backend)
                .map_err(|failure| failure.message)?;
        }
        let executor_remote = remote.clone();
        let service_policy = Arc::clone(&policy);
        let service_confine = Arc::clone(&confine);
        let executors = [ShellKind::Bash, ShellKind::Pwsh]
            .into_iter()
            .map(move |kind| {
                let config = if kind == ShellKind::Bash {
                    configs.bash.clone()
                } else {
                    configs.pwsh.clone()
                };
                let local = LocalExecutor::new(kind, config);
                let local = if let Some(remote) = &executor_remote {
                    local.with_remote(Arc::clone(remote))
                } else {
                    local
                };
                let sandbox =
                    SandboxExecutor::new(local, Arc::clone(&confine), Arc::clone(&policy))?;
                Ok::<_, String>((kind, Arc::new(sandbox) as Arc<dyn ShellExecutorFace>))
            })
            .collect::<Result<HashMap<_, _>, String>>()?;
        let controller = registry.attach_controller();
        Ok(Self {
            registry,
            _controller: controller,
            subprocesses: Mutex::new(HashMap::new()),
            executors,
            started: Mutex::new(HashMap::new()),
            run_threads: Arc::new(Mutex::new(Vec::new())),
            sends: Mutex::new(HashMap::new()),
            browser: Arc::new(crate::terminal_browser::BrowserTerminals::new()),
            policy: service_policy,
            confine: service_confine,
            panel_backends: Mutex::new(HashMap::new()),
            terminals,
            link,
            remote,
            remote_subprocesses: Mutex::new(HashMap::new()),
        })
    }
    /// Registers the sidebar Agent-terminal backend (the dsh
    /// `terminal-panel` `registerBackend` effect).
    ///
    /// # Errors
    ///
    /// The config validation or duplicate backend text.
    pub(crate) fn register_panel_backend(&self, payload: &Value) -> Result<Value, String> {
        let config = crate::terminal_panel::PanelConfig::parse(payload)?;
        let link = self.link;
        let base_policy = Arc::clone(&self.policy);
        let policy_resolver: crate::terminal_panel::backend::PolicyResolver =
            Arc::new(move |session: Option<&str>| {
                let Some((link, session)) = link.zip(session) else {
                    return base_policy.resolve_policy();
                };
                let payload = json!({ "session": session }).to_string();
                let reply = link.require(
                    fr_wire::services::sandbox_policy::SERVICE_NAME,
                    fr_wire::services::sandbox_policy::METHOD_RESOLVE,
                    payload.as_bytes(),
                )?;
                serde_json::from_slice(&reply)
                    .map_err(|error| format!("sandbox policy reply decode failed: {error}"))
            });
        let link = self.link;
        let working_directory_seam: crate::terminal_panel::backend::WorkingDirectory =
            Arc::new(move |owner: &str| panel_working_directory(link.as_ref(), owner));
        let link = self.link;
        let is_subagent: crate::terminal_panel::backend::SubagentCheck =
            Arc::new(move |owner: &str| {
                let Some(link) = link else {
                    return Ok(false);
                };
                let reply = link.require(
                    fr_wire::services::session_persistence::SERVICE_NAME,
                    fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
                    b"{}",
                )?;
                let reply: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("persisted list reply decode failed: {error}"))?;
                Ok(reply
                    .get("sessions")
                    .and_then(Value::as_array)
                    .is_some_and(|sessions| {
                        sessions.iter().any(|row| {
                            row.pointer("/header/id").and_then(Value::as_str) == Some(owner)
                                && row.pointer("/header/origin").and_then(Value::as_str)
                                    == Some("subagent")
                        })
                    }))
            });
        let backend: Arc<dyn crate::terminal_registry::TerminalBackend> =
            Arc::new(crate::terminal_panel::PanelTerminalBackend::new(
                config,
                Arc::clone(&self.browser),
                policy_resolver,
                Arc::clone(&self.confine),
                working_directory_seam,
                is_subagent,
            ));
        self.terminals
            .register_backend(Arc::clone(&backend))
            .map_err(|failure| failure.message)?;
        let token = format!("panel-{}", uuid::Uuid::new_v4());
        recover(&self.panel_backends).insert(token.clone(), backend);
        Ok(json!({ "token": token }))
    }

    /// Releases one sidebar backend registration.
    pub(crate) fn unregister_panel_backend(&self, token: &str) -> bool {
        recover(&self.panel_backends)
            .remove(token)
            .is_some_and(|backend| {
                self.terminals.unregister_backend(&backend);
                true
            })
    }

    /// The hosted PTY registry (tests drive the terminals band
    /// directly).
    #[must_use]
    pub const fn terminals(&self) -> &Arc<TerminalRegistry> {
        &self.terminals
    }
    /// The hosted browser-terminal domain (tests drive the web band
    /// directly).
    #[must_use]
    pub fn browser(&self) -> &crate::terminal_browser::BrowserTerminals {
        &self.browser
    }
    /// The hosted registry (tests drive the jobs face directly).
    #[must_use]
    pub const fn registry(&self) -> &Arc<LocalJobRegistry> {
        &self.registry
    }
    /// The registered executor for one kind.
    #[must_use]
    pub fn executor(&self, kind: ShellKind) -> Option<&Arc<dyn ShellExecutorFace>> {
        self.executors.get(&kind)
    }
    /// Registers the command as a job and spawns it (the absorbed
    /// `startJob`): the job's output sources bind the process's observed
    /// readers lazily, the run watcher spawns inside the starter and
    /// settles the job with the process outcome, and the cancel leg
    /// aborts the controller and terminates the range.
    ///
    /// # Errors
    ///
    /// The registry's refusal family (admission, validation), an
    /// unmounted kind, or a failing run-thread spawn.
    #[expect(
        clippy::too_many_arguments,
        reason = "the shell start seam keeps the wire field order plus the foreground awaited reservation flag"
    )]
    pub fn start(
        &self,
        kind: ShellKind,
        spec: ShellExecSpec,
        command: String,
        owner: Option<String>,
        tool_call: Option<JobToolCall>,
        escalation_modes: Vec<SandboxMode>,
        awaited: bool,
    ) -> Result<String, String> {
        let executor = Arc::clone(
            self.executors
                .get(&kind)
                .ok_or_else(|| format!("shell kind {} is not mounted", kind.as_str()))?,
        );
        let slot: ProcSlot = Arc::new(Mutex::new(None));
        let table_slot = Arc::clone(&slot);
        let controller = AbortSignal::new();
        let registry = Arc::clone(&self.registry);
        let run_threads = Arc::clone(&self.run_threads);
        let cwd = spec.workdir.clone();
        let job_spec = JobSpec {
            kind: kind.job_kind().to_owned(),
            label: command,
            owner,
            tool_call,
            output_limit_bytes: None,
            output: process_sources(&slot),
            run: Box::new(move |handle| {
                let job_id = handle.id().to_owned();
                let outcome_slot = Arc::new(JobOutcomeSlot::default());
                let run_registry = Arc::clone(&registry);
                let run_executor = Arc::clone(&executor);
                let run_slot = Arc::clone(&slot);
                let run_controller = Arc::clone(&controller);
                let run_outcome = Arc::clone(&outcome_slot);
                let run_threads = Arc::clone(&run_threads);
                let mut run_spec = spec;
                run_spec.signal = Some(Arc::clone(&run_controller));
                let join = std::thread::Builder::new()
                    .name("fr-shell-job-run".to_owned())
                    .spawn(move || {
                        let outcome = match run_executor.execute(&run_spec) {
                            Ok(process) => {
                                *recover(&run_slot) = Some(Arc::clone(&process));
                                if run_controller.is_aborted() {
                                    process.kill();
                                }
                                process.done();
                                process.process_outcome(&escalation_modes)
                            }
                            Err(error) => {
                                let orphaned =
                                    run_controller.is_aborted() && recover(&run_slot).is_none();
                                crate::jobs_types::JobOutcome {
                                    status: if orphaned {
                                        crate::jobs_types::JobStatus::Killed
                                    } else {
                                        crate::jobs_types::JobStatus::Failed
                                    },
                                    detail: Some(error),
                                    result: None,
                                }
                            }
                        };
                        run_outcome.store(outcome.clone());
                        run_registry.producer_settled(&job_id, outcome, true);
                    })
                    .map_err(|error| format!("job run thread spawn failed: {error}"))?;
                {
                    let mut threads = recover(&run_threads);
                    threads.retain(|thread| !thread.is_finished());
                    threads.push(join);
                }
                Ok(JobHooks {
                    cancel: Box::new(move |reason: Option<&str>| {
                        if !controller.is_aborted() {
                            match reason {
                                Some(reason) => controller.abort(reason),
                                None => controller.abort("aborted"),
                            }
                        }
                        if let Some(process) = recover(&slot).as_ref() {
                            process.kill();
                        }
                        Ok(())
                    }),
                    done: Box::new(move || outcome_slot.load()),
                })
            }),
        };
        let job_id = if awaited {
            self.registry.start_awaited(job_spec)?
        } else {
            self.registry.start(job_spec)?
        };
        self.sweep_started();
        self.started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                job_id.clone(),
                StartedJob {
                    slot: table_slot,
                    cwd,
                },
            );
        Ok(job_id)
    }
    /// Drops the absorbed-process entries whose job records left the
    /// registry (the dsh tool-closure lifetime; the table never
    /// outlives its job).
    pub(super) fn sweep_started(&self) {
        let mut started = recover(&self.started);
        started.retain(|id, _| self.registry.contains(id));
    }
    /// The foreground projection of one absorbed job's process (the dsh
    /// `process.result()`; the caller invokes it after the job settled,
    /// so the read is fail-fast rather than blocking).
    ///
    /// # Errors
    ///
    /// An unknown job, an unsettled process, or the projection's own
    /// failure (infrastructure or sandbox-unavailable).
    pub fn process_result(&self, job_id: &str) -> Result<Value, String> {
        self.sweep_started();
        let entry = {
            let started = recover(&self.started);
            started
                .get(job_id)
                .map(|entry| (Arc::clone(&entry.slot), entry.cwd.clone()))
        }
        .ok_or_else(|| format!("unknown job {job_id}"))?;
        let process = {
            let slot = recover(&entry.0);
            slot.as_ref().map(Arc::clone)
        }
        .ok_or_else(|| format!("job {job_id} process did not start"))?;
        if !process.is_done() {
            return Err(format!("job {job_id} has not settled"));
        }
        let result: ShellRunResult = process.result()?;
        serde_json::to_value(WireRunResult::from(result))
            .map_err(|error| format!("shell result reply encode failed: {error}"))
    }
    /// Tears the service down: kills live subprocess ranges, cancels and
    /// awaits every job, then joins the run threads (the dsh
    /// composition-teardown shape).
    pub fn dispose(&self) {
        let handles: Vec<Arc<SubprocessHandle>> = {
            let mut table = recover(&self.subprocesses);
            table.drain().map(|(_, entry)| entry.handle).collect()
        };
        for handle in handles {
            handle.terminate();
            let _ignored = handle.wait_for_exit(None);
        }
        if let Some(remote) = &self.remote {
            let remote_handles: Vec<String> = self
                .remote_subprocesses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .drain()
                .map(|(handle, _)| handle)
                .collect();
            for handle in remote_handles {
                let _ignored = remote.call(
                    fr_wire::services::subprocess::METHOD_TERMINATE,
                    &json!({ "handle": handle }),
                );
                let _ignored = remote.call(
                    fr_wire::services::subprocess::METHOD_DISPOSE,
                    &json!({ "handle": handle }),
                );
            }
        }
        self.registry.dispose_all();
        let _ignored = self.terminals.dispose_all();
        self.browser().dispose_all();
        let threads: Vec<std::thread::JoinHandle<()>> = {
            let mut run = recover(&self.run_threads);
            run.drain(..).collect()
        };
        for thread in threads {
            let _ = thread.join();
        }
    }
}

impl ShellService {
    /// Serves one method against the three-band face: the low band
    /// routes to `'subprocess'`, the 1000+ band to `'jobs'`, and the
    /// 2000+ band to `'shell'` (one export table, the band judgment).
    ///
    /// # Errors
    ///
    /// The payload decode refusal, an unknown method, or the handler's
    /// own failure.
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("shell service payload must be JSON: {error}"))?
        };
        let reply = if method < fr_wire::services::jobs::METHOD_DESCRIBE {
            self.serve_subprocess(method, &request)?
        } else if method < fr_wire::services::shell::METHOD_DESCRIBE {
            self.serve_jobs(method, &request)?
        } else if method < fr_wire::services::terminals::METHOD_DESCRIBE {
            self.serve_shell(method, &request)?
        } else if method < fr_wire::services::terminals_browser::METHOD_ENVIRONMENT {
            self.serve_terminals(method, &request)?
        } else {
            self.serve_terminal_browser(method, &request)?
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("shell service reply encode failed: {error}"))
    }
    /// Serves the `'shell'` 2000+ band.
    pub(super) fn serve_shell(&self, method: u32, request: &Value) -> Result<Value, String> {
        match method {
            2000 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "shell",
                "methods": ["describe", "sandboxMode", "resolve", "start", "result"],
            })),
            2001 => {
                let kind = shell_kind(request)?;
                let mode = self
                    .executors
                    .get(&kind)
                    .ok_or_else(|| format!("shell kind {} is not mounted", kind.as_str()))?
                    .sandbox_mode();
                Ok(json!({ "mode": mode }))
            }
            2002 => {
                let kind = shell_kind(request)?;
                let executor = self
                    .executors
                    .get(&kind)
                    .ok_or_else(|| format!("shell kind {} is not mounted", kind.as_str()))?;
                let request_value = request
                    .get("request")
                    .cloned()
                    .ok_or_else(|| "shell resolve payload requires request".to_owned())?;
                let parsed: ShellExecRequest = serde_json::from_value(request_value)
                    .map_err(|error| format!("shell resolve request decode failed: {error}"))?;
                let spec = executor.resolve(parsed)?;
                serde_json::to_value(spec)
                    .map(|spec| json!({ "spec": spec }))
                    .map_err(|error| format!("shell reply encode failed: {error}"))
            }
            2003 => {
                let start: WireStart = serde_json::from_value(request.clone())
                    .map_err(|error| format!("shell start payload decode failed: {error}"))?;
                let job_id = self.start(
                    start.shell,
                    start.spec,
                    start.args.command,
                    start.owner,
                    start.tool_call,
                    start.escalation_modes,
                    start.awaited,
                )?;
                let workdir = self
                    .started
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&job_id)
                    .map(|entry| entry.cwd.clone())
                    .unwrap_or_default();
                Ok(json!({ "job_id": job_id, "workdir": workdir }))
            }
            2004 => {
                let job_id = require_str(request, "job_id", "shell result")?;
                self.process_result(&job_id)
            }
            other => Err(format!("unknown shell method {other}")),
        }
    }
}
