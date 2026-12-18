// Rust guideline compliant 2026-12-18
//! The copied host vtable seam and the shell-service execution client used
//! by the hook bridges.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_INACTIVE, STATUS_OK};
use fr_wire::services::{jobs, shell};
use serde_json::{Map, Value, json};

use crate::runner::{HookShell, HookShellOutcome, HookShellRequest};

/// One copied host vtable (callable until this activation's teardown).
#[derive(Clone, Copy)]
pub struct HostLink {
    host: HostExports,
    self_activation: Option<u64>,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink")
            .field("self_activation", &self.self_activation)
            .finish_non_exhaustive()
    }
}

// SAFETY: the ABI vtable contract allows require and the ownership probes
// from any plugin thread, concurrently, until this activation's teardown
// returns; the copy is immutable.
unsafe impl Send for HostLink {}
// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly permits.
unsafe impl Sync for HostLink {}

/// The per-job wait slice while a hook command runs (milliseconds). The
/// shell service instance lock spans each wait call, so short slices let
/// cancellation probes and kills land promptly.
const HOOK_WAIT_SLICE_MS: f64 = 50.0;
/// How long cancellation waits for the killed process to settle before
/// surfacing a transport failure.
const CANCEL_SETTLE_GRACE: Duration = Duration::from_secs(5);

impl HostLink {
    /// Copies a vtable and resolves this activation's id for teardown polls.
    #[must_use]
    pub fn new(host: HostExports) -> Self {
        let mut link = Self {
            host,
            self_activation: None,
        };
        link.self_activation = link.read_self_activation();
        link
    }

    /// Performs one synchronous cross-plugin call (growable buffer).
    ///
    /// # Errors
    ///
    /// Returns the extracted service error text (or the transport detail).
    pub fn require_raw(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buffer = vec![0_u8; cap];
            let mut written = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned per the
            // export-table contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            };
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "require {service}.{method} exceeds the {} byte ceiling",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buffer.truncate(written.min(buffer.len()));
            if status == STATUS_OK {
                return Ok(buffer);
            }
            let detail = String::from_utf8_lossy(&buffer);
            return Err(fr_wire::outbound::error_message(&detail));
        }
    }

    /// Performs one synchronous call and decodes a JSON reply.
    ///
    /// # Errors
    ///
    /// Returns the require failure or the reply decode failure.
    pub fn require_json(
        &self,
        service: &str,
        method: u32,
        payload: &Value,
    ) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service}.{method} payload encode failed: {error}"))?;
        let reply = self.require_raw(service, method, &bytes)?;
        if reply.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service}.{method} reply decode failed: {error}"))
    }

    /// Grants the committed target activation access to this activation's
    /// provided service (the callback-endpoint direction).
    ///
    /// # Errors
    ///
    /// Returns the host refusal status.
    pub fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the vtable is live; both names are readable for the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }

    /// Reads this activation's process-unique id.
    fn read_self_activation(&self) -> Option<u64> {
        let mut buffer = vec![0_u8; 128];
        let mut written = 0_usize;
        // SAFETY: the self_activation entry is callable on every thread of
        // the plugin and follows the caller-owned buffer protocol.
        let status = unsafe {
            (self.host.self_activation)(
                self.host.host_handle,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        };
        if status != STATUS_OK {
            return None;
        }
        buffer.truncate(written.min(buffer.len()));
        serde_json::from_slice::<Value>(&buffer)
            .ok()
            .and_then(|value| value.get("activation").and_then(Value::as_u64))
    }

    /// This activation's id (test and diagnostic surface).
    #[must_use]
    pub const fn self_activation(&self) -> Option<u64> {
        self.self_activation
    }

    /// Read-only liveness probe (`Some(false)` only for a definite
    /// `STATUS_INACTIVE`; host errors stay conservative).
    #[must_use]
    pub fn activation_alive(&self, activation: u64) -> Option<bool> {
        // SAFETY: the activation_alive entry is read-only and callable
        // from any thread.
        let status = unsafe { (self.host.activation_alive)(self.host.host_handle, activation) };
        if status == STATUS_OK {
            Some(true)
        } else if status == STATUS_INACTIVE {
            Some(false)
        } else {
            None
        }
    }

    /// Whether this activation is still live (the teardown-cancellation
    /// probe; absent ids stay conservative).
    #[must_use]
    pub fn self_alive(&self) -> bool {
        self.self_activation
            .and_then(|id| self.activation_alive(id))
            .is_none_or(|alive| alive)
    }

    /// Resolves and starts one hook command over the shell service.
    fn start_hook_job(&self, request: &HookShellRequest) -> Result<(String, Value), String> {
        if !request.timeout_ms.is_finite() || request.timeout_ms < 0.0 {
            return Err("hook timeout must be a non-negative finite number".to_owned());
        }
        let mut exec = Map::new();
        exec.insert("command".to_owned(), json!(request.command));
        if let Some(workdir) = &request.workdir {
            exec.insert("workdir".to_owned(), json!(workdir));
        }
        exec.insert("timeout_ms".to_owned(), json!(request.timeout_ms));
        if let Some(stdin) = &request.stdin {
            exec.insert("stdin".to_owned(), json!(stdin));
        }
        if let Some(env) = &request.env {
            let mut map = Map::new();
            for (key, value) in env {
                map.insert(key.clone(), json!(value));
            }
            exec.insert("env".to_owned(), Value::Object(map));
        }
        let resolved = self.require_json(
            shell::SERVICE_NAME,
            shell::METHOD_RESOLVE,
            &json!({ "shell": "bash", "request": Value::Object(exec) }),
        )?;
        let spec = resolved
            .get("spec")
            .cloned()
            .ok_or_else(|| "shell resolve reply carries no spec".to_owned())?;
        let started = self.require_json(
            shell::SERVICE_NAME,
            shell::METHOD_START,
            &json!({
                "shell": "bash",
                "spec": spec,
                "args": { "command": request.command },
                "escalation_modes": [],
            }),
        )?;
        let job_id = started
            .get("job_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "shell start reply carries no job_id".to_owned())?
            .to_owned();
        Ok((job_id, started))
    }

    /// Executes one hook command as an unowned shell job and waits for its
    /// settlement while polling the cancellation predicate.
    fn execute_hook_command(
        &self,
        request: &HookShellRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<HookShellOutcome, String> {
        let (job_id, _started) = self.start_hook_job(request)?;
        let remove_payload = json!({ "id": job_id });
        let mut kill_confirmed = false;
        let mut kill_at: Option<Instant> = None;
        let mut kill_error_logged = false;
        let kill_body = json!({ "id": job_id, "reason": "hook aborted" });
        let result = loop {
            if cancelled() && !kill_confirmed {
                if kill_at.is_none() {
                    kill_at = Some(Instant::now());
                }
                match self.require_json(jobs::SERVICE_NAME, jobs::METHOD_KILL, &kill_body) {
                    Ok(_reply) => kill_confirmed = true,
                    Err(error) => {
                        if !kill_error_logged {
                            eprintln!("fr-hook-protocol: hook job {job_id} kill failed: {error}");
                            kill_error_logged = true;
                        }
                    }
                }
            }
            let view = match self.require_json(
                jobs::SERVICE_NAME,
                jobs::METHOD_WAIT,
                &json!({ "id": job_id, "timeout_ms": HOOK_WAIT_SLICE_MS }),
            ) {
                Ok(view) => view,
                Err(error) => {
                    // A wait fault must not orphan the running hook process:
                    // request its cancellation before surfacing the failure.
                    if !kill_confirmed
                        && let Err(kill_error) =
                            self.require_json(jobs::SERVICE_NAME, jobs::METHOD_KILL, &kill_body)
                    {
                        eprintln!("fr-hook-protocol: hook job {job_id} kill failed: {kill_error}");
                    }
                    break Err(error);
                }
            };
            let status = view.get("status").and_then(Value::as_str).unwrap_or("");
            if status != "running" && status != "stopping" {
                let result = self.require_json(
                    shell::SERVICE_NAME,
                    shell::METHOD_RESULT,
                    &json!({ "job_id": job_id }),
                );
                break result;
            }
            if let Some(at) = kill_at
                && at.elapsed() > CANCEL_SETTLE_GRACE
            {
                break Err("hook command did not settle after cancellation".to_owned());
            }
        };
        if let Err(error) = self.require_raw(
            jobs::SERVICE_NAME,
            jobs::METHOD_REMOVE,
            &serde_json::to_vec(&remove_payload).unwrap_or_default(),
        ) {
            eprintln!("fr-hook-protocol: hook job {job_id} remove failed: {error}");
        }
        let result = result?;
        let exit_code = result
            .get("exitCode")
            .and_then(Value::as_i64)
            .and_then(|code| i32::try_from(code).ok());
        let stdout = result
            .get("stdout")
            .and_then(|value| value.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let stderr = result
            .get("stderr")
            .and_then(|value| value.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(HookShellOutcome {
            exit_code,
            stdout,
            stderr,
        })
    }
}

impl HookShell for HostLink {
    fn execute(
        &self,
        request: &HookShellRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<HookShellOutcome, String> {
        self.execute_hook_command(request, cancelled)
    }
}

/// A boxed cancellation predicate for detached worker threads.
pub type CancelProbe = Arc<dyn Fn() -> bool + Send + Sync>;
