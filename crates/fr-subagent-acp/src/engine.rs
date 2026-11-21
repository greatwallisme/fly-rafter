// Rust guideline compliant 2026-11-10
//! The ACP client engine: drives one external agent through
//! initialize → session/new → session/prompt (dsh `run.ts` behavior).
//!
//! It answers permission requests by the configured policy, collects the
//! committed assistant text, and maps the terminal stop reason onto the
//! subagent vocabulary.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fr_wire::acp::{
    self, AcpContentBlock, Id, Incoming, NewSessionParams, PermissionOutcome, PromptParams,
    RequestPermissionParams, SessionNotification, SessionUpdate, StopReason,
};
use serde_json::{Value, json};

use crate::child::Child;
use crate::config::PermissionPolicy;

/// The bounded read slice the pump parks on (the engine re-checks the
/// cancellation flag between slices; the child wakes it on new data or
/// EOF).
const READ_SLICE_MS: f64 = 200.0;

/// One settled bridge run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    /// The committed assistant text (possibly empty).
    pub output: String,
    /// The wire stop-reason word the subagents notice carries.
    pub stop_reason: &'static str,
    /// The fixed-fact failure diagnostic, when the run failed.
    pub diagnostic: Option<String>,
}

/// Why one stage failed (the fixed safe-fact vocabulary).
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunFailure {
    stage: &'static str,
    category: &'static str,
    cancelled: bool,
}

impl RunFailure {
    fn outcome(&self, output: String) -> RunOutcome {
        if self.cancelled {
            return RunOutcome {
                output,
                stop_reason: "aborted",
                diagnostic: None,
            };
        }
        RunOutcome {
            output,
            stop_reason: "error",
            diagnostic: Some(format!(
                "Subagent failure (provider: ACP; stage: {}; category: {})",
                self.stage, self.category
            )),
        }
    }
}

/// The client state machine over one spawned child.
pub struct Engine {
    child: Arc<dyn Child>,
    permission: PermissionPolicy,
    cancelled: Arc<AtomicBool>,
    buffer: String,
    offset: u64,
    next_request: u64,
    output: String,
    session_id: Option<String>,
    cancel_sent: bool,
    latest_permission: Option<String>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// One engine over a child, the policy, and the shared cancel flag.
    #[must_use]
    pub fn new(
        child: Arc<dyn Child>,
        permission: PermissionPolicy,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            child,
            permission,
            cancelled,
            buffer: String::new(),
            offset: 0,
            next_request: 0,
            output: String::new(),
            session_id: None,
            cancel_sent: false,
            latest_permission: None,
        }
    }

    /// Runs one prompt to settlement (a failed run's outcome carries the
    /// fixed diagnostic instead of a protocol detail).
    #[must_use]
    pub fn run(mut self, cwd: &str, prompt: &[Value]) -> RunOutcome {
        match self.run_inner(cwd, prompt) {
            Ok(outcome) => outcome,
            Err(failure) => failure.outcome(self.output),
        }
    }

    fn run_inner(&mut self, cwd: &str, prompt: &[Value]) -> Result<RunOutcome, RunFailure> {
        let initialize = self.request(
            acp::methods::AGENT_INITIALIZE,
            &serde_json::to_value(acp::InitializeParams {
                protocol_version: acp::PROTOCOL_VERSION,
                client_capabilities: Some(json!({})),
                client_info: None,
            })
            .unwrap_or(Value::Null),
        )?;
        self.wait_response(&initialize, "initialize", "protocol")?;
        let created = self.request(
            acp::methods::AGENT_SESSION_NEW,
            &serde_json::to_value(NewSessionParams {
                cwd: cwd.to_owned(),
                additional_directories: None,
                mcp_servers: Vec::new(),
            })
            .unwrap_or(Value::Null),
        )?;
        let created = self.wait_response(&created, "new-session", "protocol")?;
        let session_id = created
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(RunFailure {
                stage: "new-session",
                category: "protocol",
                cancelled: false,
            })?;
        self.session_id = Some(session_id.clone());
        let blocks: Vec<AcpContentBlock> = prompt
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .map(|block| AcpContentBlock::Text {
                text: block
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
            .collect();
        let prompted = self.request(
            acp::methods::AGENT_SESSION_PROMPT,
            &serde_json::to_value(PromptParams {
                session_id,
                prompt: blocks,
            })
            .unwrap_or(Value::Null),
        )?;
        let response = self.wait_response(&prompted, "prompt", "transport")?;
        let result: acp::PromptResult =
            serde_json::from_value(response).map_err(|_error| RunFailure {
                stage: "prompt",
                category: "protocol",
                cancelled: false,
            })?;
        Ok(self.map_stop(result.stop_reason))
    }

    /// Maps the terminal ACP stop reason onto the subagent vocabulary
    /// (dsh `acpStopReason`, unknown variants refuse as errors).
    fn map_stop(&mut self, reason: StopReason) -> RunOutcome {
        let (stop_reason, diagnostic) = match reason {
            StopReason::EndTurn => ("completed", None),
            StopReason::MaxTokens => ("max-tokens", self.permission_diagnostic()),
            StopReason::Refusal => ("refusal", self.permission_diagnostic()),
            StopReason::Cancelled => ("aborted", None),
            StopReason::MaxTurnRequests => (
                "error",
                Some(format!(
                    "Subagent failure (provider: ACP; stage: prompt; category: remote-limit; stop reason: max_turn_requests){}",
                    self.permission_diagnostic()
                        .map_or_else(String::new, |line| format!("\n{line}"))
                )),
            ),
        };
        RunOutcome {
            output: std::mem::take(&mut self.output),
            stop_reason,
            diagnostic,
        }
    }

    fn permission_diagnostic(&self) -> Option<String> {
        self.latest_permission.clone()
    }

    /// Sends one request and answers its id.
    fn request(&mut self, method: &str, params: &Value) -> Result<Id, RunFailure> {
        self.next_request += 1;
        let id = Id::String(format!("req-{}", self.next_request));
        let frame = acp::request_frame(&id, method, params);
        self.write(&frame).map_err(|_error| RunFailure {
            stage: "protocol",
            category: "transport",
            cancelled: self.cancelled.load(Ordering::Acquire),
        })?;
        Ok(id)
    }

    /// Waits for one response while servicing notifications and client
    /// requests; a sealed stream before the response fails the stage.
    fn wait_response(
        &mut self,
        id: &Id,
        stage: &'static str,
        category: &'static str,
    ) -> Result<Value, RunFailure> {
        loop {
            self.check_cancel();
            // dsh races `cancelSettled` against the pending request and
            // settles the run `aborted` without waiting for a cooperative
            // child. Before settling, drain frames the child has already
            // written so a `session/request_permission` it issued is
            // answered rather than abandoned (a client-must-answer
            // obligation; dsh's onRequest stays live until teardown).
            if self.cancelled.load(Ordering::Acquire) {
                // dsh races `cancelSettled` against the pending request, so
                // a response the transport already delivered wins over the
                // later cancel. Read what the child has already written and
                // prefer our response when it is there; otherwise service
                // queued client requests (a permission request must be
                // answered, dsh's onRequest stays live until teardown) and
                // settle `aborted`.
                if let Some(response) = self.take_buffered_response(id, stage) {
                    return response;
                }
                return Err(RunFailure {
                    stage,
                    category,
                    cancelled: true,
                });
            }
            let (values, sealed) = self.pump().map_err(|_error| RunFailure {
                stage,
                category: "transport",
                cancelled: self.cancelled.load(Ordering::Acquire),
            })?;
            if values.is_empty() && sealed {
                return Err(RunFailure {
                    stage,
                    category,
                    cancelled: self.cancelled.load(Ordering::Acquire),
                });
            }
            for value in values {
                match self.handle(&value).map_err(|_error| RunFailure {
                    stage,
                    category: "protocol",
                    cancelled: self.cancelled.load(Ordering::Acquire),
                })? {
                    Handled::Response(response_id, outcome) if &response_id == id => {
                        return outcome.map_err(|_error| RunFailure {
                            stage,
                            category: "protocol",
                            cancelled: false,
                        });
                    }
                    Handled::Response(_, _) | Handled::Serviced => {}
                }
            }
        }
    }

    /// Reads the frames the child has already written and returns this
    /// request's response when it is among them; every other frame is
    /// serviced on the way (client requests answered, notifications folded
    /// into the output). `None` means the child has not answered yet.
    ///
    /// A read failure is NOT "no answer yet": settling the run `aborted`
    /// over a plain transport error would report a cooperative child's
    /// failure — or a response it had already written — as a cancellation.
    /// The failure is answered as a `transport` refusal instead, which keeps
    /// the diagnostic (`check_cancel` already sent the cancel; the exit is
    /// still recorded).
    fn take_buffered_response(
        &mut self,
        id: &Id,
        stage: &'static str,
    ) -> Option<Result<Value, RunFailure>> {
        let (values, _sealed) = match self.pump() {
            Ok(pumped) => pumped,
            Err(_error) => {
                // A read failure is a transport fault, not a cancellation.
                // `cancelled` stays false so the outcome keeps the category
                // (`RunFailure::outcome` drops the diagnostic on a
                // cancellation and would erase the fault entirely): the
                // caller learns the drain failed rather than reading it as
                // its own stop.
                return Some(Err(RunFailure {
                    stage,
                    category: "transport",
                    cancelled: false,
                }));
            }
        };
        let mut response = None;
        for value in values {
            match self.handle(&value) {
                Ok(Handled::Response(response_id, outcome)) if &response_id == id => {
                    response = Some(outcome.map_err(|_error| RunFailure {
                        stage,
                        category: "protocol",
                        cancelled: false,
                    }));
                }
                // Another request's response, a serviced notification, or
                // a frame the strict classifier refuses: none of them is
                // this request's answer, and the cancel path never reports
                // their detail over the caller's stop.
                Ok(Handled::Response(_, _) | Handled::Serviced) | Err(_) => {}
            }
        }
        response
    }

    /// Sends the session cancel notification once after the flag flips
    /// (the dsh request-owned cancellation path).
    fn check_cancel(&mut self) {
        if !self.cancelled.load(Ordering::Acquire) || self.cancel_sent {
            return;
        }
        self.cancel_sent = true;
        if let Some(session_id) = &self.session_id {
            let frame = acp::notification_frame(
                acp::methods::AGENT_SESSION_CANCEL,
                &json!({ "sessionId": session_id }),
            );
            let _ = self.write(&frame);
        }
    }

    fn write(&self, frame: &Value) -> Result<(), String> {
        self.child.write(&acp::encode_line(frame))
    }

    /// Pumps one read slice into parsed frames (plus the sealed flag).
    fn pump(&mut self) -> Result<(Vec<Value>, bool), String> {
        let read = self.child.read(self.offset, READ_SLICE_MS)?;
        self.offset = read.next_offset;
        self.buffer.push_str(&read.text);
        let mut frames = Vec::new();
        while let Some(index) = self.buffer.find('\n') {
            let line = self.buffer[..index].trim().to_owned();
            self.buffer.drain(..=index);
            if line.is_empty() {
                continue;
            }
            frames.push(
                serde_json::from_str::<Value>(&line)
                    .map_err(|error| format!("ACP child frame is not JSON: {error}"))?,
            );
        }
        if read.sealed {
            let tail = self.buffer.trim().to_owned();
            self.buffer.clear();
            if !tail.is_empty() {
                frames.push(
                    serde_json::from_str::<Value>(&tail)
                        .map_err(|error| format!("ACP child frame is not JSON: {error}"))?,
                );
            }
        }
        Ok((frames, read.sealed))
    }

    /// Classifies one frame: responses return to the waiter, notifications
    /// feed the output, and client requests are answered here.
    fn handle(&mut self, value: &Value) -> Result<Handled, String> {
        match acp::classify(value).map_err(|_error| "ACP child frame is malformed".to_owned())? {
            Incoming::Response(frame) => Ok(Handled::Response(frame.id, frame.outcome)),
            Incoming::Notification(notification) => {
                if notification.method == acp::methods::CLIENT_SESSION_UPDATE
                    && let Ok(update) =
                        serde_json::from_value::<SessionNotification>(notification.params)
                    && let SessionUpdate::AgentMessageChunk { content, .. } = update.update
                    && let AcpContentBlock::Text { text } = content
                {
                    self.output.push_str(&text);
                }
                Ok(Handled::Serviced)
            }
            Incoming::Request(frame) => {
                self.answer_request(&frame)?;
                Ok(Handled::Serviced)
            }
            Incoming::ResponseShaped => Ok(Handled::Serviced),
        }
    }

    /// Answers one client request: permission prompts by the policy, and
    /// every unsupported request with method-not-found.
    fn answer_request(&mut self, frame: &acp::RequestFrame) -> Result<(), String> {
        if frame.method == acp::methods::CLIENT_SESSION_REQUEST_PERMISSION {
            let params: RequestPermissionParams = serde_json::from_value(frame.params.clone())
                .map_err(|error| format!("ACP permission request is malformed: {error}"))?;
            let kind = frame
                .params
                .get("toolCall")
                .and_then(|call| call.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let outcome = match self.permission {
                PermissionPolicy::Allow => {
                    let allow = params.options.iter().find(|option| {
                        option.kind == "allow_once" || option.kind == "allow_always"
                    });
                    if let Some(allow) = allow {
                        self.latest_permission = Some(format!(
                            "ACP unattended decision (policy: allow; request: {kind}; decision: allowed)"
                        ));
                        PermissionOutcome::Selected {
                            option_id: allow.option_id.clone(),
                        }
                    } else {
                        self.latest_permission = Some(format!(
                            "ACP unattended decision (policy: allow; request: {kind}; decision: denied)"
                        ));
                        PermissionOutcome::Cancelled
                    }
                }
                PermissionPolicy::Reject => {
                    self.latest_permission = Some(format!(
                        "ACP unattended decision (policy: reject; request: {kind}; decision: denied)"
                    ));
                    PermissionOutcome::Cancelled
                }
            };
            let value = serde_json::to_value(outcome).map_err(|error| error.to_string())?;
            let reply = acp::result_frame(&frame.id, &value);
            return self.write(&reply);
        }
        let error = acp::RpcError::method_not_found(&frame.method);
        let reply = acp::error_frame(&frame.id, &error);
        self.write(&reply)
    }
}

/// One handled frame.
enum Handled {
    /// A response for the waiting request id.
    Response(Id, Result<Value, acp::RpcError>),
    /// A notification or client request serviced in place.
    Serviced,
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use super::{Engine, RunOutcome, StopReason};
    use crate::child::{Child, ChildRead};
    use crate::config::PermissionPolicy;

    /// The scripted responder signature.
    type Responder = Box<dyn Fn(&Value, &ScriptedChild) + Send + Sync>;

    /// One scripted child: writes are parsed and answered by the scripted
    /// responder; reads drain the queued output lines.
    struct ScriptedChild {
        inbound: Mutex<VecDeque<String>>,
        written: Mutex<Vec<String>>,
        sealed: Mutex<bool>,
        prompt_id: Mutex<Option<Value>>,
        /// When set, every read fails (the transport-error fixture).
        fail_reads: Mutex<bool>,
        responder: Responder,
    }

    impl ScriptedChild {
        fn new(responder: Responder) -> Arc<Self> {
            Arc::new(Self {
                inbound: Mutex::new(VecDeque::new()),
                written: Mutex::new(Vec::new()),
                sealed: Mutex::new(false),
                prompt_id: Mutex::new(None),
                fail_reads: Mutex::new(false),
                responder,
            })
        }

        fn queue_line(&self, line: impl Into<String>) {
            let line = line.into();
            self.inbound
                .lock()
                .expect("inbound lock")
                .push_back(format!("{line}\n"));
        }

        fn frames(&self) -> Vec<Value> {
            self.written
                .lock()
                .expect("written lock")
                .iter()
                .map(|line| serde_json::from_str(line.trim()).expect("written frame"))
                .collect()
        }
    }

    impl Child for ScriptedChild {
        fn write(&self, text: &str) -> Result<(), String> {
            let line = text.trim().to_owned();
            self.written.lock().expect("written lock").push(line);
            let value: Value = serde_json::from_str(text.trim()).expect("engine frame");
            (self.responder)(&value, self);
            Ok(())
        }

        fn read(&self, _from: u64, _timeout_ms: f64) -> Result<ChildRead, String> {
            if *self.fail_reads.lock().expect("fail reads lock") {
                return Err("scripted transport read failure".to_owned());
            }
            let text = {
                let mut inbound = self.inbound.lock().expect("inbound lock");
                inbound.pop_front().unwrap_or_default()
            };
            let sealed = text.is_empty() && *self.sealed.lock().expect("sealed lock");
            Ok(ChildRead {
                text,
                next_offset: 0,
                sealed,
            })
        }

        fn close_stdin(&self) {}
        fn wait_exit(&self, _timeout_ms: f64) -> bool {
            true
        }
        fn terminate(&self) {}
    }

    /// The responder for a happy path: answer initialize/new/prompt.
    fn happy_responder(chunk: &str, reason: &str) -> Responder {
        let chunk = chunk.to_owned();
        let reason = reason.to_owned();
        Box::new(move |frame: &Value, child: &ScriptedChild| {
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            let response =
                |result: Value| json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string();
            match method {
                "initialize" => child.queue_line(response(json!({}))),
                "session/new" => child.queue_line(response(json!({ "sessionId": "s-1" }))),
                "session/prompt" => {
                    child.queue_line(
                        json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {
                                "sessionId": "s-1",
                                "update": {
                                    "sessionUpdate": "agent_message_chunk",
                                    "messageId": "m",
                                    "content": { "type": "text", "text": chunk },
                                },
                            },
                        })
                        .to_string(),
                    );
                    child.queue_line(response(json!({ "stopReason": reason })));
                }
                _ => {}
            }
        })
    }

    fn run(child: Arc<ScriptedChild>, policy: PermissionPolicy) -> RunOutcome {
        let engine = Engine::new(child, policy, Arc::new(AtomicBool::new(false)));
        engine.run("/repo", &[json!({ "type": "text", "text": "do it" })])
    }

    #[test]
    fn happy_path_collects_the_text_and_maps_the_stop_reason() {
        let child = ScriptedChild::new(happy_responder("done", "end_turn"));
        let outcome = run(Arc::clone(&child), PermissionPolicy::Reject);
        assert_eq!(
            outcome,
            RunOutcome {
                output: "done".to_owned(),
                stop_reason: "completed",
                diagnostic: None,
            }
        );
        let frames = child.frames();
        assert_eq!(frames[0]["method"], "initialize");
        assert_eq!(frames[0]["params"]["protocolVersion"], 1);
        assert_eq!(frames[1]["method"], "session/new");
        assert_eq!(frames[1]["params"]["cwd"], "/repo");
        assert_eq!(frames[2]["method"], "session/prompt");
    }

    #[test]
    fn max_turn_requests_is_a_failure_with_the_fixed_diagnostic() {
        let child = ScriptedChild::new(happy_responder("", "max_turn_requests"));
        let outcome = run(child, PermissionPolicy::Reject);
        assert_eq!(outcome.stop_reason, "error");
        assert_eq!(
            outcome.diagnostic.as_deref(),
            Some(
                "Subagent failure (provider: ACP; stage: prompt; category: remote-limit; stop reason: max_turn_requests)"
            )
        );
    }

    #[test]
    fn permission_prompts_are_answered_by_the_policy() {
        let responder: Responder = Box::new(|frame: &Value, child: &ScriptedChild| {
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            match method {
                "initialize" => child
                    .queue_line(json!({ "jsonrpc": "2.0", "id": id, "result": {} }).to_string()),
                "session/new" => child.queue_line(
                    json!({ "jsonrpc": "2.0", "id": id, "result": { "sessionId": "s-1" } })
                        .to_string(),
                ),
                "session/prompt" => {
                    *child.prompt_id.lock().expect("prompt id lock") = Some(id);
                    child.queue_line(
                            json!({
                                "jsonrpc": "2.0",
                                "id": "perm-1",
                                "method": "session/request_permission",
                                "params": {
                                    "sessionId": "s-1",
                                    "toolCall": { "toolCallId": "c-1", "kind": "execute" },
                                    "options": [
                                        { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" },
                                        { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" }
                                    ],
                                },
                            })
                            .to_string(),
                        );
                }
                _ => {
                    // The engine's permission answer: settle the
                    // waiting prompt request with its captured id.
                    if method.is_empty()
                        && frame.get("id").and_then(Value::as_str) == Some("perm-1")
                    {
                        let prompt_id = child
                            .prompt_id
                            .lock()
                            .expect("prompt id lock")
                            .clone()
                            .unwrap_or(Value::Null);
                        child.queue_line(
                                json!({ "jsonrpc": "2.0", "id": prompt_id, "result": { "stopReason": "end_turn" } })
                                    .to_string(),
                            );
                    }
                }
            }
        });
        let child = ScriptedChild::new(responder);
        let outcome = run(Arc::clone(&child), PermissionPolicy::Allow);
        assert_eq!(outcome.stop_reason, "completed");
        let frames = child.frames();
        let answer = frames
            .iter()
            .find(|frame| frame.get("id").and_then(Value::as_str) == Some("perm-1"))
            .expect("the permission answer");
        assert_eq!(answer["result"]["outcome"], "selected");
        assert_eq!(answer["result"]["optionId"], "allow-once");
    }

    #[test]
    fn a_sealed_stream_before_the_response_fails_the_stage() {
        let child = ScriptedChild::new(Box::new(|_frame: &Value, child: &ScriptedChild| {
            *child.sealed.lock().expect("sealed lock") = true;
        }));
        let outcome = run(child, PermissionPolicy::Reject);
        assert_eq!(outcome.stop_reason, "error");
        assert_eq!(
            outcome.diagnostic.as_deref(),
            Some("Subagent failure (provider: ACP; stage: initialize; category: protocol)")
        );
    }

    #[test]
    fn stop_reason_mapping_covers_the_closed_union() {
        for (reason, expected) in [
            (StopReason::EndTurn, "completed"),
            (StopReason::MaxTokens, "max-tokens"),
            (StopReason::Refusal, "refusal"),
            (StopReason::Cancelled, "aborted"),
            (StopReason::MaxTurnRequests, "error"),
        ] {
            let child = ScriptedChild::new(happy_responder("", "end_turn"));
            let mut engine = Engine::new(
                child,
                PermissionPolicy::Reject,
                Arc::new(AtomicBool::new(false)),
            );
            assert_eq!(engine.map_stop(reason).stop_reason, expected);
        }
    }

    /// A response the child had already written wins over a cancel that
    /// lands afterwards — dsh's `Promise.race` resolves on whichever
    /// settles first, and the response was there first. Without this the
    /// engine reports `aborted` and discards a completed answer.
    #[test]
    fn a_response_already_written_wins_over_a_later_cancel() {
        let cancelled_handle: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
        let handle = Arc::clone(&cancelled_handle);
        let responder: Responder = Box::new(move |frame: &Value, child: &ScriptedChild| {
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            match method {
                "initialize" => child
                    .queue_line(json!({ "jsonrpc": "2.0", "id": id, "result": {} }).to_string()),
                "session/new" => child.queue_line(
                    json!({ "jsonrpc": "2.0", "id": id, "result": { "sessionId": "s-1" } })
                        .to_string(),
                ),
                "session/prompt" => {
                    // The child answers first, then the stop lands, so the
                    // answer is already in the read queue when the engine
                    // next looks at the flag.
                    child.queue_line(
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "stopReason": "end_turn" },
                        })
                        .to_string(),
                    );
                    if let Some(flag) = handle.lock().expect("flag lock").as_ref() {
                        flag.store(true, Ordering::Release);
                    }
                }
                _ => {}
            }
        });
        let child = ScriptedChild::new(responder);
        let cancelled = Arc::new(AtomicBool::new(false));
        *cancelled_handle.lock().expect("flag lock") = Some(Arc::clone(&cancelled));
        let engine = Engine::new(
            Arc::clone(&child) as Arc<dyn Child>,
            PermissionPolicy::Reject,
            cancelled,
        );
        let outcome = engine.run("/repo", &[json!({ "type": "text", "text": "x" })]);
        assert_eq!(
            outcome.stop_reason, "completed",
            "the delivered response outran the cancel"
        );
    }

    /// The cancel drain must not read a transport failure as "no answer
    /// yet". `take_buffered_response` used `pump().ok()?`, so a read error
    /// settled the run `aborted` even though the child was unreachable for
    /// an unrelated reason — the failure was invisible and the caller could
    /// not tell a cancel from an I/O fault.
    #[test]
    fn a_cancel_drain_transport_failure_keeps_its_category() {
        let child = ScriptedChild::new(happy_responder("late", "cancelled"));
        *child.fail_reads.lock().expect("fail reads lock") = true;
        let cancelled = Arc::new(AtomicBool::new(false));
        // Flip the flag right away: `run` reaches the cancel arm before the
        // first pump for the prompt.
        cancelled.store(true, Ordering::Release);
        let handle = Arc::clone(&child);
        let _ = &handle;
        let engine = Engine::new(
            Arc::clone(&child) as Arc<dyn Child>,
            PermissionPolicy::Reject,
            Arc::clone(&cancelled),
        );
        let outcome = engine.run("/repo", &[json!({ "type": "text", "text": "x" })]);
        assert_eq!(
            outcome.stop_reason, "error",
            "a transport fault during the cancel drain is reported as a fault, not as the caller's own stop"
        );
        let diagnostic = outcome.diagnostic.unwrap_or_default();
        assert!(
            diagnostic.contains("category: transport"),
            "the transport failure keeps its category: {diagnostic:?}"
        );
    }

    /// A cancel that lands before any session exists must not emit a
    /// `session/cancel` (there is no id to address), and must still settle
    /// `aborted`. The test's old name promised "sends one session cancel"
    /// while asserting only the stop reason — it pinned neither arm.
    #[test]
    fn a_cancel_before_a_session_sends_no_cancel_notification() {
        let child = ScriptedChild::new(happy_responder("late", "cancelled"));
        let cancelled = Arc::new(AtomicBool::new(false));
        let engine = Engine::new(
            Arc::clone(&child) as Arc<dyn Child>,
            PermissionPolicy::Reject,
            Arc::clone(&cancelled),
        );
        cancelled.store(true, Ordering::Release);
        let outcome = engine.run("/repo", &[json!({ "type": "text", "text": "x" })]);
        assert_eq!(outcome.stop_reason, "aborted");
        let notifications: Vec<Value> = child
            .frames()
            .into_iter()
            .filter(|frame| frame.get("id").is_none_or(Value::is_null))
            .collect();
        assert!(
            notifications.is_empty(),
            "no session existed, so no cancel is addressed: {notifications:?}"
        );
    }

    /// The hang this pins: a stop whose child never answers (the
    /// `runs`-table and `resident`-table diverging leaves the manager's
    /// `interrupt` a no-op while only the flag reaches the engine). The
    /// engine must settle `aborted` on the flag alone rather than polling
    /// read slices until the process dies.
    #[test]
    fn an_uncooperative_child_settles_aborted_on_the_flag_alone() {
        // The child answers nothing, ever, and never seals its stream.
        let child = ScriptedChild::new(Box::new(|_frame: &Value, _child: &ScriptedChild| {}));
        let cancelled = Arc::new(AtomicBool::new(false));
        let engine = Engine::new(
            Arc::clone(&child) as Arc<dyn Child>,
            PermissionPolicy::Reject,
            Arc::clone(&cancelled),
        );
        cancelled.store(true, Ordering::Release);
        let outcome = engine.run("/repo", &[json!({ "type": "text", "text": "x" })]);
        assert_eq!(outcome.stop_reason, "aborted");
        assert_eq!(outcome.diagnostic, None);
        // `session/new` never answered, so no session id exists and the
        // cancel notification must not be sent; only request frames were
        // written. Requests carry a non-null `id`; notifications do not.
        let frames = child.frames();
        assert!(
            frames
                .iter()
                .all(|frame| frame.get("id").is_some_and(|id| !id.is_null())),
            "only request frames; a response-less notification has no id: {frames:?}"
        );
    }

    /// A stop that arrives mid-flight (the flag flips after the prompt is
    /// in flight) must still settle `aborted`, not wait for the child.
    #[test]
    fn a_mid_flight_stop_settles_aborted_without_a_response() {
        let cancelled_handle: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
        let handle = Arc::clone(&cancelled_handle);
        // Initialize and session/new answer; session/prompt seeds nothing
        // and flips the cancel flag, so the prompt response never arrives.
        let responder: Responder = Box::new({
            let handle = Arc::clone(&handle);
            move |frame: &Value, child: &ScriptedChild| {
                let method = frame
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let id = frame.get("id").cloned().unwrap_or(Value::Null);
                match method {
                    "initialize" => child.queue_line(
                        json!({ "jsonrpc": "2.0", "id": id, "result": {} }).to_string(),
                    ),
                    "session/new" => child.queue_line(
                        json!({ "jsonrpc": "2.0", "id": id, "result": { "sessionId": "s-1" } })
                            .to_string(),
                    ),
                    "session/prompt" => {
                        if let Some(flag) = handle.lock().expect("flag lock").as_ref() {
                            flag.store(true, Ordering::Release);
                        }
                    }
                    _ => {}
                }
            }
        });
        let child = ScriptedChild::new(responder);
        let cancelled = Arc::new(AtomicBool::new(false));
        *cancelled_handle.lock().expect("flag lock") = Some(Arc::clone(&cancelled));
        let engine = Engine::new(
            Arc::clone(&child) as Arc<dyn Child>,
            PermissionPolicy::Reject,
            cancelled,
        );
        let outcome = engine.run("/repo", &[json!({ "type": "text", "text": "x" })]);
        assert_eq!(outcome.stop_reason, "aborted");
        // The session exists by then, so the cancel notification is sent.
        assert!(
            child.frames().iter().any(|frame| {
                frame.get("method").and_then(Value::as_str)
                    == Some(fr_wire::acp::methods::AGENT_SESSION_CANCEL)
            }),
            "the in-flight stop notifies the live session"
        );
    }

    /// A permission request the child wrote just before the stop is
    /// answered, not abandoned: the draining settle services queued client
    /// requests (the ACP client-must-answer obligation).
    #[test]
    fn a_queued_permission_request_is_answered_by_the_cancel_drain() {
        let cancelled_handle: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
        let handle = Arc::clone(&cancelled_handle);
        let responder: Responder = Box::new(move |frame: &Value, child: &ScriptedChild| {
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            match method {
                "initialize" => child
                    .queue_line(json!({ "jsonrpc": "2.0", "id": id, "result": {} }).to_string()),
                "session/new" => child.queue_line(
                    json!({ "jsonrpc": "2.0", "id": id, "result": { "sessionId": "s-1" } })
                        .to_string(),
                ),
                "session/prompt" => {
                    // The child also queued a permission request, then the
                    // stop lands before its response.
                    child.queue_line(
                        json!({
                            "jsonrpc": "2.0",
                            "id": "perm-1",
                            "method": "session/request_permission",
                            "params": {
                                "sessionId": "s-1",
                                "toolCall": { "toolCallId": "c-1", "kind": "execute" },
                                "options": [
                                    { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" }
                                ],
                            },
                        })
                        .to_string(),
                    );
                    if let Some(flag) = handle.lock().expect("flag lock").as_ref() {
                        flag.store(true, Ordering::Release);
                    }
                }
                _ => {}
            }
        });
        let child = ScriptedChild::new(responder);
        let cancelled = Arc::new(AtomicBool::new(false));
        *cancelled_handle.lock().expect("flag lock") = Some(Arc::clone(&cancelled));
        let engine = Engine::new(
            Arc::clone(&child) as Arc<dyn Child>,
            PermissionPolicy::Reject,
            cancelled,
        );
        let outcome = engine.run("/repo", &[json!({ "type": "text", "text": "x" })]);
        assert_eq!(outcome.stop_reason, "aborted");
        let answer = child
            .frames()
            .into_iter()
            .find(|frame| frame.get("id").and_then(Value::as_str) == Some("perm-1"))
            .expect("the queued permission request is answered during the drain");
        assert_eq!(answer["result"]["outcome"], "cancelled");
    }
}
