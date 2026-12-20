use super::Model;
use serde_json::Value;
use std::collections::HashSet;

/// One workflow run folded from the kernel `workflow/*` events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    /// The run identity.
    pub id: String,
    /// The metadata name.
    pub name: String,
    /// Lifecycle status (`running` / `completed` / `cancelled` / `failed`).
    pub status: String,
    /// Start timestamp (epoch ms).
    pub started_ms: i64,
    /// End timestamp (epoch ms), when settled.
    pub ended_ms: Option<i64>,
    /// Current 1-based phase index.
    pub phase_index: Option<u64>,
    /// Declared phase count.
    pub phase_total: Option<u64>,
    /// Current phase title.
    pub phase_title: Option<String>,
    /// Number of agent calls started.
    pub agents_started: u32,
    /// Number of agent calls completed.
    pub agents_done: u32,
    /// Number of agent calls failed.
    pub agents_failed: u32,
    /// Number of agent calls currently live.
    pub agents_running: u32,
    /// Terminal error message, when failed.
    pub error: Option<String>,
    /// Recent log lines (newest 500 retained).
    pub log: Vec<String>,
    /// Agent start sequence numbers already folded (the durable record and
    /// kernel event both carry the same seq; dedup keeps them idempotent).
    pub(super) agent_start_seqs: HashSet<u64>,
    /// Agent end sequence numbers already folded.
    pub(super) agent_end_seqs: HashSet<u64>,
}

/// One open workflow-list/detail overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowOverlay {
    /// Highlighted run index in the rendered sorted list.
    pub selected: usize,
    /// The open detail view, when any.
    pub detail: Option<WorkflowDetailView>,
}

/// One open workflow detail view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowDetailView {
    /// The run identity shown by this detail overlay.
    pub run_id: String,
    /// The vertical scroll offset.
    pub scroll: u16,
}

/// Appends one workflow log line, keeping the newest 500 lines.
pub(super) fn push_workflow_log(log: &mut Vec<String>, line: String) {
    const MAX_WORKFLOW_LOG_LINES: usize = 500;
    if log.len() >= MAX_WORKFLOW_LOG_LINES {
        let drop_count = log.len() + 1 - MAX_WORKFLOW_LOG_LINES;
        log.drain(..drop_count);
    }
    log.push(line);
}

impl Model {
    /// Whether one workflow run id was recorded in this session's durable log.
    #[must_use]
    pub fn owns_workflow_run(&self, id: &str) -> bool {
        self.workflow_owned.contains(id)
    }
    pub(super) fn apply_workflow_record_start(
        &mut self,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let name = data
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        let run = self.ensure_workflow_run(id, name, at_ms);
        if !name.is_empty() {
            name.clone_into(&mut run.name);
        }
        if run.status == "unknown" {
            "running".clone_into(&mut run.status);
        }
    }
    pub(super) fn apply_workflow_record_end(
        &mut self,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let status = match data.get("stopReason").and_then(Value::as_str) {
            Some("completed") => "completed",
            Some("cancelled") => "cancelled",
            _ => "failed",
        };
        let run = self.ensure_workflow_run(id, id, at_ms);
        status.clone_into(&mut run.status);
        run.ended_ms = Some(at_ms);
        run.agents_running = 0;
    }
    pub(super) fn apply_workflow_record_agent_start(
        &mut self,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let seq = data.get("seq").and_then(Value::as_u64);
        let label = data.get("label").and_then(Value::as_str).unwrap_or("agent");
        let run = self.ensure_workflow_run(id, id, at_ms);
        if let Some(seq) = seq
            && !run.agent_start_seqs.insert(seq)
        {
            return;
        }
        run.agents_started = run.agents_started.saturating_add(1);
        if seq.is_none_or(|seq| !run.agent_end_seqs.contains(&seq)) {
            run.agents_running = run.agents_running.saturating_add(1);
        }
        push_workflow_log(
            &mut run.log,
            format!("agent #{} {label} started", seq.unwrap_or(0)),
        );
    }
    pub(super) fn apply_workflow_record_agent_end(
        &mut self,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let seq = data.get("seq").and_then(Value::as_u64);
        let outcome = data
            .get("outcome")
            .and_then(Value::as_str)
            .unwrap_or("completed");
        let run = self.ensure_workflow_run(id, id, at_ms);
        if let Some(seq) = seq
            && !run.agent_end_seqs.insert(seq)
        {
            return;
        }
        if seq.is_some_and(|seq| run.agent_start_seqs.contains(&seq)) {
            run.agents_running = run.agents_running.saturating_sub(1);
        }
        match outcome {
            "completed" => run.agents_done = run.agents_done.saturating_add(1),
            "failed" => run.agents_failed = run.agents_failed.saturating_add(1),
            _ => {}
        }
        push_workflow_log(
            &mut run.log,
            format!("agent #{} {outcome}", seq.unwrap_or(0)),
        );
    }
    /// Folds one kernel `workflow/*` event into the `/workflows` run list.
    #[expect(
        clippy::too_many_lines,
        reason = "one ordered match covers the six workflow event shapes"
    )]
    pub fn apply_workflow_event(&mut self, type_name: &str, payload: &Value, now_ms: i64) {
        let info = if type_name == "workflow/start" {
            payload
        } else {
            payload.get("info").unwrap_or(&Value::Null)
        };
        let Some(id) = info.get("id").and_then(Value::as_str) else {
            return;
        };
        let meta = info.get("meta").and_then(Value::as_object);
        let name = meta
            .and_then(|meta| meta.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        match type_name {
            "workflow/start" => {
                if let Some(run) = self.workflows.iter_mut().find(|run| run.id == id) {
                    run.name = name;
                    if run.status == "unknown" {
                        "running".clone_into(&mut run.status);
                    }
                } else {
                    self.workflows.push(WorkflowRun {
                        id: id.to_owned(),
                        name,
                        status: "running".to_owned(),
                        started_ms: now_ms,
                        ended_ms: None,
                        phase_index: None,
                        phase_total: meta
                            .and_then(|meta| meta.get("phases"))
                            .and_then(Value::as_array)
                            .map(|phases| u64::try_from(phases.len()).unwrap_or(u64::MAX)),
                        phase_title: None,
                        agents_started: 0,
                        agents_done: 0,
                        agents_failed: 0,
                        agents_running: 0,
                        error: None,
                        log: Vec::new(),
                        agent_start_seqs: HashSet::new(),
                        agent_end_seqs: HashSet::new(),
                    });
                }
            }
            "workflow/phase" => {
                let title = payload
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let phases = meta
                    .and_then(|meta| meta.get("phases"))
                    .and_then(Value::as_array);
                let total = phases.map(|phases| u64::try_from(phases.len()).unwrap_or(u64::MAX));
                let index = phases.and_then(|phases| {
                    phases
                        .iter()
                        .position(|phase| {
                            phase.get("title").and_then(Value::as_str) == Some(title.as_str())
                        })
                        .map(|index| u64::try_from(index + 1).unwrap_or(u64::MAX))
                });
                let run = self.ensure_workflow_run(id, &name, now_ms);
                run.phase_title = (!title.is_empty()).then_some(title.clone());
                run.phase_index = index;
                run.phase_total = total;
                if !title.is_empty() {
                    push_workflow_log(&mut run.log, format!("▸ {title}"));
                }
            }
            "workflow/log" => {
                if let Some(message) = payload.get("message").and_then(Value::as_str) {
                    let run = self.ensure_workflow_run(id, &name, now_ms);
                    for line in message.lines() {
                        push_workflow_log(&mut run.log, line.to_owned());
                    }
                }
            }
            "workflow/agent-start" => {
                if let Some(agent) = payload.get("agent") {
                    let seq = agent.get("seq").and_then(Value::as_u64);
                    let label = agent
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("agent");
                    let run = self.ensure_workflow_run(id, &name, now_ms);
                    if let Some(seq) = seq
                        && !run.agent_start_seqs.insert(seq)
                    {
                        return;
                    }
                    run.agents_started = run.agents_started.saturating_add(1);
                    if seq.is_none_or(|seq| !run.agent_end_seqs.contains(&seq)) {
                        run.agents_running = run.agents_running.saturating_add(1);
                    }
                    push_workflow_log(
                        &mut run.log,
                        format!("agent #{} {label} started", seq.unwrap_or(0)),
                    );
                }
            }
            "workflow/agent-end" => {
                if let Some(agent) = payload.get("agent") {
                    let seq = agent.get("seq").and_then(Value::as_u64);
                    let label = agent
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("agent");
                    let outcome = agent
                        .get("outcome")
                        .and_then(Value::as_str)
                        .unwrap_or("completed");
                    let run = self.ensure_workflow_run(id, &name, now_ms);
                    if let Some(seq) = seq
                        && !run.agent_end_seqs.insert(seq)
                    {
                        return;
                    }
                    if seq.is_some_and(|seq| run.agent_start_seqs.contains(&seq)) {
                        run.agents_running = run.agents_running.saturating_sub(1);
                    }
                    match outcome {
                        "completed" => run.agents_done = run.agents_done.saturating_add(1),
                        "failed" => run.agents_failed = run.agents_failed.saturating_add(1),
                        _ => {}
                    }
                    push_workflow_log(
                        &mut run.log,
                        format!("agent #{} {label} {outcome}", seq.unwrap_or(0)),
                    );
                }
            }
            "workflow/end" => {
                let result = payload.get("result").cloned().unwrap_or(Value::Null);
                let stop = result
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("completed");
                let status = match stop {
                    "completed" => "completed",
                    "cancelled" => "cancelled",
                    _ => "failed",
                };
                let error = result
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let started = result
                    .get("agentsStarted")
                    .and_then(Value::as_u64)
                    .and_then(|count| u32::try_from(count).ok());
                let run = self.ensure_workflow_run(id, &name, now_ms);
                status.clone_into(&mut run.status);
                run.ended_ms = Some(now_ms);
                run.agents_running = 0;
                if let Some(started) = started {
                    run.agents_started = started;
                }
                run.error = error;
            }
            _ => {}
        }
    }
    pub(super) fn ensure_workflow_run(
        &mut self,
        id: &str,
        name: &str,
        now_ms: i64,
    ) -> &mut WorkflowRun {
        if let Some(index) = self.workflows.iter().position(|run| run.id == id) {
            return &mut self.workflows[index];
        }
        self.workflows.push(WorkflowRun {
            id: id.to_owned(),
            name: name.to_owned(),
            status: "running".to_owned(),
            started_ms: now_ms,
            ended_ms: None,
            phase_index: None,
            phase_total: None,
            phase_title: None,
            agents_started: 0,
            agents_done: 0,
            agents_failed: 0,
            agents_running: 0,
            error: None,
            log: Vec::new(),
            agent_start_seqs: HashSet::new(),
            agent_end_seqs: HashSet::new(),
        });
        self.workflows.last_mut().expect("the run was just pushed")
    }
    /// The workflow run indices in display order: running first by start
    /// order, terminal runs after by end time descending.
    #[must_use]
    pub fn workflow_sorted_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.workflows.len()).collect();
        indices.sort_by(|&left, &right| {
            let left_run = &self.workflows[left];
            let right_run = &self.workflows[right];
            let left_live = left_run.status == "running";
            let right_live = right_run.status == "running";
            right_live
                .cmp(&left_live)
                .then_with(|| {
                    if left_live {
                        left_run.started_ms.cmp(&right_run.started_ms)
                    } else {
                        right_run
                            .ended_ms
                            .unwrap_or(i64::MIN)
                            .cmp(&left_run.ended_ms.unwrap_or(i64::MIN))
                    }
                })
                .then_with(|| left.cmp(&right))
        });
        indices
    }
}
