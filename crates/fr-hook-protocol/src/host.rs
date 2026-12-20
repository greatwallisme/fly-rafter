// Rust guideline compliant 2026-12-18
//! The copied host vtable seam and the shell-service execution client used
//! by the hook bridges.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_wire::services::{jobs, shell};
use serde_json::{Map, Value, json};

use crate::runner::{HookShell, HookShellOutcome, HookShellRequest};

/// The per-job wait slice while a hook command runs (milliseconds). The
/// shell service instance lock spans each wait call, so short slices let
/// cancellation probes and kills land promptly.
pub use fr_host_link::HostLink;

pub(crate) trait HookHostExt {
    /// Performs one synchronous call and preserves the host status while
    /// extracting the service error text.
    ///
    /// # Errors
    ///
    /// Returns the extracted service error text (or the transport detail).
    fn require_raw_ext(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String>;
    /// Performs one synchronous call and decodes a JSON reply.
    ///
    /// # Errors
    ///
    /// Returns the require failure or the reply decode failure.
    fn require_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String>;
    /// Whether this activation is still live (teardown-cancellation probe).
    fn self_alive(&self) -> bool;
    fn start_hook_job(&self, request: &HookShellRequest) -> Result<(String, Value), String>;
    fn execute_hook_command(
        &self,
        request: &HookShellRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<HookShellOutcome, String>;
}

impl HookHostExt for HostLink {
    fn require_raw_ext(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        match self.require_status(service, method, payload) {
            Ok(bytes) => Ok(bytes),
            Err((status, buf)) => {
                if status == dougong_abi::STATUS_CAPACITY && buf.is_empty() {
                    return Err(format!(
                        "require {service}.{method} exceeds the {} byte ceiling",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                let detail = String::from_utf8_lossy(&buf);
                Err(fr_wire::outbound::error_message(&detail))
            }
        }
    }

    /// Performs one synchronous call and decodes a JSON reply.
    ///
    /// # Errors
    ///
    /// Returns the require failure or the reply decode failure.
    fn require_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service}.{method} payload encode failed: {error}"))?;
        let reply = self.require_raw_ext(service, method, &bytes)?;
        if reply.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service}.{method} reply decode failed: {error}"))
    }

    /// Whether this activation is still live (the teardown-cancellation
    /// probe; absent ids stay conservative).
    fn self_alive(&self) -> bool {
        self.self_activation()
            .and_then(|id| Self::activation_alive(self, id))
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

const HOOK_WAIT_SLICE_MS: f64 = 50.0;
/// How long cancellation waits for the killed process to settle before
/// surfacing a transport failure.
const CANCEL_SETTLE_GRACE: Duration = Duration::from_secs(5);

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
