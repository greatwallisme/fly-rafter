// Rust guideline compliant 2026-12-17
//! The copied-vtable require seam and the consumed service faces.
//!
//! Every cross-plugin call goes through `ctx.require` semantics (the
//! `HostExports.require` dynamic channel): `working-directory` for the
//! source cwd and the final directory publication, `fs` for path
//! canonicalization and existence probes, `sandbox-policy`/`sandbox` for
//! the calling session's unchanged file policy, `subprocess` for every
//! Git and Node command, and `tools` for the abort-state probe.

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};
use fr_host_link::HostLink;
use fr_wire::services::{
    fs, sandbox, sandbox_policy, session_persistence, subprocess, tools, working_directory,
};
use serde_json::{Value, json};

/// The copied host vtable wrapper (callable until this activation's
/// `teardown` returns).
#[derive(Debug, Clone, Copy)]
pub struct Outbound(HostExports);

impl Outbound {
    /// Wraps the vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self(host)
    }

    /// Copies the underlying vtable value (the host-link carrier).
    #[must_use]
    pub(crate) const fn host_exports(&self) -> HostExports {
        self.0
    }

    /// Performs one synchronous cross-plugin call with the growable buffer
    /// protocol, unwrapping the host's `{"error": ...}` failure detail.
    ///
    /// # Errors
    ///
    /// Returns the host status detail (with its error envelope unwrapped)
    /// or the documented reply ceiling refusal.
    pub fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned.
            let status = unsafe {
                (self.0.require)(
                    self.0.host_handle,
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
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err("worktree endpoint reply exceeds the size ceiling".to_owned());
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            let detail = String::from_utf8_lossy(&buf);
            return Err(fr_wire::outbound::error_message(&detail));
        }
    }

    /// Calls one method with a JSON document and decodes the JSON reply.
    fn call_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let body = serde_json::to_vec(payload)
            .map_err(|error| format!("worktree payload encode failed: {error}"))?;
        let reply = self.require(service, method, &body)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("worktree reply decode failed: {error}"))
    }

    /// `working-directory.ensure`: the validated or recovered cwd.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `cwd`.
    pub fn working_directory_ensure(
        &self,
        agent: &str,
        token: Option<u64>,
    ) -> Result<String, String> {
        self.working_directory_call(working_directory::METHOD_ENSURE, agent, None, token)
    }

    /// `working-directory.set`: publishes the new cwd and returns the
    /// canonical path.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `cwd`.
    pub fn working_directory_set(
        &self,
        agent: &str,
        path: &str,
        token: Option<u64>,
    ) -> Result<String, String> {
        self.working_directory_call(working_directory::METHOD_SET, agent, Some(path), token)
    }

    fn working_directory_call(
        &self,
        method: u32,
        agent: &str,
        path: Option<&str>,
        token: Option<u64>,
    ) -> Result<String, String> {
        let mut payload = json!({ "agent": agent });
        if let Some(path) = path {
            payload["path"] = Value::String(path.to_owned());
        }
        if let Some(token) = token {
            payload["token"] = json!(token);
        }
        let reply = self.call_json(working_directory::SERVICE_NAME, method, &payload)?;
        reply
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory reply carries no cwd".to_owned())
    }

    /// `fs.resolve`: the opaque target for `path` relative to `cwd`.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `target`.
    pub fn fs_resolve(&self, path: &str, cwd: Option<&str>) -> Result<Value, String> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = Value::String(cwd.to_owned());
        }
        let reply = self.call_json(fs::SERVICE_NAME, fs::METHOD_RESOLVE, &payload)?;
        reply
            .get("target")
            .cloned()
            .ok_or_else(|| "fs resolve reply carries no target".to_owned())
    }

    /// `fs.contains`: whether the child target stays beneath the parent.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `contained`.
    pub fn fs_contains(&self, parent: &Value, child: &Value) -> Result<bool, String> {
        let payload = json!({ "parent": parent, "child": child });
        let reply = self.call_json(fs::SERVICE_NAME, fs::METHOD_CONTAINS, &payload)?;
        if let Some(error) = reply.get("error") {
            let detail = error
                .as_str()
                .or_else(|| error.get("message").and_then(Value::as_str))
                .map_or_else(|| reply_snippet(error), str::to_owned);
            return Err(format!("fs contains refused: {detail}"));
        }
        reply
            .get("contained")
            .and_then(Value::as_bool)
            .ok_or_else(|| {
                format!(
                    "fs contains reply carries no contained flag: {}",
                    reply_snippet(&reply)
                )
            })
    }

    /// `fs.process-path`: the canonical absolute path a subprocess opens.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `path`.
    pub fn fs_process_path(&self, target: &Value) -> Result<String, String> {
        let payload = json!({ "target": target });
        let reply = self.call_json(fs::SERVICE_NAME, fs::METHOD_PROCESS_PATH, &payload)?;
        reply
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "fs process-path reply carries no path".to_owned())
    }

    /// `fs.lstat`: whether `path` currently exists (without following the
    /// final symlink).
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `info`.
    pub fn fs_lstat(&self, path: &str, cwd: Option<&str>) -> Result<Option<Value>, String> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = Value::String(cwd.to_owned());
        }
        let reply = self.call_json(fs::SERVICE_NAME, fs::METHOD_LSTAT, &payload)?;
        match reply.get("info") {
            Some(Value::Null) => Ok(None),
            Some(info) => Ok(Some(info.clone())),
            None => Err("fs lstat reply carries no info".to_owned()),
        }
    }

    /// `sandbox-policy.resolve`: the calling session's complete policy.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text.
    pub fn sandbox_policy_resolve(&self, session: &str) -> Result<Value, String> {
        let payload = json!({ "session": session });
        self.call_json(
            sandbox_policy::SERVICE_NAME,
            sandbox_policy::METHOD_RESOLVE,
            &payload,
        )
    }

    /// `sandbox.confine`: wraps one exact argv under the resolved policy.
    ///
    /// # Errors
    ///
    /// Returns the service refusal (including fail-closed
    /// `SANDBOX_UNAVAILABLE` text) or a reply missing `argv`.
    pub fn sandbox_confine(&self, argv: &[String], policy: &Value) -> Result<Vec<String>, String> {
        let payload = json!({ "argv": argv, "policy": policy });
        let reply = self.call_json(sandbox::SERVICE_NAME, sandbox::METHOD_CONFINE, &payload)?;
        serde_json::from_value(
            reply
                .get("argv")
                .cloned()
                .ok_or_else(|| "sandbox confine reply carries no argv".to_owned())?,
        )
        .map_err(|error| format!("sandbox confine argv decode failed: {error}"))
    }

    /// `subprocess.resolve-executable`: resolves a PATH name or absolute
    /// path.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `path`.
    pub fn subprocess_resolve_executable(&self, command: &str) -> Result<String, String> {
        let payload = json!({ "command": command });
        let reply = self.call_json(
            subprocess::SERVICE_NAME,
            subprocess::METHOD_RESOLVE_EXECUTABLE,
            &payload,
        )?;
        reply
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "subprocess resolve-executable reply carries no path".to_owned())
    }

    /// `subprocess.spawn`: starts one fully specified process.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing `handle`.
    pub fn subprocess_spawn(&self, spec: &Value) -> Result<String, String> {
        let reply = self.call_json(subprocess::SERVICE_NAME, subprocess::METHOD_SPAWN, spec)?;
        reply
            .get("handle")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "subprocess spawn reply carries no handle".to_owned())
    }

    /// `subprocess.wait`: one bounded wait slice for exit facts.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text.
    pub fn subprocess_wait(&self, handle: &str, timeout_ms: u64) -> Result<Value, String> {
        let payload = json!({ "handle": handle, "timeout_ms": timeout_ms });
        self.call_json(subprocess::SERVICE_NAME, subprocess::METHOD_WAIT, &payload)
    }

    /// `subprocess.read`: reads one collected stream from a byte offset.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text.
    pub fn subprocess_read(&self, handle: &str, stream: &str, from: u64) -> Result<Value, String> {
        let payload = json!({ "handle": handle, "stream": stream, "from": from });
        self.call_json(subprocess::SERVICE_NAME, subprocess::METHOD_READ, &payload)
    }

    /// `subprocess.readStream`: one bounded raw chunk from a `pipe`
    /// stream (the dsh streamed stdout face used by the archive
    /// inspection so Git output is never cut at a fixed retention cap).
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or an invalid reply shape.
    #[expect(
        clippy::cast_precision_loss,
        reason = "the wait slice is at most a few milliseconds, exactly representable as f64"
    )]
    pub fn subprocess_read_stream(
        &self,
        handle: &str,
        stream: &str,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let payload = json!({
            "handle": handle,
            "stream": stream,
            "timeout_ms": timeout_ms as f64,
        });
        self.call_json(
            subprocess::SERVICE_NAME,
            subprocess::METHOD_READ_STREAM,
            &payload,
        )
    }

    /// `subprocess.terminate`: begins the managed-range termination
    /// procedure (idempotent).
    ///
    /// # Errors
    ///
    /// Returns the service refusal text.
    pub fn subprocess_terminate(&self, handle: &str) -> Result<(), String> {
        let payload = json!({ "handle": handle });
        self.call_json(
            subprocess::SERVICE_NAME,
            subprocess::METHOD_TERMINATE,
            &payload,
        )
        .map(|_| ())
    }

    /// `subprocess.dispose`: retires one settled handle row.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text.
    pub fn subprocess_dispose(&self, handle: &str) -> Result<(), String> {
        let payload = json!({ "handle": handle });
        self.call_json(
            subprocess::SERVICE_NAME,
            subprocess::METHOD_DISPOSE,
            &payload,
        )
        .map(|_| ())
    }

    /// `session-persistence` read: the session's plugin records of the
    /// requested types (live read first, cold read fallback).
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply without an events
    /// array.
    pub fn session_events(&self, session: &str, types: &[&str]) -> Result<Vec<Value>, String> {
        let payload = json!({ "id": session, "types": types });
        let reply = self
            .call_json(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_READ,
                &payload,
            )
            .or_else(|_| {
                self.call_json(
                    session_persistence::SERVICE_NAME,
                    session_persistence::METHOD_PERSISTED_COLD_READ,
                    &payload,
                )
            })?;
        let log = reply.get("log").unwrap_or(&reply);
        Ok(log
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// `session-persistence` append: one plugin record on the session.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text.
    pub fn session_append(
        &self,
        session: &str,
        record_type: &str,
        data: &Value,
    ) -> Result<(), String> {
        let payload = json!({ "id": session, "type": record_type, "data": data });
        self.call_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &payload,
        )
        .map(|_| ())
    }

    /// `session-persistence` live read filtered to the requested durable
    /// event types: `Ok(None)` when the id is not live in this store.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text for any other failure or a reply
    /// that is not a JSON object.
    pub fn session_read_filtered(
        &self,
        session: &str,
        types: &[&str],
    ) -> Result<Option<Value>, String> {
        let payload = json!({ "id": session, "types": types });
        match self.call_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &payload,
        ) {
            Ok(reply) => Ok(Some(reply)),
            Err(error) if is_not_live_error(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `session-persistence` cold read filtered to the requested durable
    /// event types: `Ok(None)` when the stored session is absent.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text.
    pub fn session_cold_read_filtered(
        &self,
        session: &str,
        types: &[&str],
    ) -> Result<Option<Value>, String> {
        let payload = json!({ "id": session, "types": types });
        let reply = self.call_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &payload,
        )?;
        Ok(reply.get("log").filter(|log| !log.is_null()).cloned())
    }

    /// `session-persistence` stored-session header listing (`PERSISTED_LIST`):
    /// every stored header, including live pending entries.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply without a sessions array.
    pub fn persisted_list_headers(&self) -> Result<Vec<Value>, String> {
        let reply = self.call_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        )?;
        let rows = reply
            .get("sessions")
            .and_then(Value::as_array)
            .ok_or_else(|| "persisted-list reply carries no sessions array".to_owned())?;
        let mut headers = Vec::with_capacity(rows.len());
        for row in rows {
            let header = row
                .get("header")
                .cloned()
                .ok_or_else(|| "persisted-list session row carries no header".to_owned())?;
            headers.push(header);
        }
        Ok(headers)
    }

    /// Publishes one fire-and-forget host event; a refused emit is logged
    /// to stderr and otherwise ignored (the dsh `ctx.emit` emit-and-continue
    /// shape).
    pub fn emit_event(&self, event: &str, payload: &[u8]) {
        let status = HostLink::new(self.0).emit(event, payload);
        if status != STATUS_OK {
            eprintln!("fr: fr-worktree: emit {event} failed with host status {status}");
        }
    }

    /// `tools.abort-state`: whether the calling execution's signal has
    /// aborted.
    ///
    /// # Errors
    ///
    /// Returns the service refusal text or a reply missing the boolean
    /// `aborted` flag.
    pub fn tools_abort_state(&self, token: u64) -> Result<bool, String> {
        let payload = json!({ "token": token });
        let reply = self.call_json(tools::SERVICE_NAME, tools::METHOD_ABORT_STATE, &payload)?;
        reply
            .get("aborted")
            .and_then(Value::as_bool)
            .ok_or_else(|| {
                format!(
                    "tools abort-state reply carries no aborted flag: {}",
                    reply_snippet(&reply)
                )
            })
    }
}

/// Whether a `SESSION_READ` refusal is the not-live-store text.
fn is_not_live_error(error: &str) -> bool {
    error.contains("is not live in this store")
}

/// Renders one bounded diagnostic preview of a reply document.
fn reply_snippet(value: &Value) -> String {
    let text = value.to_string();
    let mut chars = text.chars();
    let mut preview: String = chars.by_ref().take(512).collect();
    if chars.next().is_some() {
        preview.push_str("...");
    }
    preview
}
