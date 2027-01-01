use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

use super::Server;
use crate::answerer::{
    BAD_ANSWER_MESSAGE, DISMISSED_MESSAGE, QUESTION_CANCELLED_MESSAGE,
    QUESTION_PROVIDER_ERROR_MESSAGE,
};
use crate::config::Config;
use crate::engine::{ChannelInbound, Connection, Engine, LineWriter, RecordingWriter};
use crate::link::{Link, ScriptedLink};

const AGENT: &str = fr_wire::services::agent::SERVICE_NAME;
const LLM: &str = fr_wire::services::llm::SERVICE_NAME;
const SUBAGENTS: &str = fr_wire::services::subagents::SERVICE_NAME;

/// The shared scripted service defaults (LLM catalog, agent lifecycle,
/// subagent ownership/drain); `None` lets the test intercept first.
fn defaults(service: &str, method: u32, payload: &Value) -> Option<Result<Value, String>> {
    if service == LLM && method == fr_wire::services::llm::METHOD_LIST_PROVIDERS {
        return Some(Ok(json!({
            "providers": [{ "id": "deepseek-official", "name": "DeepSeek" }]
        })));
    }
    if service == LLM && method == fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO {
        return Some(Ok(json!({})));
    }
    if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
        let session = payload.get("sessionId").and_then(Value::as_str);
        return Some(Ok(json!({
            "live": !matches!(session, Some("foreign" | "gone"))
        })));
    }
    if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
        return Some(Ok(json!({ "sessionId": payload.get("sessionId") })));
    }
    if service == AGENT && method == fr_wire::services::agent::METHOD_FOLLOWUP {
        return Some(Ok(json!({})));
    }
    if service == SUBAGENTS && method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS {
        return Some(Ok(json!({})));
    }
    if service == SUBAGENTS && method == fr_wire::services::subagents::METHOD_ROOT_OF {
        let agent = payload
            .get("agent")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Some(match agent {
            "child-unauth" => Err("UNAUTHORIZED: no owning agent".to_owned()),
            "child-broken" => Err("root lookup failed".to_owned()),
            "child" => Ok(json!({ "root": "root" })),
            other => Ok(json!({ "root": other })),
        });
    }
    None
}

/// One engine-backed test harness over a scripted link.
struct Harness {
    frames: Option<Sender<Option<Vec<u8>>>>,
    writer: Arc<RecordingWriter>,
    signals: Receiver<()>,
    engine: Option<JoinHandle<u32>>,
    server: Arc<Server>,
    seen: usize,
}

impl Harness {
    fn start(
        handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        let link = ScriptedLink::new(handler);
        let (inbound, frames) = ChannelInbound::pair();
        let writer = RecordingWriter::new();
        let signals = writer.receiver();
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Arc::new(Connection::new(line_writer));
        let server = Arc::new(Server::new(
            Arc::clone(&link) as Arc<dyn Link>,
            Arc::clone(&connection),
            &Config::default(),
        ));
        let engine = Engine::new(
            connection,
            Arc::clone(&server),
            Box::new(inbound),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        let engine = std::thread::spawn(move || engine.run());
        Self {
            frames: Some(frames),
            writer,
            signals,
            engine: Some(engine),
            server,
            seen: 0,
        }
    }

    fn start_default() -> Self {
        Self::start(|service, method, payload| {
            defaults(service, method, payload).unwrap_or_else(|| Ok(json!({})))
        })
    }

    fn send_frame(&self, frame: &Value) {
        let bytes = serde_json::to_vec(frame).expect("frame encode");
        self.frames
            .as_ref()
            .expect("the harness is live")
            .send(Some(bytes))
            .expect("frame send");
    }

    fn next_written(&mut self) -> Value {
        loop {
            if let Some(line) = self.writer.lines().get(self.seen) {
                self.seen += 1;
                return serde_json::from_str(line).expect("written frame JSON");
            }
            assert!(
                self.signals.recv_timeout(Duration::from_secs(5)).is_ok(),
                "timed out waiting for a written frame"
            );
        }
    }

    fn exchange(&mut self, id: &str, method: &str, params: &Value) -> Value {
        self.send_frame(&json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params
        }));
        let frame = self.next_written();
        assert_eq!(frame.get("id").and_then(Value::as_str), Some(id), "{frame}");
        frame
    }

    fn initialize(&mut self, approval: bool, questions: bool) -> Value {
        let mut params = json!({
            "cwd": "/work",
            "provider": "deepseek-official",
            "model": "deepseek-flash"
        });
        if approval {
            params["approvalRequests"] = json!(true);
        }
        if questions {
            params["capabilities"] = json!({ "userQuestions": true });
        }
        let frame = self.exchange("init", "initialize", &params);
        assert!(frame.get("error").is_none(), "{frame}");
        frame["result"].clone()
    }

    fn create_session(&mut self, id: &str) {
        let frame = self.exchange(
            "prompt",
            "session/prompt",
            &json!({
                "sessionId": id,
                "contentBlocks": [{ "type": "text", "text": "hi" }]
            }),
        );
        assert!(frame.get("error").is_none(), "{frame}");
    }

    fn next_outbound(&mut self, method: &str) -> (String, Value) {
        let frame = self.next_written();
        assert_eq!(frame["method"], json!(method), "{frame}");
        let id = frame["id"]
            .as_str()
            .expect("outbound request id is a string")
            .to_owned();
        (id, frame["params"].clone())
    }

    fn send_result(&self, id: &str, result: &Value) {
        self.send_frame(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn send_error(&self, id: &str, code: i64, message: &str) {
        self.send_frame(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }));
    }

    fn assert_no_pending_frame(&self) {
        assert_eq!(
            self.writer.lines().len(),
            self.seen,
            "no unexpected server frame was written"
        );
    }

    fn finish(mut self) -> Vec<String> {
        drop(self.frames.take());
        if let Some(engine) = self.engine.take() {
            let _ = engine.join();
        }
        self.writer.lines()
    }
}

/// One answerer call running on its own thread (the bridge blocks on the
/// client response).
struct AnswerTask {
    rx: Receiver<Result<Vec<u8>, String>>,
    handle: Option<JoinHandle<()>>,
}

fn spawn_answer(server: &Arc<Server>, question: bool, payload: &Value) -> AnswerTask {
    let server = Arc::clone(server);
    let bytes = serde_json::to_vec(payload).expect("payload encode");
    let (tx, rx) = channel();
    let handle = std::thread::spawn(move || {
        let reply = if question {
            server.answer_question(&bytes)
        } else {
            server.answer_approval(&bytes)
        };
        let _ = tx.send(reply);
    });
    AnswerTask {
        rx,
        handle: Some(handle),
    }
}

impl AnswerTask {
    fn wait(mut self) -> Value {
        let reply = self
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the answerer replied within the timeout");
        let bytes = reply.expect("the answerer returned a reply document");
        let value: Value = serde_json::from_slice(&bytes).expect("reply JSON");
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        value
    }
}

fn approval_payload() -> Value {
    json!({
        "agent": "sess",
        "tool_name": "bash",
        "call_id": "call-1",
        "reason": "write outside workspace"
    })
}

fn questions_payload() -> Value {
    json!([{
        "id": "format",
        "question": "Which format?",
        "options": [{ "label": "CSV" }, { "label": "JSON" }]
    }])
}

fn question_payload(agent: Option<&str>) -> Value {
    let mut payload = json!({ "questions": questions_payload() });
    if let Some(agent) = agent {
        payload["agent"] = json!(agent);
    }
    payload
}

#[test]
fn approval_bridge_forwards_owned_sessions_and_maps_outcomes() {
    let mut harness = Harness::start_default();
    harness.initialize(true, true);
    harness.create_session("sess");

    for outcome in ["allowed-once", "rejected", "cancelled"] {
        let task = spawn_answer(&harness.server, false, &approval_payload());
        let (id, params) = harness.next_outbound("approval/request");
        assert_eq!(
            params,
            json!({
                "sessionId": "sess",
                "toolName": "bash",
                "callId": "call-1",
                "reason": "write outside workspace"
            })
        );
        harness.send_result(&id, &json!({ "outcome": outcome }));
        assert_eq!(task.wait(), json!({ "answer": outcome }));
    }

    // Absent optionals (fr null or missing) are omitted from the request.
    let task = spawn_answer(
        &harness.server,
        false,
        &json!({ "agent": "sess", "tool_name": "bash", "call_id": null, "reason": null }),
    );
    let (id, params) = harness.next_outbound("approval/request");
    assert_eq!(params, json!({ "sessionId": "sess", "toolName": "bash" }));
    harness.send_result(&id, &json!({ "outcome": "allowed-once" }));
    assert_eq!(task.wait(), json!({ "answer": "allowed-once" }));
    let _ = harness.finish();
}

#[test]
fn approval_bridge_fails_closed_for_invalid_and_broken_transports() {
    let mut harness = Harness::start_default();
    harness.initialize(true, false);
    harness.create_session("sess");

    for invalid in [
        json!(null),
        json!({}),
        json!({ "outcome": "allow-always" }),
        json!({ "outcome": true }),
        json!({ "outcome": "unavailable" }),
    ] {
        let task = spawn_answer(&harness.server, false, &approval_payload());
        let (id, _) = harness.next_outbound("approval/request");
        harness.send_result(&id, &invalid);
        assert_eq!(task.wait(), json!({ "answer": "unavailable" }));
    }

    let task = spawn_answer(&harness.server, false, &approval_payload());
    let (id, _) = harness.next_outbound("approval/request");
    harness.send_error(&id, -32_603, "no decision");
    assert_eq!(task.wait(), json!({ "answer": "unavailable" }));

    // A closed connection settles the pending write as a transport failure
    // and still fails closed without asking the client.
    let task = spawn_answer(&harness.server, false, &approval_payload());
    let (id, _) = harness.next_outbound("approval/request");
    harness.server.connection().close();
    harness.send_error(&id, -32_603, "late");
    assert_eq!(task.wait(), json!({ "answer": "unavailable" }));
    let _ = harness.finish();
}

#[test]
fn approval_bridge_delegates_and_classifies_ownership_errors() {
    // Disabled initialize: delegate without asking the client.
    let mut disabled = Harness::start_default();
    disabled.initialize(false, false);
    disabled.create_session("sess");
    let reply = disabled
        .server
        .answer_approval(&serde_json::to_vec(&approval_payload()).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "answer": "delegate" }));
    disabled.assert_no_pending_frame();
    let _ = disabled.finish();

    let handler = |service: &str, method: u32, payload: &Value| {
        if let Some(reply) = defaults(service, method, payload) {
            return reply;
        }
        Ok(json!({}))
    };
    let mut harness = Harness::start(handler);
    harness.initialize(true, false);
    harness.create_session("sess");
    harness.create_session("root");

    // Foreign session: live but not owned by this server -> delegate.
    let foreign = json!({ "agent": "foreign", "tool_name": "bash" });
    let reply = harness
        .server
        .answer_approval(&serde_json::to_vec(&foreign).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "answer": "delegate" }));
    harness.assert_no_pending_frame();

    // UNAUTHORIZED root lookup -> delegate; other root errors -> unavailable.
    let unauth = json!({ "agent": "child-unauth", "tool_name": "bash" });
    let reply = harness
        .server
        .answer_approval(&serde_json::to_vec(&unauth).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "answer": "delegate" }));
    let broken = json!({ "agent": "child-broken", "tool_name": "bash" });
    let reply = harness
        .server
        .answer_approval(&serde_json::to_vec(&broken).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "answer": "unavailable" }));
    harness.assert_no_pending_frame();

    // A managed descendant of an owned root is claimed.
    let child = json!({ "agent": "child", "tool_name": "bash" });
    let task = spawn_answer(&harness.server, false, &child);
    let (id, params) = harness.next_outbound("approval/request");
    assert_eq!(params, json!({ "sessionId": "child", "toolName": "bash" }));
    harness.send_result(&id, &json!({ "outcome": "rejected" }));
    assert_eq!(task.wait(), json!({ "answer": "rejected" }));

    // After the SDK session disposes, an externally re-created live Agent
    // with the same id is not owned (the stale record never claims it).
    harness.server.observe_session_disposed("sess");
    let stale = json!({ "agent": "sess", "tool_name": "bash" });
    let reply = harness
        .server
        .answer_approval(&serde_json::to_vec(&stale).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "answer": "delegate" }));
    harness.assert_no_pending_frame();
    let _ = harness.finish();
}

#[test]
fn question_bridge_forwards_questions_and_validates_host_answers() {
    let mut harness = Harness::start_default();
    harness.initialize(false, true);
    harness.create_session("sess");

    let payload = question_payload(Some("sess"));
    let task = spawn_answer(&harness.server, true, &payload);
    let (id, params) = harness.next_outbound("user-question/ask");
    assert_eq!(params["sessionId"], json!("sess"));
    assert_eq!(params["questions"], questions_payload());
    assert!(
        params["requestId"]
            .as_str()
            .is_some_and(|request| !request.is_empty()),
        "{params}"
    );
    harness.send_result(
        &id,
        &json!({
            "answers": [{
                "id": "format",
                "selected": ["CSV"],
                "custom": "include a header",
                "extra": "dropped"
            }]
        }),
    );
    assert_eq!(
        task.wait(),
        json!({
            "answers": [{
                "id": "format",
                "selected": ["CSV"],
                "custom": "include a header"
            }]
        })
    );

    // A valid answer without custom omits the custom key.
    let task = spawn_answer(&harness.server, true, &payload);
    let (id, _) = harness.next_outbound("user-question/ask");
    harness.send_result(
        &id,
        &json!({ "answers": [{ "id": "format", "selected": ["JSON"] }] }),
    );
    assert_eq!(
        task.wait(),
        json!({ "answers": [{ "id": "format", "selected": ["JSON"] }] })
    );

    // Explicit dismissal maps to ASK_CANCELLED with no cancellation notice.
    let task = spawn_answer(&harness.server, true, &payload);
    let (id, _) = harness.next_outbound("user-question/ask");
    harness.send_result(&id, &json!({ "cancelled": true }));
    assert_eq!(
        task.wait(),
        json!({
            "error": {
                "code": "ASK_CANCELLED",
                "message": DISMISSED_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    harness.assert_no_pending_frame();

    for invalid in [
        json!(null),
        json!(42),
        json!({}),
        json!({ "answers": false }),
        json!({ "answers": [null] }),
        json!({ "answers": ["wrong"] }),
        json!({ "answers": [{ "selected": [] }] }),
        json!({ "answers": [{ "id": 42, "selected": [] }] }),
        json!({ "answers": [{ "id": "format" }] }),
        json!({ "answers": [{ "id": "format", "selected": false }] }),
        json!({ "answers": [] }),
        json!({ "answers": [{ "id": "wrong", "selected": [] }] }),
        json!({
            "answers": [
                { "id": "format", "selected": [] },
                { "id": "format", "selected": [] }
            ]
        }),
        json!({ "answers": [{ "id": "format", "selected": [1] }] }),
        json!({ "answers": [{ "id": "format", "selected": [], "custom": false }] }),
        json!({ "cancelled": false }),
        json!({ "cancelled": true, "answers": [] }),
    ] {
        let task = spawn_answer(&harness.server, true, &payload);
        let (id, _) = harness.next_outbound("user-question/ask");
        harness.send_result(&id, &invalid);
        assert_eq!(
            task.wait(),
            json!({
                "error": {
                    "code": "BAD_ANSWER",
                    "message": BAD_ANSWER_MESSAGE,
                    "name": "UserQuestionError"
                }
            })
        );
    }
    let _ = harness.finish();
}

#[test]
fn question_bridge_maps_errors_and_emits_cancellation() {
    let mut harness = Harness::start_default();
    harness.initialize(false, true);
    harness.create_session("sess");
    let payload = question_payload(Some("sess"));

    let task = spawn_answer(&harness.server, true, &payload);
    let (id, _) = harness.next_outbound("user-question/ask");
    harness.send_error(&id, -32_603, "host disconnected");
    assert_eq!(
        task.wait(),
        json!({
            "error": {
                "code": "PROVIDER_ERROR",
                "message": QUESTION_PROVIDER_ERROR_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    harness.assert_no_pending_frame();

    // Session disposal cancels the pending question, emits the notice,
    // and settles ASK_ABORTED.
    let task = spawn_answer(&harness.server, true, &payload);
    let (_, params) = harness.next_outbound("user-question/ask");
    let request_id = params["requestId"].clone();
    harness.server.observe_session_disposed("sess");
    assert_eq!(
        task.wait(),
        json!({
            "error": {
                "code": "ASK_ABORTED",
                "message": QUESTION_CANCELLED_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    let notice = harness.next_written();
    assert_eq!(notice["method"], json!("user-question.cancelled"));
    assert_eq!(
        notice["params"],
        json!({ "requestId": request_id, "sessionId": "sess" })
    );

    let _ = harness.finish();

    // Server shutdown cancels a pending question the same way.
    let mut harness = Harness::start_default();
    harness.initialize(false, true);
    harness.create_session("sess");
    let task = spawn_answer(&harness.server, true, &payload);
    let (_, params) = harness.next_outbound("user-question/ask");
    let request_id = params["requestId"].clone();
    harness.send_frame(&json!({
        "jsonrpc": "2.0", "id": "shut", "method": "shutdown", "params": {}
    }));
    let notice = harness.next_written();
    assert_eq!(
        notice["method"],
        json!("user-question.cancelled"),
        "{notice}"
    );
    assert_eq!(
        notice["params"],
        json!({ "requestId": request_id, "sessionId": "sess" })
    );
    let response = harness.next_written();
    assert_eq!(response["id"], json!("shut"));
    assert_eq!(response["result"], json!({}));
    assert_eq!(
        task.wait(),
        json!({
            "error": {
                "code": "ASK_ABORTED",
                "message": QUESTION_CANCELLED_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    let _ = harness.finish();

    // A closed transport maps to PROVIDER_ERROR with no notice.
    let mut closed = Harness::start_default();
    closed.initialize(false, true);
    closed.create_session("sess");
    closed.server.connection().close();
    let reply = closed
        .server
        .answer_question(&serde_json::to_vec(&payload).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(
        value,
        json!({
            "error": {
                "code": "PROVIDER_ERROR",
                "message": QUESTION_PROVIDER_ERROR_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    let _ = closed.finish();
}

#[test]
fn question_bridge_delegates_for_foreign_and_disabled_hosts() {
    let mut disabled = Harness::start_default();
    disabled.initialize(false, false);
    disabled.create_session("sess");
    let reply = disabled
        .server
        .answer_question(&serde_json::to_vec(&question_payload(Some("sess"))).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "delegate": true }));
    disabled.assert_no_pending_frame();
    let _ = disabled.finish();

    let mut harness = Harness::start_default();
    harness.initialize(false, true);
    harness.create_session("root");

    for delegate_payload in [
        question_payload(None),
        question_payload(Some("foreign")),
        question_payload(Some("child-unauth")),
    ] {
        let reply = harness
            .server
            .answer_question(&serde_json::to_vec(&delegate_payload).expect("encode"))
            .expect("reply");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value, json!({ "delegate": true }));
    }
    harness.assert_no_pending_frame();

    let broken = question_payload(Some("child-broken"));
    let reply = harness
        .server
        .answer_question(&serde_json::to_vec(&broken).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(
        value,
        json!({
            "error": {
                "code": "PROVIDER_ERROR",
                "message": "root lookup failed",
                "name": "UserQuestionError"
            }
        })
    );

    let child = question_payload(Some("child"));
    let task = spawn_answer(&harness.server, true, &child);
    let (id, params) = harness.next_outbound("user-question/ask");
    assert_eq!(params["sessionId"], json!("child"));
    harness.send_result(
        &id,
        &json!({ "answers": [{ "id": "format", "selected": ["CSV"] }] }),
    );
    assert_eq!(
        task.wait(),
        json!({ "answers": [{ "id": "format", "selected": ["CSV"] }] })
    );
    let _ = harness.finish();
}

#[test]
fn pending_answerer_requests_settle_on_shutdown_and_disposal() {
    // Session disposal: approval settles cancelled, question ASK_ABORTED
    // with its cancellation notice.
    let mut harness = Harness::start_default();
    harness.initialize(true, true);
    harness.create_session("sess");
    let approval = spawn_answer(&harness.server, false, &approval_payload());
    let question = spawn_answer(&harness.server, true, &question_payload(Some("sess")));
    let mut kinds = Vec::new();
    let mut question_request = Value::Null;
    for _ in 0..2 {
        let frame = harness.next_written();
        kinds.push(frame["method"].as_str().unwrap_or_default().to_owned());
        if frame["method"] == json!("user-question/ask") {
            question_request = frame["params"]["requestId"].clone();
        }
    }
    kinds.sort();
    assert_eq!(kinds, vec!["approval/request", "user-question/ask"]);
    harness.server.observe_session_disposed("sess");
    assert_eq!(approval.wait(), json!({ "answer": "cancelled" }));
    assert_eq!(
        question.wait(),
        json!({
            "error": {
                "code": "ASK_ABORTED",
                "message": QUESTION_CANCELLED_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    let notice = harness.next_written();
    assert_eq!(notice["method"], json!("user-question.cancelled"));
    assert_eq!(
        notice["params"],
        json!({ "requestId": question_request, "sessionId": "sess" })
    );
    let _ = harness.finish();

    // Shutdown: approval settles unavailable, question ASK_ABORTED with
    // its cancellation notice.
    let mut harness = Harness::start_default();
    harness.initialize(true, true);
    harness.create_session("sess");
    let approval = spawn_answer(&harness.server, false, &approval_payload());
    let question = spawn_answer(&harness.server, true, &question_payload(Some("sess")));
    let mut question_request = Value::Null;
    for _ in 0..2 {
        let frame = harness.next_written();
        if frame["method"] == json!("user-question/ask") {
            question_request = frame["params"]["requestId"].clone();
        }
    }
    harness.send_frame(&json!({
        "jsonrpc": "2.0", "id": "shut", "method": "shutdown", "params": {}
    }));
    let mut frames = Vec::new();
    for _ in 0..2 {
        frames.push(harness.next_written());
    }
    assert!(frames.iter().any(|frame| {
        frame["method"] == json!("user-question.cancelled")
            && frame["params"]["requestId"] == question_request
            && frame["params"]["sessionId"] == json!("sess")
    }));
    assert!(
        frames
            .iter()
            .any(|frame| { frame["id"] == json!("shut") && frame.get("error").is_none() })
    );
    assert_eq!(approval.wait(), json!({ "answer": "unavailable" }));
    assert_eq!(
        question.wait(),
        json!({
            "error": {
                "code": "ASK_ABORTED",
                "message": QUESTION_CANCELLED_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    let _ = harness.finish();
}

#[test]
fn outbound_requests_do_not_write_after_disposal_or_shutdown() {
    let mut harness = Harness::start_default();
    harness.initialize(true, true);
    harness.create_session("sess");
    harness.server.observe_session_disposed("sess");
    let reply = harness
        .server
        .answer_approval(&serde_json::to_vec(&approval_payload()).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "answer": "delegate" }));
    harness.assert_no_pending_frame();
    let _ = harness.finish();

    let mut harness = Harness::start_default();
    harness.initialize(true, true);
    harness.create_session("sess");
    harness.server.shutdown().expect("shutdown");
    let reply = harness
        .server
        .answer_question(&serde_json::to_vec(&question_payload(Some("sess"))).expect("encode"))
        .expect("reply");
    let value: Value = serde_json::from_slice(&reply).expect("JSON");
    assert_eq!(value, json!({ "delegate": true }));
    harness.assert_no_pending_frame();
    let _ = harness.finish();
}

#[test]
fn begin_poll_and_cancel_handshake_settle_pending_requests() {
    let mut harness = Harness::start_default();
    harness.initialize(true, true);
    harness.create_session("sess");

    // Approval: begin parks on the outbound request, poll reports pending,
    // and the client result settles the poll with the answer.
    let begun = harness
        .server
        .begin_answer(
            fr_wire::sdk::ANSWER_KIND_APPROVAL,
            &json!({
                "agent": "sess",
                "tool_name": "bash",
                "call_id": "call-1",
                "token": 99_u64,
                "reason": "write outside workspace"
            }),
        )
        .expect("begin");
    let request_id = begun["pending"].as_u64().expect("pending id");
    assert_eq!(begun["token"], json!(99));
    let (id, _) = harness.next_outbound("approval/request");
    assert_eq!(
        harness
            .server
            .poll_answer(request_id)
            .expect("pending poll"),
        json!({ "pending": true })
    );
    harness.send_result(&id, &json!({ "outcome": "allowed-once" }));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let reply = loop {
        let polled = harness.server.poll_answer(request_id).expect("poll");
        if let Some(reply) = polled.get("reply") {
            break reply.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "approval poll did not settle"
        );
        let _ = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(2));
    };
    assert_eq!(reply, json!({ "answer": "allowed-once" }));

    // Tool abort: cancel with the tool cause wakes the poll as cancelled
    // (no user-question notice for an approval ask).
    let begun = harness
        .server
        .begin_answer(
            fr_wire::sdk::ANSWER_KIND_APPROVAL,
            &json!({ "agent": "sess", "tool_name": "bash", "token": 7_u64 }),
        )
        .expect("begin");
    let request_id = begun["pending"].as_u64().expect("pending id");
    let _ = harness.next_outbound("approval/request");
    harness
        .server
        .cancel_answer(request_id, fr_wire::sdk::CANCEL_CAUSE_TOOL)
        .expect("cancel");
    let reply = loop {
        let polled = harness.server.poll_answer(request_id).expect("poll");
        if let Some(reply) = polled.get("reply") {
            break reply.clone();
        }
    };
    assert_eq!(reply, json!({ "answer": "cancelled" }));

    // Question abort: cancel with the tool cause settles ASK_ABORTED and
    // writes the `user-question.cancelled` notice with the request id.
    let begun = harness
        .server
        .begin_answer(
            fr_wire::sdk::ANSWER_KIND_QUESTION,
            &question_payload(Some("sess")),
        )
        .expect("begin");
    let request_id = begun["pending"].as_u64().expect("pending id");
    let (_, params) = harness.next_outbound("user-question/ask");
    let question_request = params["requestId"].clone();
    harness
        .server
        .cancel_answer(request_id, fr_wire::sdk::CANCEL_CAUSE_TOOL)
        .expect("cancel");
    let reply = loop {
        let polled = harness.server.poll_answer(request_id).expect("poll");
        if let Some(reply) = polled.get("reply") {
            break reply.clone();
        }
    };
    assert_eq!(
        reply,
        json!({
            "error": {
                "code": "ASK_ABORTED",
                "message": QUESTION_CANCELLED_MESSAGE,
                "name": "UserQuestionError"
            }
        })
    );
    let notice = harness.next_written();
    assert_eq!(notice["method"], json!("user-question.cancelled"));
    assert_eq!(
        notice["params"],
        json!({ "requestId": question_request, "sessionId": "sess" })
    );
    let _ = harness.finish();
}
