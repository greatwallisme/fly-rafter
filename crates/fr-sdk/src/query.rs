// Rust guideline compliant 2026-12-31
//! The SDK query entry: content validation, command recognition, and
//! query activity.
//!
//! Ports the dsh `query-content.ts`, `query-input.ts`, and
//! `query-activity.ts` twins. `session/query` validates its content before
//! routing; a leading `/`
//! whose descriptor resolves to a first-party builtin definition becomes
//! a native command line executed through the `commands` service, and
//! every other input keeps its block order and rides the ordinary prompt
//! path. The activity observer tracks the command's admitted model input
//! through its final reply and emits `session.query.completed`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::engine::Connection;
use crate::sync;
use crate::wire;

/// Supported first-party command capabilities (the dsh
/// `builtinCommandName` vocabulary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Builtin {
    /// `/compact`.
    Compact,
    /// `/permission`.
    Permission,
    /// `/plan`.
    Plan,
    /// `/goal`.
    Goal,
}

/// The fr definition identities of the four supported builtins.
const DEFINITION_COMPACT: &str = "fr-command-compact";
const DEFINITION_PERMISSION: &str = "fr-command-permission";
const DEFINITION_PLAN: &str = "fr-command-plan";
const DEFINITION_GOAL: &str = "fr-command-goal";

/// Maps one descriptor's definition identity to its builtin capability.
fn builtin_of(descriptor: &Value) -> Option<Builtin> {
    match descriptor.get("definitionId").and_then(Value::as_str) {
        Some(DEFINITION_COMPACT) => Some(Builtin::Compact),
        Some(DEFINITION_PERMISSION) => Some(Builtin::Permission),
        Some(DEFINITION_PLAN) => Some(Builtin::Plan),
        Some(DEFINITION_GOAL) => Some(Builtin::Goal),
        _ => None,
    }
}

/// Maps one localized alias token to its builtin capability.
fn alias_builtin(token: &str) -> Option<Builtin> {
    match token {
        "compact" | "压缩" => Some(Builtin::Compact),
        "permission" | "权限" => Some(Builtin::Permission),
        "plan" | "计划" => Some(Builtin::Plan),
        "goal" | "目标" => Some(Builtin::Goal),
        _ => None,
    }
}

/// Resolves one typed command token against the effective descriptors (the
/// dsh `resolveCommand`): an exact scoped name wins, else a localized
/// alias selects its first-party definition.
fn resolve_command<'a>(token: &str, descriptors: &'a [Value]) -> Option<&'a Value> {
    if let Some(exact) = descriptors
        .iter()
        .find(|descriptor| descriptor.get("name").and_then(Value::as_str) == Some(token))
    {
        return Some(exact);
    }
    let builtin = alias_builtin(token)?;
    let target = match builtin {
        Builtin::Compact => DEFINITION_COMPACT,
        Builtin::Permission => DEFINITION_PERMISSION,
        Builtin::Plan => DEFINITION_PLAN,
        Builtin::Goal => DEFINITION_GOAL,
    };
    descriptors
        .iter()
        .find(|descriptor| descriptor.get("definitionId").and_then(Value::as_str) == Some(target))
}

/// The dsh whitespace class (the `String.prototype.trim` set): the
/// ECMAScript whitespace set (Unicode `White_Space` plus the byte-order
/// mark, excluding U+0085).
const fn is_js_space(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Trims the ECMAScript whitespace set (the dsh `String.prototype.trim`).
#[must_use]
pub fn trim_js(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// Recognizes one native command line (the dsh `queryCommand`).
///
/// Returns the supported command line using its registered name and a
/// native-compatible separator, or `None` when the text stays an
/// ordinary prompt.
#[must_use]
pub fn query_command(text: &str, descriptors: &[Value]) -> Option<String> {
    let trimmed = trim_js(text);
    let rest = trimmed.strip_prefix('/')?;
    let (name, raw_start) = match rest.char_indices().find(|(_, ch)| is_js_space(*ch)) {
        Some((index, _)) => (&rest[..index], Some(index)),
        None => (rest, None),
    };
    let descriptor = resolve_command(name, descriptors)?;
    let builtin = builtin_of(descriptor)?;
    let registered = descriptor
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut raw_input = String::new();
    if let Some(start) = raw_start {
        let tail = &rest[start..];
        let mut chars = tail.chars();
        if let Some(first) = chars.next() {
            // The dsh rule: only the first separator character is
            // normalized, and only when it is whitespace other than
            // space/tab/CR/LF.
            if is_js_space(first) && !matches!(first, ' ' | '\t' | '\r' | '\n') {
                raw_input.push(' ');
            } else {
                raw_input.push(first);
            }
            raw_input.extend(chars);
        }
    }
    let has_separator = raw_start.is_some();
    match builtin {
        Builtin::Compact if !has_separator => Some(format!("/{registered}")),
        Builtin::Permission if has_separator => Some(format!("/{registered}{raw_input}")),
        Builtin::Plan | Builtin::Goal => Some(format!("/{registered}{raw_input}")),
        _ => None,
    }
}

/// Validates and normalizes `session/query` content blocks (the dsh
/// `queryContent`).
///
/// # Errors
///
/// Returns the dsh refusal text for malformed input.
pub fn query_content(value: Option<&Value>) -> Result<Vec<Value>, String> {
    let Some(Value::Array(values)) = value else {
        return Err("session/query requires a non-empty contentBlocks array".to_owned());
    };
    if values.is_empty() {
        return Err("session/query requires a non-empty contentBlocks array".to_owned());
    }
    let mut blocks = Vec::with_capacity(values.len());
    for value in values {
        let Some(object) = value.as_object() else {
            return Err("SDK content blocks require a string type".to_owned());
        };
        let Some(block_type) = object.get("type").and_then(Value::as_str) else {
            return Err("SDK content blocks require a string type".to_owned());
        };
        if block_type == "text" {
            let valid = object.get("text").is_some_and(Value::is_string)
                && object.keys().all(|key| key == "type" || key == "text");
            if !valid {
                return Err("SDK text blocks require only type and string text".to_owned());
            }
            blocks.push(value.clone());
        } else if block_type == "image" && object.contains_key("data") {
            let valid = object.get("data").is_some_and(Value::is_string)
                && object
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .is_some_and(|mime| crate::content::IMAGE_MEDIA_TYPES.contains(&mime))
                && object.get("name").is_none_or(Value::is_string)
                && object
                    .keys()
                    .all(|key| matches!(key.as_str(), "type" | "data" | "mimeType" | "name"));
            if !valid {
                return Err(
                    "SDK encoded images require string data, a supported mimeType and an optional string name"
                        .to_owned(),
                );
            }
            let mut normalized = json!({
                "type": "image",
                "data": object.get("data"),
                "mimeType": object.get("mimeType"),
            });
            if let Some(name) = object.get("name") {
                normalized["name"] = name.clone();
            }
            blocks.push(normalized);
        } else if block_type == "image" {
            let attached = object.get("attachment").is_some_and(Value::is_object);
            if !attached {
                return Err(
                    "SDK image blocks require encoded data or a durable attachment reference"
                        .to_owned(),
                );
            }
            blocks.push(value.clone());
        } else {
            blocks.push(value.clone());
        }
    }
    let all_blank_text = blocks.iter().all(|block| {
        block.get("type").and_then(Value::as_str) == Some("text")
            && block
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.chars().all(is_js_space))
    });
    if all_blank_text {
        return Err("session/query requires non-blank text or non-text content".to_owned());
    }
    Ok(blocks)
}

/// Selects the command attachments from validated input (the dsh
/// `queryCommandImages`): every block besides the chosen text block must
/// be an inline encoded image.
///
/// # Errors
///
/// Returns the dsh refusal text when another block shape accompanies a
/// native command.
pub fn query_command_images(blocks: &[Value], text_index: usize) -> Result<Vec<Value>, String> {
    let mut images = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if index == text_index {
            continue;
        }
        let valid = block.get("type").and_then(Value::as_str) == Some("image")
            && block.get("data").is_some_and(Value::is_string);
        if !valid {
            return Err(
                "Native SDK commands require one text block and optional encoded image blocks"
                    .to_owned(),
            );
        }
        let mut image = json!({
            "type": "image",
            "data": block.get("data"),
            "mediaType": block.get("mimeType"),
        });
        if let Some(name) = block.get("name") {
            image["name"] = name.clone();
        }
        images.push(image);
    }
    Ok(images)
}

/// Extracts the text blocks of one assistant message content (the dsh
/// `extractTextContent` default: no separator, no trim).
#[must_use]
pub fn extract_text_content(content: &Value) -> String {
    content
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// One command's completion observer (the dsh `QueryActivity`).
#[derive(Debug)]
pub struct QueryActivity {
    id: u64,
    session_id: String,
    connection: Arc<Connection>,
    registry: Arc<ActivityRegistry>,
    state: Mutex<QueryState>,
}

#[derive(Debug)]
struct QueryState {
    closed: bool,
    owning: bool,
    status_idle: bool,
    signals: QuerySignals,
    result: Option<Value>,
    command_id: Option<String>,
    goal_id: Option<String>,
    goal_outcome: Option<&'static str>,
    response: Option<String>,
    turn_reason: String,
}

/// The command-admitted input and goal stop flags.
#[derive(Debug, Default)]
struct QuerySignals {
    input: bool,
    input_idle: bool,
    goal_stopped: bool,
}

impl QueryActivity {
    /// Marks the native invocation finished (nested native commands retain
    /// the outer identity while it runs).
    pub fn release_invocation(&self) {
        sync::lock(&self.state).owning = false;
        self.check();
    }

    /// Retains the freshly executed command result (the dsh `accept`).
    pub fn accept(&self, execution: &Value) {
        {
            let mut state = sync::lock(&self.state);
            if let Some(command_id) = execution.get("commandId").and_then(Value::as_str) {
                state.command_id = Some(command_id.to_owned());
            }
            state.result = execution.get("result").cloned();
        }
        self.check();
    }

    /// Observes one committed session event of this activity's session.
    pub fn observe_event(&self, event: &Value) {
        let event_type = event.get("type").and_then(Value::as_str).unwrap_or("");
        let data = event.get("data").cloned().unwrap_or(Value::Null);
        {
            let mut state = sync::lock(&self.state);
            if state.closed {
                return;
            }
            let own = state.result.is_none() && state.owning;
            if own
                && event_type == "command/run"
                && state.command_id.is_none()
                && let Some(command_id) = data.get("commandId").and_then(Value::as_str)
            {
                state.command_id = Some(command_id.to_owned());
            }
            if own && event_type == "agent/inbox/spliced" {
                let user_inserted =
                    data.get("inserted")
                        .and_then(Value::as_array)
                        .is_some_and(|inserted| {
                            inserted.iter().any(|message| {
                                message.pointer("/source/kind").and_then(Value::as_str)
                                    == Some("user")
                            })
                        });
                if user_inserted {
                    state.signals.input = true;
                }
            }
            if event_type == "goal/change" {
                apply_goal_change(&mut state, own, &data);
            }
            if state.signals.input || state.goal_id.is_some() {
                if event_type == "assistant/message"
                    && let Some(content) = data.pointer("/message/content")
                {
                    state.response = Some(extract_text_content(content));
                }
                if event_type == "turn/end"
                    && let Some(kind) = data.pointer("/reason/kind").and_then(Value::as_str)
                {
                    kind.clone_into(&mut state.turn_reason);
                }
            }
        }
        self.check();
    }

    /// Observes one loop-status flip of this activity's session.
    pub fn observe_status(&self, status: &str) {
        {
            let mut state = sync::lock(&self.state);
            if state.closed {
                return;
            }
            state.status_idle = status == "idle";
            if status == "idle" && state.signals.input {
                state.signals.input_idle = true;
            }
        }
        self.check();
    }

    /// Observes one live driver failure of this activity's session.
    pub fn observe_agent_error(&self) {
        {
            let mut state = sync::lock(&self.state);
            if state.closed {
                return;
            }
            if state.signals.input || state.goal_id.is_some() {
                "error".clone_into(&mut state.turn_reason);
            }
        }
        self.check();
    }

    /// Marks the observed goal stopped when an activation edge disarms a
    /// still-active goal (the dsh `goal/activation-changed` listener).
    pub fn observe_goal_stopped(&self, goal_id: &str) {
        {
            let mut state = sync::lock(&self.state);
            if state.closed || state.goal_id.as_deref() != Some(goal_id) {
                return;
            }
            state.signals.goal_stopped = true;
        }
        self.check();
    }

    /// Reports the optional goal provider unloaded while this query waits
    /// on a goal (the dsh `QueryActivity.goalUnavailable`).
    pub fn goal_unavailable(&self) {
        let waiting = {
            let state = sync::lock(&self.state);
            !state.closed && state.goal_id.is_some()
        };
        if waiting {
            self.finish(
                "error",
                "The goal service was unloaded before the goal finished.",
            );
        }
    }

    /// Ends the observer when its session is disposed (the dsh
    /// `agent/disposed` listener).
    pub fn observe_disposed(&self) {
        self.finish(
            "error",
            "The Session Agent was disposed before the input finished.",
        );
    }

    /// Releases all listeners without a completion notification (the dsh
    /// `close`).
    pub fn close(&self) {
        let mut state = sync::lock(&self.state);
        if state.closed {
            return;
        }
        state.closed = true;
        drop(state);
        self.registry.remove(self.id);
    }

    /// Decides whether the observed state settles a completion (the dsh
    /// `check`).
    fn check(&self) {
        let completion = {
            let state = sync::lock(&self.state);
            if state.closed {
                return;
            }
            let Some(result) = state.result.as_ref() else {
                return;
            };
            if result.get("kind").and_then(Value::as_str) == Some("error") {
                let text = result
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                Some(("error".to_owned(), text))
            } else {
                if state.signals.input && !state.signals.input_idle {
                    return;
                }
                if let Some(outcome) = state.goal_id.as_ref().map(|_| {
                    state
                        .goal_outcome
                        .or_else(|| state.signals.goal_stopped.then_some("error"))
                }) {
                    let Some(outcome) = outcome else {
                        return;
                    };
                    if !state.status_idle {
                        return;
                    }
                    let reason = if outcome == "completed" {
                        state.turn_reason.clone()
                    } else {
                        outcome.to_owned()
                    };
                    let failure = if state.goal_outcome.is_none() {
                        "Goal execution stopped before reaching a terminal state."
                    } else {
                        ""
                    };
                    let final_response = state
                        .response
                        .as_deref()
                        .filter(|text| !text.is_empty())
                        .unwrap_or(failure)
                        .to_owned();
                    Some((reason, final_response))
                } else if state.signals.input {
                    Some((
                        state.turn_reason.clone(),
                        state.response.clone().unwrap_or_default(),
                    ))
                } else {
                    let text = result
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    Some(("completed".to_owned(), text))
                }
            }
        };
        if let Some((finish_reason, final_response)) = completion {
            self.finish(&finish_reason, &final_response);
        }
    }

    /// Emits `session.query.completed` and closes (the dsh `finish`).
    fn finish(&self, finish_reason: &str, final_response: &str) {
        let (command_id, session_id) = {
            let mut state = sync::lock(&self.state);
            if state.closed {
                return;
            }
            let command_id = state.command_id.clone();
            let session_id = self.session_id.clone();
            // Mark closed before emitting so a re-entrant event cannot
            // emit twice.
            state.closed = true;
            drop(state);
            (command_id, session_id)
        };
        if let Some(command_id) = command_id {
            self.connection.notify(
                wire::notifications::SESSION_QUERY_COMPLETED,
                &json!({
                    "sessionId": session_id,
                    "commandId": command_id,
                    "finalResponse": final_response,
                    "finishReason": finish_reason,
                }),
            );
        }
        self.registry.remove(self.id);
    }
}

/// Applies one durable `goal/change` event to the activity state.
fn apply_goal_change(state: &mut QueryState, own: bool, data: &Value) {
    let operation = data.get("operation").and_then(Value::as_str).unwrap_or("");
    if own
        && matches!(operation, "create" | "resume")
        && let Some(id) = data.pointer("/goal/id").and_then(Value::as_str)
    {
        state.goal_id = Some(id.to_owned());
    }
    if operation == "clear" {
        let cleared = data.pointer("/cleared/id").and_then(Value::as_str);
        if cleared.is_some() && cleared == state.goal_id.as_deref() {
            state.goal_outcome.get_or_insert("aborted");
        }
        return;
    }
    let goal_id = data.pointer("/goal/id").and_then(Value::as_str);
    if goal_id.is_some() && goal_id == state.goal_id.as_deref() {
        let phase = data.pointer("/goal/phase").and_then(Value::as_str);
        if let Some(phase) = phase.filter(|phase| *phase != "active") {
            let outcome = match phase {
                "complete" => "completed",
                "paused" => "aborted",
                _ => "error",
            };
            state.goal_outcome.get_or_insert(outcome);
        }
    }
}

/// The per-server registry of active query observers.
#[derive(Debug, Default)]
pub struct ActivityRegistry {
    inner: Mutex<RegistryInner>,
}

#[derive(Debug, Default)]
struct RegistryInner {
    next_id: u64,
    activities: HashMap<u64, Arc<QueryActivity>>,
}

impl ActivityRegistry {
    /// Creates one observer for a session, registered for event routing.
    pub fn begin(
        self: &Arc<Self>,
        session_id: &str,
        connection: Arc<Connection>,
    ) -> Arc<QueryActivity> {
        let mut inner = sync::lock(&self.inner);
        inner.next_id = inner.next_id.wrapping_add(1);
        let id = inner.next_id;
        let activity = Arc::new(QueryActivity {
            id,
            session_id: session_id.to_owned(),
            connection,
            registry: Arc::clone(self),
            state: Mutex::new(QueryState {
                closed: false,
                owning: true,
                result: None,
                command_id: None,
                goal_id: None,
                goal_outcome: None,
                response: None,
                turn_reason: "completed".to_owned(),
                status_idle: true,
                signals: QuerySignals::default(),
            }),
        });
        inner.activities.insert(id, Arc::clone(&activity));
        activity
    }

    /// Removes one observer.
    pub fn remove(&self, id: u64) {
        sync::lock(&self.inner).activities.remove(&id);
    }

    /// Routes one committed session event to every matching observer.
    pub fn observe_event(&self, session_id: &str, event: &Value) {
        let matching: Vec<Arc<QueryActivity>> = sync::lock(&self.inner)
            .activities
            .values()
            .filter(|activity| activity.session_id == session_id)
            .map(Arc::clone)
            .collect();
        for activity in matching {
            activity.observe_event(event);
        }
    }

    /// Routes one status flip to every matching observer.
    pub fn observe_status(&self, session_id: &str, status: &str) {
        let matching: Vec<Arc<QueryActivity>> = sync::lock(&self.inner)
            .activities
            .values()
            .filter(|activity| activity.session_id == session_id)
            .map(Arc::clone)
            .collect();
        for activity in matching {
            activity.observe_status(status);
        }
    }

    /// Routes one live failure to every matching observer.
    pub fn observe_agent_error(&self, session_id: &str) {
        let matching: Vec<Arc<QueryActivity>> = sync::lock(&self.inner)
            .activities
            .values()
            .filter(|activity| activity.session_id == session_id)
            .map(Arc::clone)
            .collect();
        for activity in matching {
            activity.observe_agent_error();
        }
    }

    /// Marks a disarmed still-active goal stopped for matching observers.
    pub fn observe_goal_stopped(&self, session_id: &str, goal_id: &str) {
        let matching: Vec<Arc<QueryActivity>> = sync::lock(&self.inner)
            .activities
            .values()
            .filter(|activity| activity.session_id == session_id)
            .map(Arc::clone)
            .collect();
        for activity in matching {
            activity.observe_goal_stopped(goal_id);
        }
    }

    /// Reports the goal provider's unload to every observer.
    pub fn goal_unavailable(&self) {
        let activities: Vec<Arc<QueryActivity>> = sync::lock(&self.inner)
            .activities
            .values()
            .map(Arc::clone)
            .collect();
        for activity in activities {
            activity.goal_unavailable();
        }
    }

    /// Ends every observer for a disposed session.
    pub fn observe_disposed(&self, session_id: &str) {
        let matching: Vec<Arc<QueryActivity>> = sync::lock(&self.inner)
            .activities
            .values()
            .filter(|activity| activity.session_id == session_id)
            .map(Arc::clone)
            .collect();
        for activity in matching {
            activity.observe_disposed();
        }
    }

    /// Releases every observer without notifications (server shutdown).
    pub fn close_all(&self) {
        let activities: Vec<Arc<QueryActivity>> = sync::lock(&self.inner)
            .activities
            .drain()
            .map(|(_, activity)| activity)
            .collect();
        for activity in activities {
            sync::lock(&activity.state).closed = true;
        }
    }
}

#[cfg(test)]
mod tests;
