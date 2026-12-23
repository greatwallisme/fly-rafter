use super::{
    Ask, AskKind, INTERACTION_METHOD_APPROVAL, INTERACTION_METHOD_DESCRIBE,
    INTERACTION_METHOD_QUESTION, INTERACTION_WAIT_SLICE, PLUGIN_NAME, PROVIDED_INTERACTION,
    PROVIDED_STARTUP, STARTUP_METHOD_ADOPT_FACTS, STARTUP_METHOD_DESCRIBE, STARTUP_METHOD_FACTS,
    ShellState, writeln_stderr,
};
use crate::model::QuestionOptionView;
use crate::model::QuestionView;
use dougong_abi::ABI_VERSION;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use serde_json::Value;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Serves one startup method.
pub(super) fn serve_startup(
    state: &ShellState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    match method {
        STARTUP_METHOD_DESCRIBE => Ok(json!({
            "name": PLUGIN_NAME,
            "provides": [PROVIDED_STARTUP, PROVIDED_INTERACTION],
            "abiVersion": ABI_VERSION,
        })
        .to_string()
        .into_bytes()),
        STARTUP_METHOD_ADOPT_FACTS => {
            let facts: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("facts document decode: {error}"))?;
            state.adopt(facts);
            Ok(json!({ "adopted": true }).to_string().into_bytes())
        }
        STARTUP_METHOD_FACTS => {
            let facts = state
                .facts
                .lock()
                .ok()
                .and_then(|slot| slot.clone())
                .unwrap_or_else(|| json!({}));
            Ok(facts.to_string().into_bytes())
        }
        other => Err(format!("unknown tui-startup method {other}")),
    }
}

/// Serves one interaction method: the ask lanes park on the UI thread.
pub(super) fn serve_interaction(
    state: &ShellState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("tui-interaction payload must be JSON: {error}"))?
    };
    match method {
        INTERACTION_METHOD_DESCRIBE => Ok(json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_INTERACTION,
            "abiVersion": ABI_VERSION,
        })
        .to_string()
        .into_bytes()),
        INTERACTION_METHOD_APPROVAL => {
            let kind = AskKind::Approval {
                agent: request
                    .get("agent")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                tool: request
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "command".to_owned(),
                call_id: request
                    .get("call_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                subject: request
                    .get("subject")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                reason: request
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            let (tx, rx) = std::sync::mpsc::channel();
            if state.ask_tx.try_send(Ask { kind, reply: tx }).is_err() {
                return Ok(json!({ "answer": "delegate" }).to_string().into_bytes());
            }
            let reply = wait_for_ask_reply(state, &rx, state.interaction_budget());
            if reply.is_none() {
                let _ = writeln_stderr(
                    "fr: tui: the approval answerer left the wait without a reply \
                     (stop/budget/disconnect); delegating",
                );
            }
            Ok(reply.map_or_else(
                || json!({ "answer": "delegate" }).to_string().into_bytes(),
                |value| value.to_string().into_bytes(),
            ))
        }
        INTERACTION_METHOD_QUESTION => {
            let questions: Vec<QuestionView> = request
                .get("questions")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(question_view_of)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let kind = AskKind::Question {
                agent: request
                    .get("agent")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                call_id: request
                    .get("call_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                questions,
            };
            let (tx, rx) = std::sync::mpsc::channel();
            if state.ask_tx.try_send(Ask { kind, reply: tx }).is_err() {
                return Ok(json!({ "delegate": true }).to_string().into_bytes());
            }
            let reply = wait_for_ask_reply(state, &rx, state.interaction_budget());
            if reply.is_none() {
                let _ = writeln_stderr(
                    "fr: tui: the question answerer left the wait without a reply \
                     (stop/budget/disconnect); delegating",
                );
            }
            Ok(reply.map_or_else(
                || json!({ "delegate": true }).to_string().into_bytes(),
                |value| value.to_string().into_bytes(),
            ))
        }
        other => Err(format!("unknown tui-interaction method {other}")),
    }
}

/// Waits on one ask's reply lane without parking forever.
///
/// The serve arms run on the caller plugin's thread and hold the dougong
/// instance lock while parked, so the wait must be breakable. Three exits
/// beyond a real reply:
///
/// - `stop` flips (teardown or the UI loop's own exit): the UI thread is
///   gone or going, and nothing will ever consume the ask, so waiting
///   longer cannot change the outcome.
/// - The reply lane's sender was dropped without a reply: the parked ask
///   died with its owner thread.
/// - The `budget` elapses: the safety net that also bounds a legitimate
///   but very slow human answer (PRD 19.2 item 58 registers the
///   deviation from dsh's unbounded wait).
///
/// Every non-reply exit answers `None`, which the callers render as the
/// fail-closed delegate.
pub(super) fn wait_for_ask_reply(
    state: &ShellState,
    rx: &std::sync::mpsc::Receiver<Value>,
    budget: Duration,
) -> Option<Value> {
    let deadline = std::time::Instant::now() + budget;
    loop {
        if state.stop.load(Ordering::SeqCst) {
            return None;
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        match rx.recv_timeout(INTERACTION_WAIT_SLICE) {
            Ok(value) => return Some(value),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Parses one question payload into the dialog view.
pub(super) fn question_view_of(item: &Value) -> Option<QuestionView> {
    let options = item
        .get("options")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some(QuestionOptionView {
                        label: row.get("label")?.as_str()?.to_owned(),
                        description: row
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let approve = item
        .pointer("/intent/approve")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(QuestionView {
        id: item.get("id")?.as_str()?.to_owned(),
        header: item
            .get("header")
            .and_then(Value::as_str)
            .map(str::to_owned),
        question: item.get("question")?.as_str()?.to_owned(),
        detail: item
            .get("detail")
            .and_then(Value::as_str)
            .map(str::to_owned),
        options,
        multi_select: item
            .get("multiSelect")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        approve,
        plan_review: item
            .pointer("/intent/kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind == "plan-review"),
    })
}

pub(super) unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays alive until
    // `teardown` reclaims it (export-table contract).
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null per the host
        // contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let reply = if matches!(
        method,
        fr_wire::services::tui_view::METHOD_DESCRIBE
            | fr_wire::services::tui_view::METHOD_REGISTER
            | fr_wire::services::tui_view::METHOD_UNREGISTER
            | fr_wire::services::tui_view::METHOD_OPEN
            | fr_wire::services::tui_view::METHOD_CLOSE
    ) {
        match crate::tui_view::serve(&state.tui_view, &state.link, method, payload) {
            Ok((reply, changed)) => {
                if changed {
                    state.notify_view_changed();
                }
                Ok(reply)
            }
            Err(message) => Err(message),
        }
    } else if matches!(
        method,
        STARTUP_METHOD_DESCRIBE | STARTUP_METHOD_ADOPT_FACTS | STARTUP_METHOD_FACTS
    ) {
        serve_startup(state, method, payload)
    } else {
        serve_interaction(state, method, payload)
    };
    let reply = match reply {
        Ok(reply) => reply,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}
