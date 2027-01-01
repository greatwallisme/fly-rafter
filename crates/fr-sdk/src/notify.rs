//! The notification bridge: the composition events mirror into
//! server-to-client frames over one plugin-owned worker thread.
//!
//! The `on_event` foreign entry only enqueues (no requires); the worker
//! consumes the queue strictly in order, so the wire order equals the
//! kernel dispatch order. Every processed job wakes every session
//! watcher afterwards (any event may settle a descendant), and the
//! write-before-publish discipline keeps the causal order: a
//! `session.event` frame is on the wire before its seq watermark joins
//! the mirror, so notifications a wait observed are always ahead of its
//! response.
//!
//! Edge derivations (PRD decision 49):
//! - `agent/status` → `session.status` (a flip is never turn output).
//! - `agent/error` → the record's live-failure latch (cured by a later
//!   committed terminal at or past the failure seq).
//! - `subagent/start` (local only, first per child) → `subagent.started`
//!   with the payload's `parent` field (the dsh created+header twin).
//! - `subagent/end` (local only) → `subagent.finished` with the dsh
//!   status mapping (`completed` → ok; `max-tokens` → ok only under
//!   `maxTokensAsSuccess`).
//! - `session/event` → forwarded verbatim, unfiltered (filtering is the
//!   client's job); unknown event types ride the envelope as-is.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use serde_json::{Value, json};

use crate::server::Server;
use crate::session::Failure;
use crate::wire;

/// One queued mirror job (the decoded `on_event` payload).
#[derive(Debug)]
pub enum Job {
    /// One committed session event (any session, any type).
    SessionEvent {
        /// The session the event committed to.
        session_id: String,
        /// The event envelope verbatim.
        event: Value,
    },
    /// One agent loop status flip.
    Status {
        /// The flipped session.
        session_id: String,
        /// The status word.
        status: String,
    },
    /// One driver-boundary failure.
    AgentError {
        /// The failing session.
        session_id: String,
        /// The failure document.
        error: Value,
        /// The failure's seq (the cure watermark).
        seq: u64,
    },
    /// One child run started (the subagent/start payload).
    SubagentStart(Value),
    /// One child run finished (the subagent/end payload).
    SubagentEnd(Value),
    /// One session was disposed (the `session/disposed` payload).
    SessionDisposed {
        /// The disposed session.
        session_id: String,
    },
    /// One process-local goal activation edge (`goal/activation-changed`).
    GoalActivation(Value),
    /// The goals provider activation ended (`goals/unavailable`).
    GoalsUnavailable,
    /// Acknowledge every job queued before this one (the query handler's
    /// synchronous-observation barrier).
    Barrier(std::sync::mpsc::Sender<()>),
}

/// Decodes one listened composition event into its job; an undecodable
/// payload is dropped (the composition never sends one).
#[must_use]
pub fn decode_job(listen_id: u32, payload: &[u8]) -> Option<Job> {
    let value: Value = serde_json::from_slice(payload).ok()?;
    match listen_id {
        wire::LISTEN_ID_SESSION_EVENT => {
            let session_id = value.get("sessionId")?.as_str()?.to_owned();
            let event = value.get("event")?.clone();
            Some(Job::SessionEvent { session_id, event })
        }
        wire::LISTEN_ID_STATUS => {
            let session_id = value.get("sessionId")?.as_str()?.to_owned();
            let status = value.get("status")?.as_str()?.to_owned();
            Some(Job::Status { session_id, status })
        }
        wire::LISTEN_ID_AGENT_ERROR => {
            let session_id = value.get("sessionId")?.as_str()?.to_owned();
            let error = value.get("error").cloned().unwrap_or(Value::Null);
            let seq = value.get("seq").and_then(Value::as_u64).unwrap_or(0);
            Some(Job::AgentError {
                session_id,
                error,
                seq,
            })
        }
        wire::LISTEN_ID_SUBAGENT_START => Some(Job::SubagentStart(value)),
        wire::LISTEN_ID_SUBAGENT_END => Some(Job::SubagentEnd(value)),
        wire::LISTEN_ID_SESSION_DISPOSED => {
            let session_id = value.get("sessionId")?.as_str()?.to_owned();
            Some(Job::SessionDisposed { session_id })
        }
        wire::LISTEN_ID_GOAL_ACTIVATION => Some(Job::GoalActivation(value)),
        wire::LISTEN_ID_GOALS_UNAVAILABLE => Some(Job::GoalsUnavailable),
        _ => None,
    }
}

/// The failure text carried by one `agent/error` payload (the dsh
/// thrown `Error`'s message; the fr payload's `error.message` field).
#[must_use]
pub fn failure_message(error: &Value) -> String {
    match error {
        Value::String(text) => text.clone(),
        Value::Object(_) => error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("agent boundary failure")
            .to_owned(),
        _ => "agent boundary failure".to_owned(),
    }
}

/// The dsh status mapping: `completed` is always ok, `max-tokens` is ok
/// only when the deployment maps max-token termination to success.
#[must_use]
pub fn success_status(stop_reason: &str, max_tokens_as_success: bool) -> &'static str {
    if stop_reason == "completed" {
        return "ok";
    }
    if stop_reason == "max-tokens" && max_tokens_as_success {
        return "ok";
    }
    "error"
}

/// Spawns the notify worker thread over the server and hands back the
/// join handle (teardown closes the job channel through the server's
/// shutdown face, then joins).
///
/// # Panics
///
/// Never; a spawn failure returns `None` (thread-exhaustion level; the
/// server keeps serving without notifications, which fail closed at the
/// enqueue face).
#[must_use]
pub fn spawn(server: Arc<Server>) -> Option<std::thread::JoinHandle<()>> {
    let (sender, receiver) = channel::<Job>();
    server.install_jobs(sender);
    std::thread::Builder::new()
        .name("fr-sdk:notify".to_owned())
        .spawn(move || worker_loop(&server, &receiver))
        .ok()
}

/// The worker loop: one job at a time, in order, then the global wake.
fn worker_loop(server: &Server, receiver: &Receiver<Job>) {
    while let Ok(job) = receiver.recv() {
        process_job(server, job);
        server.wake_all();
    }
}

/// Processes one mirror job.
fn process_job(server: &Server, job: Job) {
    match job {
        Job::SessionEvent { session_id, event } => {
            let seq = event.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let event_type = event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            // The frame is on the wire before the mirror learns the seq
            // (write-before-publish).
            server.connection().notify(
                wire::notifications::SESSION_EVENT,
                &json!({ "sessionId": session_id, "event": &event }),
            );
            if let Some(record) = server.record(&session_id) {
                record.mirror.apply_seq(seq);
                record.cure_failure(&event_type, seq);
            }
            server.observe_session_event(&session_id, &event);
        }
        Job::Status { session_id, status } => {
            server.connection().notify(
                wire::notifications::SESSION_STATUS,
                &json!({ "sessionId": session_id, "status": status }),
            );
            if let Some(record) = server.record(&session_id) {
                record.mirror.apply_status(&status);
            }
            server.observe_status(&session_id, &status);
        }
        Job::AgentError {
            session_id,
            error,
            seq,
        } => {
            if let Some(record) = server.record(&session_id) {
                record.note_failure(Failure {
                    message: failure_message(&error),
                    at_seq: seq,
                });
            }
            server.observe_agent_error(&session_id);
        }
        Job::SessionDisposed { session_id } => {
            server.observe_session_disposed(&session_id);
        }
        Job::GoalActivation(payload) => {
            server.observe_goal_activation(&payload);
        }
        Job::GoalsUnavailable => {
            server.observe_goal_unavailable();
        }
        Job::Barrier(ack) => {
            let _ = ack.send(());
        }
        Job::SubagentStart(payload) => {
            let started = server.note_subagent_start(&payload);
            if let Some(started) = started {
                server
                    .connection()
                    .notify(wire::notifications::SUBAGENT_STARTED, &started);
            }
        }
        Job::SubagentEnd(payload) => {
            let finished = finished_notification(server, &payload);
            if let Some(finished) = finished {
                server
                    .connection()
                    .notify(wire::notifications::SUBAGENT_FINISHED, &finished);
            }
        }
    }
}

/// Builds the `subagent.finished` payload from one `subagent/end` payload
/// (local children only; `None` skips the notification).
fn finished_notification(server: &Server, payload: &Value) -> Option<Value> {
    let id = payload.get("id").and_then(Value::as_str)?;
    let provider = payload.get("provider").and_then(Value::as_str)?;
    let parent = payload.get("parent").and_then(Value::as_str)?;
    if payload.get("local").and_then(Value::as_bool) != Some(true) {
        // The protocol reports only in-process child sessions; matching
        // ids or parent lineage alone never establishes locality.
        return None;
    }
    let stop_reason = payload
        .get("stopReason")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut finished = json!({
        "provider": provider,
        "agentId": id,
        "parentSessionId": parent,
        "childSessionId": id,
        "status": success_status(stop_reason, server.config().max_tokens_as_success),
        "stopReason": stop_reason,
    });
    if let Some(output) = payload.get("lastAssistantMessage")
        && !output.is_null()
    {
        finished["lastAssistantMessage"] = output.clone();
    }
    Some(finished)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Job, decode_job, failure_message, success_status};
    use serde_json::{Value, json};

    use crate::config::Config;
    use crate::engine::Connection;
    use crate::link::ScriptedLink;
    use crate::server::Server;
    use crate::wire;

    #[test]
    fn the_listen_ids_decode_into_their_jobs() {
        let session_event = serde_json::to_vec(&json!({
            "sessionId": "s", "event": { "type": "turn/end", "seq": 3 }
        }))
        .expect("payload");
        let Job::SessionEvent { session_id, event } =
            decode_job(wire::LISTEN_ID_SESSION_EVENT, &session_event).expect("job")
        else {
            panic!("session event job");
        };
        assert_eq!(session_id, "s");
        assert_eq!(event["type"], json!("turn/end"));

        let status =
            serde_json::to_vec(&json!({ "sessionId": "s", "status": "idle" })).expect("payload");
        let Job::Status { session_id, status } =
            decode_job(wire::LISTEN_ID_STATUS, &status).expect("job")
        else {
            panic!("status job");
        };
        assert_eq!(session_id, "s");
        assert_eq!(status, "idle");

        let error = serde_json::to_vec(&json!({
            "sessionId": "s", "error": { "message": "boom" }, "seq": 7
        }))
        .expect("payload");
        let Job::AgentError {
            session_id, seq, ..
        } = decode_job(wire::LISTEN_ID_AGENT_ERROR, &error).expect("job")
        else {
            panic!("error job");
        };
        assert_eq!(session_id, "s");
        assert_eq!(seq, 7);

        let start = serde_json::to_vec(&json!({
            "runId": "r", "provider": "spawn", "id": "c", "local": true, "parent": "p"
        }))
        .expect("payload");
        assert!(decode_job(wire::LISTEN_ID_SUBAGENT_START, &start).is_some());
        assert!(decode_job(wire::LISTEN_ID_SUBAGENT_END, &start).is_some());
        assert!(
            decode_job(99, &session_event).is_none(),
            "unknown listen id"
        );
        assert!(decode_job(wire::LISTEN_ID_STATUS, b"not json").is_none());
    }

    #[test]
    fn the_failure_message_reads_the_error_document() {
        assert_eq!(failure_message(&json!({ "message": "boom" })), "boom");
        assert_eq!(failure_message(&json!("plain")), "plain");
        assert_eq!(failure_message(&json!({})), "agent boundary failure");
        assert_eq!(failure_message(&Value::Null), "agent boundary failure");
    }

    #[test]
    fn the_status_mapping_follows_the_dsh_table() {
        assert_eq!(success_status("completed", false), "ok");
        assert_eq!(success_status("max-tokens", false), "error");
        assert_eq!(success_status("max-tokens", true), "ok");
        assert_eq!(success_status("cancelled", true), "error");
        assert_eq!(success_status("interrupted", true), "error");
    }

    #[test]
    fn the_started_edge_dedups_to_one_per_child_and_filters_local() {
        let server = Server::new(
            ScriptedLink::new(|_service, _method, _payload| Ok(json!({}))),
            Arc::new(Connection::new(Arc::new(crate::engine::StdioWriter))),
            &Config::default(),
        );
        let local = json!({ "runId": "r1", "provider": "spawn", "id": "c1", "local": true, "parent": "p1" });
        let first = server.note_subagent_start(&local).expect("first edge");
        assert_eq!(
            first,
            json!({ "parentSessionId": "p1", "childSessionId": "c1" })
        );
        let repeat = json!({ "runId": "r2", "provider": "spawn", "id": "c1", "local": true, "parent": "p1" });
        assert!(
            server.note_subagent_start(&repeat).is_none(),
            "the per-run edges dedup"
        );
        let external =
            json!({ "runId": "r3", "provider": "acp", "id": "c2", "local": false, "parent": "p1" });
        assert!(
            server.note_subagent_start(&external).is_none(),
            "non-local children never notify"
        );
    }

    #[test]
    fn the_finished_notification_maps_the_end_payload() {
        let server = Server::new(
            ScriptedLink::new(|_service, _method, _payload| Ok(json!({}))),
            Arc::new(Connection::new(Arc::new(crate::engine::StdioWriter))),
            &Config::default(),
        );
        let end = json!({
            "runId": "r", "provider": "spawn", "id": "c1", "local": true,
            "parent": "p1", "stopReason": "completed",
            "lastAssistantMessage": [{ "type": "text", "text": "done" }]
        });
        let finished = super::finished_notification(&server, &end).expect("finished");
        assert_eq!(finished["provider"], json!("spawn"));
        assert_eq!(finished["agentId"], json!("c1"));
        assert_eq!(finished["parentSessionId"], json!("p1"));
        assert_eq!(finished["childSessionId"], json!("c1"));
        assert_eq!(finished["status"], json!("ok"));
        assert_eq!(finished["stopReason"], json!("completed"));
        assert_eq!(
            finished["lastAssistantMessage"],
            json!([{ "type": "text", "text": "done" }])
        );

        // A non-local end never notifies.
        let external = json!({
            "runId": "r2", "provider": "acp", "id": "c2", "local": false,
            "parent": "p1", "stopReason": "completed"
        });
        assert!(super::finished_notification(&server, &external).is_none());

        // Max-tokens maps per the deployment key.
        let maxed = json!({
            "runId": "r3", "provider": "spawn", "id": "c3", "local": true,
            "parent": "p1", "stopReason": "max-tokens"
        });
        let finished = super::finished_notification(&server, &maxed).expect("finished");
        assert_eq!(
            finished["status"],
            json!("error"),
            "the schema default refuses"
        );
        assert!(
            finished.get("lastAssistantMessage").is_none(),
            "absent output omits the key"
        );
    }

    #[test]
    fn the_worker_forwards_status_and_events_verbatim() {
        let writer = crate::engine::RecordingWriter::new();
        let connection = Arc::new(crate::engine::Connection::new(
            Arc::clone(&writer) as Arc<dyn crate::engine::LineWriter>
        ));
        let server = Arc::new(Server::new(
            ScriptedLink::new(|_service, _method, _payload| Ok(json!({}))),
            Arc::clone(&connection),
            &Config::default(),
        ));
        let worker = super::spawn(Arc::clone(&server)).expect("the worker spawns");
        server.enqueue(Job::Status {
            session_id: "s".to_owned(),
            status: "running".to_owned(),
        });
        let event = json!({
            "type": "mystery/exotic", "seq": 4, "time": 7,
            "data": { "opaque": [1, 2] }, "ignorable": true
        });
        server.enqueue(Job::SessionEvent {
            session_id: "s".to_owned(),
            event,
        });
        // The worker drains the queue asynchronously; the frames land in
        // order on the recording writer.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while writer.lines().len() < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let lines = writer.lines();
        assert_eq!(lines.len(), 2, "both frames wrote: {lines:?}");
        assert_eq!(
            lines[0],
            r#"{"jsonrpc":"2.0","method":"session.status","params":{"sessionId":"s","status":"running"}}"#
        );
        // The unknown event type rides the envelope verbatim (the dsh
        // merge-extensible forward).
        let parsed: Value = serde_json::from_str(&lines[1]).expect("frame json");
        assert_eq!(parsed["method"], json!("session.event"));
        assert_eq!(parsed["params"]["event"]["type"], json!("mystery/exotic"));
        assert_eq!(parsed["params"]["event"]["seq"], json!(4));
        assert_eq!(parsed["params"]["event"]["data"]["opaque"], json!([1, 2]));
        let _ = worker;
    }
}
