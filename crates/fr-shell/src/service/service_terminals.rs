use super::{
    JobOutcomeSlot, SendSlot, ShellService, ms_checked, opt_str, optional_index, require_str,
    send_detail, send_result_json, send_source, terminal_send_request, terminal_snapshot_json,
    terminal_spawn_json,
};
use crate::jobs_local::JobHooks;
use crate::jobs_local::JobSpec;
use crate::jobs_types::JobOutcome;
use crate::jobs_types::JobToolCall;
use crate::recover;
use crate::terminal_registry::SpawnRequest;
use crate::terminal_session::SendOperation;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

impl ShellService {
    /// Serves the `'terminals'` 3000+ band (the PTY registry; the
    /// registry's coded failure texts ride through verbatim). Sends
    /// split into start/wait/cancel/read slices; the spawn and the
    /// close stay bounded blocking calls (the band discipline).
    pub(super) fn serve_terminals(&self, method: u32, request: &Value) -> Result<Value, String> {
        if (3002..=3005).contains(&method) {
            return self.serve_terminal_send(method, request);
        }
        if method == 3010 {
            return self.serve_terminal_background(request);
        }
        match method {
            3000 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "terminals",
                "methods": [
                    "describe", "spawn", "startSend", "sendWait", "sendCancel", "sendRead",
                    "read", "signal", "kill", "list", "sendBackground",
                ],
            })),
            3001 => {
                let owner = require_str(request, "owner", "terminals spawn")?;
                let spawn_request = SpawnRequest {
                    backend_type: require_str(request, "type", "terminals spawn")?,
                    name: opt_str(request, "name"),
                    cwd: opt_str(request, "cwd"),
                    interactive: false,
                };
                let result = self
                    .terminals
                    .spawn(&owner, &spawn_request)
                    .map_err(|failure| failure.message)?;
                Ok(terminal_spawn_json(&result))
            }
            3006 => {
                let owner = require_str(request, "owner", "terminals read")?;
                let session_id = require_str(request, "sessionId", "terminals read")?;
                let offset = optional_index(request, "offset")?;
                let count = optional_index(request, "count")?;
                let page = self
                    .terminals
                    .read(&owner, &session_id, offset, count)
                    .map_err(|failure| failure.message)?;
                Ok(json!({
                    "text": page.text,
                    "totalLines": page.total_lines,
                    "lineBegin": page.line_begin,
                    "lineEnd": page.line_end,
                    "truncated": page.truncated,
                }))
            }
            3007 => {
                let owner = require_str(request, "owner", "terminals signal")?;
                let session_id = require_str(request, "sessionId", "terminals signal")?;
                let signal = require_str(request, "signal", "terminals signal")?;
                let target_pgid = self
                    .terminals
                    .signal(&owner, &session_id, &signal)
                    .map_err(|failure| failure.message)?;
                Ok(json!({ "delivered": true, "targetPgid": target_pgid }))
            }
            3008 => {
                let owner = require_str(request, "owner", "terminals kill")?;
                let session_id = require_str(request, "sessionId", "terminals kill")?;
                let reason =
                    opt_str(request, "reason").unwrap_or_else(|| "model request".to_owned());
                let closed = self
                    .terminals
                    .kill(&owner, &session_id, &reason)
                    .map_err(|failure| failure.message)?;
                recover(&self.sends).remove(&(owner, session_id));
                Ok(json!({ "closed": closed }))
            }
            3009 => {
                let owner = require_str(request, "owner", "terminals list")?;
                let sessions: Vec<Value> = self
                    .terminals
                    .list(&owner)
                    .iter()
                    .map(terminal_snapshot_json)
                    .collect();
                Ok(json!({ "sessions": sessions }))
            }
            fr_wire::services::terminals::METHOD_REGISTER_PANEL_BACKEND => {
                self.register_panel_backend(request)
            }
            fr_wire::services::terminals::METHOD_UNREGISTER_PANEL_BACKEND => {
                let token = require_str(request, "token", "terminals unregister panel backend")?;
                Ok(json!({ "removed": self.unregister_panel_backend(&token) }))
            }
            other => Err(format!("unknown terminals method {other}")),
        }
    }
    /// Serves the send-slice quartet: start/wait/cancel/read (the
    /// exclusive send's wire face; the wait is the bounded poll slice).
    pub(super) fn serve_terminal_send(
        &self,
        method: u32,
        request: &Value,
    ) -> Result<Value, String> {
        match method {
            3002 => {
                let (owner, session_id) = terminal_send_request(request)?;
                let text = require_str(request, "text", "terminals startSend")?;
                let submit = request
                    .get("submit")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let operation = self
                    .terminals
                    .start_send(&owner, &session_id, &text, submit)
                    .map_err(|failure| failure.message)?;
                recover(&self.sends).insert((owner, session_id), Arc::clone(&operation));
                Ok(json!({}))
            }
            3003 => {
                let (owner, session_id) = terminal_send_request(request)?;
                let timeout_ms = request
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "terminals sendWait payload requires timeout_ms".to_owned())?;
                let timeout_ms = ms_checked(timeout_ms, "invalid wait timeout")?;
                let operation = self.active_send(&owner, &session_id)?;
                let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                while !operation.is_settled() {
                    if Instant::now() >= deadline {
                        return Ok(json!({ "settled": false }));
                    }
                    let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(5));
                }
                let result = operation
                    .done()
                    .map_err(|error| format!("PTY send failed: {error}"))?;
                Ok(send_result_json(&result))
            }
            3004 => {
                let (owner, session_id) = terminal_send_request(request)?;
                let operation = self.active_send(&owner, &session_id)?;
                let cancelled = operation.cancel();
                Ok(json!({ "cancelled": cancelled }))
            }
            _ => {
                let (owner, session_id) = terminal_send_request(request)?;
                let operation = self.active_send(&owner, &session_id)?;
                let (delta, truncated) = operation.read_output();
                Ok(json!({ "delta": delta, "truncated": truncated }))
            }
        }
    }
    /// Serves the `'terminals'` browser band (the W4-c web
    /// user-terminal face over [`Self::browser`]). The cwd rides the
    /// payload (the web adapter reads it through its own
    /// working-directory edge — the shell artifact gains no inject
    /// beyond the tool band). Value-shaped refusals ride the OK channel
    /// as `{error: BrowserFailure}` documents; transport faults stay
    /// the `Err` face.
    #[expect(
        clippy::too_many_lines,
        reason = "the band mirrors the dsh browser face one arm per method (10 wire selectors); splitting the match would scatter the one-face-per-method correspondence"
    )]
    pub(super) fn serve_terminal_browser(
        &self,
        method: u32,
        request: &Value,
    ) -> Result<Value, String> {
        use fr_wire::services::terminals_browser as wire;
        // One refusal projection: the domain's typed failure onto the
        // value channel (the dsh RemoteError face).
        let refused = |failure: crate::terminal_browser::BrowserFailure| -> Value {
            json!({ "error": failure.to_value() })
        };
        match method {
            wire::METHOD_ENVIRONMENT => {
                let cwd = opt_str(request, "cwd").unwrap_or_else(|| "/".to_owned());
                Ok(crate::terminal_browser::BrowserTerminals::environment(&cwd).to_value())
            }
            wire::METHOD_SHELLS => {
                let shells = crate::terminal_browser::discover_shells(&[
                    "zsh",
                    "bash",
                    "fish",
                    "pwsh",
                    "powershell",
                    "cmd",
                ]);
                Ok(json!({ "shells": shells
                    .iter()
                    .map(crate::terminal_browser::TerminalShell::to_value)
                    .collect::<Vec<_>>() }))
            }
            wire::METHOD_LIST => {
                let session_id = require_str(request, "sessionId", "terminals list")?;
                Ok(json!({ "terminals": self.browser().list(&session_id) }))
            }
            wire::METHOD_CREATE => {
                let session_id = require_str(request, "sessionId", "terminals create")?;
                let cwd = opt_str(request, "cwd").unwrap_or_else(|| "/".to_owned());
                let Some(request_value) = request.get("request") else {
                    return Ok(refused(crate::terminal_browser::BrowserFailure {
                        code: "terminal/unavailable",
                        message: "the create request carries no terminal request document",
                        details: json!({}),
                    }));
                };
                self.browser()
                    .create(&session_id, request_value, &cwd)
                    .map_or_else(
                        |failure| Ok(refused(failure)),
                        |terminal| Ok(json!({ "terminal": terminal })),
                    )
            }
            wire::METHOD_RETAIN_OPEN => {
                let session_id = require_str(request, "sessionId", "terminals retain")?;
                let id = require_str(request, "id", "terminals retain")?;
                self.browser().retain_open(&session_id, &id).map_or_else(
                    |failure| Ok(refused(failure)),
                    |open| Ok(json!({ "stream": open })),
                )
            }
            wire::METHOD_RETAIN_POLL => {
                let stream_id = require_str(request, "streamId", "terminals retain poll")?;
                let cursor = request.get("cursor").and_then(Value::as_u64).unwrap_or(0);
                let (frames, next, closed) = self
                    .browser()
                    .retain_poll(&stream_id, cursor)
                    .map_err(|error| format!("terminals retain poll: {error}"))?;
                Ok(json!({ "frames": frames, "cursor": next, "closed": closed }))
            }
            wire::METHOD_ATTACH_OPEN => {
                let session_id = require_str(request, "sessionId", "terminals attach")?;
                let id = require_str(request, "id", "terminals attach")?;
                let raw_projection =
                    request.get("projection").and_then(Value::as_str) == Some("ansi");
                self.browser()
                    .attach_open(&session_id, &id, raw_projection)
                    .map_or_else(
                        |failure| Ok(refused(failure)),
                        |open| Ok(json!({ "stream": open })),
                    )
            }
            wire::METHOD_ATTACH_POLL => {
                let stream_id = require_str(request, "streamId", "terminals attach poll")?;
                // The gateway's uplink deposit rides the poll face: the
                // deposit command lands on the generation's input queue.
                // A deposit-only call (no cursor — the uplink reply is
                // fire-and-forget) stops there: draining now would burn
                // the ack/echo frames on a reply nobody reads and advance
                // the observed watermark past output the next real poll
                // can never re-read. The carrier's next poll delivers the
                // queued input's effects (the dsh poll rhythm).
                if let Some(item) = request.get("deposit").filter(|item| !item.is_null())
                    && request.get("cursor").is_none()
                {
                    self.browser()
                        .deposit_input(&stream_id, item)
                        .map_err(|error| format!("terminals attach deposit: {error}"))?;
                    return Ok(json!({ "frames": [], "cursor": 0, "closed": false }));
                }
                let cursor = request.get("cursor").and_then(Value::as_u64).unwrap_or(0);
                // A poll-borne deposit lands on the generation's input
                // queue before the drain runs (one wire call, one
                // delivery); the drain's ack answers it.
                if let Some(item) = request.get("deposit").filter(|item| !item.is_null()) {
                    self.browser()
                        .deposit_input(&stream_id, item)
                        .map_err(|error| format!("terminals attach deposit: {error}"))?;
                }
                let (frames, next, closed) = self
                    .browser()
                    .attach_poll(&stream_id, cursor)
                    .map_err(|error| format!("terminals attach poll: {error}"))?;
                Ok(json!({ "frames": frames, "cursor": next, "closed": closed }))
            }
            wire::METHOD_SCREEN_READ => {
                let session_id = require_str(request, "sessionId", "terminals screen read")?;
                let id = require_str(request, "id", "terminals screen read")?;
                let offset = request
                    .get("offset")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok());
                let count = request
                    .get("count")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok());
                let max_bytes = request
                    .get("maxBytes")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok());
                self.browser()
                    .read_screen(&session_id, &id, offset, count, max_bytes)
                    .map_or_else(
                        |failure| Ok(refused(failure)),
                        |page| {
                            Ok(json!({
                                "text": page.text,
                                "totalLines": page.total_lines,
                                "lineBegin": page.line_begin,
                                "lineEnd": page.line_end,
                                "truncated": page.truncated,
                            }))
                        },
                    )
            }
            wire::METHOD_ACTIVITY => {
                let session_id = require_str(request, "sessionId", "terminals activity")?;
                let id = require_str(request, "id", "terminals activity")?;
                let activity = self.browser().inspect_activity(&session_id, &id);
                Ok(json!({ "activity": activity }))
            }
            wire::METHOD_RENAME => {
                let session_id = require_str(request, "sessionId", "terminals rename")?;
                let id = require_str(request, "id", "terminals rename")?;
                let title = require_str(request, "title", "terminals rename")?;
                self.browser()
                    .rename(&session_id, &id, &title)
                    .map_or_else(|failure| Ok(refused(failure)), |()| Ok(json!({})))
            }
            wire::METHOD_CLOSE => {
                let session_id = require_str(request, "sessionId", "terminals close")?;
                let id = require_str(request, "id", "terminals close")?;
                let closed = self.browser().close(&session_id, &id);
                Ok(json!({ "closed": closed }))
            }
            wire::METHOD_HAND_BACK => {
                let session_id = require_str(request, "sessionId", "terminals handBack")?;
                let id = require_str(request, "id", "terminals handBack")?;
                let confirmed = request
                    .get("confirmed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.browser()
                    .hand_back(&session_id, &id, confirmed)
                    .map_or_else(
                        |failure| Ok(refused(failure)),
                        |outcome| Ok(json!({ "outcome": outcome })),
                    )
            }
            wire::METHOD_WATCH_OPEN => {
                let session_id = require_str(request, "sessionId", "terminals watch")?;
                let open = self.browser().watch_open(&session_id);
                Ok(json!({ "stream": open }))
            }
            wire::METHOD_WATCH_POLL => {
                let stream_id = require_str(request, "streamId", "terminals watch poll")?;
                let cursor = request.get("cursor").and_then(Value::as_u64).unwrap_or(0);
                let (frames, next, closed) = self
                    .browser()
                    .watch_poll(&stream_id, cursor)
                    .map_err(|error| format!("terminals watch poll: {error}"))?;
                Ok(json!({ "frames": frames, "cursor": next, "closed": closed }))
            }
            other => Err(format!("unknown terminals browser method {other}")),
        }
    }
    /// Serves the absorbed background send: the dsh tool's `jobs.start`
    /// lowers onto the jobs band with the send pull source.
    pub(super) fn serve_terminal_background(&self, request: &Value) -> Result<Value, String> {
        let owner = require_str(request, "owner", "terminals sendBackground")?;
        let session_id = require_str(request, "sessionId", "terminals sendBackground")?;
        let text = require_str(request, "text", "terminals sendBackground")?;
        let submit = request
            .get("submit")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let label = require_str(request, "label", "terminals sendBackground")?;
        let call_id = require_str(request, "callId", "terminals sendBackground")?;
        let tool_call = Some(JobToolCall {
            call_id,
            root_call_id: opt_str(request, "rootCallId").unwrap_or_default(),
        });
        let output_limit_bytes = request.get("outputLimitBytes").and_then(Value::as_f64);
        let job_id = self.start_send_background(
            &owner,
            &session_id,
            &text,
            submit,
            label,
            tool_call,
            output_limit_bytes,
        )?;
        Ok(json!({ "jobId": job_id }))
    }
    pub(super) fn active_send(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Arc<SendOperation>, String> {
        self.terminals
            .send_operation(owner, session_id)
            .map_err(|failure| failure.message)
    }
    /// The absorbed background send (the dsh tool's `jobs.start` with
    /// the send pull source; the closure cannot cross the wire, so the
    /// job registration lives here — the `shell.start` judgment).
    ///
    /// # Errors
    ///
    /// The jobs admission refusal, or a failed send registration inside
    /// the starter (the dsh run-starter throw).
    #[expect(
        clippy::too_many_arguments,
        reason = "the wire payload lowers field-for-field; grouping would hide the dsh argument order"
    )]
    pub fn start_send_background(
        &self,
        owner: &str,
        session_id: &str,
        text: &str,
        submit: bool,
        label: String,
        tool_call: Option<JobToolCall>,
        output_limit_bytes: Option<f64>,
    ) -> Result<String, String> {
        let slot: SendSlot = Arc::new(Mutex::new(None));
        let jobs_registry = Arc::clone(&self.registry);
        let terminals = Arc::clone(&self.terminals);
        let run_threads = Arc::clone(&self.run_threads);
        let run_owner = owner.to_owned();
        let run_session = session_id.to_owned();
        let run_text = text.to_owned();
        let job_spec = JobSpec {
            kind: "pty-send".to_owned(),
            label,
            owner: Some(owner.to_owned()),
            tool_call,
            output_limit_bytes,
            output: vec![(None, send_source(Arc::clone(&slot)))],
            run: Box::new(move |handle| {
                let job_id = handle.id().to_owned();
                let started = terminals
                    .start_send(&run_owner, &run_session, &run_text, submit)
                    .map_err(|failure| failure.message)?;
                *recover(&slot) = Some(Arc::clone(&started));
                let outcome_slot = Arc::new(JobOutcomeSlot::default());
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let watcher_cancelled = Arc::clone(&cancelled);
                let watcher_outcome = Arc::clone(&outcome_slot);
                let watcher_started = Arc::clone(&started);
                let watcher_registry = Arc::clone(&jobs_registry);
                let join = std::thread::Builder::new()
                    .name("fr-shell-pty-send".to_owned())
                    .spawn(move || {
                        let outcome = match watcher_started.done() {
                            Ok(result) => JobOutcome {
                                status: if watcher_cancelled
                                    .load(std::sync::atomic::Ordering::SeqCst)
                                {
                                    crate::jobs_types::JobStatus::Killed
                                } else {
                                    crate::jobs_types::JobStatus::Completed
                                },
                                detail: Some(send_detail(&result)),
                                result: None,
                            },
                            Err(error) => JobOutcome {
                                status: crate::jobs_types::JobStatus::Failed,
                                detail: Some(error),
                                result: None,
                            },
                        };
                        watcher_outcome.store(outcome.clone());
                        watcher_registry.producer_settled(&job_id, outcome, true);
                    })
                    .map_err(|error| format!("pty-send watcher spawn failed: {error}"))?;
                {
                    let mut threads = recover(&run_threads);
                    threads.retain(|thread| !thread.is_finished());
                    threads.push(join);
                }
                let cancel_started = Arc::clone(&started);
                let cancel_flag = Arc::clone(&cancelled);
                Ok(JobHooks {
                    cancel: Box::new(move |_reason: Option<&str>| {
                        cancel_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        // The dsh cancel leg ignores the already-delivered
                        // word (the fence keeps its one-interrupt rule).
                        let _ignored = cancel_started.cancel();
                        Ok(())
                    }),
                    done: Box::new(move || outcome_slot.load()),
                })
            }),
        };
        self.registry.start(job_spec)
    }
}
