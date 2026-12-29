use super::{HostLink, WireGoalSeams, WireSessionAppend};
use crate::shell_env::ShellEnvRegistry;
use crate::tools::Seams;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;

/// The wire implementation of the tool bodies' cross-plugin seam
/// (dsh `ctx.*` consumption over the host vtable).
pub(super) struct WireSeams {
    pub(super) link: HostLink,
    pub(super) env: Arc<ShellEnvRegistry>,
}

impl WireSeams {
    /// One working-directory service round trip (the dsh
    /// `ctx.workingDirectory` twin over the wire; the reply's `{cwd}`
    /// decodes and the refusal detail carries the dsh text verbatim
    /// through the fr-approval `{"error": <text>}` spelling).
    pub(super) fn working_directory_call(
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

impl WireSeams {
    #[expect(
        clippy::too_many_arguments,
        reason = "the shared wire encoder keeps the start and awaited-start parameter order verbatim"
    )]
    fn start_shell(
        &self,
        shell: &str,
        spec: &Value,
        command: &str,
        owner: Option<&str>,
        call_id: &str,
        root_call_id: &str,
        escalation_modes: &[&str],
        awaited: bool,
    ) -> Result<(String, String), String> {
        let payload = json!({
            "shell": shell,
            "spec": spec,
            "args": { "command": command },
            "owner": owner,
            "tool_call": { "call_id": call_id, "root_call_id": root_call_id },
            "escalation_modes": escalation_modes,
            "awaited": awaited,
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

    fn session_origin(&self, session: &str) -> Result<Option<String>, String> {
        let payload = json!({ "id": session, "includeEvents": false, "includeSurface": false });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("session origin encode failed: {error}"))?;
        let reply = self
            .link
            .require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_SESSION_READ,
                &bytes,
            )
            .map_err(|detail| fr_wire::outbound::error_message(&detail))?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("session origin decode failed: {error}"))?;
        Ok(parsed
            .pointer("/header/origin")
            .and_then(Value::as_str)
            .map(str::to_owned))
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
        self.start_shell(
            shell,
            spec,
            command,
            owner,
            call_id,
            root_call_id,
            escalation_modes,
            false,
        )
    }

    fn shell_start_awaited(
        &self,
        shell: &str,
        spec: &Value,
        command: &str,
        owner: Option<&str>,
        call_id: &str,
        root_call_id: &str,
        escalation_modes: &[&str],
    ) -> Result<(String, String), String> {
        self.start_shell(
            shell,
            spec,
            command,
            owner,
            call_id,
            root_call_id,
            escalation_modes,
            true,
        )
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

/// The present tool's wire seams: the working-directory ensure (the
/// composed `'working-directory'` service), the projection relay read
/// (the open-turn gate), and the durable `deliverables/presented`
/// append. The three faces reuse the existing wire seals rather than
/// re-encoding their payloads.
pub(super) struct WirePresentSeams {
    pub(super) link: HostLink,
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
