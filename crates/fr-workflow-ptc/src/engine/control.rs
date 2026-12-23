// Rust guideline compliant 2026-12-23
//! Workflow engine operator controls (pause/resume, stop, restart).

use std::sync::Arc;

use fr_wire::services::{subagents, workflow as workflow_wire};
use serde_json::{Value, json};

use super::records::ProgressEvent;
use super::run::agent_call_prompt;
use super::{Engine, Run};

impl Engine {
    /// Resolves one active run from a request's `runId`.
    fn active_run(&self, request: &Value, action: &str) -> Result<Arc<Run>, String> {
        let run_id = request
            .get("runId")
            .and_then(Value::as_str)
            .filter(|run_id| !run_id.is_empty())
            .ok_or_else(|| format!("workflow {action} requires runId"))?;
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_id)
            .cloned()
            .ok_or_else(|| format!("workflow run {run_id} is not active"))
    }

    pub(super) fn pause_run(&self, request: &Value) -> Result<Value, String> {
        let run = self.active_run(request, "pause")?;
        let _callback = run.enter_callback()?;
        if run.is_cancelled() || run.is_settling() {
            return Err("workflow run has settled".to_owned());
        }
        let changed = {
            let _gate = run
                .progress_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if run.is_paused() {
                false
            } else {
                run.set_paused(true);
                true
            }
        };
        if changed {
            run.append_record(
                self,
                workflow_wire::OBS_CONTROL,
                &json!({ "runId": run.id, "action": "pause" }),
            );
        }
        Ok(json!({ "paused": true }))
    }

    pub(super) fn resume_run(&self, request: &Value) -> Result<Value, String> {
        let run = self.active_run(request, "resume")?;
        let _callback = run.enter_callback()?;
        if run.is_cancelled() || run.is_settling() {
            return Err("workflow run has settled".to_owned());
        }
        let _gate = run
            .progress_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if run.is_paused() {
            run.set_paused(false);
            run.append_record(
                self,
                workflow_wire::OBS_CONTROL,
                &json!({ "runId": run.id, "action": "resume" }),
            );
            let pending: Vec<ProgressEvent> = std::mem::take(
                &mut *run
                    .pending_progress
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            for event in pending {
                self.apply_progress(&run, event);
            }
        }
        Ok(json!({ "paused": false }))
    }

    pub(super) fn stop_agent(&self, request: &Value) -> Result<Value, String> {
        let run = self.active_run(request, "stop-agent")?;
        let _callback = run.enter_callback()?;
        let seq = request
            .get("seq")
            .and_then(Value::as_u64)
            .filter(|seq| *seq >= 1)
            .ok_or_else(|| "workflow stop-agent requires a positive seq".to_owned())?;
        if run.is_cancelled() || run.is_settling() {
            return Err("workflow run has settled".to_owned());
        }
        let child_id = {
            let mut calls = run
                .calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let call = calls
                .values_mut()
                .find(|call| call.seq == Some(seq))
                .ok_or_else(|| format!("workflow agent #{seq} is not active"))?;
            if call.result_delivered {
                return Err(format!(
                    "workflow agent #{seq} already delivered its result"
                ));
            }
            call.stopped = true;
            let child_id = call.child_id.clone();
            drop(calls);
            child_id
        };
        if let Err(error) = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_INTERRUPT,
            &json!({
                "targetSessionId": child_id,
                "authority": { "kind": "user", "parentSessionId": run.parent },
            }),
        ) {
            let mut calls = run
                .calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(call) = calls.values_mut().find(|call| call.seq == Some(seq)) {
                call.stopped = false;
            }
            drop(calls);
            return Err(error);
        }
        run.append_record(
            self,
            workflow_wire::OBS_CONTROL,
            &json!({ "runId": run.id, "action": "stop-agent", "seq": seq }),
        );
        Ok(json!({ "stopped": true }))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "restart swaps the child atomically and records both attempts plus the control edge"
    )]
    pub(super) fn restart_agent(&self, request: &Value) -> Result<Value, String> {
        let run = self.active_run(request, "restart-agent")?;
        let _callback = run.enter_callback()?;
        let seq = request
            .get("seq")
            .and_then(Value::as_u64)
            .filter(|seq| *seq >= 1)
            .ok_or_else(|| "workflow restart-agent requires a positive seq".to_owned())?;
        if run.is_cancelled() || run.is_settling() {
            return Err("workflow run has settled".to_owned());
        }
        if run.is_paused() {
            return Err("workflow run is paused; resume before restarting an agent".to_owned());
        }
        let mut calls = run
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some((&call_id, call)) = calls.iter_mut().find(|(_, call)| call.seq == Some(seq))
        else {
            return Err(format!("workflow agent #{seq} is not active"));
        };
        if call.result_delivered {
            return Err(format!(
                "workflow agent #{seq} already delivered its result"
            ));
        }
        let old_child = call.child_id.clone();
        let attempt = call.attempt + 1;
        let label = call.label.clone();
        let start_request = call.start_request.clone();
        let prompt = agent_call_prompt(&start_request);
        let reply = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_START,
            &json!({
                "provider": run.provider,
                "label": label,
                "delivery": "caller",
                "request": start_request,
            }),
        )?;
        let new_child = reply
            .get("childId")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagents start reply lacks childId".to_owned())?
            .to_owned();
        if let Err(error) = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_INTERRUPT,
            &json!({
                "targetSessionId": old_child,
                "authority": { "kind": "user", "parentSessionId": run.parent },
            }),
        ) {
            if let Err(dispose_error) = self.outbound.require_json(
                subagents::SERVICE_NAME,
                subagents::METHOD_ACTIVATION_DISPOSE,
                &json!({ "childId": new_child }),
            ) {
                eprintln!("fr: workflow-ptc: restart cleanup dispose failed: {dispose_error}");
                run.retired_children
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(new_child);
            }
            return Err(error);
        }
        call.child_id.clone_from(&new_child);
        call.attempt = attempt;
        call.result_delivered = false;
        call.stopped = false;
        drop(calls);
        run.children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(call_id, new_child.clone());
        run.retired_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(old_child.clone());
        run.attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(seq, attempt);
        let (display_label, phase) = {
            let mut live = run
                .live_agents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(info) = live.get_mut(&seq) {
                info.child_id.clone_from(&new_child);
                (info.label.clone(), info.phase.clone())
            } else {
                (format!("agent #{seq}"), None)
            }
        };
        run.append_record(
            self,
            workflow_wire::OBS_AGENT_END,
            &json!({
                "runId": run.id,
                "seq": seq,
                "attempt": attempt - 1,
                "childId": old_child,
                "outcome": "cancelled",
                "reason": "restarted",
            }),
        );
        let mut obs = json!({
            "runId": run.id,
            "seq": seq,
            "attempt": attempt,
            "label": display_label,
            "childId": new_child,
        });
        if let Some(phase) = phase {
            obs["phase"] = Value::String(phase);
        }
        if let Some(prompt) = prompt {
            obs["prompt"] = Value::String(prompt);
        }
        run.append_record(self, workflow_wire::OBS_AGENT, &obs);
        run.append_record(
            self,
            workflow_wire::OBS_CONTROL,
            &json!({
                "runId": run.id,
                "action": "restart-agent",
                "seq": seq,
                "attempt": attempt,
            }),
        );
        Ok(json!({ "childId": new_child, "attempt": attempt }))
    }
}
