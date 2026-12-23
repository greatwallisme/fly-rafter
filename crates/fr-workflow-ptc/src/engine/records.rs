// Rust guideline compliant 2026-12-23
//! Durable observation records, progress events and their validation.

use std::sync::atomic::{AtomicBool, Ordering};

use fr_wire::services::{jobs, session_persistence, workflow as workflow_wire};
use fr_workflow::{WorkflowAgentEndInfo, WorkflowAgentInfo};
use serde_json::{Value, json};

use super::run::agent_call_prompt;
use super::{Engine, Run};

/// Per-run durable record state.
#[derive(Debug)]
pub(super) struct RecordState {
    pub(super) session_id: String,
    pub(super) enabled: AtomicBool,
}

/// Background job mirror state.
#[derive(Debug)]
pub(super) struct BackgroundState {
    pub(super) job_id: String,
    pub(super) max_result_chars: usize,
}

impl Run {
    pub(super) fn append_record(&self, engine: &Engine, event_type: &str, data: &Value) {
        let Some(record) = &self.record else {
            return;
        };
        if !record.enabled.load(Ordering::Acquire) {
            return;
        }
        let payload = json!({
            "id": record.session_id,
            "type": event_type,
            "data": data,
        });
        if let Err(error) = engine.outbound.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &payload,
        ) {
            record.enabled.store(false, Ordering::Release);
            eprintln!(
                "tool-workflow: disabled durable record after {event_type} append failed: {error}"
            );
        }
    }

    pub(super) fn mirror_append(&self, engine: &Engine, text: &str) {
        let Some(background) = &self.background else {
            return;
        };
        let _ = engine.outbound.require_json(
            jobs::SERVICE_NAME,
            jobs::METHOD_APPEND,
            &json!({
                "jobId": background.job_id,
                "text": text,
                "channel": "log",
            }),
        );
    }

    pub(super) fn mirror_progress(&self, engine: &Engine, line: &str) {
        let Some(background) = &self.background else {
            return;
        };
        let _ = engine.outbound.require_json(
            jobs::SERVICE_NAME,
            jobs::METHOD_PROGRESS,
            &json!({ "jobId": background.job_id, "line": line }),
        );
    }
}

/// One validated progress event.
#[derive(Debug)]
pub(super) enum ProgressEvent {
    Phase(String),
    Log(String),
    AgentStart(WorkflowAgentInfo),
    AgentEnd(WorkflowAgentEndInfo),
}

pub(super) fn optional_text(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("workflow {key} must be a string")),
    }
}

pub(super) fn validate_progress(value: &Value) -> Result<ProgressEvent, String> {
    let Some(event) = value.as_object() else {
        return Err("workflow binding requires an object".to_owned());
    };
    match event.get("type").and_then(Value::as_str) {
        Some("phase") => {
            let title = event
                .get("title")
                .and_then(Value::as_str)
                .ok_or_else(|| "workflow phase must be a string".to_owned())?;
            Ok(ProgressEvent::Phase(title.to_owned()))
        }
        Some("log") => {
            let message = event
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(|| "workflow log must be a string".to_owned())?;
            Ok(ProgressEvent::Log(message.to_owned()))
        }
        Some("agent-start") => {
            let info = validate_agent_info(event.get("info"), false)?;
            let WorkflowAgentEndOrInfo::Start(info) = info else {
                unreachable!("non-end validation returns start info");
            };
            Ok(ProgressEvent::AgentStart(info.into_info()))
        }
        Some("agent-end") => {
            let info = validate_agent_info(event.get("info"), true)?;
            let WorkflowAgentEndOrInfo::End(info) = info else {
                unreachable!("end validation returns end info");
            };
            Ok(ProgressEvent::AgentEnd(info.into_end()))
        }
        _ => Err("invalid workflow progress event".to_owned()),
    }
}

enum WorkflowAgentEndOrInfo {
    Start(AgentInfoFields),
    End(AgentEndFields),
}

struct AgentInfoFields {
    seq: u64,
    label: String,
    phase: Option<String>,
    child_id: String,
}

impl AgentInfoFields {
    fn into_info(self) -> WorkflowAgentInfo {
        WorkflowAgentInfo {
            seq: self.seq,
            label: self.label,
            phase: self.phase,
            child_id: self.child_id,
        }
    }
}

struct AgentEndFields {
    seq: u64,
    label: String,
    phase: Option<String>,
    child_id: String,
    outcome: String,
}

impl AgentEndFields {
    fn into_end(self) -> WorkflowAgentEndInfo {
        WorkflowAgentEndInfo {
            seq: self.seq,
            label: self.label,
            phase: self.phase,
            child_id: self.child_id,
            outcome: self.outcome,
        }
    }
}

fn validate_agent_info(value: Option<&Value>, end: bool) -> Result<WorkflowAgentEndOrInfo, String> {
    let Some(info) = value.and_then(Value::as_object) else {
        return Err("workflow binding requires an object".to_owned());
    };
    let seq = info
        .get("seq")
        .and_then(Value::as_u64)
        .filter(|seq| *seq >= 1 && *seq <= 9_007_199_254_740_991)
        .ok_or_else(|| "workflow agent sequence must be a positive integer".to_owned())?;
    let label = info
        .get("label")
        .and_then(Value::as_str)
        .ok_or_else(|| "workflow agent label must be a string".to_owned())?
        .to_owned();
    let child_id = info
        .get("childId")
        .and_then(Value::as_str)
        .ok_or_else(|| "workflow child id must be a string".to_owned())?
        .to_owned();
    let phase = match info.get("phase") {
        None => None,
        Some(Value::String(phase)) => Some(phase.clone()),
        Some(_) => return Err("workflow agent phase must be a string".to_owned()),
    };
    if end {
        let outcome = match info.get("outcome").and_then(Value::as_str) {
            Some(word @ ("completed" | "failed" | "cancelled")) => word.to_owned(),
            _ => return Err("invalid workflow agent outcome".to_owned()),
        };
        Ok(WorkflowAgentEndOrInfo::End(AgentEndFields {
            seq,
            label,
            phase,
            child_id,
            outcome,
        }))
    } else {
        Ok(WorkflowAgentEndOrInfo::Start(AgentInfoFields {
            seq,
            label,
            phase,
            child_id,
        }))
    }
}

impl Engine {
    #[expect(
        clippy::too_many_lines,
        reason = "one ordered match covers progress event shapes and observation records"
    )]
    pub(super) fn apply_progress(&self, run: &Run, event: ProgressEvent) {
        match event {
            ProgressEvent::Phase(title) => {
                self.outbound.emit(
                    workflow_wire::EVENT_PHASE,
                    &json!({ "info": run.info, "title": title }),
                );
                let index = run
                    .meta
                    .phases
                    .as_ref()
                    .and_then(|phases| {
                        phases
                            .iter()
                            .position(|phase| phase.title == title)
                            .map(|index| index + 1)
                    })
                    .and_then(|index| u64::try_from(index).ok());
                let mut record = json!({ "runId": run.id, "title": title });
                if let Some(index) = index {
                    record["index"] = Value::from(index);
                }
                run.append_record(self, workflow_wire::OBS_PHASE, &record);
                run.mirror_progress(self, &title);
                run.mirror_append(self, &format!("▸ {title}\n"));
            }
            ProgressEvent::Log(message) => {
                self.outbound.emit(
                    workflow_wire::EVENT_LOG,
                    &json!({ "info": run.info, "message": message }),
                );
                run.mirror_append(self, &format!("{message}\n"));
            }
            ProgressEvent::AgentStart(info) => {
                run.live_agents
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(info.seq, info.clone());
                {
                    let mut calls = run
                        .calls
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(call) = calls
                        .values_mut()
                        .find(|call| call.child_id == info.child_id)
                    {
                        call.seq = Some(info.seq);
                    }
                }
                run.attempts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .entry(info.seq)
                    .or_insert(1);
                self.outbound.emit(
                    workflow_wire::EVENT_AGENT_START,
                    &json!({ "info": run.info, "agent": info }),
                );
                let mut data = json!({
                    "runId": run.id,
                    "seq": info.seq,
                    "label": info.label,
                    "childId": info.child_id,
                });
                if let Some(phase) = &info.phase {
                    data["phase"] = Value::String(phase.clone());
                }
                run.append_record(self, workflow_wire::RECORD_AGENT_START, &data);
                let prompt = {
                    let calls = run
                        .calls
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    calls
                        .values()
                        .find(|call| call.child_id == info.child_id)
                        .and_then(|call| agent_call_prompt(&call.start_request))
                };
                let mut obs = json!({
                    "runId": run.id,
                    "seq": info.seq,
                    "attempt": 1,
                    "label": info.label,
                    "childId": info.child_id,
                });
                if let Some(phase) = &info.phase {
                    obs["phase"] = Value::String(phase.clone());
                }
                if let Some(prompt) = prompt {
                    obs["prompt"] = Value::String(prompt);
                }
                run.append_record(self, workflow_wire::OBS_AGENT, &obs);
                run.mirror_append(
                    self,
                    &format!("agent #{} {} started\n", info.seq, info.label),
                );
            }
            ProgressEvent::AgentEnd(info) => {
                let observed = run
                    .live_agents
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&info.seq);
                let Some(live_info) = observed else {
                    return;
                };
                let attempt = run
                    .attempts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&info.seq)
                    .copied()
                    .unwrap_or(1);
                let stopped = {
                    let calls = run
                        .calls
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    calls
                        .values()
                        .find(|call| call.seq == Some(info.seq))
                        .is_some_and(|call| call.stopped)
                };
                self.outbound.emit(
                    workflow_wire::EVENT_AGENT_END,
                    &json!({ "info": run.info, "agent": info }),
                );
                run.append_record(
                    self,
                    workflow_wire::RECORD_AGENT_END,
                    &json!({ "runId": run.id, "seq": info.seq, "outcome": info.outcome }),
                );
                let mut obs = json!({
                    "runId": run.id,
                    "seq": info.seq,
                    "attempt": attempt,
                    "childId": live_info.child_id,
                    "outcome": info.outcome,
                });
                if stopped {
                    obs["reason"] = Value::String("operator".to_owned());
                }
                run.append_record(self, workflow_wire::OBS_AGENT_END, &obs);
                run.mirror_append(self, &format!("agent #{} {}\n", info.seq, info.outcome));
            }
        }
    }
}
