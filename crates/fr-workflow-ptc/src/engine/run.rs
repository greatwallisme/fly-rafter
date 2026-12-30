// Rust guideline compliant 2026-12-23
//! Workflow run driving, cancellation, PTC guest execution and settlement.

use std::sync::atomic::Ordering;

use fr_wire::services::{
    jobs, ptc_runtime, subagents, workflow as workflow_wire, working_directory,
};
use fr_workflow::{
    WorkflowAgentEndInfo, WorkflowAgentInfo, WorkflowResult, WorkflowStopReason,
    parse_guest_result, render_result,
};
use serde_json::{Value, json};

use super::{ENGINE_POLL_INTERVAL, Engine, Run};

/// Cancels one run (first reason wins) and signals the PTC runtime.
pub(super) fn cancel_run(engine: &Engine, run: &Run, reason: &str) {
    let first = {
        let _paused = run
            .paused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut slot = run
            .cancel_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let first = if slot.is_none() {
            *slot = Some(reason.to_owned());
            run.cancelled.store(true, Ordering::Release);
            true
        } else {
            false
        };
        drop(slot);
        first
    };
    run.pause_cv.notify_all();
    if !first {
        return;
    }
    run.append_record(
        engine,
        workflow_wire::OBS_CONTROL,
        &json!({
            "runId": run.id,
            "action": "cancel",
            "detail": reason,
        }),
    );
    let ptc_id = run
        .ptc_run_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(ptc_id) = ptc_id {
        send_ptc_cancel(engine, run, &ptc_id, reason);
    }
}

pub(super) fn send_ptc_cancel(engine: &Engine, run: &Run, ptc_id: &str, reason: &str) {
    if run.ptc_cancel_sent.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Err(error) = engine.outbound.require_json(
        ptc_runtime::SERVICE_NAME,
        ptc_runtime::METHOD_CANCEL,
        &json!({ "run_id": ptc_id, "reason": reason }),
    ) {
        run.ptc_cancel_sent.store(false, Ordering::Release);
        if !run.ptc_cancel_reported.swap(true, Ordering::AcqRel) {
            eprintln!("fr: workflow-ptc: cancel request failed: {error}");
        }
    }
}

/// The run's driving thread: resolve the directory, start the PTC guest,
/// poll until settlement, then finalize cleanup/events/records/job.
pub(super) fn drive(engine: &Engine, run: &Run) {
    let outcome = execute_run(engine, run);
    // dsh's catch arm lets cancellation win over every runtime error before
    // settlement; keep that priority even when the failure happens before
    // the poll loop.
    let outcome = if run.is_cancelled() {
        cancelled_result_if_any(run).unwrap_or(outcome)
    } else {
        outcome
    };
    finalize(engine, run, outcome);
}

#[expect(
    clippy::too_many_lines,
    reason = "the run's directory/PTC/poll/result sequence reads as one drive flow"
)]
pub(super) fn execute_run(engine: &Engine, run: &Run) -> WorkflowResult {
    let cwd = match engine.outbound.require_json(
        working_directory::SERVICE_NAME,
        working_directory::METHOD_ENSURE,
        &json!({ "agent": run.parent }),
    ) {
        Ok(reply) => match reply.get("cwd").and_then(Value::as_str) {
            Some(cwd) => cwd.to_owned(),
            None => {
                return error_result(run, "working-directory reply lacks cwd");
            }
        },
        Err(error) => return error_result(run, error),
    };
    *run.cwd
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cwd.clone());
    if let Some(result) = cancelled_result_if_any(run) {
        return result;
    }
    if run.sandbox_mode.is_none() && run.policy_mode != "danger-full-access" {
        return error_result(
            run,
            format!(
                "workflow runtime cannot enforce the {} file policy",
                run.policy_mode
            ),
        );
    }
    let program = if run.program_format == "function-body" {
        engine.program.clone()
    } else {
        format!("await (async () => {{\n{}\n}})()", engine.program)
    };
    let start_request = json!({
        "runTag": run.id,
        "program": program,
        "bindings": [{
            "global": "workflowHost",
            "functions": {
                "begin": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_BEGIN,
                },
                "startChild": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_START_CHILD,
                },
                "childResult": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_CHILD_RESULT,
                    "wait": true,
                },
                "disposeChild": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_DISPOSE_CHILD,
                },
                "progress": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_PROGRESS,
                },
            },
        }],
        "cwd": cwd,
        "timeout_ms": Value::Null,
        "policy": {
            "mode": run.policy_mode,
            "workspace_root": run.policy_workspace_root,
            "session_id": run.policy_session_id,
        },
    });
    let started = match engine.outbound.require_json(
        ptc_runtime::SERVICE_NAME,
        ptc_runtime::METHOD_START,
        &start_request,
    ) {
        Ok(reply) => reply,
        Err(error) => return error_result(run, error),
    };
    let ptc_id = match started.get("run_id").and_then(Value::as_str) {
        Some(id) => id.to_owned(),
        None => return error_result(run, "ptcRuntime start reply lacks run_id"),
    };
    *run.ptc_run_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ptc_id.clone());
    let ptc_outcome = loop {
        if run.is_cancelled() {
            send_ptc_cancel(
                engine,
                run,
                &ptc_id,
                run.cancel_reason()
                    .as_deref()
                    .unwrap_or("workflow cancelled"),
            );
        }
        match engine.outbound.require_json(
            ptc_runtime::SERVICE_NAME,
            ptc_runtime::METHOD_POLL,
            &json!({ "run_id": ptc_id }),
        ) {
            Ok(reply) => match reply.get("status").and_then(Value::as_str) {
                Some("pending") => {}
                Some("done") => break reply.get("outcome").cloned().unwrap_or(Value::Null),
                _ => return error_result(run, "ptcRuntime poll reply is malformed"),
            },
            Err(error) => return error_result(run, error),
        }
        let _outcome = fr_timeout::WaitToken::new().wait_for(ENGINE_POLL_INTERVAL);
    };
    if let Some(result) = cancelled_result_if_any(run) {
        return result;
    }
    if let Some(error) = ptc_outcome.get("error").and_then(Value::as_object) {
        let kind = error
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return error_result(
            run,
            format!("workflow execution failed ({kind}): {message}"),
        );
    }
    let Some(value) = ptc_outcome.get("value") else {
        return error_result(
            run,
            "workflow execution failed (invalid-output): program produced no value",
        );
    };
    match parse_guest_result(value) {
        Ok(result) => result,
        Err(error) => error_result(run, error),
    }
}

pub(super) fn cancelled_result_if_any(run: &Run) -> Option<WorkflowResult> {
    let reason = run.cancel_reason()?;
    Some(WorkflowResult {
        value: Value::Null,
        stop_reason: WorkflowStopReason::Cancelled,
        error: Some(format!("workflow run cancelled: {reason}")),
        agents_started: run.started_count(),
    })
}

pub(super) fn error_result(run: &Run, error: impl Into<String>) -> WorkflowResult {
    WorkflowResult {
        value: Value::Null,
        stop_reason: WorkflowStopReason::Error,
        error: Some(error.into()),
        agents_started: run.started_count(),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "run settlement disposes children, records terminal agents, settles the job and releases the run"
)]
pub(super) fn finalize(engine: &Engine, run: &Run, result: WorkflowResult) {
    run.close_callbacks();
    let remaining: Vec<(u64, String)> = {
        let mut children = run
            .children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *children).into_iter().collect()
    };
    let mut children_to_dispose: Vec<String> =
        remaining.into_iter().map(|(_, child)| child).collect();
    children_to_dispose.extend(std::mem::take(
        &mut *run
            .retired_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    ));
    for child_id in children_to_dispose {
        if let Err(error) = engine.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_ACTIVATION_DISPOSE,
            &json!({ "childId": child_id }),
        ) {
            eprintln!("fr: workflow-ptc: child dispose failed: {error}");
        }
    }
    let live: Vec<WorkflowAgentInfo> = {
        let mut agents = run
            .live_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *agents).into_values().collect()
    };
    for info in live {
        let attempt = run
            .attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&info.seq)
            .copied()
            .unwrap_or(1);
        let end = WorkflowAgentEndInfo {
            seq: info.seq,
            label: info.label,
            phase: info.phase,
            child_id: info.child_id,
            outcome: "cancelled".to_owned(),
        };
        engine.outbound.emit(
            workflow_wire::EVENT_AGENT_END,
            &json!({ "info": run.info, "agent": end }),
        );
        run.append_record(
            engine,
            workflow_wire::RECORD_AGENT_END,
            &json!({ "runId": run.id, "seq": end.seq, "outcome": end.outcome }),
        );
        run.append_record(
            engine,
            workflow_wire::OBS_AGENT_END,
            &json!({
                "runId": run.id,
                "seq": end.seq,
                "attempt": attempt,
                "childId": end.child_id,
                "outcome": end.outcome,
            }),
        );
        run.mirror_append(engine, &format!("agent #{} {}\n", end.seq, end.outcome));
    }
    run.calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    engine.outbound.emit(
        workflow_wire::EVENT_END,
        &json!({ "info": run.info, "result": result.info() }),
    );
    run.append_record(
        engine,
        workflow_wire::RECORD_RUN_END,
        &json!({
            "runId": run.id,
            "stopReason": result.stop_reason.as_str(),
        }),
    );
    if let Some(background) = &run.background {
        let outcome = job_outcome(&result, &run.meta.name, background.max_result_chars);
        if let Err(error) = engine.outbound.require_json(
            jobs::SERVICE_NAME,
            jobs::METHOD_SETTLE,
            &json!({ "jobId": background.job_id, "outcome": outcome }),
        ) {
            eprintln!("fr: workflow-ptc: background job settle failed: {error}");
        }
    }
    *run.outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
    if run.background.is_some() || run.release_on_settle.load(Ordering::Acquire) {
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&run.id);
    }
}

/// Extracts the first prompt text block from a subagent start request.
pub(super) fn agent_call_prompt(start_request: &Value) -> Option<String> {
    start_request
        .get("prompt")
        .and_then(Value::as_array)
        .and_then(|blocks| blocks.first())
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

pub(super) fn job_outcome(result: &WorkflowResult, name: &str, max_result_chars: usize) -> Value {
    match result.stop_reason {
        WorkflowStopReason::Completed => {
            let count = result.agents_started;
            let agents = if count == 1 { "agent" } else { "agents" };
            json!({
                "status": "completed",
                "detail": format!("{count} {agents}"),
                "result": render_result(name, count, &result.value, max_result_chars),
            })
        }
        WorkflowStopReason::Cancelled => json!({ "status": "killed" }),
        WorkflowStopReason::Error => json!({
            "status": "failed",
            "detail": result.error.as_deref().unwrap_or("unknown error"),
        }),
    }
}
