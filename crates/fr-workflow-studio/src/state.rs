// Rust guideline compliant 2026-12-23
//! Workflow Studio state, key handling and service-control actions.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use fr_host_link::HostLink;
use fr_wire::services::tui_view::{FrameReply, Key, Mouse, ViewNotice, ViewReply};
use fr_wire::services::{
    session_persistence, tui_view, workflow as workflow_wire, workflow_library, working_directory,
};
use serde_json::{Value, json};

use crate::model::{
    StudioData, WorkflowConfirm, WorkflowFilter, WorkflowRun, WorkflowSaveDialog,
    WorkflowStudioView, filtered_agents,
};
use crate::render::build_frame;

/// The hard cap on runs retained in one open session.
pub const MAX_RUNS: usize = 64;
/// The hard cap on agents retained per run.
pub const MAX_AGENTS: usize = 4096;
/// The hard cap on attempts retained per agent.
pub const MAX_ATTEMPTS: usize = 16;
/// The hard cap on script bytes retained for save.
pub const MAX_SCRIPT_BYTES: usize = 1_048_576;
/// The Inspector preview line ceiling.
pub const MAX_PREVIEW_LINES: usize = 120;

/// One ancestor view mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioMode {
    /// The multi-run picker.
    RunList,
    /// One run's Studio view.
    Run {
        /// The shown run id.
        run_id: String,
    },
}

/// The live metrics of one subagent child.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentProgress {
    /// Latest concise activity label.
    pub activity: String,
    /// Event time of the latest update (epoch ms).
    pub updated_ms: i64,
    /// Turns started by the child.
    pub turns: u64,
    /// Cumulative uncached input tokens.
    pub input_tokens: u64,
    /// Cumulative output tokens.
    pub output_tokens: u64,
}

/// The cached Inspector preview for one child session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InspectorPreview {
    /// Extracted prompt/tool/result/log lines (bounded to 120).
    pub lines: Vec<String>,
    /// Last refresh timestamp.
    pub refreshed_ms: i64,
}

/// The open Studio state.
#[derive(Debug, Default)]
pub struct StudioState {
    /// Whether the surface is currently open.
    pub open: bool,
    /// The owning session.
    pub session_id: String,
    /// The session's working directory.
    pub cwd: String,
    /// The folded runs.
    pub data: StudioData,
    /// Current mode.
    pub mode: Option<StudioMode>,
    /// Whether Esc from a run returns to the run list.
    pub from_list: bool,
    /// Run-list cursor.
    pub list_selected: usize,
    /// Active run view.
    pub view: WorkflowStudioView,
    /// Agent filter.
    pub filter: WorkflowFilter,
    /// Selected agent sequence.
    pub selected: Option<u64>,
    /// Selected phase index.
    pub selected_phase: usize,
    /// Whether Inspector is open.
    pub inspector: bool,
    /// Main scroll offset.
    pub scroll: usize,
    /// Inspector scroll offset.
    pub inspector_scroll: usize,
    /// Armed confirmation.
    pub confirm: Option<WorkflowConfirm>,
    /// Open save dialog.
    pub save_dialog: Option<WorkflowSaveDialog>,
    /// Transient notice shown in the Studio footer.
    pub notice: Option<(String, i64)>,
    /// Live child progress.
    pub progress: HashMap<String, SubagentProgress>,
    /// Inspector preview cache.
    pub previews: HashMap<String, InspectorPreview>,
    /// Incrementing content revision.
    pub revision: u64,
    /// Last rendered lines and viewport key.
    last_lines: Option<(u16, u16, Vec<tui_view::FrameLine>)>,
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis()),
    )
    .unwrap_or(0)
}

fn require_json(
    link: &HostLink,
    service: &str,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("workflow studio payload encode failed: {error}"))?;
    let reply = link.require(service, method, &bytes)?;
    serde_json::from_slice(&reply)
        .map_err(|error| format!("workflow studio reply decode failed: {error}"))
}

fn notice_reply(text: impl Into<String>) -> ViewNotice {
    ViewNotice {
        text: text.into(),
        level: None,
    }
}

impl StudioState {
    /// Clears all per-session state (surface close / teardown).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    const fn mark_changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Resolves the working directory for one session.
    fn resolve_cwd(link: &HostLink, agent: &str) -> Result<String, String> {
        for method in [
            working_directory::METHOD_GET,
            working_directory::METHOD_ENSURE,
        ] {
            if let Ok(reply) = require_json(
                link,
                working_directory::SERVICE_NAME,
                method,
                &json!({ "agent": agent }),
            ) && let Some(cwd) = reply.get("cwd").and_then(Value::as_str)
                && !cwd.is_empty()
            {
                return Ok(cwd.to_owned());
            }
        }
        std::env::current_dir()
            .map(|path| path.display().to_string())
            .map_err(|error| format!("workflow studio cannot resolve cwd: {error}"))
    }

    /// Opens the Studio for one session and loads its durable workflow records.
    ///
    /// # Errors
    ///
    /// The cwd, log, or surface-open refusal text.
    pub fn open_session(&mut self, link: &HostLink, agent: &str) -> Result<(), String> {
        let cwd = Self::resolve_cwd(link, agent)?;
        self.reset();
        self.open = true;
        agent.clone_into(&mut self.session_id);
        self.cwd = cwd;
        self.load_history(link, agent)?;
        self.mode = if self.data.workflows.len() == 1 {
            self.from_list = false;
            Some(StudioMode::Run {
                run_id: self.data.workflows[0].id.clone(),
            })
        } else {
            self.from_list = false;
            Some(StudioMode::RunList)
        };
        require_json(
            link,
            tui_view::SERVICE_NAME,
            tui_view::METHOD_OPEN,
            &json!({
                "surface": "workflow-studio",
                "sessionId": agent,
            }),
        )
        .map(|_| ())
    }

    pub(crate) fn fold_record(
        &mut self,
        type_name: &str,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        match type_name {
            "tool-workflow/run-start" => self.data.apply_workflow_record_start(data, at_ms),
            "tool-workflow/run-end" => self.data.apply_workflow_record_end(data, at_ms),
            "tool-workflow/agent-start" => self.data.apply_workflow_record_agent_start(data, at_ms),
            "tool-workflow/agent-end" => self.data.apply_workflow_record_agent_end(data, at_ms),
            "workflow-obs/run"
            | "workflow-obs/phase"
            | "workflow-obs/agent"
            | "workflow-obs/agent-end"
            | "workflow-obs/control" => self.data.apply_workflow_obs(type_name, data, at_ms),
            _ => {}
        }
        self.cap_data();
    }

    fn fold_record_value(&mut self, event: &Value) {
        let Some(type_name) = event.get("type").and_then(Value::as_str) else {
            return;
        };
        let time = event
            .get("time")
            .and_then(Value::as_i64)
            .unwrap_or_else(now_ms);
        let Some(data) = event.get("data").and_then(Value::as_object) else {
            return;
        };
        if self.data.workflows.len() >= MAX_RUNS && type_name == "workflow-obs/run" {
            let run_id = data.get("runId").and_then(Value::as_str).unwrap_or("");
            if !self.data.workflows.iter().any(|run| run.id == run_id) {
                return;
            }
        }
        self.fold_record(type_name, data, time);
        self.cap_data();
    }

    fn cap_data(&mut self) {
        if self.data.workflows.len() > MAX_RUNS {
            let excess = self.data.workflows.len() - MAX_RUNS;
            self.data.workflows.drain(..excess);
        }
        for run in &mut self.data.workflows {
            if run.agents.len() > MAX_AGENTS {
                run.agents.truncate(MAX_AGENTS);
            }
            for agent in &mut run.agents {
                if agent.attempts.len() > MAX_ATTEMPTS {
                    let excess = agent.attempts.len() - MAX_ATTEMPTS;
                    agent.attempts.drain(..excess);
                }
            }
            if run
                .script
                .as_ref()
                .is_some_and(|script| script.len() > MAX_SCRIPT_BYTES)
            {
                run.script = None;
            }
        }
    }

    fn load_history(&mut self, link: &HostLink, agent: &str) -> Result<(), String> {
        let types: Vec<&str> = workflow_wire::ALL_RECORD_TYPES.to_vec();
        let live = require_json(
            link,
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &json!({
                "id": agent,
                "types": types,
                "includeSurface": false,
            }),
        );
        match live {
            Ok(reply) => {
                if let Some(events) = reply.get("events").and_then(Value::as_array) {
                    for event in events {
                        self.fold_record_value(event);
                    }
                }
                Ok(())
            }
            Err(live_error) => {
                let probe = require_json(
                    link,
                    session_persistence::SERVICE_NAME,
                    session_persistence::METHOD_PERSISTED_COLD_READ,
                    &json!({ "id": agent, "includeEvents": false }),
                )
                .map_err(|probe_error| format!("{live_error}; cold fallback: {probe_error}"))?;
                let total = probe
                    .pointer("/log/total")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let mut from = 0_u64;
                while from < total {
                    let to = (from + 512).min(total);
                    let page = require_json(
                        link,
                        session_persistence::SERVICE_NAME,
                        session_persistence::METHOD_PERSISTED_COLD_READ,
                        &json!({ "id": agent, "from": from, "to": to, "includeEvents": true }),
                    )?;
                    if let Some(events) = page.pointer("/log/events").and_then(Value::as_array) {
                        for event in events {
                            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
                            if workflow_wire::ALL_RECORD_TYPES.contains(&kind) {
                                self.fold_record_value(event);
                            }
                        }
                    }
                    from = to;
                }
                Ok(())
            }
        }
    }

    /// Folds one live kernel workflow event.
    pub fn handle_workflow_event(&mut self, type_name: &str, payload: &Value, now: i64) {
        if !self.open {
            return;
        }
        let run_id = if type_name == "workflow/start" {
            payload.get("id").and_then(Value::as_str)
        } else {
            payload.pointer("/info/id").and_then(Value::as_str)
        };
        let Some(run_id) = run_id else {
            return;
        };
        if !self.data.workflows.iter().any(|run| run.id == run_id) {
            return;
        }
        self.data.apply_workflow_event(type_name, payload, now);
        self.cap_data();
        self.mark_changed();
    }

    /// Folds one live `session/event` crossing for the active session or a
    /// known child.
    pub fn handle_session_event(&mut self, payload: &Value) {
        if !self.open {
            return;
        }
        let Some(session_id) = payload.get("sessionId").and_then(Value::as_str) else {
            return;
        };
        let Some(event) = payload.get("event") else {
            return;
        };
        if session_id == self.session_id {
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            if workflow_wire::ALL_RECORD_TYPES.contains(&kind) {
                self.fold_record_value(event);
                self.mark_changed();
            }
            return;
        }
        if !self
            .data
            .workflows
            .iter()
            .any(|run| run.agents.iter().any(|agent| agent.child_id == session_id))
        {
            return;
        }
        self.apply_child_event(session_id, event);
        self.mark_changed();
    }

    fn apply_child_event(&mut self, session_id: &str, event: &Value) {
        let time = event
            .get("time")
            .and_then(Value::as_i64)
            .unwrap_or_else(now_ms);
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let data = event.get("data").cloned().unwrap_or(Value::Null);
        let progress = self.progress.entry(session_id.to_owned()).or_default();
        match kind {
            "turn/start" => {
                progress.turns = progress.turns.saturating_add(1);
                "running".clone_into(&mut progress.activity);
                progress.updated_ms = time;
            }
            "tool/call" => {
                let name = data.get("name").and_then(Value::as_str).unwrap_or("tool");
                let arguments = data.get("arguments").and_then(Value::as_str).unwrap_or("");
                progress.activity = child_tool_activity(name, arguments);
                progress.updated_ms = time;
            }
            "tool/result" => {
                progress.activity = if data.get("error").is_some_and(|value| !value.is_null()) {
                    "tool error".to_owned()
                } else {
                    "tool result".to_owned()
                };
                progress.updated_ms = time;
            }
            "assistant/message" => {
                if let Some(usage) = data.get("usage") {
                    progress.input_tokens = progress.input_tokens.saturating_add(
                        usage
                            .get("inputTokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    );
                    progress.output_tokens = progress.output_tokens.saturating_add(
                        usage
                            .get("outputTokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    );
                }
                "assistant".clone_into(&mut progress.activity);
                progress.updated_ms = time;
            }
            "user/message" => {
                "prompt".clone_into(&mut progress.activity);
                progress.updated_ms = time;
            }
            "turn/end" | "compaction/end" => {
                "idle".clone_into(&mut progress.activity);
                progress.updated_ms = time;
            }
            "compaction/start" => {
                "compacting".clone_into(&mut progress.activity);
                progress.updated_ms = time;
            }
            _ => {}
        }
    }

    /// Handles `session/disposed`.
    pub fn handle_session_disposed(&mut self, payload: &Value) {
        let session = payload.get("sessionId").and_then(Value::as_str);
        if self.open && session == Some(self.session_id.as_str()) {
            self.reset();
        }
    }

    pub(crate) fn current_run(&self) -> Option<&WorkflowRun> {
        let StudioMode::Run { run_id } = self.mode.as_ref()? else {
            return None;
        };
        self.data.workflows.iter().find(|run| &run.id == run_id)
    }

    fn current_run_id(&self) -> Option<String> {
        match self.mode.as_ref()? {
            StudioMode::Run { run_id } => Some(run_id.clone()),
            StudioMode::RunList => None,
        }
    }

    fn sorted_run_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.data.workflows.len()).collect();
        indices.sort_by(|&left, &right| {
            let left_run = &self.data.workflows[left];
            let right_run = &self.data.workflows[right];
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

    fn selected_run_index(&self) -> usize {
        let sorted = self.sorted_run_indices();
        if sorted.is_empty() {
            return 0;
        }
        let selected_id = self.current_run_id();
        sorted
            .iter()
            .position(|&index| {
                selected_id
                    .as_deref()
                    .is_some_and(|id| self.data.workflows[index].id == id)
            })
            .unwrap_or_else(|| self.list_selected.min(sorted.len() - 1))
    }

    fn visible_agent_seqs(&self, run: &WorkflowRun) -> Vec<u64> {
        filtered_agents(run, self.filter)
            .into_iter()
            .map(|agent| agent.seq)
            .collect()
    }

    fn move_selection(&mut self, delta: i32) {
        let Some(run_id) = self.current_run_id() else {
            return;
        };
        let Some(run) = self.data.workflows.iter().find(|run| run.id == run_id) else {
            return;
        };
        let visible = self.visible_agent_seqs(run);
        if visible.is_empty() {
            self.selected = None;
            return;
        }
        let current = self
            .selected
            .and_then(|seq| visible.iter().position(|candidate| *candidate == seq))
            .map_or(0_i32, |index| i32::try_from(index).unwrap_or(0));
        let max = i32::try_from(visible.len() - 1).unwrap_or(0);
        let next = current.saturating_add(delta).clamp(0, max);
        self.selected = visible.get(usize::try_from(next).unwrap_or(0)).copied();
        self.mark_changed();
    }

    fn back(&mut self) -> ViewReply {
        if self.confirm.is_some() {
            self.confirm = None;
            self.mark_changed();
            return ViewReply {
                consumed: true,
                redraw: true,
                ..ViewReply::default()
            };
        }
        if self.save_dialog.is_some() {
            self.save_dialog = None;
            self.mark_changed();
            return ViewReply {
                consumed: true,
                redraw: true,
                ..ViewReply::default()
            };
        }
        if self.inspector {
            self.inspector = false;
            self.mark_changed();
            return ViewReply {
                consumed: true,
                redraw: true,
                ..ViewReply::default()
            };
        }
        if self.from_list && self.data.workflows.len() > 1 {
            self.list_selected = self.selected_run_index();
            self.mode = Some(StudioMode::RunList);
            self.mark_changed();
            return ViewReply {
                consumed: true,
                redraw: true,
                ..ViewReply::default()
            };
        }
        self.close_and_clear()
    }

    fn close_and_clear(&mut self) -> ViewReply {
        self.reset();
        ViewReply {
            consumed: true,
            close: true,
            redraw: true,
            notice: None,
        }
    }

    fn open_selected_run(&mut self) -> ViewReply {
        let sorted = self.sorted_run_indices();
        let Some(&index) = sorted.get(self.list_selected) else {
            return ViewReply {
                consumed: true,
                redraw: true,
                ..ViewReply::default()
            };
        };
        let run_id = self.data.workflows[index].id.clone();
        self.mode = Some(StudioMode::Run { run_id });
        self.from_list = self.data.workflows.len() > 1;
        self.view = WorkflowStudioView::Board;
        self.scroll = 0;
        self.selected = None;
        self.mark_changed();
        ViewReply {
            consumed: true,
            redraw: true,
            ..ViewReply::default()
        }
    }

    fn confirm_workflow(&mut self, link: &HostLink, confirm: WorkflowConfirm) -> ViewReply {
        self.confirm = None;
        let Some(run_id) = self.current_run_id() else {
            return ViewReply {
                consumed: true,
                redraw: true,
                ..ViewReply::default()
            };
        };
        let (method, payload) = match confirm {
            WorkflowConfirm::StopRun => (
                workflow_wire::METHOD_CANCEL,
                json!({ "runId": run_id, "reason": "stopped by operator" }),
            ),
            WorkflowConfirm::StopAgent(seq) => (
                workflow_wire::METHOD_STOP_AGENT,
                json!({ "runId": run_id, "seq": seq }),
            ),
            WorkflowConfirm::RestartAgent(seq) => (
                workflow_wire::METHOD_RESTART_AGENT,
                json!({ "runId": run_id, "seq": seq }),
            ),
        };
        let notice = match require_json(link, workflow_wire::SERVICE_NAME, method, &payload) {
            Ok(_) => match confirm {
                WorkflowConfirm::StopRun => "Workflow run stopped.".to_owned(),
                WorkflowConfirm::StopAgent(seq) => format!("Workflow agent #{seq} stopped."),
                WorkflowConfirm::RestartAgent(seq) => format!("Workflow agent #{seq} restarted."),
            },
            Err(error) => match confirm {
                WorkflowConfirm::StopRun => format!("Workflow stop failed: {error}"),
                WorkflowConfirm::StopAgent(_) => format!("Workflow agent stop failed: {error}"),
                WorkflowConfirm::RestartAgent(_) => {
                    format!("Workflow agent restart failed: {error}")
                }
            },
        };
        self.notice = Some((notice.clone(), now_ms()));
        self.mark_changed();
        ViewReply {
            consumed: true,
            redraw: true,
            notice: Some(notice_reply(notice)),
            ..ViewReply::default()
        }
    }

    fn toggle_pause(&mut self, link: &HostLink) -> ViewReply {
        let Some(run) = self.current_run() else {
            return ViewReply {
                consumed: true,
                ..ViewReply::default()
            };
        };
        if run.status != "running" {
            self.set_notice("Only a live workflow run can be paused.");
            return ViewReply {
                consumed: true,
                redraw: true,
                ..ViewReply::default()
            };
        }
        let run_id = run.id.clone();
        let paused = !run.paused;
        let method = if paused {
            workflow_wire::METHOD_PAUSE
        } else {
            workflow_wire::METHOD_RESUME
        };
        let notice = match require_json(
            link,
            workflow_wire::SERVICE_NAME,
            method,
            &json!({ "runId": run_id }),
        ) {
            Ok(_) => {
                if let Some(run) = self.data.workflows.iter_mut().find(|run| run.id == run_id) {
                    run.paused = paused;
                }
                if paused {
                    "Workflow run paused."
                } else {
                    "Workflow run resumed."
                }
                .to_owned()
            }
            Err(error) => format!(
                "Workflow {} failed: {error}",
                if paused { "pause" } else { "resume" }
            ),
        };
        self.set_notice(&notice);
        ViewReply {
            consumed: true,
            redraw: true,
            notice: Some(notice_reply(notice)),
            ..ViewReply::default()
        }
    }

    fn set_notice(&mut self, text: &str) {
        self.notice = Some((text.to_owned(), now_ms()));
        self.mark_changed();
    }

    /// Handles one key forwarded by the TUI host.
    #[expect(
        clippy::too_many_lines,
        reason = "the Studio key router is one ordered confirm/save/run modal stack"
    )]
    pub fn handle_key(
        &mut self,
        link: &HostLink,
        session_id: &str,
        key: &Key,
        now: i64,
    ) -> ViewReply {
        if !self.open || session_id != self.session_id {
            return ViewReply {
                consumed: true,
                ..ViewReply::default()
            };
        }
        let ctrl = key.ctrl;
        let alt = key.alt;
        if ctrl {
            return if key.code == "char" && key.ch.as_deref() == Some("c") {
                self.back()
            } else {
                ViewReply {
                    consumed: true,
                    ..ViewReply::default()
                }
            };
        }
        if alt {
            return ViewReply {
                consumed: true,
                ..ViewReply::default()
            };
        }
        if let Some(confirm) = self.confirm {
            return match key.code.as_str() {
                "esc" => {
                    self.confirm = None;
                    self.mark_changed();
                    ViewReply {
                        consumed: true,
                        redraw: true,
                        ..ViewReply::default()
                    }
                }
                "char" if matches!(key.ch.as_deref(), Some("y" | "n" | "q")) => {
                    if matches!(key.ch.as_deref(), Some("y")) {
                        self.confirm_workflow(link, confirm)
                    } else {
                        self.confirm = None;
                        self.mark_changed();
                        ViewReply {
                            consumed: true,
                            redraw: true,
                            ..ViewReply::default()
                        }
                    }
                }
                "enter" => self.confirm_workflow(link, confirm),
                "char"
                    if key.ch.as_deref() == Some("x")
                        && matches!(
                            confirm,
                            WorkflowConfirm::StopRun | WorkflowConfirm::StopAgent(_)
                        ) =>
                {
                    self.confirm_workflow(link, confirm)
                }
                "char"
                    if key.ch.as_deref() == Some("r")
                        && matches!(confirm, WorkflowConfirm::RestartAgent(_)) =>
                {
                    self.confirm_workflow(link, confirm)
                }
                _ => ViewReply {
                    consumed: true,
                    ..ViewReply::default()
                },
            };
        }
        if self.save_dialog.is_some() {
            let dialog = self.save_dialog.clone().unwrap_or_default();
            return match key.code.as_str() {
                "esc" => {
                    self.save_dialog = None;
                    self.mark_changed();
                    ViewReply {
                        consumed: true,
                        redraw: true,
                        ..ViewReply::default()
                    }
                }
                "char" if key.ch.as_deref() == Some("u") => {
                    let scope = if dialog.scope == "project" {
                        "user".to_owned()
                    } else {
                        "project".to_owned()
                    };
                    self.open_save_dialog(link, &scope);
                    ViewReply {
                        consumed: true,
                        redraw: true,
                        ..ViewReply::default()
                    }
                }
                "char" | "enter" => {
                    if key.code == "char" && key.ch.as_deref() != Some("s") {
                        return ViewReply {
                            consumed: true,
                            ..ViewReply::default()
                        };
                    }
                    if dialog.exists && !dialog.overwrite_armed {
                        if let Some(open) = self.save_dialog.as_mut() {
                            open.overwrite_armed = true;
                        }
                        self.mark_changed();
                        return ViewReply {
                            consumed: true,
                            redraw: true,
                            ..ViewReply::default()
                        };
                    }
                    self.confirm_save(link, &dialog);
                    ViewReply {
                        consumed: true,
                        redraw: true,
                        ..ViewReply::default()
                    }
                }
                _ => ViewReply {
                    consumed: true,
                    ..ViewReply::default()
                },
            };
        }
        if matches!(self.mode, Some(StudioMode::RunList)) {
            return self.handle_run_list_key(link, key);
        }
        self.handle_run_key(link, key, now)
    }

    fn handle_run_list_key(&mut self, _link: &HostLink, key: &Key) -> ViewReply {
        let total = self.sorted_run_indices().len();
        match key.code.as_str() {
            "esc" => self.close_and_clear(),
            "char" if key.ch.as_deref() == Some("q") => self.close_and_clear(),
            "up" | "char" if key.code == "up" || key.ch.as_deref() == Some("k") => {
                self.list_selected = self.list_selected.saturating_sub(1);
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "down" | "char" if key.code == "down" || key.ch.as_deref() == Some("j") => {
                if total > 0 {
                    self.list_selected = (self.list_selected + 1).min(total - 1);
                }
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "enter" => self.open_selected_run(),
            _ => ViewReply {
                consumed: true,
                ..ViewReply::default()
            },
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the Studio run view key table covers filters, views, controls and save"
    )]
    fn handle_run_key(&mut self, link: &HostLink, key: &Key, _now: i64) -> ViewReply {
        match key.code.as_str() {
            "esc" => self.back(),
            "char" if key.ch.as_deref() == Some("q") => self.back(),
            "tab" => {
                self.view = self.view.next();
                self.scroll = 0;
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "backtab" => {
                self.view = self.view.previous();
                self.scroll = 0;
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "char" if matches!(key.ch.as_deref(), Some("1" | "2" | "3")) => {
                self.view = match key.ch.as_deref() {
                    Some("2") => WorkflowStudioView::Timeline,
                    Some("3") => WorkflowStudioView::Graph,
                    _ => WorkflowStudioView::Board,
                };
                self.scroll = 0;
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "char" if key.ch.as_deref() == Some("f") => {
                self.filter = self.filter.next();
                self.selected = None;
                self.scroll = 0;
                self.move_selection(0);
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "up" => {
                self.move_selection(-1);
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "down" => {
                self.move_selection(1);
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "left" => {
                self.selected_phase = self.selected_phase.saturating_sub(1);
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "right" => {
                self.selected_phase = self.selected_phase.saturating_add(1);
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "enter" => {
                if self.selected.is_some() {
                    self.inspector = !self.inspector;
                    self.inspector_scroll = 0;
                } else {
                    self.move_selection(1);
                }
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "char" if key.ch.as_deref() == Some("j") => {
                self.scroll_by(1);
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "char" if key.ch.as_deref() == Some("k") => {
                self.scroll_by(-1);
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "page-down" => {
                self.scroll_by(10);
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "page-up" => {
                self.scroll_by(-10);
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "char" if key.ch.as_deref() == Some("p") => self.toggle_pause(link),
            "char" if key.ch.as_deref() == Some("x") => {
                if let Some(seq) = self.selected {
                    self.confirm = Some(WorkflowConfirm::StopAgent(seq));
                } else {
                    self.confirm = Some(WorkflowConfirm::StopRun);
                }
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "char" if key.ch.as_deref() == Some("r") => {
                let Some(seq) = self.selected else {
                    self.set_notice("Restart needs a selected agent.");
                    return ViewReply {
                        consumed: true,
                        redraw: true,
                        ..ViewReply::default()
                    };
                };
                if self.current_run().is_some_and(|run| run.paused) {
                    self.set_notice(
                        "Workflow run is paused; press p to resume before restarting an agent.",
                    );
                    return ViewReply {
                        consumed: true,
                        redraw: true,
                        ..ViewReply::default()
                    };
                }
                self.confirm = Some(WorkflowConfirm::RestartAgent(seq));
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "char" if key.ch.as_deref() == Some("s") => {
                let available = self
                    .current_run()
                    .is_some_and(|run| run.script.is_some() && run.meta.is_some());
                if !available {
                    self.set_notice("Workflow script is not available for this run.");
                    return ViewReply {
                        consumed: true,
                        redraw: true,
                        ..ViewReply::default()
                    };
                }
                self.open_save_dialog(link, "project");
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            _ => ViewReply {
                consumed: true,
                ..ViewReply::default()
            },
        }
    }

    fn scroll_by(&mut self, delta: i32) {
        let max = self.current_run().map_or(0, |run| {
            if self.inspector {
                MAX_PREVIEW_LINES.saturating_sub(1)
            } else {
                filtered_agents(run, self.filter).len().saturating_sub(1)
            }
        });
        if self.inspector {
            let next = i32::try_from(self.inspector_scroll)
                .unwrap_or(i32::MAX)
                .saturating_add(delta)
                .max(0);
            self.inspector_scroll = usize::try_from(next).unwrap_or(usize::MAX).min(max);
        } else {
            let next = i32::try_from(self.scroll)
                .unwrap_or(i32::MAX)
                .saturating_add(delta)
                .max(0);
            self.scroll = usize::try_from(next).unwrap_or(usize::MAX).min(max);
        }
    }

    fn open_save_dialog(&mut self, link: &HostLink, scope: &str) {
        let Some(run) = self.current_run().cloned() else {
            return;
        };
        let base = match scope {
            "project" => format!("{}/.fly-rafter/workflows", self.cwd),
            "user" => {
                let Ok(home) = fr_config::resolve_home(None) else {
                    self.set_notice("Workflow save failed: cannot resolve FR_HOME.");
                    return;
                };
                format!("{}/workflows", home.display())
            }
            _ => return,
        };
        let path = format!("{base}/{}.js", run.name);
        let command = format!("/{}", run.name);
        let exists = require_json(
            link,
            workflow_library::SERVICE_NAME,
            workflow_library::METHOD_LIST,
            &json!({ "agent": self.session_id, "cwd": self.cwd }),
        )
        .ok()
        .and_then(|reply| reply.get("scripts").and_then(Value::as_array).cloned())
        .is_some_and(|scripts| {
            scripts
                .iter()
                .any(|entry| entry.get("path").and_then(Value::as_str) == Some(path.as_str()))
        });
        self.save_dialog = Some(WorkflowSaveDialog {
            scope: scope.to_owned(),
            path,
            command,
            exists,
            overwrite_armed: false,
        });
        self.mark_changed();
    }

    fn confirm_save(&mut self, link: &HostLink, dialog: &WorkflowSaveDialog) {
        let Some(run) = self.current_run().cloned() else {
            self.set_notice("Workflow run script is no longer available.");
            self.save_dialog = None;
            return;
        };
        let Some(meta) = run.meta.clone() else {
            self.set_notice("Workflow meta is not available for saving.");
            self.save_dialog = None;
            return;
        };
        let Some(script) = run.script else {
            self.set_notice("Workflow script is not available for saving.");
            self.save_dialog = None;
            return;
        };
        let result = require_json(
            link,
            workflow_library::SERVICE_NAME,
            workflow_library::METHOD_SAVE,
            &json!({
                "agent": self.session_id,
                "cwd": self.cwd,
                "scope": dialog.scope,
                "meta": meta,
                "script": script,
                "overwrite": dialog.overwrite_armed,
            }),
        );
        self.save_dialog = None;
        match result {
            Ok(reply) => {
                let path = reply.get("path").and_then(Value::as_str).unwrap_or("");
                let command = reply.get("command").and_then(Value::as_str).unwrap_or("");
                self.set_notice(&format!("Saved workflow script to {path} ({command})."));
            }
            Err(error) => self.set_notice(&format!("Workflow save failed: {error}")),
        }
    }

    /// Handles one mouse event from the TUI host.
    pub fn handle_mouse(&mut self, session_id: &str, mouse: &Mouse) -> ViewReply {
        if !self.open || session_id != self.session_id {
            return ViewReply {
                consumed: true,
                ..ViewReply::default()
            };
        }
        match mouse.kind.as_str() {
            "scroll-up" => {
                if matches!(self.mode, Some(StudioMode::RunList)) {
                    self.list_selected = self.list_selected.saturating_sub(1);
                } else {
                    self.scroll_by(-1);
                }
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            "scroll-down" => {
                if matches!(self.mode, Some(StudioMode::RunList)) {
                    let total = self.sorted_run_indices().len();
                    if total > 0 {
                        self.list_selected = (self.list_selected + 1).min(total - 1);
                    }
                } else {
                    self.scroll_by(1);
                }
                self.mark_changed();
                ViewReply {
                    consumed: true,
                    redraw: true,
                    ..ViewReply::default()
                }
            }
            _ => ViewReply {
                consumed: true,
                ..ViewReply::default()
            },
        }
    }

    /// Builds or reuses a frame for the current viewport.
    pub fn frame(
        &mut self,
        link: &HostLink,
        width: u16,
        height: u16,
        now: i64,
        _request_revision: Option<u64>,
    ) -> FrameReply {
        if !self.open {
            return FrameReply {
                unchanged: false,
                revision: self.revision,
                lines: Vec::new(),
            };
        }
        self.maybe_refresh_preview(link, now);
        let lines = build_frame(self, width, height, now);
        if let Some((last_width, last_height, last_lines)) = &self.last_lines
            && *last_width == width
            && *last_height == height
            && *last_lines == lines
        {
            return FrameReply {
                unchanged: true,
                revision: self.revision,
                lines: Vec::new(),
            };
        }
        self.revision = self.revision.wrapping_add(1);
        self.last_lines = Some((width, height, lines.clone()));
        FrameReply {
            unchanged: false,
            revision: self.revision,
            lines,
        }
    }

    fn maybe_refresh_preview(&mut self, link: &HostLink, now: i64) {
        if !self.inspector {
            return;
        }
        let Some(run) = self.current_run() else {
            return;
        };
        let Some(seq) = self.selected else {
            return;
        };
        let Some(agent) = run.agents.iter().find(|agent| agent.seq == seq) else {
            return;
        };
        if agent.child_id.is_empty() {
            return;
        }
        let refresh = self
            .previews
            .get(&agent.child_id)
            .is_none_or(|preview| now.saturating_sub(preview.refreshed_ms) >= 500);
        if !refresh {
            return;
        }
        let preview = Self::fetch_preview(link, &agent.child_id, now);
        self.previews.insert(agent.child_id.clone(), preview);
    }

    fn fetch_preview(link: &HostLink, child_id: &str, now: i64) -> InspectorPreview {
        let read = require_json(
            link,
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &json!({ "id": child_id, "includeSurface": false }),
        );
        let events = read
            .ok()
            .and_then(|reply| reply.get("events").and_then(Value::as_array).cloned())
            .unwrap_or_default();
        let mut lines = Vec::new();
        for event in events.iter().rev().take(MAX_PREVIEW_LINES) {
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            let data = event.get("data").cloned().unwrap_or(Value::Null);
            match kind {
                "tool/call" => {
                    let name = data.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let arguments = data.get("arguments").and_then(Value::as_str).unwrap_or("");
                    lines.push(format!("▸ {name}: {}", truncate_activity(arguments, 60)));
                }
                "tool/result" => {
                    lines.push(if data.get("error").is_some_and(|value| !value.is_null()) {
                        "✕ tool result (error)".to_owned()
                    } else {
                        "✓ tool result".to_owned()
                    });
                }
                "user/message" => {
                    if let Some(text) =
                        data.get("content")
                            .and_then(Value::as_array)
                            .and_then(|blocks| {
                                blocks
                                    .iter()
                                    .find_map(|block| block.get("text").and_then(Value::as_str))
                            })
                    {
                        lines.push(format!("prompt: {}", truncate_activity(text, 60)));
                    }
                }
                "assistant/message" => {
                    if let Some(text) = data.get("message").and_then(|message| {
                        message
                            .get("content")
                            .and_then(Value::as_array)
                            .and_then(|blocks| {
                                blocks
                                    .iter()
                                    .find_map(|block| block.get("text").and_then(Value::as_str))
                            })
                    }) {
                        lines.push(format!("assistant: {}", truncate_activity(text, 60)));
                    }
                }
                _ => {}
            }
            if lines.len() >= MAX_PREVIEW_LINES {
                break;
            }
        }
        lines.reverse();
        InspectorPreview {
            lines,
            refreshed_ms: now,
        }
    }
}

fn child_tool_activity(name: &str, arguments: &str) -> String {
    let parsed: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
    let key = match name {
        "bash" | "pwsh" => Some("command"),
        "read" | "read_image" | "write" | "edit" => Some("file_path"),
        "grep" | "glob" => Some("pattern"),
        _ => None,
    };
    let value = key
        .and_then(|key| parsed.get(key).and_then(Value::as_str))
        .or_else(|| parsed.get("path").and_then(Value::as_str))
        .or_else(|| {
            parsed
                .as_object()
                .and_then(|map| map.values().find_map(Value::as_str))
        });
    match value {
        Some(text) if !text.trim().is_empty() => format!("{name}: {}", truncate_activity(text, 48)),
        _ => name.to_owned(),
    }
}

fn truncate_activity(text: &str, limit: usize) -> String {
    let single: String = text
        .chars()
        .map(|ch| if ch == '\n' { ' ' } else { ch })
        .collect();
    if single.chars().count() <= limit {
        single
    } else {
        single
            .chars()
            .take(limit.saturating_sub(1))
            .collect::<String>()
            + "…"
    }
}
