// Rust guideline compliant 2026-12-23
use serde_json::Value;
use std::collections::HashSet;

/// The bounded per-session workflow fold state.
#[derive(Debug, Clone, Default)]
pub struct StudioData {
    /// Folded runs in first-seen order.
    pub workflows: Vec<WorkflowRun>,
    /// Run ids recorded in this session's durable log.
    pub(crate) workflow_owned: HashSet<String>,
}

/// One phase group of a workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowPhaseRun {
    /// The phase title.
    pub title: String,
    /// Optional one-line detail from the script meta.
    pub detail: Option<String>,
    /// Optional provider override from the script meta.
    pub provider: Option<String>,
    /// Optional model override from the script meta.
    pub model: Option<String>,
    /// When the phase was entered (epoch ms).
    pub entered_ms: Option<i64>,
    /// When the next phase started or the run settled (epoch ms).
    pub left_ms: Option<i64>,
    /// Whether the phase was declared in `meta.phases`.
    pub declared: bool,
}

/// One attempt of an agent call (a restart starts a new attempt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowAttempt {
    /// The child session serving this attempt.
    pub child_id: String,
    /// Attempt start time (epoch ms).
    pub started_ms: i64,
    /// Attempt end time (epoch ms), when settled.
    pub ended_ms: Option<i64>,
    /// Attempt outcome (`completed` / `failed` / `cancelled`).
    pub outcome: Option<String>,
    /// Optional operator/restart reason.
    pub reason: Option<String>,
    /// The prompt requested for this attempt, when folded from obs records.
    pub prompt: Option<String>,
}

/// One agent call's folded state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowAgentRun {
    /// 1-based call sequence number.
    pub seq: u64,
    /// Display label.
    pub label: String,
    /// The phase the agent belongs to.
    pub phase: Option<String>,
    /// The child session serving the current attempt.
    pub child_id: String,
    /// Current attempt start time (epoch ms).
    pub started_ms: i64,
    /// Current attempt end time (epoch ms), when settled.
    pub ended_ms: Option<i64>,
    /// Current attempt outcome.
    pub outcome: Option<String>,
    /// Whether the operator stopped this agent.
    pub stopped: bool,
    /// The latest prompt folded for this agent, when available.
    pub prompt: Option<String>,
    /// All attempts in order.
    pub attempts: Vec<WorkflowAttempt>,
}

impl WorkflowAgentRun {
    /// The current 1-based attempt number.
    #[must_use]
    pub fn attempt(&self) -> u32 {
        u32::try_from(self.attempts.len())
            .unwrap_or(u32::MAX)
            .max(1)
    }

    /// Current attempt duration in milliseconds.
    #[must_use]
    pub fn duration_ms(&self, now_ms: i64) -> i64 {
        (self.ended_ms.unwrap_or(now_ms) - self.started_ms).max(0)
    }
}

/// One operator control action recorded for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowControl {
    /// The action (`pause` / `resume` / `stop-agent` / `restart-agent` / `cancel`).
    pub action: String,
    /// When the action happened (epoch ms).
    pub at_ms: i64,
    /// The selected agent sequence for agent-scoped actions.
    pub seq: Option<u64>,
    /// The attempt number for restart actions.
    pub attempt: Option<u32>,
    /// Optional detail.
    pub detail: Option<String>,
}

/// One workflow run folded from kernel events and durable records.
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
    /// The script meta description, when folded.
    pub description: Option<String>,
    /// The raw script body, when folded from the fr-own run record.
    pub script: Option<String>,
    /// The raw meta value, when folded from the kernel start or run record.
    pub meta: Option<Value>,
    /// Phase groups in declaration/observed order.
    pub phases: Vec<WorkflowPhaseRun>,
    /// Agent calls sorted by sequence.
    pub agents: Vec<WorkflowAgentRun>,
    /// Operator control history.
    pub controls: Vec<WorkflowControl>,
    /// Whether the run is currently paused by the operator.
    pub paused: bool,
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

fn new_workflow_run(id: &str, name: &str, now_ms: i64) -> WorkflowRun {
    WorkflowRun {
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
        description: None,
        script: None,
        meta: None,
        phases: Vec::new(),
        agents: Vec::new(),
        controls: Vec::new(),
        paused: false,
        agent_start_seqs: HashSet::new(),
        agent_end_seqs: HashSet::new(),
    }
}

/// Parses declared phases from a workflow meta object.
fn declared_phases(meta: &serde_json::Map<String, Value>) -> Vec<WorkflowPhaseRun> {
    meta.get("phases")
        .and_then(Value::as_array)
        .map(|phases| {
            phases
                .iter()
                .filter_map(|phase| {
                    let title = phase
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|title| !title.is_empty())?
                        .to_owned();
                    Some(WorkflowPhaseRun {
                        title,
                        detail: phase
                            .get("detail")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        provider: phase
                            .get("provider")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        model: phase
                            .get("model")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        entered_ms: None,
                        left_ms: None,
                        declared: true,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Merges newly declared phases while preserving observed phase timing.
fn merge_declared_phases(run: &mut WorkflowRun, declared: Vec<WorkflowPhaseRun>) {
    if declared.is_empty() {
        return;
    }
    let observed = std::mem::take(&mut run.phases);
    let mut merged: Vec<WorkflowPhaseRun> = declared;
    let declared_titles: HashSet<String> = merged.iter().map(|phase| phase.title.clone()).collect();
    for mut existing in observed {
        if let Some(phase) = merged
            .iter_mut()
            .find(|phase| phase.title == existing.title)
        {
            if phase.entered_ms.is_none() {
                phase.entered_ms = existing.entered_ms;
            }
            if phase.left_ms.is_none() {
                phase.left_ms = existing.left_ms;
            }
        } else {
            existing.declared = false;
            merged.push(existing);
        }
    }
    let _ = declared_titles;
    run.phases = merged;
    run.phase_total = u64::try_from(run.phases.len()).ok().or(run.phase_total);
}

fn ensure_phase(run: &mut WorkflowRun, title: &str, declared: bool) {
    if title.is_empty() || run.phases.iter().any(|phase| phase.title == title) {
        return;
    }
    run.phases.push(WorkflowPhaseRun {
        title: title.to_owned(),
        detail: None,
        provider: None,
        model: None,
        entered_ms: None,
        left_ms: None,
        declared,
    });
}

fn enter_phase(run: &mut WorkflowRun, title: &str, at_ms: i64, index: Option<u64>) {
    if title.is_empty() {
        return;
    }
    for phase in &mut run.phases {
        if phase.title != title
            && phase.entered_ms.is_some()
            && phase.left_ms.is_none()
            && phase.entered_ms.is_some_and(|entered| entered <= at_ms)
        {
            phase.left_ms = Some(at_ms);
        }
    }
    ensure_phase(run, title, index.is_some());
    if let Some(phase) = run.phases.iter_mut().find(|phase| phase.title == title) {
        if phase.entered_ms.is_none() {
            phase.entered_ms = Some(at_ms);
        }
        phase.left_ms = None;
    }
    run.phase_title = Some(title.to_owned());
    if let Some(index) = index {
        run.phase_index = Some(index);
    }
    run.phase_total = Some(
        u64::try_from(run.phases.len())
            .unwrap_or(u64::MAX)
            .max(run.phase_total.unwrap_or(0)),
    );
}

fn close_active_phase(run: &mut WorkflowRun, at_ms: i64) {
    for phase in &mut run.phases {
        if phase.entered_ms.is_some() && phase.left_ms.is_none() {
            phase.left_ms = Some(at_ms);
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "attempt folding carries identity, phase and timing fields"
)]
fn start_attempt(
    run: &mut WorkflowRun,
    seq: u64,
    attempt: u32,
    label: &str,
    phase: Option<&str>,
    child_id: Option<&str>,
    prompt: Option<&str>,
    at_ms: i64,
) {
    let child_id = child_id.unwrap_or("").to_owned();
    let Some(agent) = run.agents.iter_mut().find(|agent| agent.seq == seq) else {
        let attempts = vec![WorkflowAttempt {
            child_id: child_id.clone(),
            started_ms: at_ms,
            ended_ms: None,
            outcome: None,
            reason: None,
            prompt: prompt.map(str::to_owned),
        }];
        run.agents.push(WorkflowAgentRun {
            seq,
            label: label.to_owned(),
            phase: phase.map(str::to_owned),
            child_id,
            started_ms: at_ms,
            ended_ms: None,
            outcome: None,
            stopped: false,
            prompt: prompt.map(str::to_owned),
            attempts,
        });
        run.agents.sort_by_key(|agent| agent.seq);
        return;
    };
    if !label.is_empty() {
        label.clone_into(&mut agent.label);
    }
    if let Some(prompt) = prompt {
        agent.prompt = Some(prompt.to_owned());
    }
    if phase.is_some() {
        agent.phase = phase.map(str::to_owned);
    }
    if !child_id.is_empty() {
        agent.child_id.clone_from(&child_id);
    }
    let current_attempt = agent.attempt();
    if attempt > current_attempt {
        agent.attempts.push(WorkflowAttempt {
            child_id: child_id.clone(),
            started_ms: at_ms,
            ended_ms: None,
            outcome: None,
            reason: None,
            prompt: prompt.map(str::to_owned),
        });
        agent.started_ms = at_ms;
        agent.ended_ms = None;
        agent.outcome = None;
        agent.stopped = false;
    } else if let Some(existing) = agent
        .attempts
        .get_mut(usize::try_from(attempt.saturating_sub(1)).unwrap_or(0))
    {
        if !child_id.is_empty() {
            existing.child_id.clone_from(&child_id);
        }
        if existing.outcome.is_none() {
            agent.started_ms = existing.started_ms;
        }
    }
}

fn end_attempt(
    run: &mut WorkflowRun,
    seq: u64,
    attempt: Option<u32>,
    child_id: Option<&str>,
    outcome: &str,
    reason: Option<&str>,
    at_ms: i64,
) {
    let Some(agent) = run.agents.iter_mut().find(|agent| agent.seq == seq) else {
        let attempt_row = WorkflowAttempt {
            child_id: child_id.unwrap_or("").to_owned(),
            started_ms: at_ms,
            ended_ms: Some(at_ms),
            outcome: Some(outcome.to_owned()),
            reason: reason.map(str::to_owned),
            prompt: None,
        };
        run.agents.push(WorkflowAgentRun {
            seq,
            label: "agent".to_owned(),
            phase: None,
            child_id: child_id.unwrap_or("").to_owned(),
            started_ms: at_ms,
            ended_ms: Some(at_ms),
            outcome: Some(outcome.to_owned()),
            stopped: reason == Some("operator"),
            prompt: None,
            attempts: vec![attempt_row],
        });
        run.agents.sort_by_key(|agent| agent.seq);
        return;
    };
    let target = match attempt {
        Some(attempt) => usize::try_from(attempt.saturating_sub(1)).unwrap_or(0),
        None => agent.attempts.len().saturating_sub(1),
    };
    if agent.attempts.is_empty() {
        agent.attempts.push(WorkflowAttempt {
            child_id: agent.child_id.clone(),
            started_ms: agent.started_ms,
            ended_ms: None,
            outcome: None,
            reason: None,
            prompt: agent.prompt.clone(),
        });
    }
    let last_index = agent.attempts.len().saturating_sub(1);
    let target = target.min(last_index);
    if let Some(row) = agent.attempts.get_mut(target) {
        if let Some(child_id) = child_id.filter(|child| !child.is_empty())
            && row.child_id.is_empty()
        {
            child_id.clone_into(&mut row.child_id);
        }
        row.ended_ms = Some(at_ms);
        row.outcome = Some(outcome.to_owned());
        if let Some(reason) = reason {
            row.reason = Some(reason.to_owned());
        }
    }
    if target == last_index {
        agent.ended_ms = Some(at_ms);
        agent.outcome = Some(outcome.to_owned());
        if reason == Some("operator") {
            agent.stopped = true;
        }
    }
}

fn record_control(
    run: &mut WorkflowRun,
    action: &str,
    at_ms: i64,
    seq: Option<u64>,
    attempt: Option<u32>,
    detail: Option<&str>,
) {
    run.controls.push(WorkflowControl {
        action: action.to_owned(),
        at_ms,
        seq,
        attempt,
        detail: detail.map(str::to_owned),
    });
    match action {
        "pause" => run.paused = true,
        "resume" | "cancel" => run.paused = false,
        "stop-agent" => {
            if let Some(seq) = seq
                && let Some(agent) = run.agents.iter_mut().find(|agent| agent.seq == seq)
            {
                agent.stopped = true;
            }
        }
        _ => {}
    }
}

impl StudioData {
    /// Whether one workflow run id was recorded in this session's durable log.
    #[must_use]
    pub fn owns_workflow_run(&self, id: &str) -> bool {
        self.workflow_owned.contains(id)
    }

    pub(crate) fn apply_workflow_record_start(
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

    pub(crate) fn apply_workflow_record_end(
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
        run.paused = false;
        close_active_phase(run, at_ms);
    }

    pub(crate) fn apply_workflow_record_agent_start(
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
        let phase = data.get("phase").and_then(Value::as_str);
        let child_id = data.get("childId").and_then(Value::as_str);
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
        if let Some(seq) = seq {
            start_attempt(run, seq, 1, label, phase, child_id, None, at_ms);
        }
        push_workflow_log(
            &mut run.log,
            format!("agent #{} {label} started", seq.unwrap_or(0)),
        );
    }

    pub(crate) fn apply_workflow_record_agent_end(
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
        if let Some(seq) = seq {
            end_attempt(run, seq, None, None, outcome, None, at_ms);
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
                let declared = meta.map(declared_phases).unwrap_or_default();
                let meta_value = info.get("meta").cloned();
                let description = meta
                    .and_then(|meta| meta.get("description"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(run) = self.workflows.iter_mut().find(|run| run.id == id) {
                    run.name = name;
                    if run.status == "unknown" {
                        "running".clone_into(&mut run.status);
                    }
                    if description.is_some() {
                        run.description = description;
                    }
                    if meta_value.is_some() {
                        run.meta = meta_value;
                    }
                    merge_declared_phases(run, declared);
                } else {
                    let mut run = new_workflow_run(id, &name, now_ms);
                    run.description = description;
                    run.meta = meta_value;
                    run.phase_total = if declared.is_empty() {
                        None
                    } else {
                        u64::try_from(declared.len()).ok()
                    };
                    run.phases = declared;
                    self.workflows.push(run);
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
                if index.is_none() {
                    ensure_phase(run, &title, false);
                }
                enter_phase(run, &title, now_ms, index);
                run.phase_total = total.or(run.phase_total);
                run.phase_title = (!title.is_empty()).then_some(title.clone());
                run.phase_index = index;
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
                    let label = label.to_owned();
                    let phase = agent
                        .get("phase")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let child_id = agent
                        .get("childId")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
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
                    if let Some(seq) = seq {
                        let phase = phase
                            .as_deref()
                            .or(run.phase_title.as_deref())
                            .map(str::to_owned);
                        start_attempt(
                            run,
                            seq,
                            1,
                            &label,
                            phase.as_deref(),
                            child_id.as_deref(),
                            None,
                            now_ms,
                        );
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
                    let child_id = agent
                        .get("childId")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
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
                    if let Some(seq) = seq {
                        end_attempt(run, seq, None, child_id.as_deref(), outcome, None, now_ms);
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
                run.paused = false;
                if let Some(started) = started {
                    run.agents_started = started;
                }
                run.error = error;
                close_active_phase(run, now_ms);
            }
            _ => {}
        }
    }

    /// Folds one fr-own workflow observation record.
    pub(crate) fn apply_workflow_obs(
        &mut self,
        type_name: &str,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        match type_name {
            "workflow-obs/run" => {
                let name = data
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(id);
                let run = self.ensure_workflow_run(id, name, at_ms);
                if !name.is_empty() {
                    name.clone_into(&mut run.name);
                }
                if let Some(meta) = data.get("meta").and_then(Value::as_object) {
                    let declared = declared_phases(meta);
                    run.description = meta
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    merge_declared_phases(run, declared);
                }
                if let Some(script) = data.get("script").and_then(Value::as_str) {
                    run.script = Some(script.to_owned());
                }
                if let Some(meta) = data.get("meta") {
                    run.meta = Some(meta.clone());
                }
                if run.status == "unknown" {
                    "running".clone_into(&mut run.status);
                }
            }
            "workflow-obs/phase" => {
                let title = data.get("title").and_then(Value::as_str).unwrap_or("");
                let index = data.get("index").and_then(Value::as_u64);
                let run = self.ensure_workflow_run(id, id, at_ms);
                enter_phase(run, title, at_ms, index);
            }
            "workflow-obs/agent" => {
                let Some(seq) = data.get("seq").and_then(Value::as_u64) else {
                    return;
                };
                let attempt = data
                    .get("attempt")
                    .and_then(Value::as_u64)
                    .and_then(|attempt| u32::try_from(attempt).ok())
                    .unwrap_or(1);
                let label = data.get("label").and_then(Value::as_str).unwrap_or("");
                let phase = data.get("phase").and_then(Value::as_str);
                let child_id = data.get("childId").and_then(Value::as_str);
                let prompt = data.get("prompt").and_then(Value::as_str);
                let run = self.ensure_workflow_run(id, id, at_ms);
                start_attempt(run, seq, attempt, label, phase, child_id, prompt, at_ms);
            }
            "workflow-obs/agent-end" => {
                let Some(seq) = data.get("seq").and_then(Value::as_u64) else {
                    return;
                };
                let attempt = data
                    .get("attempt")
                    .and_then(Value::as_u64)
                    .and_then(|attempt| u32::try_from(attempt).ok());
                let outcome = data
                    .get("outcome")
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                let reason = data.get("reason").and_then(Value::as_str);
                let child_id = data.get("childId").and_then(Value::as_str);
                let run = self.ensure_workflow_run(id, id, at_ms);
                end_attempt(run, seq, attempt, child_id, outcome, reason, at_ms);
            }
            "workflow-obs/control" => {
                let action = data.get("action").and_then(Value::as_str).unwrap_or("");
                let seq = data.get("seq").and_then(Value::as_u64);
                let attempt = data
                    .get("attempt")
                    .and_then(Value::as_u64)
                    .and_then(|attempt| u32::try_from(attempt).ok());
                let detail = data.get("detail").and_then(Value::as_str);
                let run = self.ensure_workflow_run(id, id, at_ms);
                record_control(run, action, at_ms, seq, attempt, detail);
            }
            _ => {}
        }
    }

    pub(crate) fn ensure_workflow_run(
        &mut self,
        id: &str,
        name: &str,
        now_ms: i64,
    ) -> &mut WorkflowRun {
        if let Some(index) = self.workflows.iter().position(|run| run.id == id) {
            return &mut self.workflows[index];
        }
        self.workflows.push(new_workflow_run(id, name, now_ms));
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

/// The active Studio view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowStudioView {
    /// Phase-grouped agent board.
    #[default]
    Board,
    /// Real time-axis Gantt view.
    Timeline,
    /// Phase-column graph view.
    Graph,
}

impl WorkflowStudioView {
    /// The next view in the tab order.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Board => Self::Timeline,
            Self::Timeline => Self::Graph,
            Self::Graph => Self::Board,
        }
    }

    /// The previous view in the tab order.
    #[must_use]
    pub const fn previous(self) -> Self {
        match self {
            Self::Board => Self::Graph,
            Self::Timeline => Self::Board,
            Self::Graph => Self::Timeline,
        }
    }
}

/// The Studio agent filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowFilter {
    /// Every agent.
    #[default]
    All,
    /// Agents that have not settled.
    Running,
    /// Agents that failed.
    Failed,
}

impl WorkflowFilter {
    /// The next filter in the cycle.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Running,
            Self::Running => Self::Failed,
            Self::Failed => Self::All,
        }
    }

    /// The filter label for the footer.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Running => "running",
            Self::Failed => "failed",
        }
    }

    /// Whether one agent matches this filter.
    #[must_use]
    pub fn matches(self, agent: &WorkflowAgentRun) -> bool {
        match self {
            Self::All => true,
            Self::Running => agent.outcome.is_none(),
            Self::Failed => agent.outcome.as_deref() == Some("failed"),
        }
    }
}

/// A pending destructive confirmation in the Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowConfirm {
    /// Stop the whole run.
    StopRun,
    /// Stop one agent sequence.
    StopAgent(u64),
    /// Restart one agent sequence.
    RestartAgent(u64),
}

/// The open save-script dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowSaveDialog {
    /// The target library scope (`project` or `user`).
    pub scope: String,
    /// The absolute file path shown to the operator.
    pub path: String,
    /// The slash command name (`/<name>`).
    pub command: String,
    /// Whether the target file already exists.
    pub exists: bool,
    /// Whether the overwrite has been armed by the first confirm.
    pub overwrite_armed: bool,
}

/// The agents of one run matching one filter.
#[must_use]
pub fn filtered_agents(run: &WorkflowRun, filter: WorkflowFilter) -> Vec<&WorkflowAgentRun> {
    run.agents
        .iter()
        .filter(|agent| filter.matches(agent))
        .collect()
}
