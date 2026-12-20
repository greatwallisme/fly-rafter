#![cfg_attr(
    not(feature = "plugin"),
    allow(
        dead_code,
        unused_imports,
        reason = "the DSO export shell is gated off for rlib consumers"
    )
)]
// Rust guideline compliant 2026-10-29
//! The dylib artifact shell: descriptor, activation wiring, and the
//! export table (the fr-shell judgment shape).
//!
//! The activation sequence declares the durable change event type,
//! grants the two consumers, reads the mounted shell's default mode,
//! registers the two prompt sections, the `workingDirectory`
//! projection, and the two tools — any refusal declines the activation
//! fail-closed (a half-wired tools fabric must not exist).

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::ABI_VERSION;
use dougong_abi::HostExports;
use dougong_abi::PluginExports;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use serde_json::Value;
use serde_json::json;

use crate::service::BuiltinTools;
use crate::shell_env::ShellEnvRegistry;
use crate::tools::Seams;

/// The plugin name the host registers the artifact under.
pub const PLUGIN_NAME: &str = "fr-tools-builtin";

/// The kernel-event ids the descriptor's listen map binds (the
/// fr-agent-loop `EV_CHUNK_READY` judgment: the map value rides the
/// `on_event` dispatch).
pub const EV_JOB_SETTLED: u32 = 1;
/// The claimed-event id (the wake-budget reset leg).
pub const EV_INBOX_CLAIMED: u32 = 2;
/// The session-mirror event id (the 3A push-ruling leg: the four
/// projection cells fold the mirrored event and push on change).
pub const EV_SESSION_EVENT: u32 = 3;
/// The session-created event id (the per-session cell reset and default
/// push leg, REQ-FR-SESSION-23).
pub const EV_SESSION_CREATED: u32 = 4;
/// The session-disposed event id (the per-session projection-cell
/// reclamation edge, REQ-FR-SESSION-23).
pub const EV_SESSION_DISPOSED: u32 = 6;

/// The kernel event names this artifact listens for (the fr-shell owner
/// crate keeps the same words; the string stays verbatim).
pub const EVENT_JOB_SETTLED: &str = "job/settled";
/// The claimed event (the fr-agent-loop owner crate's word).
pub const EVENT_INBOX_CLAIMED: &str = "agent/inbox/claimed";
/// The session-mirror event (the shared protocol table's word; the
/// host pump re-emits the fr-session mirror lane under this name).
pub const EVENT_SESSION_EVENT: &str = fr_wire::services::events::EVENT_SESSION;
/// The created event (the shared protocol table's word; the host pump
/// re-emits the fr-session mirror lane under this name).
pub const EVENT_SESSION_CREATED: &str = fr_wire::services::events::EVENT_SESSION_CREATED;
/// The disposed event (the per-session projection-cell reclamation edge;
/// the host pump re-emits it under the dsh `session/disposed` word).
pub const EVENT_SESSION_DISPOSED: &str = "session/disposed";

/// The static descriptor: one provided service, fourteen injected
/// seams (the terminals band rides the baked-gated terminal family)
/// (the search tools' subprocess face rides the injection), and the
/// three listened events — the spill listeners register at activation
/// instead (the descriptor `listen` map stays a dylib event face, not a
/// tools-pipeline registration).
const DESCRIPTOR: &str = "{\"name\":\"fr-tools-builtin\",\"provide\":[\"builtin-tools\",\"fs\",\"user-questions\",\"plan-mode\",\"goals\",\"session-query\",\"skills\"],\"inject\":[\"tools\",\"shell\",\"jobs\",\"sandbox-policy\",\"approval\",\"session-persistence\",\"system-prompt\",\"subprocess\",\"attachments\",\"llm\",\"session-projections\",\"session-projection-cache\",\"storage-domain\",\"terminals\",\"working-directory\"],\"listen\":{\"job/settled\":1,\"agent/inbox/claimed\":2,\"session/event-projection\":3,\"session/created\":4,\"session/disposed\":6}}";

/// One copied host vtable with the require+grant arms (the approval
/// `HostLink` judgment shape widened by the v4 grant entry).
#[derive(Clone, Copy)]
pub struct HostLink {
    host: HostExports,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

// SAFETY: the copied vtable's raw host handle is opaque to this plugin
// and the export-table contract serializes host calls per activation;
// the approval/session shell judgments carry the same declaration.
unsafe impl Send for HostLink {}
// SAFETY: see `Send` — every require goes through the same serialized
// host entry point.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Copies one vtable.
    #[must_use]
    pub(crate) const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol).
    pub(crate) fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        match self.require_status(service, method, payload) {
            Ok(reply) => Ok(reply),
            Err((status, buf)) => Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            )),
        }
    }

    /// Calls one service method and preserves the host status and raw error
    /// body (the structured-code carrier for the remote fs backend).
    pub(crate) fn require_status(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, Vec<u8>)> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err((STATUS_FAILED, b"reply exceeds the size ceiling".to_vec()));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err((status, buf));
        }
    }

    /// Publishes one kernel event with a JSON payload (the
    /// `schedule/changed` notifier; the fr-storage emit shape).
    pub(crate) fn emit(&self, event: &str, payload: &str) {
        // SAFETY: the vtable contract guarantees validity for this call;
        // byte-string arguments are read-only for the call's duration.
        let _status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
    }

    /// Grants one committed target activation access to a provided
    /// service (the D31 registration primitive; no call, no buffer).
    pub(crate) fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both names are read-only byte strings for
        // the call.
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

    /// Registers one kernel teardown delivery: when this activation is
    /// disposed (including the failed-setup effect rollback), the kernel
    /// calls `method` on `service` with `{"owner": <this activation>}`
    /// (the ABI v8 ownership primitive; no call, no buffer).
    pub(crate) fn watch(&self, service: &str, method: u32) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; the name is a read-only byte string.
        let status = unsafe {
            (self.host.watch)(
                self.host.host_handle,
                service.as_ptr(),
                service.len(),
                method,
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "watch {service}#{method} failed with host status {status}"
            ))
        }
    }
}

/// The wire implementation of the tool bodies' cross-plugin seam
/// (dsh `ctx.*` consumption over the host vtable).
struct WireSeams {
    link: HostLink,
    env: Arc<ShellEnvRegistry>,
}

impl WireSeams {
    /// One working-directory service round trip (the dsh
    /// `ctx.workingDirectory` twin over the wire; the reply's `{cwd}`
    /// decodes and the refusal detail carries the dsh text verbatim
    /// through the fr-approval `{"error": <text>}` spelling).
    fn working_directory_call(
        &self,
        method: u32,
        agent: &str,
        path: Option<&str>,
    ) -> Result<String, String> {
        let mut payload = json!({ "agent": agent });
        if let Some(path) = path {
            payload["path"] = Value::String(path.to_owned());
        }
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("working-directory encode failed: {error}"))?;
        let reply = self
            .link
            .require(
                fr_wire::services::working_directory::SERVICE_NAME,
                method,
                &bytes,
            )
            .map_err(|detail| fr_wire::outbound::error_message(&detail))?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("working-directory decode failed: {error}"))?;
        parsed
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory reply carries no cwd".to_owned())
    }
}

impl crate::tools::PolicySeam for WireSeams {
    fn resolve_policy(&self, session: Option<&str>) -> Result<Option<Value>, String> {
        let payload = session.map_or_else(|| json!({}), |session| json!({ "session": session }));
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("policy encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::sandbox_policy::SERVICE_NAME,
            fr_wire::services::sandbox_policy::METHOD_RESOLVE,
            &bytes,
        )?;
        let policy: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("policy decode failed: {error}"))?;
        Ok(Some(policy))
    }
}

impl crate::tools::AttachmentSeam for WireSeams {
    fn image_limits(&self) -> Result<Value, String> {
        let reply = self.link.require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_IMAGE_LIMITS,
            b"{}",
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("image-limits decode failed: {error}"))
    }

    fn save_image(&self, input: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(input)
            .map_err(|error| format!("save-image encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_SAVE_IMAGE,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("save-image decode failed: {error}"))
    }
}

impl crate::tools::LlmSeam for WireSeams {
    fn resolve_model_info(&self, provider: &str, model: &str) -> Result<Value, String> {
        let payload = json!({ "provider": provider, "model": model });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("resolve-model-info encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
            &bytes,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("resolve-model-info decode failed: {error}"))
    }
}

impl crate::tools::RouteHeaderSeam for WireSeams {
    fn request_header(&self, session: &str) -> Result<Value, String> {
        let payload = json!({ "id": session });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("request-header encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_REQUEST_HEADER,
            &bytes,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("request-header decode failed: {error}"))
    }
}

impl crate::tools::ApprovalSeam for WireSeams {
    fn request(&self, ask: &fr_sandbox::escalation::EscalationAsk) -> Result<String, String> {
        self.request_with_subject(ask, None)
    }

    fn request_with_subject(
        &self,
        ask: &fr_sandbox::escalation::EscalationAsk,
        subject: Option<&str>,
    ) -> Result<String, String> {
        let payload = json!({
            "agent": ask.agent,
            "tool_name": ask.tool_name,
            "call_id": ask.call_id,
            "reason": ask.reason,
            "subject": subject,
            "display_reason": { "en": ask.display_reason.en, "zh": ask.display_reason.zh },
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("approval encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::approval::SERVICE_NAME,
            fr_wire::services::approval::METHOD_REQUEST,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("approval decode failed: {error}"))?;
        parsed
            .get("outcome")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "approval reply lacks an outcome".to_owned())
    }
}

impl Seams for WireSeams {
    fn policy(&self) -> &dyn crate::tools::PolicySeam {
        self
    }

    fn approval(&self) -> &dyn crate::tools::ApprovalSeam {
        self
    }

    fn attachments(&self) -> Option<&dyn crate::tools::AttachmentSeam> {
        Some(self)
    }

    fn llm(&self) -> Option<&dyn crate::tools::LlmSeam> {
        Some(self)
    }

    fn route_header(&self) -> Option<&dyn crate::tools::RouteHeaderSeam> {
        Some(self)
    }

    fn shell_resolve(&self, shell: &str, request: &Value) -> Result<Value, String> {
        let payload = json!({ "shell": shell, "request": request });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("resolve encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::shell::SERVICE_NAME,
            fr_wire::services::shell::METHOD_RESOLVE,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("resolve decode failed: {error}"))
    }

    fn shell_start(
        &self,
        shell: &str,
        spec: &Value,
        command: &str,
        owner: Option<&str>,
        call_id: &str,
        root_call_id: &str,
        escalation_modes: &[&str],
    ) -> Result<(String, String), String> {
        let payload = json!({
            "shell": shell,
            "spec": spec,
            "args": { "command": command },
            "owner": owner,
            "tool_call": { "call_id": call_id, "root_call_id": root_call_id },
            "escalation_modes": escalation_modes,
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("start encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::shell::SERVICE_NAME,
            fr_wire::services::shell::METHOD_START,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("start decode failed: {error}"))?;
        let job_id = parsed
            .get("job_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "shell start reply lacks job_id".to_owned())?
            .to_owned();
        let workdir = parsed
            .get("workdir")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok((job_id, workdir))
    }

    fn jobs_wait(&self, id: &str, timeout_ms: f64, caller: Option<&str>) -> Result<Value, String> {
        let payload = json!({ "id": id, "timeout_ms": timeout_ms, "caller": caller });
        let bytes = serde_json::to_vec(&payload).map_err(|e| format!("wait encode failed: {e}"))?;
        let reply = self.link.require(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_WAIT,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|e| format!("wait decode failed: {e}"))
    }

    fn jobs_read(&self, id: &str, caller: Option<&str>) -> Result<Value, String> {
        let payload = json!({ "id": id, "caller": caller });
        let bytes = serde_json::to_vec(&payload).map_err(|e| format!("read encode failed: {e}"))?;
        let reply = self.link.require(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_READ,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|e| format!("read decode failed: {e}"))
    }

    fn abort_state(&self, token: u64) -> Result<bool, String> {
        let payload = json!({ "token": token });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("abort-state encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_ABORT_STATE,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("abort-state decode failed: {error}"))?;
        Ok(parsed
            .get("aborted")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    fn jobs_list(&self, caller: Option<&str>) -> Result<Value, String> {
        let payload = json!({ "caller": caller });
        let bytes = serde_json::to_vec(&payload).map_err(|e| format!("list encode failed: {e}"))?;
        let reply = self.link.require(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_LIST,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|e| format!("list decode failed: {e}"))
    }

    fn jobs_get(&self, id: &str, caller: Option<&str>) -> Result<Value, String> {
        let payload = json!({ "id": id, "caller": caller });
        let bytes = serde_json::to_vec(&payload).map_err(|e| format!("get encode failed: {e}"))?;
        let reply = self.link.require(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_GET,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|e| format!("get decode failed: {e}"))
    }

    fn jobs_kill(
        &self,
        id: &str,
        caller: Option<&str>,
        reason: Option<&str>,
    ) -> Result<String, String> {
        let payload = json!({ "id": id, "caller": caller, "reason": reason });
        let bytes = serde_json::to_vec(&payload).map_err(|e| format!("kill encode failed: {e}"))?;
        let reply = self.link.require(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_KILL,
            &bytes,
        )?;
        let parsed: Value =
            serde_json::from_slice(&reply).map_err(|e| format!("kill decode failed: {e}"))?;
        parsed
            .get("result")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "jobs kill reply lacks result".to_owned())
    }

    fn jobs_remove(&self, id: &str, caller: Option<&str>) -> Result<(), String> {
        let payload = json!({ "id": id, "caller": caller });
        let bytes =
            serde_json::to_vec(&payload).map_err(|e| format!("remove encode failed: {e}"))?;
        self.link.require(
            fr_wire::services::jobs::SERVICE_NAME,
            fr_wire::services::jobs::METHOD_REMOVE,
            &bytes,
        )?;
        Ok(())
    }

    fn shell_result(&self, job_id: &str) -> Result<Value, String> {
        let payload = json!({ "job_id": job_id });
        let bytes =
            serde_json::to_vec(&payload).map_err(|e| format!("result encode failed: {e}"))?;
        let reply = self.link.require(
            fr_wire::services::shell::SERVICE_NAME,
            fr_wire::services::shell::METHOD_RESULT,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|e| format!("result decode failed: {e}"))
    }

    fn working_directory_ensure(&self, agent: &str) -> Result<String, String> {
        self.working_directory_call(
            fr_wire::services::working_directory::METHOD_ENSURE,
            agent,
            None,
        )
    }

    fn working_directory_set(&self, agent: &str, path: &str) -> Result<String, String> {
        self.working_directory_call(
            fr_wire::services::working_directory::METHOD_SET,
            agent,
            Some(path),
        )
    }

    fn shell_env_collect(
        &self,
        agent: Option<&str>,
    ) -> Result<crate::shell_env::FrozenEnv, String> {
        self.env.collect(&crate::shell_env::Execution {
            agent: agent.map(str::to_owned),
        })
    }

    fn capture_before(&self, session: Option<&str>, path: &str) -> Result<(), String> {
        // The dsh write-intent/edit-intent waterfall listener's require
        // twin (the 2026-11-26 ruling): the before snapshot completes
        // before the tool writes. An absent owner session has no
        // recorder to attach (the dsh actor-undefined arm); an absent
        // or failing workspaceChanges plugin degrades to the plain
        // write (the dsh deployment-without-the-plugin shape).
        let Some(session) = session else {
            return Ok(());
        };
        let payload = json!({ "sessionId": session, "targetKey": path });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("capture-before encode failed: {error}"))?;
        self.link
            .require(
                fr_wire::services::workspace_changes::SERVICE_NAME,
                fr_wire::services::workspace_changes::METHOD_CAPTURE_BEFORE,
                &bytes,
            )
            .map(|_| ())
    }

    fn subprocess_spawn(&self, spec: &Value) -> Result<String, String> {
        let bytes =
            serde_json::to_vec(spec).map_err(|error| format!("spawn encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_SPAWN,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("spawn decode failed: {error}"))?;
        parsed
            .get("handle")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "subprocess spawn reply lacks handle".to_owned())
    }

    fn subprocess_read(&self, handle: &str, stream: &str, from: u64) -> Result<Value, String> {
        let payload = json!({ "handle": handle, "stream": stream, "from": from });
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("read encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_READ,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("read decode failed: {error}"))
    }

    fn subprocess_wait(&self, handle: &str, timeout_ms: f64) -> Result<Value, String> {
        let payload = json!({ "handle": handle, "timeout_ms": timeout_ms });
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("wait encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_WAIT,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("wait decode failed: {error}"))
    }

    fn subprocess_dispose(&self, handle: &str) -> Result<(), String> {
        let payload = json!({ "handle": handle });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("dispose encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_DISPOSE,
            &bytes,
        )?;
        Ok(())
    }

    fn subprocess_resolve_executable(&self, command: &str) -> Result<String, String> {
        let payload = json!({ "command": command });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("resolveExecutable encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_RESOLVE_EXECUTABLE,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("resolveExecutable decode failed: {error}"))?;
        parsed
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "subprocess resolve reply lacks path".to_owned())
    }

    fn spill_store_save_text(&self, save: &Value) -> Result<Option<Value>, String> {
        let bytes =
            serde_json::to_vec(save).map_err(|error| format!("saveText encode failed: {error}"))?;
        match self.link.require(
            fr_wire::services::spill_store::SERVICE_NAME,
            fr_wire::services::spill_store::METHOD_SAVE_TEXT,
            &bytes,
        ) {
            Ok(reply) => {
                let parsed: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("saveText decode failed: {error}"))?;
                Ok(Some(parsed))
            }
            // The opportunistic consumption mirrors the dsh `ctx.get`:
            // a service no provider committed (undeclared or inactive)
            // is the absent backend, not a storage failure.
            Err(text) if text.contains("status -3") || text.contains("status -4") => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn terminals(&self) -> Option<&dyn crate::tools::TerminalSeams> {
        Some(self)
    }
}

impl crate::tools::TerminalSeams for WireSeams {
    fn spawn(&self, owner: &str, spec: &Value) -> Result<Value, String> {
        let mut payload = spec.clone();
        payload["owner"] = Value::String(owner.to_owned());
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("terminals spawn encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_SPAWN,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("spawn decode failed: {error}"))
    }

    fn start_send(
        &self,
        owner: &str,
        session_id: &str,
        text: &str,
        submit: bool,
    ) -> Result<Value, String> {
        let payload = json!({
            "owner": owner,
            "sessionId": session_id,
            "text": text,
            "submit": submit,
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("start-send encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_START_SEND,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("start-send decode failed: {error}"))
    }

    fn send_wait(&self, owner: &str, session_id: &str, timeout_ms: u64) -> Result<Value, String> {
        let payload = json!({
            "owner": owner,
            "sessionId": session_id,
            "timeout_ms": timeout_ms,
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("send-wait encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_SEND_WAIT,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("send-wait decode failed: {error}"))
    }

    fn send_cancel(&self, owner: &str, session_id: &str) -> Result<Value, String> {
        let payload = json!({
            "owner": owner,
            "sessionId": session_id,
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("send-cancel encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_SEND_CANCEL,
            &bytes,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("send-cancel decode failed: {error}"))
    }

    fn send_read(&self, owner: &str, session_id: &str) -> Result<Value, String> {
        let payload = json!({ "owner": owner, "sessionId": session_id });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("send-read encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_SEND_READ,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("send-read decode failed: {error}"))
    }

    fn read(
        &self,
        owner: &str,
        session_id: &str,
        offset: Option<u64>,
        count: Option<u64>,
    ) -> Result<Value, String> {
        let mut payload = json!({ "owner": owner, "sessionId": session_id });
        if let Some(offset) = offset {
            payload["offset"] = json!(offset);
        }
        if let Some(count) = count {
            payload["count"] = json!(count);
        }
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("read encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_READ,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("read decode failed: {error}"))
    }

    fn signal(&self, owner: &str, session_id: &str, signal: &str) -> Result<Value, String> {
        let payload = json!({
            "owner": owner,
            "sessionId": session_id,
            "signal": signal,
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("signal encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_SIGNAL,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("signal decode failed: {error}"))
    }

    fn kill(&self, owner: &str, session_id: &str, reason: &str) -> Result<Value, String> {
        let payload = json!({
            "owner": owner,
            "sessionId": session_id,
            "reason": reason,
        });
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("kill encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_KILL,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("kill decode failed: {error}"))
    }

    fn list(&self, owner: &str) -> Result<Value, String> {
        let bytes = serde_json::to_vec(&json!({ "owner": owner }))
            .map_err(|error| format!("list encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_LIST,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("list decode failed: {error}"))
    }

    fn send_background(&self, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("send-background encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::terminals::SERVICE_NAME,
            fr_wire::services::terminals::METHOD_SEND_BACKGROUND,
            &bytes,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("send-background decode failed: {error}"))
    }
}

/// One activation-sequence step: one require, `None` on any refusal
/// (the fail-closed decline).
fn step(link: &HostLink, service: &str, method: u32, payload: &[u8]) -> Option<()> {
    let payload = normalize_register_payload(service, method, payload)?;
    link.require(service, method, &payload).ok().map(|_| ())
}

/// Normalizes one registration payload onto the standard JSON Schema
/// dialect before it crosses the wire (the 2026-11-04 first-co-load
/// ruling: the crate's authoring dialect carries `required: true` inside
/// property definitions — compact for pinned tables — while the tools
/// registry validates the standard object-level `required` array form
/// the dsh catalog emits; the boundary conversion is the single point
/// where the two dialects meet).
fn normalize_register_payload(service: &str, method: u32, payload: &[u8]) -> Option<Vec<u8>> {
    if service != fr_wire::services::tools::SERVICE_NAME
        || method != fr_wire::services::tools::METHOD_REGISTER
    {
        return Some(payload.to_vec());
    }
    let mut value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    crate::schema::standardize_required(&mut value);
    serde_json::to_vec(&value).ok()
}

/// The escalation modes the registration advertises, resolved from the
/// mounted shell's default mode (dsh: `undefined` mode advertises
/// nothing).
fn escalation_modes_from(mode: Option<&str>) -> Vec<&'static str> {
    match mode {
        Some(_) => crate::service::ESCALATION_MODES.to_vec(),
        None => Vec::new(),
    }
}

/// The four pushed projection cells (the 3A push ruling): the
/// registrant self-holds each fold's state, folds every mirrored
/// `session/event` incrementally, and pushes the full four-key map
/// through the registry's `update` face whenever any cell changes. The
/// read side answers the pushed cell with no fold relay, so the
/// prompt-assembly ring (state-of relay vs. the held instance locks)
/// stays structurally cut. Each session keeps its own cell set (dsh
/// `cells.get(session)`), so alternating sessions never re-seed.
#[derive(Debug, Default, Clone)]
struct ProjectionCells {
    /// The todo snapshot (null until one `todo/write` lands).
    todos: Value,
    /// The goal replay state.
    goal: crate::goal::GoalProjectionState,
    /// The timed-question fold.
    questions: crate::user_questions::FoldState,
    /// The plan-mode fold.
    plan: crate::plan_mode::PlanUnitState,
}

#[derive(Debug, Clone, Copy, Default)]
struct ProjectionChanges(u8);

impl ProjectionChanges {
    const TODOS: u8 = 1 << 0;
    const GOAL: u8 = 1 << 1;
    const QUESTIONS: u8 = 1 << 2;
    const PLAN: u8 = 1 << 3;

    const fn any(self) -> bool {
        self.0 != 0
    }

    fn includes(self, key: &str) -> bool {
        key == crate::todo::PROJECTION_KEY && self.0 & Self::TODOS != 0
            || key == crate::goal::PROJECTION_KEY && self.0 & Self::GOAL != 0
            || key == crate::user_questions::PROJECTION_KEY && self.0 & Self::QUESTIONS != 0
            || key == crate::plan_mode::PROJECTION_KEY && self.0 & Self::PLAN != 0
    }
}

impl ProjectionChanges {
    const fn mark(&mut self, flag: u8) {
        self.0 |= flag;
    }
}

impl ProjectionCells {
    /// Folds one mirrored session event into every cell (each fold's
    /// per-event apply; every fold is latest-wins, so one event is one
    /// state step); answers which cells changed.
    fn apply(&mut self, event: &Value) -> ProjectionChanges {
        let mut changed = ProjectionChanges::default();
        let todos = crate::todo::apply_event_state(&self.todos, event);
        if todos != self.todos {
            self.todos = todos;
            changed.mark(ProjectionChanges::TODOS);
        }
        let goal = crate::goal::apply_goal_projection(&self.goal, event);
        if goal != self.goal {
            self.goal = goal;
            changed.mark(ProjectionChanges::GOAL);
        }
        let questions = crate::user_questions::apply_event(&self.questions, event);
        if questions != self.questions {
            self.questions = questions;
            changed.mark(ProjectionChanges::QUESTIONS);
        }
        let plan = crate::plan_mode::apply_event(&self.plan, event);
        if plan != self.plan {
            self.plan = plan;
            changed.mark(ProjectionChanges::PLAN);
        }
        changed
    }

    /// The full four-key state map for one `update` push (each cell's
    /// value is the unit's INTERNAL fold state — the dsh
    /// `ProjectionCheckpoint` contract, `val: structuredClone(cell.state)`:
    /// the host-side readers (the plan controller's narration/policy reads,
    /// the goal service's projection replay state) consume the same
    /// state-of/checkpoint faces and need the host keys).
    fn states(&self) -> std::collections::BTreeMap<&'static str, Value> {
        let mut states = std::collections::BTreeMap::new();
        states.insert(crate::todo::PROJECTION_KEY, self.todos.clone());
        states.insert(crate::goal::PROJECTION_KEY, self.goal.to_value());
        states.insert(
            crate::user_questions::PROJECTION_KEY,
            serde_json::to_value(&self.questions).unwrap_or_else(|_| json!({})),
        );
        states.insert(
            crate::plan_mode::PROJECTION_KEY,
            serde_json::to_value(&self.plan).unwrap_or_else(|_| json!({})),
        );
        states
    }

    /// The CLIENT views (the dsh `wire.view` crops) for the same four keys.
    ///
    /// They ride every push next to the internal states: the relay must
    /// never call back into this activation to compute a view — that would
    /// be an owner → relay → owner instance-lock cycle (`reentrancy_cycle`).
    /// dsh computes `wire.view` in the registrant for the same reason; here
    /// the value rides the push instead of a callback, which is the only
    /// structural difference.
    fn views(&self) -> std::collections::BTreeMap<&'static str, Value> {
        let mut views = std::collections::BTreeMap::new();
        // `todos`: `view: state => state`.
        views.insert(crate::todo::PROJECTION_KEY, self.todos.clone());
        // `goal`: `view: state => state.current`.
        views.insert(
            crate::goal::PROJECTION_KEY,
            self.goal
                .to_value()
                .get("current")
                .cloned()
                .unwrap_or(Value::Null),
        );
        // `userQuestions`: `view: state => state.questions`.
        views.insert(
            crate::user_questions::PROJECTION_KEY,
            serde_json::to_value(&self.questions.questions).unwrap_or_else(|_| json!({})),
        );
        // `plan`: the `{active, pending}` crop.
        views.insert(
            crate::plan_mode::PROJECTION_KEY,
            crate::plan_mode::wire_view(&self.plan),
        );
        views
    }
}

/// The activation's projection bookkeeping: per-session cell sets keyed by
/// session id (dsh `cells.get(session)`, session-projection index.ts
/// 365-380) so alternating sessions stop re-seeding the whole log on every
/// message (session.md item 11). A cell set lives exactly as long as its
/// session is known to the activation: it is dropped on the disposal edge
/// (`session/disposed`, wired through [`EV_SESSION_DISPOSED`] below), never
/// evicted while live. Evicting a live session would strand it on a stale
/// checkpoint whose re-seed can never rejoin the registry watermark —
/// silently wrong projection values — so the map is bounded by the session
/// count, matching dsh's per-session lifetime ownership.
#[derive(Default)]
struct ProjectionState {
    sessions: std::collections::HashMap<String, ProjectionCells>,
}

impl ProjectionState {
    /// The cells for one session (mutable — the fold advances them);
    /// `None` when the session has no live cell set (the caller seeds).
    fn cells_for(&mut self, session: &str) -> Option<&mut ProjectionCells> {
        self.sessions.get_mut(session)
    }

    /// Inserts one freshly seeded set for a session.
    fn insert_cells(&mut self, session: String, cells: ProjectionCells) {
        self.sessions.insert(session, cells);
    }

    /// Drops one disposed session's cell set (the disposal edge). The next
    /// event under that id re-seeds from the checkpoint, which is the
    /// correct fold for a fresh incarnation (a disposed id that returns is
    /// a re-created session, not a continuation).
    fn forget_session(&mut self, session: &str) {
        let () = self.sessions.remove(session).map_or((), |_cells| ());
    }

    /// The live cell-set count (the reclamation pin).
    #[cfg(test)]
    fn session_count(&self) -> usize {
        self.sessions.len()
    }
}

/// The tools fabric state: the composed runtime over one copied
/// vtable.
pub struct BuiltinState {
    tools: BuiltinTools,
    fs: Arc<crate::fs_domain::FsDomain>,
    gate: crate::observation::ObservedStateGate,
    /// The activation's outbound seam copy the `'skills'` serve face
    /// requires its session reads through (the session-query engine
    /// holds its own copy; `Copy`).
    link: HostLink,
    /// The spill listeners' CPS pairing stash (the enter leg parks the
    /// call and result; the exit leg consumes them).
    pending: std::sync::Mutex<std::collections::HashMap<(u32, u64), (Value, Value)>>,
    /// The per-session search-cap overlay (a preset may vary the over-cap
    /// glob page per session).
    search_caps: crate::search_core::SearchCapOverlays,
    /// The four pushed projection cells (the 3A push ruling; the
    /// session-mirror listener folds and pushes through this map).
    projections: std::sync::Mutex<ProjectionState>,
    /// The completion-notice machine's queue sender; dropping it ends
    /// the worker at teardown.
    tasks: Option<std::sync::mpsc::Sender<crate::job_tools::NoticeTask>>,
    /// The notice worker's join handle (joined before the state drops).
    worker: Option<std::thread::JoinHandle<()>>,
    /// The user-question answerer endpoint chain (the M2 registration
    /// face; the ask face captured a clone at assembly).
    answerers: Arc<crate::user_questions::Answerers>,
    /// The queued `userQuestions.answer` replies (the dsh `queuedReplies`
    /// map: steer accepted but the message not yet observed in the log;
    /// the answer face inserts on accept, retires on the durable reply or
    /// the session's disposal, and teardown drops the whole set — a row
    /// that outlives its session must not refuse future answers forever).
    queued_replies: std::sync::Mutex<std::collections::BTreeSet<(String, String)>>,
    /// The plan-mode controller (the `/plan` command's `get`/`set` face
    /// and the pre-step pending flush).
    plans: Arc<crate::plan_controller::PlanController>,
}

impl std::fmt::Debug for BuiltinState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuiltinState").finish_non_exhaustive()
    }
}

/// Declares the durable change vocabulary through the idempotent
/// re-activation face (the `ensure` arm skips known names, so a retry
/// after a failed activation never fails on a duplicate). The artifact
/// owns `working-directory/change` and `todo/write` (the goal/schedule
/// change events join with their batches).
fn declare_change_event(link: &HostLink) -> Option<()> {
    step(
        link,
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        serde_json::to_vec(&json!({
            "types": [
                crate::todo::CHANGE_EVENT,
                crate::goal::CHANGE_EVENT,
                crate::plan_mode::CHANGE_EVENT,
                crate::present_tool::PRESENTED_EVENT,
            ]
        }))
        .ok()?
        .as_slice(),
    )
}

/// Registers the three kernel teardown deliveries that release this
/// activation's cross-plugin registrations (the failed-setup effect
/// rollback delivers the same records, so registration residue is
/// kernel-reversed rather than compensated by hand).
fn watch_release_targets(link: &HostLink) -> Option<()> {
    for (service, method) in [
        (
            fr_wire::services::system_prompt::SERVICE_NAME,
            fr_wire::services::system_prompt::METHOD_RELEASE_BY_OWNER,
        ),
        (
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_RELEASE_BY_OWNER,
        ),
        (
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_RELEASE_BY_OWNER,
        ),
    ] {
        link.watch(service, method).ok()?;
    }
    Some(())
}

/// Reads the mounted shell's default mode (the escalation
/// advertisement and the pwsh description appendix gate).
fn read_default_mode(link: &HostLink) -> Option<Vec<&'static str>> {
    let mode_reply = link
        .require(
            fr_wire::services::shell::SERVICE_NAME,
            fr_wire::services::shell::METHOD_SANDBOX_MODE,
            b"{\"shell\": \"bash\"}",
        )
        .ok()?;
    let mode: Value = serde_json::from_slice(&mode_reply).ok()?;
    let mode_word = mode.get("mode").and_then(Value::as_str);
    Some(escalation_modes_from(mode_word))
}

/// The environment lookup for the provider option resolution (the dsh
/// `process.env` read; the credential layer resolves once at activation
/// because the fr provider options are construction-time data — the
/// per-operation env re-read is the one seam-route deviation, recorded
/// in the module notes).
fn web_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The web runtime over the row config's provider sections: each
/// provider resolver applies its own defaults and environment fallbacks
/// to its section, exactly as the dsh plugin config did.
fn build_web_runtime(config: &crate::web_config::WebConfig) -> Option<crate::web_seam::WebRuntime> {
    let env = |name: &str| web_env(name);
    let mut runtime = crate::web_seam::WebRuntime::new();
    let official: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_search_deepseek::DeepSeekSearchProvider::new(
            crate::web_search_deepseek::resolve_options(&config.search_deepseek, &env),
        ));
    runtime.register_search_provider(official).ok()?;
    let api_search: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_deepseek_api::DeepSeekSearchApiProvider::new(
            crate::web_deepseek_api::resolve_search_options(&config.deepseek_api, &env),
        ));
    runtime.register_search_provider(api_search).ok()?;
    let api_fetch: std::sync::Arc<dyn crate::web_seam::WebFetchProvider> =
        std::sync::Arc::new(crate::web_deepseek_api::DeepSeekFetchApiProvider::new(
            crate::web_deepseek_api::resolve_fetch_options(&config.deepseek_api, &env),
        ));
    runtime.register_fetch_provider(api_fetch).ok()?;
    let http = crate::web_fetch_http::HttpFetchProvider::new(
        crate::web_fetch_http::resolve_limits(&config.fetch_http).ok()?,
    );
    runtime
        .register_fetch_provider(std::sync::Arc::new(http))
        .ok()?;
    let exa: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_search_exa::ExaSearchProvider::new(
            crate::web_search_exa::resolve_options(&config.search_exa, &env),
        ));
    runtime.register_search_provider(exa).ok()?;
    let perplexity: std::sync::Arc<dyn crate::web_seam::WebSearchProvider> =
        std::sync::Arc::new(crate::web_search_perplexity::PerplexitySearchProvider::new(
            crate::web_search_perplexity::resolve_options(&config.search_perplexity, &env),
        ));
    runtime.register_search_provider(perplexity).ok()?;
    Some(runtime)
}

/// The eight prompt sections (dsh `ctx.systemPrompt.section`): the names,
/// the dsh orders, and the script-extracted verbatim texts (the catalog
/// generator; the PRD 22 rule — the texts live in the dsh tool sources,
/// not the catalog). The write text composes with the source's
/// conditional (the edit tail rides while edit registers, which the M1
/// composition always does); the grep text composes the same way (the
/// read tail); the goal text composes over the extracted threshold
/// template. The `str_replace_editor` registers no section (the dsh
/// source injects no systemPrompt; the Q16b-4A ruling).
#[cfg(test)]
pub(crate) fn prompt_sections() -> Vec<(String, f64, String, Option<&'static str>)> {
    let default = crate::web_config::WebConfig::default();
    prompt_sections_for(&default)
}

/// The section table over one resolved web configuration's tool gates.
pub(crate) fn prompt_sections_for(
    config: &crate::web_config::WebConfig,
) -> Vec<(String, f64, String, Option<&'static str>)> {
    prompt_sections_with(SectionGates {
        terminals: true,
        web: WebSection::from_flags(config.search, config.fetch),
    })
}

/// The web pair's section mounts (the dsh `tool:web_search` row rides
/// both arms with a variant text; the `tool:web_fetch` row rides the
/// fetch-enabled arm).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WebSection {
    /// Neither web row.
    None,
    /// The search row only (the fallback search text).
    SearchOnly,
    /// The fetch row only (the search tool is disabled).
    FetchOnly,
    /// Both rows (the fetch-variant search text plus the fetch row).
    Both,
}

impl WebSection {
    const fn from_flags(search: bool, fetch: bool) -> Self {
        match (search, fetch) {
            (true, true) => Self::Both,
            (true, false) => Self::SearchOnly,
            (false, true) => Self::FetchOnly,
            (false, false) => Self::None,
        }
    }
}

/// The baked section gates (the parameterized table's mounts: the
/// pty/web rows gate while the base ten always ride).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SectionGates {
    /// The terminal-family mount (the pty row).
    pub terminals: bool,
    /// The web pair's mount.
    pub web: WebSection,
}

/// The parameterized section table (the gates drive the `tool:pty`
/// row: the dsh section call lives inside the tool-terminal apply, so
/// the unmounted compositions register nothing).
pub(crate) fn prompt_sections_with(
    gates: SectionGates,
) -> Vec<(String, f64, String, Option<&'static str>)> {
    let SectionGates { terminals, web } = gates;
    let web_search = matches!(web, WebSection::SearchOnly | WebSection::Both);
    let web_fetch = matches!(web, WebSection::FetchOnly | WebSection::Both);
    let mut sections = vec![
        (
            "tool:bash".to_owned(),
            1000.0,
            crate::catalog_gen::BASH_SECTION_TEXT.to_owned(),
            Some("bash"),
        ),
        (
            "tool:pwsh".to_owned(),
            1010.0,
            crate::catalog_gen::PWSH_SECTION_TEXT.to_owned(),
            Some("pwsh"),
        ),
        (
            "tool:read".to_owned(),
            1100.0,
            crate::catalog_gen::READ_SECTION_TEXT.to_owned(),
            Some("read"),
        ),
        (
            "tool:write".to_owned(),
            1200.0,
            crate::fs_tools::write_section_text(true),
            Some("write"),
        ),
        (
            "tool:edit".to_owned(),
            1300.0,
            crate::catalog_gen::EDIT_SECTION_TEXT.to_owned(),
            Some("edit"),
        ),
        (
            "tool:glob".to_owned(),
            1400.0,
            crate::catalog_gen::GLOB_SECTION_TEXT.to_owned(),
            Some("glob"),
        ),
        (
            "tool:grep".to_owned(),
            1500.0,
            crate::search_tools::grep_section_text(true),
            Some("grep"),
        ),
        (
            "tool:goal".to_owned(),
            2400.0,
            crate::schema::goal_section_text(crate::goal_tools::BAKED_BLOCKED_AFTER),
            Some("create_goal"),
        ),
        (
            "tool:jobs".to_owned(),
            1600.0,
            crate::catalog_gen::JOBS_SECTION_TEXT.to_owned(),
            Some("job_output"),
        ),
        (
            "tool:session-query".to_owned(),
            crate::session_query_tools::SECTION_ORDER,
            crate::catalog_gen::SESSION_QUERY_SECTION_TEXT.to_owned(),
            Some("session_search"),
        ),
    ];
    if web_search {
        sections.push((
            "tool:web_search".to_owned(),
            2000.0,
            crate::web_tools::web_search_section_text(web_fetch),
            Some("web_search"),
        ));
    }
    if web_fetch {
        sections.push((
            "tool:web_fetch".to_owned(),
            2100.0,
            crate::catalog_gen::WEB_FETCH_SECTION_TEXT.to_owned(),
            Some("web_fetch"),
        ));
    }
    if terminals {
        sections.push((
            "tool:pty".to_owned(),
            1700.0,
            crate::catalog_gen::PTY_SECTION_TEXT.to_owned(),
            // The presets that do not mount terminal tools mask
            // `terminal_open` through the managed allow table; gating the
            // guidance on it keeps those sessions guidance-free.
            Some("terminal_open"),
        ));
    }
    sections
}

/// Registers the dynamic `plan:policy` section (the dsh
/// `ctx.systemPrompt.section` text fn over the wire textProvider
/// endpoint; the deployment guidance renders only while plan mode is
/// active or pending for the assembling session).
fn register_plan_policy_section(link: &HostLink) -> Option<()> {
    step(
        link,
        fr_wire::services::system_prompt::SERVICE_NAME,
        fr_wire::services::system_prompt::METHOD_REGISTER_SECTION,
        serde_json::to_vec(&json!({
            "name": crate::plan_mode::POLICY_SECTION,
            "order": 500.0,
            "text": {
                "textProvider": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_PLAN_POLICY_SECTION,
                },
            },
        }))
        .ok()?
        .as_slice(),
    )
}

/// Registers the two prompt sections (dsh `ctx.systemPrompt.section`).
fn register_sections(link: &HostLink, web_config: &crate::web_config::WebConfig) -> Option<()> {
    for (name, order, text, requires_tool) in prompt_sections_for(web_config) {
        let mut body = serde_json::json!({
            "name": name,
            "order": order,
            "text": text,
        });
        // The tool-guidance gate: the section renders only for sessions
        // whose preset allows the tool (dsh mounts the tool plugin, hence
        // its section, per preset).
        if let Some(tool) = requires_tool {
            body["requiresTool"] = serde_json::Value::String(tool.to_owned());
        }
        step(
            link,
            fr_wire::services::system_prompt::SERVICE_NAME,
            fr_wire::services::system_prompt::METHOD_REGISTER_SECTION,
            serde_json::to_vec(&body).ok()?.as_slice(),
        )?;
    }
    Some(())
}

/// Registers the four self-held projections — the `todos` projection
/// (stateVersion 2), the `goal` projection (stateVersion 6), the timed
/// `userQuestions` projection (stateVersion 2), and the `plan`
/// projection (stateVersion 3) — then pushes each cell's initial
/// (empty-log) state through the registry's `update` face. The 3A
/// push ruling: the registration carries no fold endpoint, so the
/// registry's state-of answers the pushed cell with no fold relay (the
/// prompt-assembly ring stays cut). (The `workingDirectory` projection
/// registers in its owner plugin since 18d.)
fn register_projection(link: &HostLink) -> Option<()> {
    for (key, version, view) in [
        (
            crate::todo::PROJECTION_KEY,
            crate::todo::STATE_VERSION,
            crate::service::METHOD_TODOS_VIEW,
        ),
        (
            crate::goal::PROJECTION_KEY,
            crate::goal::STATE_VERSION,
            crate::service::METHOD_GOAL_VIEW,
        ),
        (
            crate::user_questions::PROJECTION_KEY,
            crate::user_questions::STATE_VERSION,
            crate::service::METHOD_USER_QUESTIONS_VIEW,
        ),
        (
            crate::plan_mode::PROJECTION_KEY,
            crate::plan_mode::STATE_VERSION,
            crate::service::METHOD_PLAN_VIEW,
        ),
    ] {
        step(
            link,
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_REGISTER,
            serde_json::to_vec(&json!({
                "key": key,
                "stateVersion": version,
                "view": { "service": crate::service::SERVICE_NAME, "method": view },
            }))
            .ok()?
            .as_slice(),
        )?;
    }
    Some(())
}

/// How many projection-push refusals the activation reports before going
/// quiet (a persistently refused key must not flood the diagnostic sink).
const MAX_PUSH_REFUSAL_REPORTS: usize = 3;

/// The process-wide push-refusal report counter.
static PUSH_REFUSAL_REPORTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Pushes the full four-key state map through the registry's `update`
/// face (one require per key; the foldless registration's state face).
///
/// A per-key refusal is contained, not propagated. The push set is the
/// activation's own four keys, but the registry is a separate plugin: a
/// registration it dropped (an unloaded domain, a schema change between
/// builds) refuses that key while the rest stay live. Failing the whole
/// crossing there marked the durable session event lane as failed, which
/// is a much worse outcome than one stale cell — the next state-changing
/// event converges it and the operator gets the diagnostic below.
///
/// # Errors
///
/// Only a payload encode failure (unreachable: the payload is a plain JSON
/// object) answers `None`.
fn push_projection_states(
    link: &HostLink,
    cells: &ProjectionCells,
    id: &str,
    seq: i64,
    seeded: Option<&Value>,
) -> Option<()> {
    push_projection_states_for(link, cells, id, seq, seeded, None)
}

/// Pushes the full four-key map for seeding, or only the changed keys for
/// one folded event (an event usually changes a single cell; sending the
/// other three as unchanged `update` frames is pure cross-plugin traffic).
fn push_projection_states_for(
    link: &HostLink,
    cells: &ProjectionCells,
    id: &str,
    seq: i64,
    seeded: Option<&Value>,
    changes: Option<ProjectionChanges>,
) -> Option<()> {
    let views = cells.views();
    for (key, state) in cells.states() {
        if let Some(changes) = changes
            && !changes.includes(key)
        {
            continue;
        }
        let row_seq = seeded
            .and_then(|rows| rows.get(key))
            .and_then(|row| row.get("seq"))
            .and_then(Value::as_i64)
            .unwrap_or(seq);
        let payload = serde_json::to_vec(&json!({
            "id": id,
            "key": key,
            "state": state,
            "view": views.get(key).cloned().unwrap_or(Value::Null),
            "seq": row_seq,
        }))
        .ok()?;
        if step(
            link,
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_UPDATE,
            &payload,
        )
        .is_none()
        {
            // Bounded: a persistently refused key would otherwise print one
            // line per projected event (the same flood guard the
            // connection's undecodable-frame reports use).
            let seen = PUSH_REFUSAL_REPORTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if seen < MAX_PUSH_REFUSAL_REPORTS {
                eprintln!(
                    "fr: tools-builtin: projection \"{key}\" update for session \"{id}\" was refused \
                     (the cell stays stale until the next state-changing event)"
                );
            }
        }
    }
    Some(())
}

/// One registration-table row: the name, the composed facts, the five
/// endpoint selectors, the sibling-overlap flag, and the timeout.
type RegistrationRow = (
    &'static str,
    String,
    Value,
    Value,
    bool,
    u32,
    u32,
    u32,
    u32,
    u32,
    Option<f64>,
    Option<u32>,
);

/// Registers the tools (the fr-tools register face; the endpoints point
/// back at this artifact's own service). The read tool opts into sibling
/// overlap (`isConcurrencySafe`); the exclusives stay absent. The
/// glob/grep declarations carry the cooperative timeout budget; the
/// opt-in editor registers only when the composition bakes the knob on
/// (the M1 bundle leaves it off).
#[expect(
    clippy::too_many_lines,
    reason = "the tuple table mirrors the dsh registrations one arm per tool; splitting it would hide the correspondence"
)]
fn register_tools(
    link: &HostLink,
    advertise_escalation: bool,
    attachments_mounted: bool,
    web_config: &crate::web_config::WebConfig,
    terminal_config: &crate::terminal_tools::TerminalConfig,
) -> Option<()> {
    let tools: Vec<RegistrationRow> = vec![
        (
            "bash",
            crate::schema::bash_description(),
            crate::schema::bash_parameters(true, advertise_escalation, true),
            crate::schema::shell_output_schema(),
            false,
            crate::service::METHOD_BASH_EXECUTE,
            crate::service::METHOD_BASH_RENDER,
            crate::service::METHOD_BASH_PRESENT_CALL,
            crate::service::METHOD_BASH_PRESENT_RESULT,
            crate::service::METHOD_PRESENTATION_META,
            None,
            None,
        ),
        (
            "pwsh",
            crate::schema::pwsh_description(advertise_escalation),
            crate::schema::pwsh_parameters(true, advertise_escalation, true),
            crate::schema::shell_output_schema(),
            false,
            crate::service::METHOD_PWSH_EXECUTE,
            crate::service::METHOD_PWSH_RENDER,
            crate::service::METHOD_PWSH_PRESENT_CALL,
            crate::service::METHOD_PWSH_PRESENT_RESULT,
            crate::service::METHOD_PRESENTATION_META,
            None,
            None,
        ),
        (
            "read",
            crate::catalog_gen::READ_DESCRIPTION.to_owned(),
            crate::schema::read_parameters(),
            crate::schema::read_output_schema(),
            true,
            crate::service::METHOD_READ_EXECUTE,
            crate::service::METHOD_READ_RENDER,
            crate::service::METHOD_READ_PRESENT_CALL,
            crate::service::METHOD_READ_PRESENT_RESULT,
            crate::service::METHOD_READ_PRESENTATION_META,
            None,
            None,
        ),
        (
            "write",
            crate::catalog_gen::WRITE_DESCRIPTION.to_owned(),
            crate::schema::write_parameters(advertise_escalation),
            crate::schema::write_output_schema(),
            false,
            crate::service::METHOD_WRITE_EXECUTE,
            crate::service::METHOD_WRITE_RENDER,
            crate::service::METHOD_WRITE_PRESENT_CALL,
            crate::service::METHOD_WRITE_PRESENT_RESULT,
            crate::service::METHOD_WRITE_PRESENTATION_META,
            None,
            None,
        ),
        (
            "edit",
            crate::catalog_gen::EDIT_DESCRIPTION.to_owned(),
            crate::schema::edit_parameters(advertise_escalation),
            crate::schema::edit_output_schema(),
            false,
            crate::service::METHOD_EDIT_EXECUTE,
            crate::service::METHOD_EDIT_RENDER,
            crate::service::METHOD_EDIT_PRESENT_CALL,
            crate::service::METHOD_EDIT_PRESENT_RESULT,
            crate::service::METHOD_EDIT_PRESENTATION_META,
            None,
            None,
        ),
        (
            "glob",
            crate::schema::glob_description(
                crate::search_core::baked_caps().sample_over_cap_glob_results,
            ),
            crate::schema::glob_parameters(),
            crate::schema::glob_output_schema(),
            false,
            crate::service::METHOD_GLOB_EXECUTE,
            crate::service::METHOD_GLOB_RENDER,
            crate::service::METHOD_GLOB_PRESENT_CALL,
            crate::service::METHOD_GLOB_PRESENT_RESULT,
            crate::service::METHOD_GLOB_PRESENTATION_META,
            Some(crate::search_core::baked_caps().timeout_ms),
            Some(crate::service::METHOD_GLOB_DESCRIBE),
        ),
        (
            "grep",
            crate::schema::grep_description(),
            crate::schema::grep_parameters(),
            crate::schema::grep_output_schema(),
            false,
            crate::service::METHOD_GREP_EXECUTE,
            crate::service::METHOD_GREP_RENDER,
            crate::service::METHOD_GREP_PRESENT_CALL,
            crate::service::METHOD_GREP_PRESENT_RESULT,
            crate::service::METHOD_GREP_PRESENTATION_META,
            Some(crate::search_core::baked_caps().timeout_ms),
            None,
        ),
    ];
    for (
        name,
        description,
        parameters,
        output_schema,
        concurrency_safe,
        execute,
        render_m,
        present_call,
        present_result,
        presentation_meta,
        timeout_ms,
        describe,
    ) in tools
    {
        let mut registration = json!({
            "name": name,
            "description": description,
            "parameters": parameters,
            "output": {
                "schema": output_schema,
                "render": {
                    "service": crate::service::SERVICE_NAME,
                    "method": render_m,
                },
                "presentationMeta": {
                    "service": crate::service::SERVICE_NAME,
                    "method": presentation_meta,
                },
            },
            "execute": { "service": crate::service::SERVICE_NAME, "method": execute },
            "presentCall": { "service": crate::service::SERVICE_NAME, "method": present_call },
            "presentResult": { "service": crate::service::SERVICE_NAME, "method": present_result },
        });
        if let Some(describe) = describe {
            registration["describe"] = serde_json::json!({
                "service": crate::service::SERVICE_NAME,
                "method": describe,
            });
        }
        if concurrency_safe {
            registration["isConcurrencySafe"] = serde_json::Value::Bool(true);
        }
        if let Some(timeout_ms) = timeout_ms {
            registration["timeoutMs"] = json!(timeout_ms);
        }
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The composition-conditional image tool rides the read family:
    // content-addressed attachment writes are idempotent, so concurrent
    // reads of the same file cannot conflict (the dsh
    // `isConcurrencySafe` judgment).
    if attachments_mounted {
        let registration = json!({
            "name": "read_image",
            "description": crate::catalog_gen::READ_IMAGE_DESCRIPTION.to_owned(),
            "parameters": crate::schema::read_image_parameters(),
            "output": {
                "schema": crate::schema::read_image_output_schema(),
                "render": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_READ_IMAGE_RENDER,
                },
                "presentationMeta": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_READ_IMAGE_PRESENTATION_META,
                },
            },
            "execute": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_READ_IMAGE_EXECUTE,
            },
            "presentCall": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_READ_IMAGE_PRESENT_CALL,
            },
            "isConcurrencySafe": true,
        });
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    if crate::sre_tools::str_replace_editor_registered() {
        let registration = json!({
            "name": "str_replace_editor",
            "description": crate::schema::str_replace_editor_description(),
            "parameters": crate::schema::str_replace_editor_parameters(),
            "output": {
                "schema": crate::schema::str_replace_editor_output_schema(),
                "render": {
                    "service": crate::service::SERVICE_NAME,
                    "method": crate::service::METHOD_STR_REPLACE_EDITOR_RENDER,
                },
            },
            "execute": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_STR_REPLACE_EDITOR_EXECUTE,
            },
            "presentCall": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_STR_REPLACE_EDITOR_PRESENT_CALL,
            },
        });
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The whole-list snapshot tool (dsh `tool-todo`; no opt-in gate, no
    // presentResult/presentationMeta endpoints — the partial-face
    // precedent). The baked `allow-parallel-in-progress` judgment mirrors
    // the headless bundle row (`true`).
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        serde_json::to_vec(&todo_write_registration())
            .ok()?
            .as_slice(),
    )?;
    // The deliverables declaration tool (dsh `tool-present`, the M5 web
    // face; PRD 19.2 entry 60). The partial-face precedent: exclusive
    // scheduling, no presentResult/presentationMeta — the dsh source
    // declares neither, only an `output.render`.
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        serde_json::to_vec(&present_registration()).ok()?.as_slice(),
    )?;
    // The three goal controls (dsh `tool-goal`; the same partial-face
    // shape: exclusive scheduling, no presentResult/presentationMeta,
    // the shared oneOf output contract).
    for registration in [
        get_goal_registration(),
        create_goal_registration(),
        update_goal_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The three job controls (dsh `tool-jobs`; the same partial-face
    // shape: exclusive scheduling, no presentResult/presentationMeta;
    // the finalize listeners register separately below — the dsh
    // finalizeContent hook rides the post-execute CPS face).
    for registration in [
        job_output_registration(),
        job_list_registration(),
        job_kill_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The four reminder controls (dsh `tool-schedule`; the same
    // partial-face shape: exclusive scheduling, no
    // presentResult/presentationMeta, the shared oneOf view/error
    // contract).
    for registration in [
        schedule_create_registration(),
        schedule_list_registration(),
        schedule_delete_registration(),
        schedule_update_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The two interaction tools (dsh `tool-ask-user` legacy default +
    // the plan-mode exit tool; the Q16d-1A unconditional registration).
    // The five session-query tools ride the same unconditional
    // registration (Q16d-1A; the two search bodies carry the resolved
    // deadline, the three read bodies the concurrency-safe fact).
    for registration in [
        ask_user_question_registration(),
        exit_plan_mode_registration(),
        session_search_registration(),
        session_event_search_registration(),
        session_trace_registration(),
        session_event_trace_registration(),
        session_event_read_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The two web tools (dsh `tool-web`: the `search`/`fetch` gates and
    // the per-tool timeout budgets come from the row config). An enabled
    // tool stays visible while its provider is unavailable — the
    // execution-time structured error is the dsh judgment.
    if web_config.search {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&web_search_registration(web_config.search_timeout_ms))
                .ok()?
                .as_slice(),
        )?;
    }
    if web_config.fetch {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&web_fetch_registration(web_config.fetch_timeout_ms))
                .ok()?
                .as_slice(),
        )?;
    }
    // The working-directory tool (dsh `tool-working-directory`; the
    // dsh base bundle mounts it, so the registration is unconditional
    // — the Q16f-F baked mirror judgment).
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        serde_json::to_vec(&working_directory_registration())
            .ok()?
            .as_slice(),
    )?;
    // The skill loader (dsh `tool-skill`; the dsh base bundle mounts
    // the row unconditionally — the `BAKED_SKILL_TOOLS` toggle carries
    // the same judgment, and the toolVisible gate flips right after
    // the row lands: dsh `ctx.tools.get('skill', agent) === skillTool`).
    if crate::skill_tools::BAKED_SKILL_TOOLS {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&skill_registration()).ok()?.as_slice(),
        )?;
    }
    // The cordis-inspect pair (dsh `tool-cordis`; the dsh base bundle
    // mounts neither tool — web-app/desktop compositions only — so the
    // baked gate stays off; the Q16f-B ruling).
    if crate::inspect_tools::BAKED_CORDIS_INSPECT {
        for registration in [
            cordis_inspect_list_registration(),
            cordis_inspect_query_registration(),
        ] {
            step(
                link,
                fr_wire::services::tools::SERVICE_NAME,
                fr_wire::services::tools::METHOD_REGISTER,
                serde_json::to_vec(&registration).ok()?.as_slice(),
            )?;
        }
    }
    // The workspace-dependencies tool (dsh `tool-workspace-
    // dependencies`; the Q16f-E ruling — the baked composition mounts
    // no row and ships no payload; the tool mounts only over a
    // deployment config with a required payload source).
    if crate::wsd_tools::BAKED_WORKSPACE_DEPENDENCIES {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&load_workspace_dependencies_registration())
                .ok()?
                .as_slice(),
        )?;
    }
    // The plugin-management tool (dsh `tool-plugin-manager`; the dsh
    // base bundle mounts the row `disabled: true` — the Q16f-A opt-in
    // gate — so the baked gate stays off and the profile patch face
    // stays opt-in).
    if crate::plugin_manager_tools::BAKED_PLUGIN_MANAGER {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&plugin_manager_registration())
                .ok()?
                .as_slice(),
        )?;
    }
    // The six terminal tools (dsh `tool-terminal`; the merged
    // `fr-tools-builtin` row carries its config at the top level and
    // registers the family in every shipped bundle). The persistent
    // twins are never registered globally: their `bash`/`pwsh` names
    // collide with the plain pair by design, so a preset mounts them
    // into the session overlay through METHOD_PERSISTENT_SHELL_REGISTRATIONS.
    for registration in [
        terminal_open_registration(),
        terminal_send_registration_with(terminal_config.enable_run_in_background),
        terminal_read_registration(),
        terminal_signal_registration(),
        terminal_close_registration(),
        terminal_list_registration(),
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER,
            serde_json::to_vec(&registration).ok()?.as_slice(),
        )?;
    }
    // The model-facing schema provider: the prompt assembly consults this
    // endpoint for every tool schema. Without it the assembly's tool list
    // is empty, the provider request carries no `tools`, and the model
    // emits provider-native tool markup (DeepSeek DSML) as plain text
    // instead of structured tool calls. The tools fabric's wire-schema
    // projection (method 10) returns exactly the `ToolProviderResult`
    // shape; the tools activation's `system-prompt` grant authorizes the
    // assembly's own require.
    let schema_provider = serde_json::to_vec(&json!({
        "provider": {
            "service": fr_wire::services::tools::SERVICE_NAME,
            "method": fr_wire::services::tools::METHOD_WIRE_SCHEMAS,
        },
    }))
    .ok()?;
    step(
        link,
        fr_wire::services::system_prompt::SERVICE_NAME,
        fr_wire::services::system_prompt::METHOD_REGISTER_TOOLS,
        &schema_provider,
    )?;
    register_spill_listeners(link);
    register_finalize_listeners(link);
    Some(())
}

/// The `web_search` registration row (dsh `ctx.tools.register`,
/// call-for-call; the full face with the configured search budget and
/// the concurrency-safe provider read).
#[must_use]
pub fn web_search_registration(timeout_ms: f64) -> Value {
    json!({
        "name": "web_search",
        "description": crate::catalog_gen::WEB_SEARCH_DESCRIPTION,
        "parameters": crate::schema::web_search_parameters(),
        "output": {
            "schema": crate::schema::web_search_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_SEARCH_RENDER,
            },
            "presentationMeta": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_SEARCH_PRESENTATION_META,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_SEARCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_SEARCH_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_SEARCH_PRESENT_RESULT,
        },
        "isConcurrencySafe": true,
        "timeoutMs": timeout_ms,
    })
}

/// The `web_fetch` registration row (dsh `ctx.tools.register`,
/// call-for-call; the full face with the configured fetch budget and
/// the concurrency-safe provider read).
#[must_use]
pub fn web_fetch_registration(timeout_ms: f64) -> Value {
    json!({
        "name": "web_fetch",
        "description": crate::catalog_gen::WEB_FETCH_DESCRIPTION,
        "parameters": crate::schema::web_fetch_parameters(),
        "output": {
            "schema": crate::schema::web_fetch_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_FETCH_RENDER,
            },
            "presentationMeta": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WEB_FETCH_PRESENTATION_META,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_FETCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_FETCH_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WEB_FETCH_PRESENT_RESULT,
        },
        "isConcurrencySafe": true,
        "timeoutMs": timeout_ms,
    })
}

/// The `working_directory` registration row (dsh `ctx.tools.register`).
///
/// Call-for-call: the dsh defineTool carries no custom present faces
/// and no concurrency flag, so the partial face keeps exactly the
/// execute/render output pair — the exclusive, generic-presentation
/// default.
#[must_use]
pub fn working_directory_registration() -> Value {
    json!({
        "name": "working_directory",
        "description": crate::catalog_gen::WORKING_DIRECTORY_DESCRIPTION,
        "parameters": crate::schema::working_directory_parameters(),
        "output": {
            "schema": crate::schema::working_directory_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WORKING_DIRECTORY_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WORKING_DIRECTORY_EXECUTE,
        },
    })
}

/// The `skill` registration row (dsh `ctx.tools.register(skillTool)`, 1:1).
///
/// The catalog-verbatim description, the single `name` parameter, the
/// output schema with the render projection, and the three endpoints
/// (the fr service's own selector band; tool-skill/src/index.ts:106-165).
#[must_use]
pub fn skill_registration() -> Value {
    json!({
        "name": "skill",
        "description": crate::catalog_gen::SKILL_DESCRIPTION,
        "parameters": crate::schema::skill_parameters(),
        "output": {
            "schema": crate::schema::skill_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SKILL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SKILL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SKILL_PRESENT_CALL,
        },
    })
}

/// The `cordis_inspect_list` registration row (dsh `ctx.tools.
/// register`; the baked gate stays off per the Q16f-B ruling).
#[must_use]
pub fn cordis_inspect_list_registration() -> Value {
    json!({
        "name": "cordis_inspect_list",
        "description": crate::catalog_gen::CORDIS_INSPECT_LIST_DESCRIPTION,
        "parameters": crate::schema::cordis_inspect_list_parameters(),
        "output": {
            "schema": crate::schema::inspect_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_INSPECT_LIST_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_INSPECT_LIST_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_INSPECT_LIST_PRESENT_CALL,
        },
    })
}

/// The `cordis_inspect_query` registration row (dsh `ctx.tools.
/// register`; the baked gate stays off per the Q16f-B ruling).
#[must_use]
pub fn cordis_inspect_query_registration() -> Value {
    json!({
        "name": "cordis_inspect_query",
        "description": crate::catalog_gen::CORDIS_INSPECT_QUERY_DESCRIPTION,
        "parameters": crate::schema::cordis_inspect_query_parameters(),
        "output": {
            "schema": crate::schema::inspect_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_INSPECT_QUERY_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_INSPECT_QUERY_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_INSPECT_QUERY_PRESENT_CALL,
        },
    })
}

/// The `load_workspace_dependencies` registration row (dsh
/// `ctx.tools.register`; the baked gate stays off per the Q16f-E
/// ruling — the row serves opt-in deployments carrying a payload).
#[must_use]
pub fn load_workspace_dependencies_registration() -> Value {
    json!({
        "name": "load_workspace_dependencies",
        "description": crate::catalog_gen::LOAD_WORKSPACE_DEPENDENCIES_DESCRIPTION,
        "parameters": crate::schema::load_workspace_dependencies_parameters(),
        "output": {
            "schema": crate::schema::load_workspace_dependencies_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_WSD_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WSD_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_WSD_PRESENT_CALL,
        },
    })
}

/// The `plugin_manager` registration row (dsh `ctx.tools.register`,
/// call-for-call; the partial face kept out of the baked composition
/// by the Q16f-A opt-in gate).
///
/// The face omits the presentResult and presentationMeta keys, rides
/// exclusive scheduling, and carries no timeout.
#[must_use]
pub fn plugin_manager_registration() -> Value {
    json!({
        "name": "plugin_manager",
        "description": crate::catalog_gen::PLUGIN_MANAGER_DESCRIPTION.to_owned(),
        "parameters": crate::schema::plugin_manager_parameters(),
        "output": {
            "schema": crate::schema::plugin_manager_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PLUGIN_MANAGER_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PLUGIN_MANAGER_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PLUGIN_MANAGER_PRESENT_CALL,
        },
    })
}

/// The `terminal_open` registration row (dsh `ctx.tools.register`,
/// call-for-call; the partial face carries presentCall only).
#[must_use]
pub fn terminal_open_registration() -> Value {
    json!({
        "name": "terminal_open",
        "description": crate::catalog_gen::TERMINAL_OPEN_DESCRIPTION,
        "parameters": crate::schema::terminal_open_parameters(),
        "output": {
            "schema": crate::schema::terminal_open_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_OPEN_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_OPEN_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_OPEN_PRESENT_CALL,
        },
    })
}

/// The `terminal_send` registration row over the default background flag.
#[must_use]
pub fn terminal_send_registration() -> Value {
    terminal_send_registration_with(crate::terminal_tools::BAKED_ENABLE_RUN_IN_BACKGROUND)
}

/// The `terminal_send` registration row (dsh `ctx.tools.register`;
/// the full face: presentResult and presentationMeta ride). The
/// `run_in_background` parameter and description follow the row config.
#[must_use]
pub fn terminal_send_registration_with(enable_run_in_background: bool) -> Value {
    json!({
        "name": "terminal_send",
        "description": crate::schema::terminal_send_description(enable_run_in_background),
        "parameters": crate::schema::terminal_send_parameters(enable_run_in_background),
        "output": {
            "schema": crate::schema::terminal_send_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_SEND_RENDER,
            },
            "presentationMeta": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_SEND_PRESENTATION_META,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SEND_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SEND_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SEND_PRESENT_RESULT,
        },
    })
}

/// The `terminal_read` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_read_registration() -> Value {
    json!({
        "name": "terminal_read",
        "description": crate::catalog_gen::TERMINAL_READ_DESCRIPTION,
        "parameters": crate::schema::terminal_read_parameters(),
        "output": {
            "schema": crate::schema::terminal_read_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_READ_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_READ_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_READ_PRESENT_CALL,
        },
    })
}

/// The `terminal_signal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_signal_registration() -> Value {
    json!({
        "name": "terminal_signal",
        "description": crate::catalog_gen::TERMINAL_SIGNAL_DESCRIPTION,
        "parameters": crate::schema::terminal_signal_parameters(),
        "output": {
            "schema": crate::schema::terminal_signal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_SIGNAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SIGNAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_SIGNAL_PRESENT_CALL,
        },
    })
}

/// The `terminal_close` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_close_registration() -> Value {
    json!({
        "name": "terminal_close",
        "description": crate::catalog_gen::TERMINAL_CLOSE_DESCRIPTION,
        "parameters": crate::schema::terminal_close_parameters(),
        "output": {
            "schema": crate::schema::terminal_close_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_CLOSE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_CLOSE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_CLOSE_PRESENT_CALL,
        },
    })
}

/// The `terminal_list` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn terminal_list_registration() -> Value {
    json!({
        "name": "terminal_list",
        "description": crate::catalog_gen::TERMINAL_LIST_DESCRIPTION,
        "parameters": crate::schema::terminal_list_parameters(),
        "output": {
            "schema": crate::schema::terminal_list_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_LIST_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_LIST_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TERMINAL_LIST_PRESENT_CALL,
        },
    })
}

/// The persistent `bash` registration row (dsh
/// `tool-bash-persistent`: the plain-string output contract, the
/// terminal present-call card, no finalizeContent).
#[must_use]
pub fn persistent_bash_registration() -> Value {
    json!({
        "name": "bash",
        "description": crate::catalog_gen::BASH_PERSISTENT_DESCRIPTION,
        "parameters": crate::schema::persistent_bash_parameters(),
        "output": {
            "schema": crate::schema::persistent_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PERSISTENT_BASH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_BASH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_BASH_PRESENT_CALL,
        },
    })
}

/// The persistent `pwsh` registration row (the bash twin over the
/// PowerShell texts).
#[must_use]
pub fn persistent_pwsh_registration() -> Value {
    json!({
        "name": "pwsh",
        "description": crate::catalog_gen::PWSH_PERSISTENT_DESCRIPTION,
        "parameters": crate::schema::persistent_pwsh_parameters(),
        "output": {
            "schema": crate::schema::persistent_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PERSISTENT_PWSH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_PWSH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PERSISTENT_PWSH_PRESENT_CALL,
        },
    })
}

/// The `job_output` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn job_output_registration() -> Value {
    json!({
        "name": "job_output",
        "description": crate::catalog_gen::JOB_OUTPUT_DESCRIPTION,
        "parameters": crate::schema::job_output_parameters(),
        "output": {
            "schema": crate::schema::job_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_JOB_OUTPUT_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_OUTPUT_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_OUTPUT_PRESENT_CALL,
        },
    })
}

/// The `job_list` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn job_list_registration() -> Value {
    json!({
        "name": "job_list",
        "description": crate::catalog_gen::JOB_LIST_DESCRIPTION,
        "parameters": crate::schema::job_list_parameters(),
        "output": {
            "schema": crate::schema::job_list_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_JOB_LIST_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_LIST_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_LIST_PRESENT_CALL,
        },
    })
}

/// The `job_kill` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn job_kill_registration() -> Value {
    json!({
        "name": "job_kill",
        "description": crate::catalog_gen::JOB_KILL_DESCRIPTION,
        "parameters": crate::schema::job_kill_parameters(),
        "output": {
            "schema": crate::schema::job_kill_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_JOB_KILL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_KILL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_JOB_KILL_PRESENT_CALL,
        },
    })
}

/// The `schedule_create` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn schedule_create_registration() -> Value {
    json!({
        "name": "schedule_create",
        "description": crate::catalog_gen::SCHEDULE_CREATE_DESCRIPTION,
        "parameters": crate::schema::schedule_create_parameters(),
        "output": {
            "schema": crate::schema::schedule_create_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_CREATE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_CREATE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_CREATE_PRESENT_CALL,
        },
    })
}

/// The `schedule_list` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn schedule_list_registration() -> Value {
    json!({
        "name": "schedule_list",
        "description": crate::catalog_gen::SCHEDULE_LIST_DESCRIPTION,
        "parameters": crate::schema::schedule_list_parameters(),
        "output": {
            "schema": crate::schema::schedule_list_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_LIST_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_LIST_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_LIST_PRESENT_CALL,
        },
    })
}

/// The `schedule_delete` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn schedule_delete_registration() -> Value {
    json!({
        "name": "schedule_delete",
        "description": crate::catalog_gen::SCHEDULE_DELETE_DESCRIPTION,
        "parameters": crate::schema::schedule_delete_parameters(),
        "output": {
            "schema": crate::schema::schedule_delete_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_DELETE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_DELETE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_DELETE_PRESENT_CALL,
        },
    })
}

/// The `ask_user_question` registration row (dsh `ctx.tools.register`,
/// the blocking legacy default: no presentCall, no presentationMeta,
/// and the timed schema variant stays the Q16d-3A pure arm).
#[must_use]
pub fn ask_user_question_registration() -> Value {
    json!({
        "name": "ask_user_question",
        "description": crate::catalog_gen::ASK_USER_QUESTION_DESCRIPTION,
        "parameters": crate::schema::ask_user_question_parameters(),
        "output": {
            "schema": crate::schema::ask_user_question_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_ASK_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_ASK_EXECUTE,
        },
    })
}

/// The `exit_plan_mode` registration row (dsh plan-mode
/// `ctx.tools.register`: the catalog-stable schema that stays mounted
/// while plan mode is inactive).
#[must_use]
pub fn exit_plan_mode_registration() -> Value {
    json!({
        "name": "exit_plan_mode",
        "description": crate::catalog_gen::EXIT_PLAN_MODE_DESCRIPTION,
        "parameters": crate::schema::exit_plan_mode_parameters(),
        "output": {
            "schema": crate::schema::exit_plan_mode_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_EXIT_PLAN_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_EXIT_PLAN_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_EXIT_PLAN_PRESENT_CALL,
        },
        "presentResult": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_EXIT_PLAN_PRESENT_RESULT,
        },
    })
}

/// The `schedule_update` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn schedule_update_registration() -> Value {
    json!({
        "name": "schedule_update",
        "description": crate::catalog_gen::SCHEDULE_UPDATE_DESCRIPTION,
        "parameters": crate::schema::schedule_update_parameters(),
        "output": {
            "schema": crate::schema::schedule_update_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SCHEDULE_UPDATE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_UPDATE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SCHEDULE_UPDATE_PRESENT_CALL,
        },
    })
}

/// Registers the two finalize listeners (the dsh `finalizeContent` of
/// `job_output`/`job_kill`; the spill-listener registration shape over
/// the post-execute CPS face).
fn register_finalize_listeners(link: &HostLink) -> Option<()> {
    for method in [
        crate::service::METHOD_JOB_OUTPUT_FINALIZE,
        crate::service::METHOD_JOB_KILL_FINALIZE,
    ] {
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER_LISTENER,
            serde_json::to_vec(&json!({
                "stage": "post-execute",
                "endpoint": {
                    "service": crate::service::SERVICE_NAME,
                    "method": method,
                },
            }))
            .ok()?
            .as_slice(),
        )?;
    }
    // The six terminal tools share one finalizeContent (the dsh
    // shared const); the listener registers with the family.
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER_LISTENER,
        serde_json::to_vec(&json!({
            "stage": "post-execute",
            "endpoint": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TERMINAL_FINALIZE,
            },
        }))
        .ok()?
        .as_slice(),
    )?;
    Some(())
}

/// The `get_goal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn get_goal_registration() -> Value {
    json!({
        "name": "get_goal",
        "description": crate::catalog_gen::GET_GOAL_DESCRIPTION,
        "parameters": crate::schema::get_goal_parameters(),
        "output": {
            "schema": crate::schema::goal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_GET_GOAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_GET_GOAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_GET_GOAL_PRESENT_CALL,
        },
    })
}

/// The `create_goal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn create_goal_registration() -> Value {
    json!({
        "name": "create_goal",
        "description": crate::catalog_gen::CREATE_GOAL_DESCRIPTION,
        "parameters": crate::schema::create_goal_parameters(),
        "output": {
            "schema": crate::schema::goal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_CREATE_GOAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_CREATE_GOAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_CREATE_GOAL_PRESENT_CALL,
        },
    })
}

/// The `update_goal` registration row (dsh `ctx.tools.register`,
/// call-for-call).
#[must_use]
pub fn update_goal_registration() -> Value {
    json!({
        "name": "update_goal",
        "description": crate::catalog_gen::UPDATE_GOAL_DESCRIPTION,
        "parameters": crate::schema::update_goal_parameters(),
        "output": {
            "schema": crate::schema::goal_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_UPDATE_GOAL_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_UPDATE_GOAL_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_UPDATE_GOAL_PRESENT_CALL,
        },
    })
}

/// The `todo_write` registration row (dsh `ctx.tools.register(defineTool)`,
/// call-for-call).
///
/// No `isConcurrencySafe` key (the fail-closed exclusive default), no
/// presentResult/presentationMeta endpoints (the dsh source declares
/// none), and the `other` presentation family riding presentCall.
#[must_use]
pub fn todo_write_registration() -> Value {
    json!({
        "name": "todo_write",
        "description": crate::schema::todo_write_description(true),
        "parameters": crate::schema::todo_write_parameters(),
        "output": {
            "schema": crate::schema::todo_write_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TODO_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TODO_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_TODO_PRESENT_CALL,
        },
    })
}

/// The `present` registration row (dsh `tool-present` `defineTool`,
/// call-for-call).
///
/// No `isConcurrencySafe` key (the fail-closed exclusive default), no
/// presentCall/presentResult/presentationMeta endpoints (the dsh source
/// declares none — it supplies only an `output.render`).
#[must_use]
pub fn present_registration() -> Value {
    json!({
        "name": "present",
        "description": crate::catalog_gen::PRESENT_DESCRIPTION,
        "parameters": crate::schema::present_parameters(),
        "output": {
            "schema": crate::schema::present_output_schema(),
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_PRESENT_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_PRESENT_EXECUTE,
        },
    })
}

/// The present tool's wire seams: the working-directory ensure (the
/// composed `'working-directory'` service), the projection relay read
/// (the open-turn gate), and the durable `deliverables/presented`
/// append. The three faces reuse the existing wire seals rather than
/// re-encoding their payloads.
struct WirePresentSeams {
    link: HostLink,
}

impl crate::present_tool::PresentSeams for WirePresentSeams {
    fn working_directory_ensure(&self, agent: &str) -> Result<String, String> {
        let mut payload = json!({ "agent": agent });
        let _ = &mut payload;
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("working-directory encode failed: {error}"))?;
        let reply = self
            .link
            .require(
                fr_wire::services::working_directory::SERVICE_NAME,
                fr_wire::services::working_directory::METHOD_ENSURE,
                &bytes,
            )
            .map_err(|detail| fr_wire::outbound::error_message(&detail))?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("working-directory decode failed: {error}"))?;
        parsed
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory ensure answered no cwd".to_owned())
    }

    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        <WireGoalSeams as crate::goal_service::GoalSeams>::projection_state(
            &WireGoalSeams { link: self.link },
            session,
            key,
        )
    }

    fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String> {
        crate::todo::SessionAppend::append(
            &WireSessionAppend { link: self.link },
            session,
            event_type,
            data,
        )
    }
}

/// Registers the two capped-result spill listeners (dsh
/// `ctx.on('tools/post-execute')` in the apply functions; the fr
/// tools-pipeline registration face).
fn register_spill_listeners(link: &HostLink) -> Option<()> {
    for (method, tool_name) in [
        (crate::service::METHOD_GLOB_SPILL, "glob"),
        (crate::service::METHOD_GREP_SPILL, "grep"),
    ] {
        let _ = tool_name;
        step(
            link,
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_REGISTER_LISTENER,
            serde_json::to_vec(&json!({
                "stage": "post-execute",
                "endpoint": {
                    "service": crate::service::SERVICE_NAME,
                    "method": method,
                },
            }))
            .ok()?
            .as_slice(),
        )?;
    }
    Some(())
}

impl BuiltinState {
    /// Assembles the state over one copied vtable with the default web
    /// configuration; `None` declines the activation fail-closed.
    #[must_use]
    pub fn try_new(link: Option<HostLink>) -> Option<Self> {
        Self::try_new_with_config(link, &crate::web_config::WebConfig::default())
    }

    /// Assembles the state over one copied vtable with the resolved web
    /// configuration and the default terminal/persistent settings.
    #[must_use]
    pub fn try_new_with_config(
        link: Option<HostLink>,
        web_config: &crate::web_config::WebConfig,
    ) -> Option<Self> {
        Self::try_new_with_configs(
            link,
            web_config,
            &crate::terminal_tools::TerminalConfig::default(),
            &crate::persistent::PersistentConfig::default(),
        )
    }

    /// Assembles the state over one copied vtable with the resolved web,
    /// terminal, and persistent configurations; `None` declines the
    /// activation fail-closed.
    #[must_use]
    pub fn try_new_with_configs(
        link: Option<HostLink>,
        web_config: &crate::web_config::WebConfig,
        terminal_config: &crate::terminal_tools::TerminalConfig,
        persistent_config: &crate::persistent::PersistentConfig,
    ) -> Option<Self> {
        Self::try_new_with_configs_and_backend(
            link,
            web_config,
            terminal_config,
            persistent_config,
            "local",
        )
    }

    /// Assembles the state with the selected filesystem backend (`local`
    /// or `ssh`); the SSH selection delegates the fs domain to the granted
    /// `'fs-ssh'` provider face while every tool body keeps the same
    /// `FsDomain` facade.
    #[expect(
        clippy::too_many_lines,
        reason = "the assembly mirrors the dsh plugin composition one arm per domain; splitting it would hide the correspondence"
    )]
    #[must_use]
    pub fn try_new_with_configs_and_backend(
        link: Option<HostLink>,
        web_config: &crate::web_config::WebConfig,
        terminal_config: &crate::terminal_tools::TerminalConfig,
        persistent_config: &crate::persistent::PersistentConfig,
        fs_backend: &str,
    ) -> Option<Self> {
        let link = link?;

        // The D31 grants: the tools fabric consumes the execute/render
        // endpoints; the projection relay consumes the fold endpoint.
        link.grant("tools", "builtin-tools").ok()?;
        link.grant("session-projections", "builtin-tools").ok()?;
        // The 2026-11-09 22h cycle-cut ruling: fr-agent-loop declares
        // `skills` (this crate's face), so this crate's former `agent`
        // inject is replaced by fr-agent-loop's D31 grant — the cycle
        // agent-loop → skills → tools-builtin → agent closes at the
        // grant. The loop-side descriptor inject is the capability the
        // child realm driver consumes directly; the reverse consumer
        // (this crate's completion notices) rides the grant.
        // The 2026-11-05 18d cycle-cut ruling (the declared-inject
        // twin of the two rulings above): fr-working-directory consumes
        // this crate's `fs` service, and this crate declares
        // `working-directory` — a declared fs inject would close the
        // declaration cycle and gate both activations. The capability
        // rides a grant; the timing holds: this crate's declared
        // working-directory inject gates this setup on the target's
        // commit, so the grant's target is committed here.
        link.grant("working-directory", "fs").ok()?;
        // The 2026-11-22 file-consumption meter ruling: fr-llm's
        // file_request_text resolver needs `fs` (this crate provides it)
        // at request time, and a static inject on fr-llm would close the
        // declaration cycle fr-llm -> fs -> fr-tools-builtin -> llm ->
        // fr-llm (the boot Pending that shape produces). The capability
        // rides this grant — granting a provided service is kernel-legal
        // (the `attachments` leg lives in fr-attachment, the only owner).
        // A refused grant refuses the activation loudly (stderr, per the
        // memory note dougong-setup-null-has-no-refusal-text): fr-llm
        // would fold every refused require to the no-path arm invisibly.
        if link
            .grant(fr_wire::services::llm::SERVICE_NAME, "fs")
            .is_err()
        {
            eprintln!("fr-tools-builtin: fr-llm fs grant refused");
            return None;
        }
        // The 2026-11-05 first-real-turn ruling (user-approved; the
        // mechanism per this file's own D31 judgments): the prompt
        // assembly requires the registered sections' textProvider
        // endpoints (the plan-policy section's 905) on the assembling
        // crate's own vtable, so the capability rides a grant instead of
        // a system-prompt inject — a declared inject would close the
        // declaration cycle system-prompt -> builtin-tools -> approval ->
        // system-prompt (the boot fatal the first real turn caught; the
        // fr-approval section's grant is the identical judgment). The
        // timing holds: this crate injects system-prompt, so the target
        // commits before this setup runs, and the endpoint requires fire
        // only at assemble time.
        link.grant("system-prompt", "builtin-tools").ok()?;
        let escalation = read_default_mode(&link)?;
        // The composition gate (the dsh `ctx.inject(['attachments'], …)`
        // conditional registration): without a committed durable store
        // the deployment cannot durably commit image bytes, so the tool
        // never registers; the execute body keeps a defensive re-check
        // for direct callers.
        let attachments_mounted = link
            .require(
                fr_wire::services::attachments::SERVICE_NAME,
                fr_wire::services::attachments::METHOD_DESCRIBE,
                b"{}",
            )
            .is_ok();
        // The completion-notice machine: the queue and the plugin-owned
        // worker thread (joined at teardown; the pump discipline). The
        // worker rides a copy of the shared HostLink — its requires
        // serialize through the host contract like every other consumer
        // thread.
        let (tasks, receiver) = std::sync::mpsc::channel::<crate::job_tools::NoticeTask>();
        let notices = Arc::new(crate::job_tools::NoticeState::new(
            tasks.clone(),
            crate::job_tools::BAKED_DELIVERY,
            crate::job_tools::BAKED_WAKE_BUDGET,
        ));

        // The managed-environment registry over the resolved home and the
        // launcher's profile facts (FR_PROFILE / FR_PROFILE_DIR).
        let env = ShellEnvRegistry::new(None).ok()?.with_launch_profile();

        // The in-crate fs domain (the dsh ctx.fs isomorph; the `'fs'`
        // service and the skills provider own it — the working-directory
        // domain moved to its owner plugin in 18d and consumes this
        // service over the wire).
        let config = crate::fs_domain::FsDomainConfig::new().ok()?;
        let policy = WireStandingPolicy { link };
        let domain = crate::fs_domain::FsDomain::new(
            config,
            Box::new(policy),
            escalation.first().map(|mode| (*mode).to_owned()),
        );
        let fs = Arc::new(if fs_backend == "ssh" {
            domain.with_remote(Arc::new(WireRemoteFs { link }))
        } else {
            domain
        });

        // The todo domain over the wire append seam (the baked
        // `allow-parallel-in-progress: true` bundle judgment).
        let lists = crate::todo::TodoLists::new(true, Box::new(WireSessionAppend { link }));

        // The goal domain over the wire read/append/relay seams (the
        // baked `default-max-goal-rounds: 256` and
        // `blocked-after-consecutive-rounds: 3` defaults; the bundle
        // adds no goal config rows — the dsh base judgment).
        let goals = crate::goal_service::Goals::new(Box::new(WireGoalSeams { link }));

        let env_arc = Arc::new(env);
        let seams = WireSeams {
            link,
            env: Arc::clone(&env_arc),
        };
        let answerers = Arc::new(crate::user_questions::Answerers::new());
        let ask_answerers = Arc::clone(&answerers);
        let ask =
            crate::interaction_tools::InteractionState::production_ask_with(move |questions| {
                answer_via_endpoints(link, &ask_answerers, questions)
            });
        let interactions = Arc::new(crate::interaction_tools::InteractionState {
            questions: crate::user_questions::TimedWaits::default(),
            plans: Box::new(WireGoalSeams { link }),
            ask,
            disposed: false,
            user_questions_present: true,
        });
        let plans = Arc::new(crate::plan_controller::PlanController::new(Box::new(
            WirePlanSeams { link },
        )));
        let session_query = Arc::new(crate::session_query_tools::SessionQueryRuntime {
            engine: Arc::new(crate::session_query::SessionQueryEngine::new(
                Arc::new(WireSessionQuery { link }),
                crate::session_query::EngineConfig::default(),
            )),
            max_search_results: crate::session_query_tools::BAKED_MAX_SEARCH_RESULTS,
        });
        // The web runtime over the row config's provider sections and
        // provider pins (the dsh base composition's rows map onto this
        // row's `web` and `web-*` groups).
        let web = build_web_runtime(web_config)?;
        // The skill runtime over the single-layer registry (Q93-A): the
        // baked collect-cache cap (the dsh `DEFAULT_COLLECT_CACHE_ENTRIES`
        // judgment), the filesystem provider registers first (the dsh
        // base composition's only skill provider), and the toolVisible
        // gate flips right after the registration row landed in
        // `register_tools` above.
        let registry = std::sync::Arc::new(
            crate::skill_runtime::SkillRegistry::new(
                crate::skill_runtime::DEFAULT_COLLECT_CACHE_ENTRIES,
            )
            .ok()?,
        );
        // The filesystem provider over the in-crate fs domain and the
        // process environment (the dsh `$DSH_HOME` resolution chain; the
        // baked config carries no overrides, so the defaults resolve the
        // real roots).
        let skills_provider = crate::skill_filesystem::FileSystemSkillProvider::new(
            std::sync::Arc::downgrade(&registry),
            std::sync::Arc::clone(&fs),
            &crate::skill_filesystem::FileSystemProviderConfig::default(),
            &|key: &str| std::env::var(key).ok(),
        )
        .ok()?;
        // The registration disposer never fires: the teardown drops the
        // whole registry and the provider's Drop stops its watch thread
        // (the kernel reverses the activation; the dsh provider
        // registration is likewise never unregistered).
        drop(
            registry
                .register_provider(|_| Ok(Box::new(skills_provider)))
                .ok()?,
        );
        let skills = std::sync::Arc::new(crate::skill_tools::SkillRuntime {
            catalog_description_max_length:
                crate::skill_tools::resolve_catalog_description_max_length(
                    crate::skill_tools::DEFAULT_CATALOG_DESCRIPTION_MAX_LENGTH,
                )
                .ok()?,
            registered: std::sync::atomic::AtomicBool::new(false),
            next_id: std::sync::Arc::new(|| {
                fr_wire::ids::MessageId::new(uuid::Uuid::new_v4().to_string())
            }),
            registry,
        });
        // The registration row landed in `register_tools` above (the
        // dsh `ctx.tools.get('skill', agent) === skillTool` gate); the
        // gate flip is the row's liveness fact.
        if crate::skill_tools::BAKED_SKILL_TOOLS {
            skills.mark_registered();
        }
        let tools = BuiltinTools::new(
            Box::new(seams),
            env_arc,
            Arc::new(lists),
            Arc::new(goals),
            Arc::clone(&notices),
            Some(link),
            Arc::clone(&interactions),
            Arc::clone(&session_query),
            std::sync::Arc::new(crate::terminal_tools::FinalizeParks::default()),
            std::sync::Arc::new(crate::persistent::PersistentShells::default()),
            std::sync::Arc::new(crate::inspect_tools::InspectRegistry::new()),
            None,
            std::sync::Arc::new(web),
            web_config.clone(),
            Some(std::sync::Arc::clone(&skills)),
            crate::present_tool::PresentTool::new(
                crate::present_tool::DEFAULT_MAX_FILES,
                std::sync::Arc::clone(&fs),
                Box::new(WirePresentSeams { link }),
            ),
            *terminal_config,
            persistent_config.clone(),
        )
        .ok()?;

        // Kernel-reversed cross-plugin registrations: the watch records
        // precede the registrations, so a failure from here on (including
        // the checks below) delivers the releases in the failed-setup
        // effect rollback.
        watch_release_targets(&link)?;
        register_sections(&link, web_config)?;
        register_plan_policy_section(&link)?;
        register_projection(&link)?;
        register_tools(
            &link,
            !escalation.is_empty(),
            attachments_mounted,
            web_config,
            terminal_config,
        )?;

        // The last fallible cross-plugin step: the idempotent vocabulary
        // declaration. A failure here still delivers the watch releases,
        // and the declaration is retry-safe. (The schedule domain open
        // and its runtime thread moved to `fr-schedule` — the W4-b
        // migration ruling; the four tools forward over the wire.)
        declare_change_event(&link)?;

        // Plugin-owned workers spawn only after every fallible step: a
        // failed activation cannot leak a thread.
        let worker = crate::job_tools::spawn_notice_worker(Arc::clone(&notices), receiver, link);

        Some(Self {
            tools,
            fs,
            gate: crate::observation::ObservedStateGate::new(),
            link,
            pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            search_caps: crate::search_core::SearchCapOverlays::default(),
            projections: std::sync::Mutex::new(ProjectionState::default()),
            tasks: Some(tasks),
            worker: Some(worker),
            answerers,
            queued_replies: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            plans,
        })
    }

    /// The hosted runtime (tests drive the wire face).
    #[must_use]
    pub const fn tools(&self) -> &BuiltinTools {
        &self.tools
    }

    /// The hosted fs domain (tests drive the wire face).
    #[must_use]
    pub const fn fs(&self) -> &Arc<crate::fs_domain::FsDomain> {
        &self.fs
    }

    /// The hosted observation gate (the fs tool bodies' policy slot).
    #[must_use]
    pub const fn gate(&self) -> &crate::observation::ObservedStateGate {
        &self.gate
    }
}

/// The remote filesystem backend over the granted `'fs-ssh'` provider face
/// (PRD 19.2 entry 141 structural carrier).
struct WireRemoteFs {
    link: HostLink,
}

impl WireRemoteFs {
    fn call(&self, method: u32, payload: &Value) -> Result<Value, crate::fs_types::FsError> {
        let bytes = serde_json::to_vec(payload).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("fs-ssh payload encode failed: {error}"),
            )
        })?;
        let reply = self
            .link
            .require_status(fr_wire::services::fs_ssh::SERVICE_NAME, method, &bytes)
            .map_err(|(status, body)| remote_fs_error(&body, status))?;
        serde_json::from_slice(&reply).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("fs-ssh reply decode failed: {error}"),
            )
        })
    }
}

fn fs_code_from_word(word: &str) -> Option<crate::fs_types::FsErrorCode> {
    use crate::fs_types::FsErrorCode;
    Some(match word {
        "FS_NOT_FOUND" => FsErrorCode::NotFound,
        "FS_NOT_DIRECTORY" => FsErrorCode::NotDirectory,
        "FS_NOT_TEXT" => FsErrorCode::NotText,
        "FS_NOT_REGULAR_FILE" => FsErrorCode::NotRegularFile,
        "FS_TOO_LARGE" => FsErrorCode::TooLarge,
        "FS_PERMISSION_DENIED" => FsErrorCode::PermissionDenied,
        "FS_SANDBOX_DENIED" => FsErrorCode::SandboxDenied,
        "FS_IO_ERROR" => FsErrorCode::IoError,
        "FS_STALE_VERSION" => FsErrorCode::StaleVersion,
        "FS_NOT_OBSERVED" => FsErrorCode::NotObserved,
        "FS_EDIT_NOT_FOUND" => FsErrorCode::EditNotFound,
        "FS_AMBIGUOUS_EDIT" => FsErrorCode::AmbiguousEdit,
        "FS_ABORTED" => FsErrorCode::Aborted,
        _ => return None,
    })
}

fn remote_fs_error(body: &[u8], status: i32) -> crate::fs_types::FsError {
    use crate::fs_types::FsError;
    use crate::fs_types::FsErrorCode;
    if let Ok(value) = serde_json::from_slice::<Value>(body)
        && let Some(error) = value.get("error")
    {
        let (message, code) = error.as_object().map_or_else(
            || {
                (
                    error
                        .as_str()
                        .unwrap_or("remote filesystem operation failed")
                        .to_owned(),
                    None,
                )
            },
            |object| {
                (
                    object
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("remote filesystem operation failed")
                        .to_owned(),
                    object.get("code").and_then(Value::as_str),
                )
            },
        );
        return FsError::new(
            code.and_then(fs_code_from_word)
                .unwrap_or(FsErrorCode::IoError),
            message,
        );
    }
    FsError::new(
        FsErrorCode::IoError,
        format!(
            "remote filesystem call failed with host status {status}: {}",
            String::from_utf8_lossy(body)
        ),
    )
}

fn decode_target_value(
    value: &Value,
) -> Result<crate::fs_types::FsTarget, crate::fs_types::FsError> {
    serde_json::from_value(value.clone()).map_err(|error| {
        crate::fs_types::FsError::new(
            crate::fs_types::FsErrorCode::IoError,
            format!("remote target decode failed: {error}"),
        )
    })
}

fn decode_reply_field<T: serde::de::DeserializeOwned>(
    reply: &Value,
    field: &str,
) -> Result<T, crate::fs_types::FsError> {
    let value = reply.get(field).cloned().ok_or_else(|| {
        crate::fs_types::FsError::new(
            crate::fs_types::FsErrorCode::IoError,
            format!("remote reply is missing `{field}`"),
        )
    })?;
    serde_json::from_value(value).map_err(|error| {
        crate::fs_types::FsError::new(
            crate::fs_types::FsErrorCode::IoError,
            format!("remote reply `{field}` decode failed: {error}"),
        )
    })
}

impl crate::fs_domain::RemoteFs for WireRemoteFs {
    fn resolve(
        &self,
        path: &str,
        cwd: Option<&str>,
    ) -> Result<crate::fs_types::FsTarget, crate::fs_types::FsError> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = json!(cwd);
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_RESOLVE, &payload)?;
        let target = reply.get("target").ok_or_else(|| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                "fs-ssh resolve reply requires target",
            )
        })?;
        decode_target_value(target)
    }

    fn stat(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<Option<crate::fs_types::FsInfo>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_STAT,
            &json!({ "target": target }),
        )?;
        let info = reply.get("info").cloned().unwrap_or(Value::Null);
        if info.is_null() {
            return Ok(None);
        }
        serde_json::from_value(info).map(Some).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("remote info decode failed: {error}"),
            )
        })
    }

    fn lstat(
        &self,
        path: &str,
        cwd: Option<&str>,
    ) -> Result<Option<crate::fs_types::FsPathInfo>, crate::fs_types::FsError> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = json!(cwd);
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_LSTAT, &payload)?;
        let info = reply.get("info").cloned().unwrap_or(Value::Null);
        if info.is_null() {
            return Ok(None);
        }
        serde_json::from_value(info).map(Some).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("remote path info decode failed: {error}"),
            )
        })
    }

    fn read_text(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<String, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_READ_TEXT,
            &json!({ "target": target }),
        )?;
        decode_reply_field(&reply, "text")
    }

    fn stream_open(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<String, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_STREAM_OPEN,
            &json!({ "target": target }),
        )?;
        decode_reply_field(&reply, "id")
    }

    fn stream_next(&self, id: &str) -> Result<(bool, String), crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_STREAM_NEXT,
            &json!({ "id": id }),
        )?;
        Ok((
            reply.get("done").and_then(Value::as_bool).unwrap_or(true),
            reply
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        ))
    }

    fn stream_close(&self, id: &str) {
        let _ignored = self.call(
            fr_wire::services::fs_ssh::METHOD_STREAM_CLOSE,
            &json!({ "id": id }),
        );
    }

    fn read_bytes(
        &self,
        target: &crate::fs_types::FsTarget,
        max_bytes: u64,
    ) -> Result<Vec<u8>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_READ_BYTES,
            &json!({ "target": target, "max_bytes": max_bytes }),
        )?;
        let encoded: String = decode_reply_field(&reply, "bytes")?;
        fr_wire::base64::decode_base64(&encoded).map_err(|_error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                "remote bytes reply is not valid base64",
            )
        })
    }

    fn read_byte_range(
        &self,
        target: &crate::fs_types::FsTarget,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_READ_BYTE_RANGE,
            &json!({ "target": target, "offset": offset, "length": length }),
        )?;
        let encoded: String = decode_reply_field(&reply, "bytes")?;
        fr_wire::base64::decode_base64(&encoded).map_err(|_error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                "remote bytes reply is not valid base64",
            )
        })
    }

    fn list_dir(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<Vec<crate::fs_types::FsDirEntry>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_LIST_DIR,
            &json!({ "target": target }),
        )?;
        decode_reply_field(&reply, "entries")
    }

    fn mkdir(
        &self,
        path: &str,
        cwd: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<String, crate::fs_types::FsError> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = json!(cwd);
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_MKDIR, &payload)?;
        decode_reply_field(&reply, "target")
    }

    fn write_text(
        &self,
        target: &crate::fs_types::FsTarget,
        content: &str,
        expected: Option<&crate::fs_types::FsWriteIntent>,
        policy: Option<&Value>,
    ) -> Result<crate::fs_types::FsWriteOutcome, crate::fs_types::FsError> {
        let mut payload = json!({
            "target": target,
            "content": content,
        });
        if let Some(expected) = expected {
            payload["expected"] = serde_json::to_value(expected).map_err(|error| {
                crate::fs_types::FsError::new(
                    crate::fs_types::FsErrorCode::IoError,
                    format!("write intent encode failed: {error}"),
                )
            })?;
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_WRITE_TEXT, &payload)?;
        decode_reply_field(&reply, "outcome")
    }

    fn edit_text(
        &self,
        target: &crate::fs_types::FsTarget,
        edit: &crate::fs_types::FsEditRequest,
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<crate::fs_types::FsEditOutcome, crate::fs_types::FsError> {
        let mut payload = json!({
            "target": target,
            "edit": serde_json::to_value(edit).map_err(|error| {
                crate::fs_types::FsError::new(
                    crate::fs_types::FsErrorCode::IoError,
                    format!("edit encode failed: {error}"),
                )
            })?,
        });
        if let Some(version) = expected {
            payload["expected"] = json!({ "version": version });
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_EDIT_TEXT, &payload)?;
        decode_reply_field(&reply, "outcome")
    }
}

/// The standing sandbox-policy resolution over the wire (the dsh
/// `ctx.sandboxPolicy.resolve()` consumption).
struct WireStandingPolicy {
    link: HostLink,
}

impl crate::fs_domain::StandingPolicy for WireStandingPolicy {
    fn resolve(&self, session: Option<&str>) -> Result<Value, String> {
        let payload = session.map_or_else(|| json!({}), |session| json!({ "session": session }));
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("policy encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::sandbox_policy::SERVICE_NAME,
            fr_wire::services::sandbox_policy::METHOD_RESOLVE,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("policy decode failed: {error}"))
    }
}

/// The durable todo snapshots over the `'session-persistence'` append
/// face (the dsh `agent.session.append` consumption for the whole-list
/// tool).
struct WireSessionAppend {
    link: HostLink,
}

impl crate::todo::SessionAppend for WireSessionAppend {
    fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "id": session,
            "type": event_type,
            "data": data,
        }))
        .map_err(|error| format!("session append encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        Ok(())
    }
}

/// The goal domain's wire seams: the session-persistence read/append
/// faces and the session-projections relay (the dsh
/// `snapshotEvents`/`session.append`/`stateOf` consumption).
/// The interaction bodies ride the same wire seam (the delegated
/// projection read; one seam type serves both faces).
impl crate::interaction_tools::InteractionSeam for WireGoalSeams {
    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        crate::goal_service::GoalSeams::projection_state(self, session, key)
    }
}

struct WireGoalSeams {
    link: HostLink,
}

impl std::fmt::Debug for WireGoalSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireGoalSeams").finish_non_exhaustive()
    }
}

impl crate::goal_service::GoalSeams for WireGoalSeams {
    fn read_log(&self, session: &str) -> Result<Option<crate::goal_service::ColdGoalLog>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "includeSurface": false }))
            .map_err(|error| format!("session read encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("session read decode failed: {error}"))?;
        if parsed.get("header").is_none() {
            // The read face answers nothing for an absent session.
            return Ok(None);
        }
        Ok(Some(crate::goal_service::ColdGoalLog {
            inherited_event_count: parsed
                .get("inheritedEventCount")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            events: parsed
                .get("events")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        }))
    }

    fn append_change(&self, session: &str, change: &Value) -> Result<i64, String> {
        let bytes = serde_json::to_vec(&json!({
            "id": session,
            "type": crate::goal::CHANGE_EVENT,
            "data": change,
        }))
        .map_err(|error| format!("session append encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("session append decode failed: {error}"))?;
        Ok(parsed
            .pointer("/event/seq")
            .and_then(Value::as_i64)
            .unwrap_or_default())
    }

    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "key": key }))
            .map_err(|error| format!("projection encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection decode failed: {error}"))?;
        Ok(parsed.get("state").cloned())
    }

    fn emit_activation_changed(&self, session: &str, payload: &Value) {
        let bytes = serde_json::to_string(payload)
            .unwrap_or_else(|_| json!({ "sessionId": session }).to_string());
        self.link
            .emit(crate::goal::ACTIVATION_CHANGED_EVENT, &bytes);
    }
}

/// Dispatches one question batch through the registered answerer
/// endpoint chain (the dsh waterfall twin over the dynamic channel).
///
/// The first endpoint returning an `answers` array claims the request;
/// `{"delegate": true}` and any transport/decode failure delegate to
/// the next endpoint; `{"cancelled": true}` settles as `ASK_CANCELLED`;
/// an exhausted chain resolves `NO_PROVIDER`.
fn answer_via_endpoints(
    link: HostLink,
    answerers: &crate::user_questions::Answerers,
    questions: &[crate::user_questions::Question],
) -> Result<Value, crate::user_questions::UserQuestionError> {
    let payload = serde_json::to_vec(&json!({ "questions": questions }))
        .map_err(|_error| crate::user_questions::UserQuestionError::no_provider())?;
    for endpoint in answerers.endpoints() {
        let Ok(reply) = link.require(&endpoint.service, endpoint.method, &payload) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
            continue;
        };
        if value.get("cancelled").and_then(Value::as_bool) == Some(true) {
            return Err(crate::user_questions::UserQuestionError::cancelled());
        }
        if value.get("answers").is_some_and(Value::is_array) {
            return Ok(value);
        }
    }
    Err(crate::user_questions::UserQuestionError::no_provider())
}

/// The plan controller's wire seams (the same session-persistence append
/// and session-projections relay the goal domain uses, plus the agent
/// service's non-waking inject for the narration).
struct WirePlanSeams {
    link: HostLink,
}

impl std::fmt::Debug for WirePlanSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WirePlanSeams").finish_non_exhaustive()
    }
}

impl crate::plan_controller::PlanSeams for WirePlanSeams {
    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "key": key }))
            .map_err(|error| format!("projection encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection decode failed: {error}"))?;
        Ok(parsed.get("state").cloned())
    }

    fn append_plan_mode(&self, session: &str, active: bool) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "id": session,
            "type": crate::plan_controller::CHANGE_EVENT,
            "data": { "active": active },
        }))
        .map_err(|error| format!("plan append encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        Ok(())
    }

    fn inject(&self, session: &str, message: Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(&json!({
            "sessionId": session,
            "message": message,
        }))
        .map_err(|error| format!("plan inject encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_INJECT,
            &bytes,
        )?;
        Ok(())
    }
}

/// The goal view's wire rendering (the durable snapshot plus the
/// counters and activation the `/goal` status block reads).
fn goal_view_value(view: &crate::goal_service::GoalView) -> Value {
    let mut value = view.snapshot.to_value();
    if let Some(object) = value.as_object_mut() {
        object.insert("roundsStarted".to_owned(), json!(view.rounds_started));
        object.insert("createdAt".to_owned(), json!(view.created_at));
        object.insert("updatedAt".to_owned(), json!(view.updated_at));
        object.insert("activation".to_owned(), json!(view.activation.as_str()));
    }
    value
}

/// One domain-error reply envelope (the structured code stays routable
/// to the command layer).
fn goal_error_reply(error: &crate::goal_service::GoalError) -> Value {
    json!({
        "error": {
            "code": error.code,
            "message": error.message,
            "name": "GoalError",
        }
    })
}

/// Reads the `{id, revision}` goal reference from a service payload.
fn goal_ref_of(request: &Value) -> Result<crate::goal::GoalRef, String> {
    let id = request
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "goal request requires an id".to_owned())?;
    let revision = request
        .get("revision")
        .and_then(Value::as_i64)
        .ok_or_else(|| "goal request requires a revision".to_owned())?;
    Ok(crate::goal::GoalRef {
        id: id.to_owned(),
        revision,
    })
}

/// Serves the `'goal'` service face (the `/goal` command's domain
/// access; the tool bodies keep their open-turn authority gates).
fn serve_goal(state: &BuiltinState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    use fr_wire::services::goals as wire;
    if method == wire::METHOD_DESCRIBE {
        return Ok(json!({
            "name": PLUGIN_NAME,
            "service": wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        })
        .to_string()
        .into_bytes());
    }
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("goal payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .ok_or_else(|| "goal request requires an agent".to_owned())?;
    let goals = state.tools().goals();
    let reply = match method {
        wire::METHOD_GET => match goals.get(agent) {
            Ok(view) => json!({ "goal": view.as_ref().map(goal_view_value) }),
            Err(error) => goal_error_reply(&error),
        },
        wire::METHOD_CREATE => {
            let objective = request
                .get("objective")
                .and_then(Value::as_str)
                .ok_or_else(|| "goal create requires an objective".to_owned())?;
            let create = crate::goal_service::CreateGoalRequest {
                objective: objective.to_owned(),
                max_goal_rounds: request.get("max_goal_rounds").and_then(Value::as_i64),
            };
            match goals.create(agent, &create) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_EDIT => {
            let reference = goal_ref_of(&request)?;
            let objective = request.get("objective").and_then(Value::as_str);
            let edit = crate::goal_service::EditGoalRequest {
                objective: objective.map(str::to_owned),
                max_goal_rounds: request.get("max_goal_rounds").and_then(Value::as_i64),
            };
            match goals.edit(agent, &reference, &edit) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_PAUSE => {
            let reference = goal_ref_of(&request)?;
            match goals.pause(agent, &reference) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_RESUME => {
            let reference = goal_ref_of(&request)?;
            match goals.resume(agent, &reference) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_COMPLETE => {
            let reference = goal_ref_of(&request)?;
            match goals.complete(agent, &reference) {
                Ok(view) => json!({ "goal": goal_view_value(&view) }),
                Err(error) => goal_error_reply(&error),
            }
        }
        wire::METHOD_CLEAR => {
            let reference = goal_ref_of(&request)?;
            match goals.clear(agent, &reference) {
                Ok(_) => json!({}),
                Err(error) => goal_error_reply(&error),
            }
        }
        other => return Err(format!("unknown goal method {other}")),
    };
    Ok(reply.to_string().into_bytes())
}

/// Serves the `'plan-mode'` service face (`/plan`'s get/set).
fn serve_plan_mode(state: &BuiltinState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    use fr_wire::services::plan_mode as wire;
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("plan-mode payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .ok_or_else(|| "plan-mode request requires an agent".to_owned())?;
    if method == wire::METHOD_GET {
        return state
            .plans
            .get(agent)
            .map(|view| view.to_string().into_bytes());
    }
    if method == wire::METHOD_PRE_STEP_BOUNDARY {
        let narration = state.plans.flush_at_boundary(agent)?;
        return serde_json::to_vec(&json!({ "message": narration }))
            .map_err(|error| format!("plan-mode boundary flush encode: {error}"));
    }
    let active = request
        .get("active")
        .and_then(Value::as_bool)
        .ok_or_else(|| "plan-mode set requires an active boolean".to_owned())?;
    let outcome = state.plans.set(agent, active)?;
    Ok(json!({ "outcome": outcome.as_str() })
        .to_string()
        .into_bytes())
}

/// One user-question error envelope (the taxonomy rides as data so the
/// consumer keeps the machine-routable code).
fn user_question_error_reply(error: &crate::user_questions::UserQuestionError) -> Value {
    json!({
        "error": {
            "code": error.code,
            "message": error.message,
            "name": "UserQuestionError",
        }
    })
}

/// Decodes the ask request shared by the plain and timed faces.
fn ask_request_of(request: &Value) -> Result<crate::user_questions::AskRequest, String> {
    let questions = serde_json::from_value::<Vec<crate::user_questions::Question>>(
        request.get("questions").cloned().unwrap_or(Value::Null),
    )
    .map_err(|error| format!("questions must decode: {error}"))?;
    Ok(crate::user_questions::AskRequest {
        questions,
        agent: request
            .get("agent")
            .and_then(Value::as_str)
            .map(str::to_owned),
        aborted: request
            .get("aborted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Serves the `'user-questions'` service face (the ask arms plus the M2
/// answerer registration).
fn serve_user_questions(
    state: &BuiltinState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    use fr_wire::services::user_questions as wire;
    match method {
        wire::METHOD_REGISTER_ANSWERER => {
            #[derive(serde::Deserialize)]
            struct Request {
                endpoint: crate::user_questions::AnswererEndpoint,
            }
            let request: Request = serde_json::from_slice(payload)
                .map_err(|error| format!("register-answerer payload must be JSON: {error}"))?;
            let token = state.answerers.register(request.endpoint);
            Ok(json!({ "token": token }).to_string().into_bytes())
        }
        wire::METHOD_UNREGISTER_ANSWERER => {
            #[derive(serde::Deserialize)]
            struct Request {
                token: u64,
            }
            let request: Request = serde_json::from_slice(payload)
                .map_err(|error| format!("unregister-answerer payload must be JSON: {error}"))?;
            let removed = state.answerers.unregister(request.token);
            Ok(json!({ "removed": removed }).to_string().into_bytes())
        }
        wire::METHOD_ASK | wire::METHOD_ASK_TIMED => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("ask payload must be JSON: {error}"))?;
            let ask = ask_request_of(&request)?;
            let answerer = |items: &[crate::user_questions::Question]| {
                answer_via_endpoints(state.link, &state.answerers, items)
            };
            let seams = crate::user_questions::AskSeams {
                answerer: Some(&answerer),
                ..crate::user_questions::AskSeams::default()
            };
            if method == wire::METHOD_ASK {
                return Ok(match crate::user_questions::ask(&ask, &seams) {
                    Ok(answer) => answer.to_string().into_bytes(),
                    Err(error) => user_question_error_reply(&error).to_string().into_bytes(),
                });
            }
            let call_id = request
                .get("call_id")
                .and_then(Value::as_str)
                .ok_or_else(|| "ask-timed requires a call_id".to_owned())?;
            let timeout_ms = request
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .ok_or_else(|| "ask-timed requires a timeout_ms".to_owned())?;
            let waits = &state.tools().interactions().questions;
            let reply =
                match crate::user_questions::ask_timed(&ask, call_id, timeout_ms, waits, &seams) {
                    Ok(crate::user_questions::TimedAskResult::Answer(answer)) => {
                        json!({ "answer": answer })
                    }
                    Ok(crate::user_questions::TimedAskResult::Pending { call_id }) => {
                        json!({ "pending": true, "call_id": call_id })
                    }
                    Err(error) => user_question_error_reply(&error),
                };
            Ok(reply.to_string().into_bytes())
        }
        wire::METHOD_ANSWER => serve_user_questions_answer(state, payload),
        wire::METHOD_WAIT_STATUS => serve_user_questions_wait_status(state, payload),
        other => Err(format!("unknown user-questions method {other}")),
    }
}

/// Serves the `userQuestions.answer` continued path (the dsh
/// `UserQuestionService.answer`, interaction/user-questions/src/index.ts:164).
///
/// The reply lands as one steered `user` message whose source names the
/// call — the projection's reply arm then settles the question when the
/// log carries the message. Validations run in the dsh order: the call
/// must be a live continued question (`false` when unknown), the batch
/// must name each question exactly once (`BAD_ANSWER`), and no reply may
/// already be queued (`REPLY_QUEUED`).
fn serve_user_questions_answer(state: &BuiltinState, payload: &[u8]) -> Result<Vec<u8>, String> {
    use fr_wire::services::agent as agent_wire;
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("answer payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .ok_or_else(|| "answer requires an agent".to_owned())?;
    let call_id = request
        .get("callId")
        .and_then(Value::as_str)
        .filter(|call| !call.is_empty())
        .ok_or_else(|| "answer requires a callId".to_owned())?;
    let batch: crate::user_questions::AnswerBatch =
        serde_json::from_value(request.get("answer").cloned().unwrap_or(Value::Null))
            .map_err(|error| format!("answer batch must decode: {error}"))?;
    // The continued row comes from the folded projection (the durable
    // fact), not a process-local map: the same fold the TUI and web
    // surfaces render settles against.
    let folded_value = crate::user_questions::fold(&projection_events(state, agent)?);
    let questions_value = folded_value
        .get("questions")
        .cloned()
        .unwrap_or(Value::Null);
    let view: crate::user_questions::ProjectionView =
        serde_json::from_value(questions_value).unwrap_or_default();
    let Some(question) = view.active.iter().find(|item| {
        item.call_id == call_id && item.state == crate::user_questions::QuestionState::Continued
    }) else {
        // An unknown or already-settled call answers false (the dsh
        // `find === undefined` arm; a stale double-answer is a no-op,
        // not an error).
        return Ok(json!({ "answered": false }).to_string().into_bytes());
    };
    if let Err(error) =
        crate::user_questions::validate_answer_batch(call_id, &question.questions, &batch)
    {
        // The refusal rides the wire-OK error document (the dsh
        // `BAD_ANSWER` code + verbatim text), not the wire failure.
        return Ok(user_question_error_reply(&error).to_string().into_bytes());
    }
    // A reply for this call must not already be waiting in the inbox:
    // the queued table holds the accepts whose steered message has not
    // landed in the durable log yet (the dsh queuedReplies map), and a
    // landed reply retires the row before this check (the dsh queue-or-
    // history observation). The reservation is atomic with the check —
    // check-then-insert across two locks would let two concurrent answers
    // for the same call both pass and double-steer the reply message.
    retire_landed_reply(state, agent, call_id);
    {
        let mut queued = state.queued_replies.lock().expect("queued replies lock");
        if queued.contains(&(agent.to_owned(), call_id.to_owned())) {
            let error = crate::user_questions::reply_queued();
            return Ok(user_question_error_reply(&error).to_string().into_bytes());
        }
        // Reserve under the same lock: a concurrent twin answer sees the
        // row and refuses even before this steer lands.
        queued.insert((agent.to_owned(), call_id.to_owned()));
    }
    let text = crate::user_questions::reply_message_text(call_id, &question.questions, &batch);
    let message = json!({
        "role": "user",
        "id": uuid::Uuid::new_v4().to_string(),
        "content": [{ "type": "text", "text": text }],
        "source": {
            "kind": crate::user_questions::REPLY_SOURCE_KIND,
            "callId": call_id,
            "outcome": "answered",
        },
    });
    let bytes = serde_json::to_vec(&json!({ "sessionId": agent, "message": message }))
        .map_err(|error| format!("steer encode failed: {error}"))?;
    // A steer refusal rides the structured error document (the same shape
    // as BAD_ANSWER/REPLY_QUEUED) so the web caller can route on a code
    // instead of a bare internal-error string.
    if state
        .link
        .require(agent_wire::SERVICE_NAME, agent_wire::METHOD_STEER, &bytes)
        .is_err()
    {
        // The steer never landed: release the reservation so a retry is
        // possible (the dsh queued.delete on a failed enqueue).
        state
            .queued_replies
            .lock()
            .expect("queued replies lock")
            .remove(&(agent.to_owned(), call_id.to_owned()));
        let error = crate::user_questions::UserQuestionError {
            message: "the session refused the steered reply".to_owned(),
            code: "REPLY_REFUSED",
        };
        return Ok(user_question_error_reply(&error).to_string().into_bytes());
    }
    // The steer was accepted: the reservation made before the steer stays
    // as the queued row until the durable log retires it.
    Ok(json!({ "answered": true }).to_string().into_bytes())
}

/// Retires one queued reply once the durable log carries it (the dsh
/// queue-or-history observation: the message landing settles the call,
/// so the table row must not outlive it).
fn retire_landed_reply(state: &BuiltinState, agent: &str, call_id: &str) {
    let landed = projection_has_queued_reply(state, agent, call_id).unwrap_or(false);
    if landed {
        state
            .queued_replies
            .lock()
            .expect("queued replies lock")
            .remove(&(agent.to_owned(), call_id.to_owned()));
    }
}

/// Reads the session events one answer validation folds over (the
/// persisted cold read; an absent session names the wire refusal the
/// caller maps to `session/not-found`).
fn projection_events(state: &BuiltinState, session: &str) -> Result<Value, String> {
    let bytes = serde_json::to_vec(&json!({ "id": session }))
        .map_err(|error| format!("session read encode failed: {error}"))?;
    let reply = state
        .link
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
            &bytes,
        )
        .map_err(|error| format!("session {session:?} is not available: {error}"))?;
    let parsed: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session read decode failed: {error}"))?;
    // The fold consumes the events array (the durable rows), not the log
    // wrapper.
    Ok(parsed
        .pointer("/log/events")
        .cloned()
        .unwrap_or_else(|| json!([])))
}

/// Whether a `user-question-reply` message for this call is already in
/// the session's events but not yet consumed by the projection's settle
/// arm (the dsh inbox/queued duplicate check over the durable log).
fn projection_has_queued_reply(
    state: &BuiltinState,
    session: &str,
    call_id: &str,
) -> Result<bool, String> {
    let events = projection_events(state, session)?;
    let Some(rows) = events.as_array() else {
        return Ok(false);
    };
    Ok(rows.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("user/message")
            && event.pointer("/data/source/kind").and_then(Value::as_str)
                == Some(crate::user_questions::REPLY_SOURCE_KIND)
            && event.pointer("/data/source/callId").and_then(Value::as_str) == Some(call_id)
    }))
}

/// Serves the `userQuestions.attachWait` status read (the dsh `waits` map
/// face the attach stream polls; no lock is held across polls — the
/// stream's slice loop re-enters this selector).
fn serve_user_questions_wait_status(
    state: &BuiltinState,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("wait-status payload must be JSON: {error}"))?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .ok_or_else(|| "wait-status requires an agent".to_owned())?;
    let call_id = request
        .get("callId")
        .and_then(Value::as_str)
        .filter(|call| !call.is_empty())
        .ok_or_else(|| "wait-status requires a callId".to_owned())?;
    let wait = state.tools().interactions().questions.get(agent, call_id);
    let Some(wait) = wait else {
        return Ok(json!({ "wait": Value::Null }).to_string().into_bytes());
    };
    Ok(json!({
        "wait": {
            "deadlineMs": wait.deadline_ms(),
            "settled": wait.aborted(),
        }
    })
    .to_string()
    .into_bytes())
}

/// The session-query corpus's wire source (the live read, the
/// persisted faces, and the projection relay over one copied vtable;
/// the `WireGoalSeams` judgment shape).
struct WireSessionQuery {
    link: HostLink,
}

impl std::fmt::Debug for WireSessionQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireSessionQuery").finish_non_exhaustive()
    }
}

impl crate::session_query::QueryWire for WireSessionQuery {
    fn session_read(&self, id: &str) -> Result<Option<crate::session_query::QueryLog>, String> {
        let mut require = |method: u32, payload: &[u8]| {
            self.link.require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                method,
                payload,
            )
        };
        let Some(log) = fr_wire::session_read::read_live_log(id, &mut require)? else {
            return Ok(None);
        };
        if log.header.is_none() {
            // The read face answers nothing for an absent session.
            return Ok(None);
        }
        Ok(Some(crate::session_query::QueryLog {
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            events: log.events,
        }))
    }

    fn catalog_scan(&self, id: &str) -> Result<Option<crate::session_query::CatalogScan>, String> {
        let bytes = serde_json::to_vec(&json!({
            "id": id,
            "types": ["user/message"],
            "dataFields": { "user/message": ["source"] },
            "includeSurface": true,
        }))
        .map_err(|error| format!("catalog read encode failed: {error}"))?;
        let reply = match self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &bytes,
        ) {
            Ok(reply) => reply,
            Err(error) => {
                if error.contains("is not live in this store") {
                    return Ok(None);
                }
                return Err(error);
            }
        };
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("catalog read decode failed: {error}"))?;
        if parsed.get("header").is_none() {
            return Ok(None);
        }
        let sources = parsed
            .get("events")
            .and_then(Value::as_array)
            .map(|events| {
                events
                    .iter()
                    .filter_map(|event| {
                        let seq = event.get("seq").and_then(Value::as_u64)?;
                        let source = event.pointer("/data/source")?.clone();
                        Some((seq, source))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let surface = parsed
            .get("surface")
            .and_then(Value::as_array)
            .map(|nodes| nodes.iter().filter_map(Value::as_u64).collect())
            .unwrap_or_default();
        Ok(Some(crate::session_query::CatalogScan { sources, surface }))
    }

    fn persisted_list(&self) -> Result<Vec<Value>, String> {
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
            b"{}",
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("persisted list decode failed: {error}"))?;
        Ok(parsed
            .get("sessions")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.get("header").cloned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default())
    }

    fn persisted_cold_read(
        &self,
        id: &str,
    ) -> Result<Option<crate::session_query::QueryLog>, String> {
        let mut require = |method: u32, payload: &[u8]| {
            self.link.require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                method,
                payload,
            )
        };
        let Some(log) = fr_wire::session_read::read_cold_log(id, &mut require)? else {
            return Ok(None);
        };
        Ok(Some(crate::session_query::QueryLog {
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            events: log.events,
        }))
    }

    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "key": key }))
            .map_err(|error| format!("projection encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection decode failed: {error}"))?;
        Ok(parsed.get("state").cloned())
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a
    // writable `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable
        // for this call; absent config arrives as null.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if !host.is_null()
        && let Err(error) = fr_schema::validate_plugin_config("fr-tools-builtin", &config_value)
    {
        eprintln!("fr-tools-builtin: setup refused: {error}");
        return std::ptr::null_mut();
    }
    let web_config = match crate::web_config::WebConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let terminal_config = match crate::terminal_tools::TerminalConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let persistent_config = match crate::persistent::PersistentConfig::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr-tools-builtin: setup refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let fs_backend = match config_value.get("fs-backend") {
        None | Some(serde_json::Value::Null) => "local",
        Some(serde_json::Value::String(word)) if word == "local" || word == "ssh" => word.as_str(),
        Some(other) => {
            eprintln!("fr-tools-builtin: setup refused: invalid fs-backend {other}");
            return std::ptr::null_mut();
        }
    };
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    let Some(state) = BuiltinState::try_new_with_configs_and_backend(
        link,
        &web_config,
        &terminal_config,
        &persistent_config,
        fs_backend,
    ) else {
        // Decline activation (null handle): a half-wired tools fabric
        // must not exist.
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(state)).cast::<c_void>()
}

unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the
    // export-table contract.
    let state = unsafe { &*(handle.cast::<BuiltinState>()) };
    // The fs domain and the tool bands ride the same export table (the
    // per-artifact method-space judgment; the fr-shell three-band
    // precedent).
    let reply = if (fr_wire::services::fs::METHOD_DESCRIBE..=fr_wire::services::fs::METHOD_MKDIR)
        .contains(&method)
    {
        state.fs().serve(method, payload)
    } else if (crate::service::METHOD_READ_EXECUTE..=crate::service::METHOD_EDIT_PRESENTATION_META)
        .contains(&method)
    {
        let deps = crate::fs_tools::FsToolDeps {
            fs: state.fs(),
            gate: state.gate(),
            seams: state.tools().seams(),
            advertised: state.fs().sandbox_mode().is_some(),
        };
        crate::fs_tools::serve(&deps, method, payload)
    } else if (crate::service::METHOD_READ_IMAGE_EXECUTE
        ..=crate::service::METHOD_READ_IMAGE_PRESENTATION_META)
        .contains(&method)
    {
        let deps = crate::fs_read_image::ImageToolDeps {
            fs: state.fs(),
            gate: state.gate(),
            seams: state.tools().seams(),
        };
        crate::fs_read_image::serve(&deps, method, payload)
    } else if (crate::service::METHOD_GLOB_EXECUTE..=crate::service::METHOD_SEARCH_CAPS)
        .contains(&method)
    {
        let deps = crate::search_tools::SearchToolDeps {
            seams: state.tools().seams(),
            pending: &state.pending,
            caps: &state.search_caps,
        };
        crate::search_tools::serve(&deps, method, payload)
    } else if (crate::service::METHOD_STR_REPLACE_EDITOR_EXECUTE
        ..=crate::service::METHOD_STR_REPLACE_EDITOR_PRESENT_CALL)
        .contains(&method)
    {
        let deps = crate::fs_tools::FsToolDeps {
            fs: state.fs(),
            gate: state.gate(),
            seams: state.tools().seams(),
            advertised: state.fs().sandbox_mode().is_some(),
        };
        crate::sre_tools::serve(&deps, method, payload)
    } else if (fr_wire::services::skills::METHOD_PRE_STEP..=fr_wire::services::skills::METHOD_LIST)
        .contains(&method)
    {
        // The `'skills'` service's own selector band: the pre-step
        // transform over the wire session reads (the dsh `agent/pre-step`
        // listeners' service carrier) plus the invocation-neutral catalog
        // the TUI `/` menu lists (the per-artifact method-space judgment).
        // Both methods live on this artifact's export table, so the band
        // must cover all of it — a gap here silently refuses the selector
        // with the artifact-wide "unknown method" fallback.
        let reads = WireSessionQuery { link: state.link };
        let deps = crate::skill_tools::SkillServiceDeps {
            runtime: state.tools().skills(),
            seams: state.tools().seams(),
            reads: &reads,
        };
        crate::skill_tools::serve(&deps, method, payload)
    } else if (fr_wire::services::user_questions::METHOD_ASK
        ..=fr_wire::services::user_questions::METHOD_UNREGISTER_ANSWERER)
        .contains(&method)
    {
        serve_user_questions(state, method, payload)
    } else if (fr_wire::services::plan_mode::METHOD_GET
        ..=fr_wire::services::plan_mode::METHOD_PRE_STEP_BOUNDARY)
        .contains(&method)
    {
        serve_plan_mode(state, method, payload)
    } else if (fr_wire::services::goals::METHOD_DESCRIBE
        ..=fr_wire::services::goals::METHOD_COMPLETE)
        .contains(&method)
    {
        serve_goal(state, method, payload)
    } else {
        state.tools().serve(method, payload)
    };
    let reply = match reply {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// The listened events: the settlement handler runs the notice machine's
// judge-and-enqueue fast path (no require, no blocking — the AGENT-LOOP
// spec invariant); the claimed handler resets the wake budget; the
// session-mirror handlers fold the four projection cells and push on
// change (one blocking require pair — the 3A push ruling); the
// `session/created` handler seeds a new session's cells from the
// checkpoint cache. Those write `{}` and answer OK.
unsafe extern "C" fn on_event(
    handle: *mut c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<BuiltinState>()) };
    // Same empty-payload shape as `call` (null/0 pairs).
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let outcome = match event {
        EV_JOB_SETTLED => handle_job_settled(state, payload),
        EV_INBOX_CLAIMED => handle_inbox_claimed(state, payload),
        EV_SESSION_EVENT => handle_session_event(&state.link, &state.projections, payload),
        EV_SESSION_CREATED => handle_session_created(&state.link, &state.projections, payload),
        EV_SESSION_DISPOSED => handle_session_disposed(&state.projections, payload),
        _ => Err(format!("unknown event id {event}")),
    };
    match outcome {
        Ok(()) => {
            // SAFETY: host buffer contract; an empty JSON object reply.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listener on this artifact defers; the kernel never delivers a
    // continuation here.
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once; the notice worker joins before the state drops (the sender
    // drops first, so the worker's recv unwinds and the join waits for
    // the in-flight delivery to contain).
    let mut state = unsafe { Box::from_raw(handle.cast::<BuiltinState>()) };
    drop(state.tasks.take());
    // Close the shared-arc sender copy too: the worker holds an arc of the
    // notice state, so only an explicit close lets its `recv` return before
    // this join (the 2026-11-04 in-process shutdown hang).
    state.tools().notices().close_tasks();
    if let Some(worker) = state.worker.take() {
        let _ignored = worker.join();
    }
    // The persistent shells close before the vtable goes dark (the
    // dsh shell-cleanup effect; best-effort — a dead terminals band
    // cannot block the teardown).
    if let Some(terminals) = state.tools.seams().terminals() {
        state.tools.persistent_shells().dispose(terminals);
    }
    drop(state);
}

/// Handles one `job/settled` notification: the notice machine's
/// judge-and-enqueue fast path (no require, no blocking — the
/// AGENT-LOOP spec invariant). The dsh skip arms ride in order: a
/// model-requested kill (`killedByModel.delete`), a released wait
/// (`awaited`), a teardown settlement, and an unowned job.
fn handle_job_settled(state: &BuiltinState, payload: &[u8]) -> Result<(), String> {
    let event: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_JOB_SETTLED} payload is invalid: {error}"))?;
    if event.get("type").and_then(Value::as_str) != Some("settled") {
        return Ok(());
    }
    let job = event.get("job").cloned().unwrap_or(Value::Null);
    let Some(id) = job.get("id").and_then(Value::as_str) else {
        return Ok(());
    };
    let delivered = state.tools().notices().consumes_model_kill(id)
        || event
            .get("awaited")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if delivered
        || event.get("cause").and_then(Value::as_str) == Some("teardown")
        || job.get("owner").and_then(Value::as_str).is_none()
    {
        return Ok(());
    }
    let Some(session_id) = job.get("owner").and_then(Value::as_str) else {
        return Ok(());
    };
    state
        .tools()
        .notices()
        .enqueue(crate::job_tools::NoticeTask {
            session_id: session_id.to_owned(),
            message: crate::job_tools::notice_message(&job),
        });
    Ok(())
}

/// Handles one `agent/inbox/claimed` notification: the wake-budget
/// reset when the claimed message carries a user source (the dsh
/// claimed filter; a no-op while no budget is configured — the dsh
/// listener would not even register).
fn handle_inbox_claimed(state: &BuiltinState, payload: &[u8]) -> Result<(), String> {
    let event: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_INBOX_CLAIMED} payload is invalid: {error}"))?;
    let Some(session_id) = event.get("sessionId").and_then(Value::as_str) else {
        return Ok(());
    };
    let is_user = matches!(
        event.pointer("/message/source/kind").cloned().unwrap_or(Value::Null),
        Value::String(kind) if kind == "user"
    );
    if is_user {
        state.tools().notices().reset_wake_budget(session_id);
    }
    Ok(())
}

/// The consumer-side wire mirror of the `session/event` payload (the
/// shared mirror shape every listener decodes; the compaction artifact
/// keeps its own copy). The `sessionId` keys each session's own cell set
/// (dsh per-session cells; the Phase-11 fix replaced the old
/// single-active-session map).
#[derive(serde::Deserialize)]
struct SessionEventMirror {
    /// The mirrored log event (the `{type, seq, time, data}` shape).
    event: Value,
}

/// The minimal session-event envelope: the listener needs the session id and
/// event type before deciding whether the four projected folds consume the
/// event at all. Skipping the full `Value` tree for unrelated events avoids
/// allocating hundreds of KiB for every assistant/tool event.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionEventHeaderMirror {
    session_id: String,
    event: EventTypeMirror,
}

/// The event type only (the rest of `event` is skipped by serde without
/// allocation).
#[derive(serde::Deserialize)]
struct EventTypeMirror {
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

/// Whether any of this activation's four projection folds consumes an event
/// of this type (todo/goal/user-questions/plan mode).
fn projection_relevant_event(kind: &str) -> bool {
    matches!(
        kind,
        crate::todo::CHANGE_EVENT
            | fr_wire::event::event_type::TURN_START
            | crate::goal::CHANGE_EVENT
            | fr_wire::event::event_type::USER_MESSAGE
            | fr_wire::event::event_type::REQUEST_HEADER
            | fr_wire::event::event_type::TOOL_CALL
            | fr_wire::event::event_type::TOOL_RESULT
            | "tool/ptc-dispatch"
            | "command/run"
            | "command/done"
            | "plan/mode"
    )
}

/// Handles one `session/event` mirror crossing (the 3A push ruling,
/// REQ-FR-SESSION-23): when the event names a different session than the
/// active cell set, the set is reseeded from the cache checkpoint outside
/// the lock (the seed requires cross-plugin calls; holding the cell lock
/// across them would rebuild the ring the 3A ruling cut). The mirrored
/// event then folds and, when any cell changed, the full four-key state
/// pushes through the registry's `update` face.
///
/// # Errors
///
/// The payload decode, the cell-lock poisoning, or the push require
/// refusal text.
fn handle_session_event(
    link: &HostLink,
    state: &std::sync::Mutex<ProjectionState>,
    payload: &[u8],
) -> Result<(), String> {
    let header: SessionEventHeaderMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_SESSION_EVENT} payload is invalid: {error}"))?;
    let kind = header.event.kind.as_deref().unwrap_or_default();
    let needs_seed = {
        let mut guard = state
            .lock()
            .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?;
        guard.cells_for(&header.session_id).is_none()
    };
    let seeded = if needs_seed {
        seed_cells(link, &header.session_id)
    } else {
        None
    };
    // The seed-adoption and fold run under the lock; the cross-plugin pushes
    // run AFTER it is dropped (a synchronously require'd listener chain must
    // never re-enter a held std::sync::Mutex, and the four-key IPC round
    // trips must not serialize every other session's folds).
    let push: Option<(
        ProjectionCells,
        i64,
        Option<Value>,
        Option<ProjectionChanges>,
    )> = {
        let mut guard = state
            .lock()
            .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?;
        let seeded_rows = if guard.cells_for(&header.session_id).is_none() {
            // The first event of this session under this activation: adopt
            // the seeded checkpoint (or an empty set) as its cell entry (the
            // per-session map keeps alternating sessions from re-seeding —
            // session.md item 11).
            if let Some((cells, rows)) = seeded {
                guard.insert_cells(header.session_id.clone(), cells);
                Some(rows)
            } else {
                guard.insert_cells(header.session_id.clone(), ProjectionCells::default());
                None
            }
        } else {
            None
        };
        let cells = guard
            .cells_for(&header.session_id)
            .expect("inserted or present above");
        let outcome = if let Some(rows) = seeded_rows {
            Some((cells.clone(), -1, Some(rows), None))
        } else if projection_relevant_event(kind) {
            let mirror: SessionEventMirror = serde_json::from_slice(payload)
                .map_err(|error| format!("{EVENT_SESSION_EVENT} payload is invalid: {error}"))?;
            let changes = cells.apply(&mirror.event);
            changes.any().then(|| {
                let seq = mirror
                    .event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .unwrap_or(-1);
                (cells.clone(), seq, None, Some(changes))
            })
        } else {
            None
        };
        // The lock ends HERE: the clone the push reads is already ours, and
        // the cross-plugin require must run lock-free (a synchronously
        // require'd listener chain must never re-enter a held std::sync::
        // Mutex). The explicit drop makes that boundary structural for the
        // clippy significant-drop lint and future readers.
        drop(guard);
        outcome
    };
    if let Some((cells, seq, rows, changes)) = push {
        push_projection_states_for(
            link,
            &cells,
            &header.session_id,
            seq,
            rows.as_ref(),
            changes,
        )
        .ok_or_else(|| "projection state push failed".to_owned())?;
    }
    let is_turn_end = kind == fr_wire::event::event_type::TURN_END;
    // The turn/end checkpoint runs after this registrant's fold: the cache
    // reads the pushed cells, so the producer orders the write instead of
    // racing the cache's own listener on the same event.
    if is_turn_end {
        let payload = serde_json::to_vec(&json!({ "id": header.session_id })).unwrap_or_default();
        let _ = link.require("session-projection-cache", 3, &payload);
    }
    Ok(())
}

/// Handles one `session/created` mirror crossing (REQ-FR-SESSION-23): the
/// new session's checkpoint rows seed the activation's single cell set
/// (outside the lock), and the seeded or empty state pushes under the new
/// session id.
///
/// # Errors
///
/// The payload decode, the cell-lock poisoning, or the push require
/// refusal text.
fn handle_session_created(
    link: &HostLink,
    state: &std::sync::Mutex<ProjectionState>,
    payload: &[u8],
) -> Result<(), String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CreatedMirror {
        session_id: String,
    }
    let mirror: CreatedMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_SESSION_CREATED} payload is invalid: {error}"))?;
    let seeded = seed_cells(link, &mirror.session_id);
    let (cells, rows) = seeded.unwrap_or_else(|| (ProjectionCells::default(), Value::Null));
    // The push requires outside the cell lock (the state-mutex must not
    // straddle a host require; clippy's significant-drop guard).
    push_projection_states(
        link,
        &cells,
        &mirror.session_id,
        -1,
        (!rows.is_null()).then_some(&rows),
    )
    .ok_or_else(|| "projection state push failed".to_owned())?;
    // The seeded or empty set is adopted only when this session has no live
    // cell set yet. Since the per-key push containment above, a refused push
    // no longer aborts this crossing, so an unconditional insert here would
    // overwrite a set an event handler has already folded (losing its
    // advanced state and watermark) with the staler checkpoint rows.
    let mut guard = state
        .lock()
        .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?;
    if guard.cells_for(&mirror.session_id).is_none() {
        guard.insert_cells(mirror.session_id, cells);
    }
    drop(guard);
    Ok(())
}

/// Pulls one session's checkpoint rows through the cache and decodes the
/// four cells (the seed-pull face, REQ-FR-SESSION-23). The call sits
/// outside the cell lock; a failure costs a longer replay, never a wrong
/// pushed cell.
fn seed_cells(link: &HostLink, id: &str) -> Option<(ProjectionCells, Value)> {
    // Seeding only needs the session header and inherited cut; the log
    // events themselves are never inspected here.
    let read = serde_json::to_vec(&json!({
        "id": id,
        "includeEvents": false,
        "includeSurface": false,
    }))
    .ok()?;
    let read = link
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &read,
        )
        .ok()?;
    let read: Value = serde_json::from_slice(&read).ok()?;
    let header = read.get("header").cloned()?;
    let inherited = read
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let payload = serde_json::to_vec(&json!({
        "id": id,
        "header": header,
        "inheritedEventCount": inherited,
    }))
    .ok()?;
    let seed = link.require("session-projection-cache", 5, &payload).ok()?;
    let seed: Value = serde_json::from_slice(&seed).ok()?;
    let rows = seed.get("rows").cloned()?;
    let value_of = |key: &str| {
        rows.get(key)
            .and_then(|row| row.get("val"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    // The seed rows carry the unit's INTERNAL fold state (the dsh
    // `ProjectionCheckpoint` contract — `val: structuredClone(cell.state)`):
    // the checkpoint persisted the host keys, so the hydrate restores the
    // full fold directly (the seen/rejection ledger and the plan
    // bookkeeping survive restarts).
    let goal = crate::goal::GoalProjectionState::from_value(&value_of(crate::goal::PROJECTION_KEY))
        .unwrap_or_default();
    let questions =
        serde_json::from_value(value_of(crate::user_questions::PROJECTION_KEY)).unwrap_or_default();
    let plan =
        serde_json::from_value(value_of(crate::plan_mode::PROJECTION_KEY)).unwrap_or_default();
    Some((
        ProjectionCells {
            todos: value_of(crate::todo::PROJECTION_KEY),
            goal,
            questions,
            plan,
        },
        rows,
    ))
}

/// Handles one `session/disposed` crossing: the disposed session's cell
/// set leaves the activation's table, so a long-lived process does not
/// accumulate one set per session ever seen (the dsh per-session lifetime
/// ownership: the cell dies with the Session object).
///
/// A disposed id that later returns is a re-created session, and its first
/// event re-seeds from the checkpoint (`handle_session_event`'s seed leg) —
/// the natural fold for a fresh incarnation.
///
/// # Errors
///
/// The payload decode or the cell-lock poisoning.
fn handle_session_disposed(
    state: &std::sync::Mutex<ProjectionState>,
    payload: &[u8],
) -> Result<(), String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DisposedMirror {
        session_id: String,
    }
    let mirror: DisposedMirror = serde_json::from_slice(payload)
        .map_err(|error| format!("{EVENT_SESSION_DISPOSED} payload is invalid: {error}"))?;
    state
        .lock()
        .map_err(|_poisoned| "projection cells lock poisoned".to_owned())?
        .forget_session(&mirror.session_id);
    Ok(())
}

/// Export table for the fr-tools-builtin dylib artifact.
#[cfg(feature = "plugin")]
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

/// The `session_search` registration row (dsh `ctx.tools.register`:
/// the resolved deadline rides the row; the exclusive default holds).
#[must_use]
pub fn session_search_registration() -> Value {
    json!({
        "name": "session_search",
        "description": crate::catalog_gen::SESSION_SEARCH_DESCRIPTION,
        "parameters": crate::schema::session_search_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_SEARCH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_SEARCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_SEARCH_PRESENT_CALL,
        },
        "timeoutMs": json!(crate::session_query_tools::BAKED_SEARCH_TIMEOUT_MS),
    })
}

/// The `session_event_search` registration row (the same shape; the
/// current-session step exclusion rides the body).
#[must_use]
pub fn session_event_search_registration() -> Value {
    json!({
        "name": "session_event_search",
        "description": crate::catalog_gen::SESSION_EVENT_SEARCH_DESCRIPTION,
        "parameters": crate::schema::session_event_search_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_EVENT_SEARCH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_SEARCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_SEARCH_PRESENT_CALL,
        },
        "timeoutMs": json!(crate::session_query_tools::BAKED_SEARCH_TIMEOUT_MS),
    })
}

/// The `session_trace` registration row (the concurrency-safe read).
#[must_use]
pub fn session_trace_registration() -> Value {
    json!({
        "name": "session_trace",
        "description": crate::catalog_gen::SESSION_TRACE_DESCRIPTION,
        "parameters": crate::schema::session_trace_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_TRACE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_TRACE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_TRACE_PRESENT_CALL,
        },
        "isConcurrencySafe": true,
    })
}

/// The `session_event_trace` registration row (the concurrency-safe
/// read).
#[must_use]
pub fn session_event_trace_registration() -> Value {
    json!({
        "name": "session_event_trace",
        "description": crate::catalog_gen::SESSION_EVENT_TRACE_DESCRIPTION,
        "parameters": crate::schema::session_event_trace_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_EVENT_TRACE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_TRACE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_TRACE_PRESENT_CALL,
        },
        "isConcurrencySafe": true,
    })
}

/// The `session_event_read` registration row (the concurrency-safe
/// read).
#[must_use]
pub fn session_event_read_registration() -> Value {
    json!({
        "name": "session_event_read",
        "description": crate::catalog_gen::SESSION_EVENT_READ_DESCRIPTION,
        "parameters": crate::schema::session_event_read_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_EVENT_READ_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_READ_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_READ_PRESENT_CALL,
        },
        "isConcurrencySafe": true,
    })
}

#[cfg(test)]
mod tests;
