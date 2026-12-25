use super::{
    Block, Model, QueueMode, ToolCard, ToolStatus, assistant_visible_reasoning,
    assistant_visible_text, message_text, truncate_activity,
};
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::ids::ToolCallId;
use fr_wire::message::KnownMessage;
use fr_wire::message::Message;
use serde_json::Value;
use std::collections::HashMap;

/// One durable child row (the parent's `subagent/catalog` fold).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRow {
    /// The child session identity.
    pub id: String,
    /// The durable creation label, when the row carries one.
    pub label: Option<String>,
    /// The discovery mode (`one-shot`/`continuable`/`external`/`unknown`).
    pub mode: String,
    /// The child's creation time (epoch ms) from `childCreatedAt`.
    pub created_at: u64,
}

/// Tree and lifecycle metadata for one subagent row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentLineage {
    /// The parent session identity (the root session or another child).
    pub parent: Option<String>,
    /// Nesting depth (1 = direct child of the current session).
    pub depth: usize,
    /// Lifecycle word (`running`/`inactive`/`done`/`failed`/`stopped`).
    pub status: String,
    /// Optional error/stop detail.
    pub detail: Option<String>,
}

/// One running delegation row for the fixed subagent card.
///
/// The row follows the `subagent/start` → `subagent/end` lifecycle
/// edges: a settled tool call never retires it, because the child keeps
/// running after the activation reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationRow {
    /// The child session identity the start/end edges name.
    pub id: String,
    /// The model-written description (the agent's display name).
    pub label: String,
    /// The delegated prompt (the running task).
    pub task: String,
    /// The delegation's start anchor (epoch ms); zero when no anchor is
    /// observable, in which case the duration segment is omitted.
    pub started_ms: i64,
}

/// Live progress folded from one child session's own events.
///
/// The parent transcript never mixes child events into its blocks; this
/// side channel only drives the subagent panel and the fixed delegation
/// card (last activity, turn count and cumulative token usage).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentProgress {
    /// The latest concise activity label (for example `bash: cargo test`).
    pub activity: String,
    /// The durable event time of the latest progress update (epoch ms).
    pub updated_ms: i64,
    /// The number of turns started by the child.
    pub turns: u64,
    /// Cumulative uncached input tokens reported by the child.
    pub input_tokens: u64,
    /// Cumulative output tokens reported by the child.
    pub output_tokens: u64,
    /// Cumulative cached-read tokens reported by the child.
    pub cache_read_tokens: u64,
    /// Cumulative cache-write tokens reported by the child.
    pub cache_write_tokens: u64,
}

/// One read-only session preview (a child session from Ctrl+R, or a
/// candidate session from the `/resume` picker's Ctrl+V).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentPreview {
    /// The overlay heading (`Subagent` or `Session`).
    pub heading: String,
    /// The previewed session identity.
    pub id: String,
    /// The display title (`label`, else the id).
    pub title: String,
    /// The rendered message lines.
    pub lines: Vec<String>,
    /// The vertical scroll offset (rows; the renderer clamps it).
    pub scroll: usize,
    /// Whether the viewport follows the newest row (the default for a
    /// freshly opened child preview; scrolling up turns it off).
    pub follow_tail: bool,
}

/// One parent-to-child message being composed from the Ctrl+R panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentPrompt {
    /// The target child session.
    pub target: String,
    /// The draft text.
    pub text: String,
}

/// Last parent-to-child message delivery state for one child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentDelivery {
    /// The requested delivery mode.
    pub mode: QueueMode,
    /// Lifecycle state: `sent`, `queued`, `claimed`, or `failed`.
    pub state: String,
    /// The durable message id returned by the subagent service, when any.
    pub message_id: Option<String>,
    /// Failure detail when `state == "failed"`.
    pub detail: Option<String>,
    /// Epoch ms when the delivery was attempted.
    pub sent_ms: i64,
}

impl SubagentDelivery {
    /// One compact status segment for the subagent panel/composer.
    #[must_use]
    pub fn label(&self) -> String {
        let mode = match self.mode {
            QueueMode::Steer => "steering",
            QueueMode::FollowUp => "follow-up",
        };
        format!("{mode} {}", self.state)
    }
}

/// Extracts the child session identity from a subagent activation result
/// (`started subagent <id>` or the structured `{kind, subagentId}` value).
pub(super) fn subagent_id_in_result(result: &str) -> Option<String> {
    for line in result.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("started subagent ")
            && let Some(id) = rest.split_whitespace().next().filter(|id| !id.is_empty())
        {
            return Some(id.to_owned());
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = value
            .get("subagentId")
            .or_else(|| value.pointer("/value/subagentId"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        if let Some(id) = id {
            return Some(id.to_owned());
        }
    }
    None
}

/// One concise activity label for a child tool call's arguments.
pub(super) fn child_tool_activity(name: &str, arguments: &str) -> String {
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
        Some(text) if !text.trim().is_empty() => {
            format!("{name}: {}", truncate_activity(text, 48))
        }
        _ => name.to_owned(),
    }
}

/// The call id of one tool result message's source, when present.
#[must_use]
pub fn tool_call_id_of(message: &Message) -> Option<&ToolCallId> {
    let Message::Known(message) = message else {
        return None;
    };
    match message.as_ref() {
        KnownMessage::Tool {
            source,
            tool_call_id,
            ..
        } => {
            let _ = source;
            Some(tool_call_id)
        }
        _ => None,
    }
}

impl Model {
    /// Records one `subagent/start` edge for a child this session owns:
    /// the fixed card row appears (dsh lifecycle edges; the tool call's
    /// lifetime ends at activation, so it can never anchor the row).
    pub fn apply_subagent_start(&mut self, payload: &Value) {
        let Some(id) = payload
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        self.cleared_subagents.remove(id);
        // Only this session's direct children belong on its card; the
        // bus also carries grandchildren's edges.
        if payload.get("parent").and_then(Value::as_str) != Some(self.session_id.as_str()) {
            return;
        }
        let catalog = self.subagents.iter().find(|row| row.id == id);
        let label = catalog
            .and_then(|row| row.label.clone())
            .unwrap_or_default();
        let task = self.delegation_task(&label).unwrap_or_default();
        let started_ms = catalog
            .map(|row| row.created_at)
            .filter(|created| *created > 0)
            .map_or(0, |created| i64::try_from(created).unwrap_or(0));
        let row = DelegationRow {
            id: id.to_owned(),
            label,
            task,
            started_ms,
        };
        match self.delegations.iter_mut().find(|entry| entry.id == id) {
            Some(existing) => *existing = row,
            None => self.delegations.push(row),
        }
        let progress = self.subagent_progress.entry(id.to_owned()).or_default();
        "starting".clone_into(&mut progress.activity);
        if started_ms > 0 {
            progress.updated_ms = started_ms;
        }
        let root = self.session_id.clone();
        let lineage = self.subagent_lineage.entry(id.to_owned()).or_default();
        lineage.parent.get_or_insert(root);
        if lineage.depth == 0 {
            lineage.depth = 1;
        }
        "running".clone_into(&mut lineage.status);
        lineage.detail = None;
    }
    /// Applies one `agent/status` flip for a known descendant without
    /// polling the catalog: running flips the lineage live, and an idle
    /// flip clears running only when no terminal lifecycle state won.
    pub fn apply_child_status(&mut self, session_id: &str, status: &str) -> bool {
        let Some(lineage) = self.subagent_lineage.get_mut(session_id) else {
            return false;
        };
        let next = if status == "running" {
            "running".to_owned()
        } else if matches!(lineage.status.as_str(), "done" | "failed" | "stopped") {
            return false;
        } else {
            "inactive".to_owned()
        };
        if lineage.status == next {
            return false;
        }
        lineage.status = next;
        if lineage.status == "running" {
            lineage.detail = None;
        }
        true
    }

    /// Retires one `subagent/end` edge's row.
    pub fn apply_subagent_end(&mut self, payload: &Value) {
        let Some(id) = payload.get("id").and_then(Value::as_str) else {
            return;
        };
        if self.subagent_interrupt_confirm.as_deref() == Some(id) {
            self.subagent_interrupt_confirm = None;
        }
        self.delegations.retain(|row| row.id != id);
        let reason = payload
            .get("stopReason")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(progress) = self.subagent_progress.get_mut(id) {
            progress.activity = reason.as_deref().map_or_else(
                || "finished".to_owned(),
                |reason| format!("finished: {}", truncate_activity(reason, 24)),
            );
        }
        if let Some(entries) = self.subagent_deliveries.get_mut(id) {
            for delivery in entries.iter_mut() {
                if delivery.state == "queued" {
                    "failed".clone_into(&mut delivery.state);
                    delivery.detail = Some(format!(
                        "subagent ended ({}) before consuming the queued follow-up",
                        reason.as_deref().unwrap_or("completed")
                    ));
                }
            }
        }
        let status = match reason.as_deref().unwrap_or("completed") {
            "completed" => "done",
            "aborted" | "cancelled" | "canceled" | "interrupted" => "stopped",
            // error/failed/max-tokens/refusal and unknown spellings never
            // render as a successful completion.
            _ => "failed",
        };
        let lineage = self.subagent_lineage.entry(id.to_owned()).or_default();
        status.clone_into(&mut lineage.status);
        lineage.detail = reason;
    }
    /// Applies one `listDescendants` entry list, merging nested children and
    /// refreshing their tree status/parent links.
    #[expect(
        clippy::too_many_lines,
        reason = "the flat descendants merge, terminal-status preservation and tree reorder stay one ordered pass"
    )]
    pub fn apply_descendant_rows(&mut self, entries: &[Value]) -> bool {
        let mut changed = false;
        let root = self.session_id.clone();
        for entry in entries {
            let Some(id) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if self.cleared_subagents.contains(id) {
                continue;
            }
            let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("child");
            let parent = entry
                .get("parent")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    self.subagent_lineage
                        .get(id)
                        .and_then(|row| row.parent.clone())
                })
                .or_else(|| (id != root).then(|| root.clone()));
            let depth = entry
                .get("depth")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or_else(|| {
                    if parent.as_deref() == Some(root.as_str()) {
                        1
                    } else {
                        2
                    }
                });
            let (status, detail, label) = if kind == "diagnostic" {
                let reason = entry
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("unavailable");
                (
                    "failed".to_owned(),
                    Some(reason.to_owned()),
                    Some(format!("{id} ({reason})")),
                )
            } else {
                let catalog = entry
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("inactive");
                let existing = self.subagent_lineage.get(id);
                // The catalog only knows running/inactive; preserve the
                // terminal lifecycle state and stop detail set by events.
                let (status, detail) = if catalog == "running" {
                    ("running".to_owned(), None)
                } else if let Some(lineage) = existing
                    && matches!(lineage.status.as_str(), "done" | "failed" | "stopped")
                {
                    (lineage.status.clone(), lineage.detail.clone())
                } else {
                    (catalog.to_owned(), None)
                };
                (
                    status,
                    detail,
                    entry
                        .get("label")
                        .and_then(Value::as_str)
                        .filter(|label| !label.is_empty())
                        .map(str::to_owned),
                )
            };
            if let Some(row) = self.subagents.iter_mut().find(|row| row.id == id) {
                if let Some(label) = label
                    && row.label.as_deref() != Some(label.as_str())
                {
                    row.label = Some(label);
                    changed = true;
                }
                if kind == "diagnostic" && row.mode != "diagnostic" {
                    "diagnostic".clone_into(&mut row.mode);
                    changed = true;
                }
            } else {
                self.subagents.push(SubagentRow {
                    id: id.to_owned(),
                    label,
                    mode: if kind == "diagnostic" {
                        "diagnostic".to_owned()
                    } else {
                        "nested".to_owned()
                    },
                    created_at: 0,
                });
                changed = true;
            }
            let lineage = self.subagent_lineage.entry(id.to_owned()).or_default();
            if lineage.parent != parent
                || lineage.depth != depth
                || lineage.status != status
                || lineage.detail != detail
            {
                lineage.parent = parent;
                lineage.depth = depth;
                lineage.status = status;
                lineage.detail = detail;
                changed = true;
            }
        }
        if changed {
            self.reorder_subagents();
            self.subagent_selected = self
                .subagent_selected
                .min(self.subagents.len().saturating_sub(1));
        }
        changed
    }
    pub(super) fn reorder_subagents(&mut self) {
        fn visit(
            parent: &str,
            by_parent: &mut HashMap<Option<String>, Vec<SubagentRow>>,
            ordered: &mut Vec<SubagentRow>,
            visited: &mut std::collections::HashSet<String>,
        ) {
            if let Some(children) = by_parent.remove(&Some(parent.to_owned())) {
                for child in children {
                    if visited.insert(child.id.clone()) {
                        let id = child.id.clone();
                        ordered.push(child);
                        visit(&id, by_parent, ordered, visited);
                    }
                }
            }
        }
        let root = self.session_id.clone();
        let rows = std::mem::take(&mut self.subagents);
        let mut by_parent: HashMap<Option<String>, Vec<SubagentRow>> = HashMap::new();
        for row in rows {
            let parent = self
                .subagent_lineage
                .get(&row.id)
                .and_then(|lineage| lineage.parent.clone());
            by_parent.entry(parent).or_default().push(row);
        }
        let mut ordered = Vec::new();
        let mut visited = std::collections::HashSet::new();
        visit(&root, &mut by_parent, &mut ordered, &mut visited);
        let mut remaining: Vec<SubagentRow> = by_parent
            .into_values()
            .flatten()
            .filter(|row| visited.insert(row.id.clone()))
            .collect();
        ordered.append(&mut remaining);
        self.subagents = ordered;
    }
    /// The lineage metadata for one subagent row.
    #[must_use]
    pub fn subagent_lineage(&self, id: &str) -> Option<&SubagentLineage> {
        self.subagent_lineage.get(id)
    }
    /// The effective lifecycle word for one subagent row.
    #[must_use]
    pub fn subagent_effective_status(&self, id: &str) -> String {
        if self.delegations.iter().any(|row| row.id == id) {
            return "running".to_owned();
        }
        self.subagent_lineage
            .get(id)
            .map(|lineage| lineage.status.clone())
            .filter(|status| !status.is_empty())
            .unwrap_or_else(|| "inactive".to_owned())
    }
    /// Whether one subagent is currently running.
    #[must_use]
    pub fn subagent_is_running(&self, id: &str) -> bool {
        self.subagent_effective_status(id) == "running"
    }
    /// The start timestamp for elapsed display, when known.
    #[must_use]
    pub fn subagent_started_ms(&self, id: &str) -> i64 {
        if let Some(delegation) = self.delegations.iter().find(|row| row.id == id)
            && delegation.started_ms > 0
        {
            return delegation.started_ms;
        }
        self.subagents
            .iter()
            .find(|row| row.id == id)
            .filter(|row| row.created_at > 0)
            .and_then(|row| i64::try_from(row.created_at).ok())
            .unwrap_or(0)
    }
    /// Number of descendants below one subagent row.
    #[must_use]
    pub fn subagent_descendant_count(&self, id: &str) -> usize {
        let mut count = 0_usize;
        let mut stack: Vec<String> = self
            .subagent_lineage
            .iter()
            .filter(|(_, lineage)| lineage.parent.as_deref() == Some(id))
            .map(|(child, _)| child.clone())
            .collect();
        let mut seen = std::collections::HashSet::new();
        while let Some(child) = stack.pop() {
            if !seen.insert(child.clone()) {
                continue;
            }
            count += 1;
            stack.extend(
                self.subagent_lineage
                    .iter()
                    .filter(|(_, lineage)| lineage.parent.as_deref() == Some(child.as_str()))
                    .map(|(next, _)| next.clone()),
            );
        }
        count
    }
    /// All descendant ids below one subagent row.
    pub(super) fn subagent_descendant_ids(&self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack: Vec<String> = self
            .subagent_lineage
            .iter()
            .filter(|(_, lineage)| lineage.parent.as_deref() == Some(id))
            .map(|(child, _)| child.clone())
            .collect();
        let mut seen = std::collections::HashSet::new();
        while let Some(child) = stack.pop() {
            if !seen.insert(child.clone()) {
                continue;
            }
            out.push(child.clone());
            stack.extend(
                self.subagent_lineage
                    .iter()
                    .filter(|(_, lineage)| lineage.parent.as_deref() == Some(child.as_str()))
                    .map(|(next, _)| next.clone()),
            );
        }
        out
    }
    /// Removes one finished subagent row (with a finished subtree); returns
    /// false while it or any descendant is still running.
    pub fn clear_finished_subagent(&mut self, id: &str) -> bool {
        if self.subagent_is_running(id) {
            return false;
        }
        let descendants = self.subagent_descendant_ids(id);
        if descendants
            .iter()
            .any(|child| self.subagent_is_running(child))
        {
            return false;
        }
        self.subagents
            .retain(|row| row.id != id && !descendants.contains(&row.id));
        self.subagent_lineage.remove(id);
        self.subagent_deliveries.remove(id);
        self.cleared_subagents.insert(id.to_owned());
        if self
            .subagent_interrupt_confirm
            .as_deref()
            .is_some_and(|target| target == id || descendants.iter().any(|child| child == target))
        {
            self.subagent_interrupt_confirm = None;
        }
        for child in descendants {
            self.subagent_lineage.remove(&child);
            self.subagent_deliveries.remove(&child);
            self.cleared_subagents.insert(child);
        }
        self.subagent_selected = self
            .subagent_selected
            .min(self.subagents.len().saturating_sub(1));
        true
    }
    /// Removes all finished subagent rows (whole finished subtrees).
    pub fn clear_finished_subagents(&mut self) {
        loop {
            let before = self.subagents.len();
            let ids: Vec<String> = self.subagents.iter().map(|row| row.id.clone()).collect();
            for id in ids {
                let _ = self.clear_finished_subagent(&id);
            }
            if self.subagents.len() == before {
                break;
            }
        }
        self.subagent_selected = self
            .subagent_selected
            .min(self.subagents.len().saturating_sub(1));
    }
    /// The display label for one subagent (label, else short id).
    #[must_use]
    pub fn subagent_display_name(&self, id: &str) -> String {
        self.subagents
            .iter()
            .find(|row| row.id == id)
            .and_then(|row| row.label.clone())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| id.to_owned())
    }
    /// Records the outcome of one parent-to-child message delivery.
    pub fn record_subagent_delivery(
        &mut self,
        target: &str,
        mode: QueueMode,
        message_id: Option<String>,
        detail: Option<String>,
        now_ms: i64,
    ) {
        let (state, detail) = if detail.is_some() {
            ("failed".to_owned(), detail)
        } else {
            (
                match mode {
                    QueueMode::Steer => "sent",
                    QueueMode::FollowUp => "queued",
                }
                .to_owned(),
                None,
            )
        };
        let entries = self
            .subagent_deliveries
            .entry(target.to_owned())
            .or_default();
        entries.push(SubagentDelivery {
            mode,
            state,
            message_id,
            detail,
            sent_ms: now_ms,
        });
        while entries.len() > 8 {
            entries.remove(0);
        }
    }

    /// The latest recorded delivery outcome for one child, when any.
    #[must_use]
    pub fn subagent_delivery(&self, target: &str) -> Option<&SubagentDelivery> {
        self.subagent_deliveries
            .get(target)
            .and_then(|entries| entries.last())
    }

    /// The most recent failed delivery for one child, when any (a later
    /// successful steer must not hide an earlier queued follow-up failure).
    #[must_use]
    pub fn failed_subagent_delivery(&self, target: &str) -> Option<&SubagentDelivery> {
        self.subagent_deliveries
            .get(target)?
            .iter()
            .rev()
            .find(|delivery| delivery.state == "failed")
    }

    /// Marks the oldest queued follow-up sent at or before `at_ms` as
    /// claimed when the child starts its next turn.
    pub fn claim_subagent_delivery(&mut self, target: &str, at_ms: i64) {
        if let Some(entries) = self.subagent_deliveries.get_mut(target)
            && let Some(delivery) = entries.iter_mut().find(|delivery| {
                delivery.mode == QueueMode::FollowUp
                    && delivery.state == "queued"
                    && delivery.sent_ms <= at_ms
            })
        {
            "claimed".clone_into(&mut delivery.state);
        }
    }

    /// The live progress record for one child session, when any event has
    /// been observed for it.
    #[must_use]
    pub fn subagent_progress(&self, id: &str) -> Option<&SubagentProgress> {
        self.subagent_progress.get(id)
    }
    /// The live progress record for one subagent tool card, joined through
    /// the activation result text (`started subagent <id>`) or JSON value.
    #[must_use]
    pub fn subagent_progress_for_card(&self, card: &ToolCard) -> Option<&SubagentProgress> {
        if !matches!(card.name.as_str(), "subagent" | "subagent_fork") {
            return None;
        }
        let id = subagent_id_in_result(card.result.as_deref()?)?;
        self.subagent_progress.get(&id)
    }
    /// Folds one event emitted by a known child session into that child's
    /// progress record. Foreign sessions are ignored so another window's
    /// stream can never leak into this parent's panel.
    pub fn apply_child_event(&mut self, session_id: &str, event: &SessionEvent) {
        let known = self.subagents.iter().any(|row| row.id == session_id)
            || self.delegations.iter().any(|row| row.id == session_id);
        if !known {
            return;
        }
        let progress = self
            .subagent_progress
            .entry(session_id.to_owned())
            .or_default();
        match &event.data {
            SessionEventData::TurnStart(_) => {
                progress.turns = progress.turns.saturating_add(1);
                "running".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            SessionEventData::UserMessage(message) => {
                let text = message_text(message);
                if !text.trim().is_empty() {
                    progress.activity = format!("prompt: {}", truncate_activity(&text, 40));
                    progress.updated_ms = event.time;
                }
            }
            SessionEventData::AssistantMessage(data) => {
                if let Some(usage) = &data.usage {
                    progress.input_tokens =
                        progress.input_tokens.saturating_add(usage.input_tokens);
                    progress.output_tokens =
                        progress.output_tokens.saturating_add(usage.output_tokens);
                    progress.cache_read_tokens = progress
                        .cache_read_tokens
                        .saturating_add(usage.cache_read_tokens.unwrap_or(0));
                    progress.cache_write_tokens = progress
                        .cache_write_tokens
                        .saturating_add(usage.cache_write_tokens.unwrap_or(0));
                }
                let text = assistant_visible_text(&data.message);
                let reasoning = assistant_visible_reasoning(&data.message);
                progress.activity = if !text.trim().is_empty() {
                    format!("assistant: {}", truncate_activity(&text, 40))
                } else if !reasoning.trim().is_empty() {
                    "thinking".to_owned()
                } else {
                    "assistant".to_owned()
                };
                progress.updated_ms = event.time;
            }
            SessionEventData::ToolCall(call) => {
                progress.activity = child_tool_activity(&call.name, &call.arguments);
                progress.updated_ms = event.time;
            }
            SessionEventData::ToolResult(data) => {
                progress.activity = if data.error.is_some() {
                    "tool error".to_owned()
                } else {
                    "tool result".to_owned()
                };
                progress.updated_ms = event.time;
            }
            SessionEventData::TurnEnd(_) => {
                "idle".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            SessionEventData::Unknown(unknown) if unknown.type_name == "compaction/start" => {
                "compacting".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            SessionEventData::Unknown(unknown) if unknown.type_name == "compaction/end" => {
                "idle".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            _ => {}
        }
        if matches!(&event.data, SessionEventData::TurnStart(_)) {
            self.claim_subagent_delivery(session_id, event.time);
        }
    }
    /// The `subagent/start` payload's prompt join: the delegation tool
    /// call whose model-written description names this child (catalog
    /// labels and tool descriptions are the same model output). The
    /// prompt is optional — a resumed catalog may have no tool card.
    pub(super) fn delegation_task(&self, label: &str) -> Option<String> {
        self.blocks.iter().rev().find_map(|block| {
            let Block::Tool(card) = block else {
                return None;
            };
            if !matches!(card.name.as_str(), "subagent" | "subagent_fork") {
                return None;
            }
            let arguments: Value = serde_json::from_str(&card.arguments).ok()?;
            if arguments.get("description").and_then(Value::as_str)? != label {
                return None;
            }
            arguments
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    }
    /// The running delegation rows, newest first — the fixed subagent
    /// card's row set.
    #[must_use]
    pub fn running_delegations(&self) -> Vec<DelegationRow> {
        self.delegations.iter().rev().cloned().collect()
    }
    /// The current tool-card state for rendering.
    #[must_use]
    pub fn tool_status(&self, card: &ToolCard, now_ms: i64) -> ToolStatus {
        if let Some(error) = card.error {
            let started = card.started_ms.unwrap_or(card.created_ms);
            let elapsed =
                u64::try_from(card.finished_ms.unwrap_or(now_ms) - started).unwrap_or_default();
            return if error {
                ToolStatus::Err(elapsed)
            } else {
                ToolStatus::Ok(elapsed)
            };
        }
        if card.started_ms.is_some() {
            ToolStatus::Running
        } else {
            ToolStatus::Queued
        }
    }
}
