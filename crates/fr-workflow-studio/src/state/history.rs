// Rust guideline compliant 2026-12-23
//! Paged durable-history and Inspector-preview reads for Studio state.

use fr_host_link::HostLink;
use fr_wire::services::{session_persistence, workflow as workflow_wire};
use serde_json::{Value, json};

use super::{InspectorPreview, MAX_PREVIEW_LINES, StudioState, require_json, truncate_activity};

/// The initial page width in events for paged history reads.
const PAGE_EVENTS: u64 = 128;
/// The raw event tail read for the Inspector preview.
const PREVIEW_TAIL_EVENTS: u64 = 512;
/// The preview event types (the four rendered kinds).
const PREVIEW_TYPES: &[&str] = &[
    "tool/call",
    "tool/result",
    "user/message",
    "assistant/message",
];

fn is_reply_ceiling(error: &str) -> bool {
    error.contains("ABI reply ceiling") || error.contains("reply still exceeds")
}

fn is_not_live(error: &str) -> bool {
    error.contains("is not live in this store")
}

fn live_total(link: &HostLink, id: &str) -> Result<u64, String> {
    let reply = require_json(
        link,
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_READ,
        &json!({ "id": id, "includeEvents": false, "includeSurface": false }),
    )?;
    reply
        .get("total")
        .and_then(Value::as_u64)
        .ok_or_else(|| "session read probe reply lacks total".to_owned())
}

fn live_range(
    link: &HostLink,
    id: &str,
    start: u64,
    end: u64,
    types: Option<&[&str]>,
) -> Result<Vec<Value>, String> {
    let mut events = Vec::new();
    let mut from = start;
    let mut page = PAGE_EVENTS.min(end.saturating_sub(start).max(1));
    while from < end {
        let to = from.saturating_add(page).min(end);
        let mut payload = json!({
            "id": id,
            "from": from,
            "to": to,
            "includeSurface": false,
        });
        if let Some(types) = types {
            payload["types"] = json!(types);
        }
        match require_json(
            link,
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &payload,
        ) {
            Ok(reply) => {
                let Some(raw) = reply.get("events").and_then(Value::as_array) else {
                    return Err("session read reply requires an events array".to_owned());
                };
                events.extend(raw.iter().cloned());
                from = to;
            }
            Err(error) if page > 1 && is_reply_ceiling(&error) => {
                page = ((to - from) / 2).max(1);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(events)
}

fn cold_total(link: &HostLink, id: &str) -> Result<Option<u64>, String> {
    let reply = require_json(
        link,
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_COLD_READ,
        &json!({ "id": id, "includeEvents": false }),
    )?;
    let Some(log) = reply.get("log") else {
        return Ok(None);
    };
    Ok(Some(log.get("total").and_then(Value::as_u64).unwrap_or(0)))
}

fn cold_range(link: &HostLink, id: &str, start: u64, end: u64) -> Result<Vec<Value>, String> {
    let mut events = Vec::new();
    let mut from = start;
    let mut page = PAGE_EVENTS.min(end.saturating_sub(start).max(1));
    while from < end {
        let to = from.saturating_add(page).min(end);
        let payload = json!({
            "id": id,
            "from": from,
            "to": to,
            "includeEvents": true,
        });
        match require_json(
            link,
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &payload,
        ) {
            Ok(reply) => {
                let Some(raw) = reply
                    .get("log")
                    .and_then(|log| log.get("events"))
                    .and_then(Value::as_array)
                else {
                    return Err("persisted cold read reply requires a log events array".to_owned());
                };
                if raw.is_empty() && from < to {
                    return Err(format!(
                        "persisted cold read page {from}..{to} returned no events"
                    ));
                }
                events.extend(raw.iter().cloned());
                from = to;
            }
            Err(error) if page > 1 && is_reply_ceiling(&error) => {
                page = ((to - from) / 2).max(1);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(events)
}

impl StudioState {
    /// Loads the session's durable workflow records (live, paged on the ABI
    /// reply ceiling, with the cold paged fallback).
    pub(super) fn load_history(&mut self, link: &HostLink, agent: &str) -> Result<(), String> {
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
            Err(live_error) if is_reply_ceiling(&live_error) => {
                let total = live_total(link, agent)?;
                let events = live_range(link, agent, 0, total, Some(&types))?;
                for event in &events {
                    self.fold_record_value(event);
                }
                Ok(())
            }
            Err(live_error) => self
                .load_cold_history(link, agent)
                .map_err(|cold_error| format!("{live_error}; cold fallback: {cold_error}")),
        }
    }

    fn load_cold_history(&mut self, link: &HostLink, agent: &str) -> Result<(), String> {
        let Some(total) = cold_total(link, agent)? else {
            return Ok(());
        };
        let events = cold_range(link, agent, 0, total)?;
        for event in &events {
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            if workflow_wire::ALL_RECORD_TYPES.contains(&kind) {
                self.fold_record_value(event);
            }
        }
        Ok(())
    }

    /// Refreshes the selected child's preview at most every 500 ms while
    /// the Inspector is open.
    pub(super) fn maybe_refresh_preview(&mut self, link: &HostLink, now: i64) {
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
        match Self::read_preview_events(link, child_id) {
            Ok(events) => InspectorPreview {
                lines: preview_lines(&events),
                refreshed_ms: now,
                error: None,
            },
            Err(error) => InspectorPreview {
                lines: Vec::new(),
                refreshed_ms: now,
                error: Some(error),
            },
        }
    }

    fn read_preview_events(link: &HostLink, child_id: &str) -> Result<Vec<Value>, String> {
        let probe = require_json(
            link,
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &json!({ "id": child_id, "includeEvents": false, "includeSurface": false }),
        );
        match probe {
            Ok(reply) => {
                if let Some(events) = reply
                    .get("events")
                    .and_then(Value::as_array)
                    .filter(|events| !events.is_empty())
                {
                    return Ok(events.clone());
                }
                let total = reply.get("total").and_then(Value::as_u64).unwrap_or(0);
                let from = total.saturating_sub(PREVIEW_TAIL_EVENTS);
                if from >= total {
                    return Ok(Vec::new());
                }
                live_range(link, child_id, from, total, Some(PREVIEW_TYPES))
            }
            Err(error) if is_not_live(&error) => {
                let Some(total) = cold_total(link, child_id)? else {
                    return Ok(Vec::new());
                };
                let from = total.saturating_sub(PREVIEW_TAIL_EVENTS);
                if from >= total {
                    return Ok(Vec::new());
                }
                cold_range(link, child_id, from, total)
            }
            Err(error) if is_reply_ceiling(&error) => {
                let total = live_total(link, child_id)?;
                let from = total.saturating_sub(PREVIEW_TAIL_EVENTS);
                if from >= total {
                    return Ok(Vec::new());
                }
                live_range(link, child_id, from, total, Some(PREVIEW_TYPES))
            }
            Err(error) => Err(error),
        }
    }
}

fn preview_lines(events: &[Value]) -> Vec<String> {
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
    lines
}
