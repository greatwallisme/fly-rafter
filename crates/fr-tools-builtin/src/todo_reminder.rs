// Rust guideline compliant 2026-12-29
//! Advisory todo-list update reminders (dsh `tool-todo/src/reminder.ts`,
//! call-for-call): the `todoReminder` projection fold, the reminder text
//! renderer, and the per-step reminder read.
//!
//! The dsh plugin registers a host-only `todoReminder` projection unit and
//! a prepended `agent/pre-step` listener that appends one snapshot message
//! after the downstream decision. fr keeps the listener out of this
//! activation: the fs provider must not hold its instance lock across a
//! deferred pre-step continuation (`reentrancy_cycle`). `fr-agent-preset`
//! owns the deferred continuation and calls
//! `builtin-tools#METHOD_TODO_REMINDER_PRE_STEP` at settlement to obtain
//! the reminder message this module renders.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::plugin_shell::HostLink;
use crate::todo::TodoItem;

/// The model-facing message source kind (dsh `REMINDER_SOURCE_NAME`).
pub const REMINDER_SOURCE_NAME: &str = "todo-reminder";

/// The projection key (dsh `todoReminder`).
pub const PROJECTION_KEY: &str = "todoReminder";

/// The projection format version (dsh `stateVersion: 1`).
pub const STATE_VERSION: u64 = 1;

/// Default completed assistant messages between Todo writes or reminders
/// (dsh `DEFAULT_REMINDER_INTERVAL_STEPS`).
pub const DEFAULT_INTERVAL_STEPS: u64 = 64;

/// Default maximum UTF-16 code-unit length of one complete reminder (dsh
/// `DEFAULT_MAX_REMINDER_CHARS`).
pub const DEFAULT_MAX_REMINDER_CHARS: usize = 16 * 1024;

/// The reminder guidance paragraph (dsh `REMINDER_GUIDANCE`,
/// source-verbatim).
pub const REMINDER_GUIDANCE: &str = "An open task list has remained unchanged while the work continued. Reconcile it with actual progress before proceeding when the list is still useful. Invoke `todo_write` with `todos` set to the entire replacement array: move finished work to `completed` as soon as it finishes, mark work currently underway `in_progress`, and leave later work `pending`. Rebuild the array when its items no longer match the task. If tracking adds no value, clear the recorded list with `todos: []`. Keep this maintenance note out of the response to the user.";

/// The reminder header (dsh `REMINDER_PREFIX`, the three joined lines).
pub const REMINDER_PREFIX: &str = concat!(
    "<system-reminder>\n",
    "An open task list has remained unchanged while the work continued. Reconcile it with actual progress before proceeding when the list is still useful. Invoke `todo_write` with `todos` set to the entire replacement array: move finished work to `completed` as soon as it finishes, mark work currently underway `in_progress`, and leave later work `pending`. Rebuild the array when its items no longer match the task. If tracking adds no value, clear the recorded list with `todos: []`. Keep this maintenance note out of the response to the user.\n",
    "\n",
    "Current todo list:"
);

/// The reminder footer (dsh `REMINDER_SUFFIX`).
pub const REMINDER_SUFFIX: &str = "</system-reminder>";

/// The truncation marker inside a capped reminder (dsh
/// `TRUNCATION_NOTICE`).
pub const TRUNCATION_NOTICE: &str = "[todo items outside this excerpt omitted; rebuild or clear the list instead of guessing their contents]";

/// The minimum character cap required to retain fixed guidance and the
/// truncation marker (dsh `MIN_REMINDER_CHARS`, the joined UTF-16 length;
/// the fixed text is ASCII so the byte length is the same).
pub const MIN_REMINDER_CHARS: usize =
    REMINDER_PREFIX.len() + 1 + TRUNCATION_NOTICE.len() + 1 + REMINDER_SUFFIX.len();

/// Resolved `tool-todo` reminder configuration (dsh `ReminderConfig`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderConfig {
    /// Whether stale-list reminders are injected on accepted steps.
    pub enabled: bool,
    /// Completed model steps between reminders.
    pub interval_steps: u64,
    /// Maximum UTF-16 code units in one complete model-visible reminder.
    pub max_reminder_chars: usize,
}

impl Default for ReminderConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_steps: DEFAULT_INTERVAL_STEPS,
            max_reminder_chars: DEFAULT_MAX_REMINDER_CHARS,
        }
    }
}

impl ReminderConfig {
    /// Parses the `reminder` sub-object of the `fr-tools-builtin` row
    /// (`enabled`, `interval-steps`, `max-reminder-chars`); omitted fields
    /// use the dsh defaults.
    ///
    /// # Errors
    ///
    /// Returns the refusal text for a non-boolean switch, an interval that
    /// is not a positive integer, or a character cap below the minimum.
    pub fn parse(config: &Value) -> Result<Self, String> {
        let Some(reminder) = config.get("reminder").and_then(Value::as_object) else {
            return Ok(Self::default());
        };
        let enabled = match reminder.get("enabled") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(other) => {
                return Err(format!(
                    "tools-builtin: reminder.enabled must be a boolean, got {other}"
                ));
            }
        };
        let interval_steps = match reminder.get("interval-steps") {
            None | Some(Value::Null) => DEFAULT_INTERVAL_STEPS,
            Some(value) => value.as_u64().filter(|steps| *steps >= 1).ok_or_else(|| {
                "tools-builtin: reminder.interval-steps must be a positive integer".to_owned()
            })?,
        };
        let max_reminder_chars = match reminder.get("max-reminder-chars") {
            None | Some(Value::Null) => DEFAULT_MAX_REMINDER_CHARS,
            Some(value) => value
                .as_u64()
                .and_then(|chars| usize::try_from(chars).ok())
                .filter(|chars| *chars >= MIN_REMINDER_CHARS)
                .ok_or_else(|| {
                    format!(
                        "tools-builtin: reminder.max-reminder-chars must be an integer of at least {MIN_REMINDER_CHARS}"
                    )
                })?,
        };
        Ok(Self {
            enabled,
            interval_steps,
            max_reminder_chars,
        })
    }
}

/// One session's reminder schedule state (dsh `todoReminderStateSchema`).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoReminderState {
    /// The unfinished items of the latest `todo/write`, or `None` when the
    /// list is absent or every item completed.
    pub unfinished_todos: Option<Vec<TodoItem>>,
    /// Completed `assistant/message` events since the latest Todo write or
    /// reminder.
    pub assistant_messages_since_anchor: u64,
}

impl TodoReminderState {
    /// Applies one session event to the state (dsh `apply`).
    pub fn apply_event(&mut self, event: &Value) {
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            return;
        };
        match kind {
            crate::todo::CHANGE_EVENT => {
                let Some(todos) = event
                    .pointer("/data/todos")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<Vec<TodoItem>>(value).ok())
                else {
                    return;
                };
                let unfinished = todos
                    .iter()
                    .any(|item| item.status != "completed")
                    .then_some(todos);
                self.unfinished_todos = unfinished;
                self.assistant_messages_since_anchor = 0;
            }
            fr_wire::event::event_type::USER_MESSAGE
                if event.pointer("/data/source/kind").and_then(Value::as_str)
                    == Some(REMINDER_SOURCE_NAME) =>
            {
                self.assistant_messages_since_anchor = 0;
            }
            fr_wire::event::event_type::ASSISTANT_MESSAGE if self.unfinished_todos.is_some() => {
                self.assistant_messages_since_anchor =
                    self.assistant_messages_since_anchor.saturating_add(1);
            }
            _ => {}
        }
    }
}

/// Folds a batch of stored events over an optional seed (the projection
/// fold endpoint payload: `{seed?, events}`).
#[must_use]
pub fn fold_request(request: &Value) -> TodoReminderState {
    let mut state = request
        .get("seed")
        .filter(|seed| !seed.is_null())
        .cloned()
        .and_then(|seed| serde_json::from_value::<TodoReminderState>(seed).ok())
        .unwrap_or_default();
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            state.apply_event(event);
        }
    }
    state
}

/// The UTF-16 code-unit length (the JS `String.length` parity for the
/// character caps).
#[must_use]
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// Renders one reminder message text, applying `max_chars` with the dsh
/// keep-around-the-first-unfinished-item truncation.
#[must_use]
pub fn render_reminder(todos: &[TodoItem], max_chars: usize) -> String {
    let lines: Vec<String> = todos
        .iter()
        .enumerate()
        .map(|(index, todo)| {
            format!(
                "{}. [{}] {}",
                index + 1,
                todo.status,
                serde_json::to_string(&todo.content).unwrap_or_default()
            )
        })
        .collect();
    let complete = format!("{REMINDER_PREFIX}\n{}\n{REMINDER_SUFFIX}", lines.join("\n"));
    if utf16_len(&complete) <= max_chars {
        return complete;
    }
    let first_unfinished = todos
        .iter()
        .position(|todo| todo.status != "completed")
        .unwrap_or_else(|| todos.len().saturating_sub(1));
    let mut before: Vec<String> = lines[..first_unfinished].to_vec();
    let anchor = lines.get(first_unfinished).cloned().unwrap_or_default();
    let after: Vec<String> = lines
        .iter()
        .skip(first_unfinished.saturating_add(1))
        .cloned()
        .collect();
    let mut kept: Vec<String> = Vec::new();
    let mut chars = MIN_REMINDER_CHARS;
    let take = |line: &str, prepend: bool, kept: &mut Vec<String>, chars: &mut usize| {
        let line_chars = utf16_len(line).saturating_add(1);
        if chars.saturating_add(line_chars) > max_chars {
            return false;
        }
        if prepend {
            kept.insert(0, line.to_owned());
        } else {
            kept.push(line.to_owned());
        }
        *chars += line_chars;
        true
    };
    if take(&anchor, false, &mut kept, &mut chars) {
        if let Some(adjacent) = before.last().cloned() {
            if take(&adjacent, true, &mut kept, &mut chars) {
                let () = before.pop().map_or((), |_| ());
            } else {
                before.clear();
            }
        }
        for line in &after {
            if !take(line, false, &mut kept, &mut chars) {
                break;
            }
        }
        for line in before.iter().rev() {
            if !take(line, true, &mut kept, &mut chars) {
                break;
            }
        }
    }
    let mut body: Vec<String> = Vec::with_capacity(kept.len() + 2);
    body.extend(kept);
    body.push(TRUNCATION_NOTICE.to_owned());
    format!("{REMINDER_PREFIX}\n{}\n{REMINDER_SUFFIX}", body.join("\n"))
}

/// Builds one reminder user message (the dsh `createUserMessage` shape:
/// snapshot form with one attributed section).
#[must_use]
pub fn reminder_message(text: &str) -> Value {
    json!({
        "role": "user",
        "id": uuid::Uuid::new_v4().to_string(),
        "content": [{ "type": "text", "text": text }],
        "source": {
            "kind": REMINDER_SOURCE_NAME,
            "form": "snapshot",
            "sections": [{ "name": REMINDER_SOURCE_NAME, "text": text }],
        },
    })
}

/// One session's incremental fold cell: the state and the stored-log index
/// it was folded through.
#[derive(Debug, Clone)]
struct ReminderCell {
    state: TodoReminderState,
    folded_upto: u64,
}

/// The reminder runtime: the resolved config and the per-session fold
/// cells.
pub struct ReminderRuntime {
    config: ReminderConfig,
    cells: Mutex<HashMap<String, ReminderCell>>,
}

impl std::fmt::Debug for ReminderRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReminderRuntime")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl ReminderRuntime {
    /// Assembles the runtime over one resolved reminder config.
    #[must_use]
    pub fn new(config: ReminderConfig) -> Self {
        Self {
            config,
            cells: Mutex::new(HashMap::new()),
        }
    }

    /// The resolved reminder configuration.
    #[must_use]
    pub const fn config(&self) -> &ReminderConfig {
        &self.config
    }

    /// Drops one disposed session's fold cell (the disposal edge).
    pub fn forget_session(&self, session_id: &str) {
        if let Ok(mut cells) = self.cells.lock() {
            let () = cells.remove(session_id).map_or((), |_| ());
        }
    }

    /// Returns the reminder message due at this accepted pre-step, when
    /// the session has an unfinished list unchanged for the configured
    /// number of model steps and `todo_write` is visible to the agent.
    ///
    /// A failed read degrades to no reminder rather than blocking the
    /// step; the refusal is reported on stderr.
    #[must_use]
    pub fn reminder_for(&self, link: &HostLink, session_id: &str) -> Option<Value> {
        if !self.config.enabled {
            return None;
        }
        if !tool_available(link, session_id) {
            return None;
        }
        let state = self.advance_cell(link, session_id)?;
        let todos = state
            .unfinished_todos
            .filter(|_| state.assistant_messages_since_anchor >= self.config.interval_steps)?;
        Some(reminder_message(&render_reminder(
            &todos,
            self.config.max_reminder_chars,
        )))
    }

    /// Reads the committed log tail and advances the session cell; `None`
    /// when the read is refused.
    fn advance_cell(&self, link: &HostLink, session_id: &str) -> Option<TodoReminderState> {
        let (seed, folded) = {
            let cells = self.cells.lock().ok()?;
            cells.get(session_id).map_or_else(
                || (TodoReminderState::default(), 0),
                |cell| (cell.state.clone(), cell.folded_upto),
            )
        };
        let Some((state, total)) = read_and_fold(link, session_id, seed, folded) else {
            eprintln!(
                "fr: tools-builtin: todo reminder skipped; the stored-log read for session \"{session_id}\" was refused"
            );
            return None;
        };
        let mut cells = self.cells.lock().ok()?;
        cells.insert(
            session_id.to_owned(),
            ReminderCell {
                state: state.clone(),
                folded_upto: total,
            },
        );
        drop(cells);
        Some(state)
    }
}

/// Reads the stored log tail from `folded` and folds the reminder events.
fn read_and_fold(
    link: &HostLink,
    session_id: &str,
    seed: TodoReminderState,
    folded: u64,
) -> Option<(TodoReminderState, u64)> {
    let body = serde_json::to_vec(&json!({
        "id": session_id,
        "from": folded,
        "includeSurface": false,
        "types": [
            crate::todo::CHANGE_EVENT,
            fr_wire::event::event_type::USER_MESSAGE,
            fr_wire::event::event_type::ASSISTANT_MESSAGE,
        ],
        "dataFields": {
            crate::todo::CHANGE_EVENT: ["todos"],
            fr_wire::event::event_type::USER_MESSAGE: ["source"],
            fr_wire::event::event_type::ASSISTANT_MESSAGE: [],
        },
    }))
    .ok()?;
    let reply = link
        .require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &body,
        )
        .ok()?;
    let log: Value = serde_json::from_slice(&reply).ok()?;
    let events = log.get("events").and_then(Value::as_array)?;
    let mut state = seed;
    for event in events {
        state.apply_event(event);
    }
    let total = log
        .get("total")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| folded.saturating_add(u64::try_from(events.len()).unwrap_or(u64::MAX)));
    Some((state, total))
}

/// Whether `todo_write` is available to the calling agent (the dsh
/// `ctx.tools.get(TODO_WRITE_TOOL_NAME, agent) !== undefined` gate).
fn tool_available(link: &HostLink, session_id: &str) -> bool {
    let Ok(payload) = serde_json::to_vec(&json!({ "agent": session_id })) else {
        return false;
    };
    let Ok(reply) = link.require(
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_WIRE_SCHEMAS,
        &payload,
    ) else {
        eprintln!(
            "fr: tools-builtin: todo reminder skipped; the tool availability read for session \"{session_id}\" was refused"
        );
        return false;
    };
    let Ok(document) = serde_json::from_slice::<Value>(&reply) else {
        return false;
    };
    document
        .get("availableNames")
        .and_then(Value::as_array)
        .is_some_and(|names| {
            names
                .iter()
                .any(|name| name.as_str() == Some(crate::todo::TODO_WRITE_TOOL_NAME))
        })
}

#[cfg(test)]
mod tests;
