// Rust guideline compliant 2026-12-29
//! The todo reminder module tests.

use super::*;

fn item(content: &str, status: &str) -> TodoItem {
    TodoItem {
        content: content.to_owned(),
        status: status.to_owned(),
    }
}

fn todo_write(items: &[(&str, &str)]) -> Value {
    serde_json::json!({
        "type": "todo/write",
        "data": {
            "todos": items
                .iter()
                .map(|(content, status)| serde_json::json!({ "content": content, "status": status }))
                .collect::<Vec<_>>(),
        },
    })
}

#[test]
fn config_defaults_and_validates_the_reminder_group() {
    let default = ReminderConfig::parse(&serde_json::json!({})).expect("defaults");
    assert_eq!(default, ReminderConfig::default());
    assert!(!default.enabled);
    assert_eq!(default.interval_steps, DEFAULT_INTERVAL_STEPS);
    assert_eq!(default.max_reminder_chars, DEFAULT_MAX_REMINDER_CHARS);

    let parsed = ReminderConfig::parse(&serde_json::json!({
        "reminder": {
            "enabled": true,
            "interval-steps": 3,
            "max-reminder-chars": MIN_REMINDER_CHARS,
        },
    }))
    .expect("valid");
    assert!(parsed.enabled);
    assert_eq!(parsed.interval_steps, 3);
    assert_eq!(parsed.max_reminder_chars, MIN_REMINDER_CHARS);

    ReminderConfig::parse(&serde_json::json!({ "reminder": { "enabled": "yes" } })).unwrap_err();
    ReminderConfig::parse(&serde_json::json!({ "reminder": { "interval-steps": 0 } })).unwrap_err();
    ReminderConfig::parse(&serde_json::json!({
        "reminder": { "max-reminder-chars": MIN_REMINDER_CHARS - 1 }
    }))
    .unwrap_err();
}

#[test]
fn fold_tracks_unfinished_lists_and_resets_on_reminders() {
    let mut state = TodoReminderState::default();
    assert_eq!(state.unfinished_todos, None);
    // An assistant message without an open list never advances the count.
    state.apply_event(&serde_json::json!({ "type": "assistant/message", "data": {} }));
    assert_eq!(state.assistant_messages_since_anchor, 0);

    state.apply_event(&todo_write(&[
        ("done", "completed"),
        ("active", "in_progress"),
        ("later", "pending"),
    ]));
    assert_eq!(state.unfinished_todos.as_ref().map(Vec::len), Some(3));
    assert_eq!(state.assistant_messages_since_anchor, 0);
    state.apply_event(&serde_json::json!({ "type": "assistant/message", "data": {} }));
    state.apply_event(&serde_json::json!({ "type": "assistant/message", "data": {} }));
    assert_eq!(state.assistant_messages_since_anchor, 2);

    // A user message with another source does not reset the anchor.
    state.apply_event(&serde_json::json!({
        "type": "user/message",
        "data": { "source": { "kind": "user" } },
    }));
    assert_eq!(state.assistant_messages_since_anchor, 2);

    // The reminder snapshot resets the count.
    state.apply_event(&serde_json::json!({
        "type": "user/message",
        "data": { "source": { "kind": "todo-reminder" } },
    }));
    assert_eq!(state.assistant_messages_since_anchor, 0);

    // An all-completed list clears the unfinished set.
    state.apply_event(&serde_json::json!({ "type": "assistant/message", "data": {} }));
    state.apply_event(&todo_write(&[("done", "completed")]));
    assert_eq!(state.unfinished_todos, None);
    assert_eq!(state.assistant_messages_since_anchor, 0);
}

#[test]
fn fold_request_resumes_from_a_seed() {
    let request = serde_json::json!({
        "seed": {
            "unfinishedTodos": [{ "content": "a", "status": "pending" }],
            "assistantMessagesSinceAnchor": 4,
        },
        "events": [{ "type": "assistant/message", "data": {} }],
    });
    let state = fold_request(&request);
    assert_eq!(state.assistant_messages_since_anchor, 5);
    assert_eq!(state.unfinished_todos, Some(vec![item("a", "pending")]));
}

#[test]
fn render_returns_the_complete_text_when_it_fits() {
    let todos = vec![item("write spec", "in_progress"), item("ship", "pending")];
    let text = render_reminder(&todos, DEFAULT_MAX_REMINDER_CHARS);
    assert_eq!(
        text,
        format!(
            "{REMINDER_PREFIX}\n1. [in_progress] \"write spec\"\n2. [pending] \"ship\"\n{REMINDER_SUFFIX}"
        )
    );
}

#[test]
fn render_caps_around_the_first_unfinished_item() {
    let anchor_content = "a".repeat(120);
    let mut todos = vec![
        item("first done", "completed"),
        item("second done", "completed"),
        item(&anchor_content, "in_progress"),
    ];
    for index in 0..10 {
        todos.push(item(&format!("trailing task {index}"), "pending"));
    }
    let anchor_line = format!("3. [in_progress] \"{anchor_content}\"");
    let adjacent_line = "2. [completed] \"second done\"";
    let after_one = "4. [pending] \"trailing task 0\"";
    let max = MIN_REMINDER_CHARS
        + 1
        + utf16_len(&anchor_line)
        + 1
        + utf16_len(adjacent_line)
        + 1
        + utf16_len(after_one);
    let text = render_reminder(&todos, max);
    assert!(text.contains(&anchor_line), "the anchor stays: {text}");
    assert!(
        text.contains(adjacent_line),
        "the adjacent line stays: {text}"
    );
    assert!(text.contains(after_one), "the following line stays: {text}");
    assert!(
        !text.contains("trailing task 9"),
        "the tail is dropped: {text}"
    );
    assert!(text.contains(TRUNCATION_NOTICE));
    assert!(utf16_len(&text) <= max);
}

#[test]
fn reminder_message_carries_the_snapshot_source() {
    let message = reminder_message("body");
    assert_eq!(message["role"], "user");
    assert_eq!(message["content"][0]["text"], "body");
    assert_eq!(message["source"]["kind"], "todo-reminder");
    assert_eq!(message["source"]["form"], "snapshot");
    assert_eq!(
        message["source"]["sections"],
        serde_json::json!([{ "name": "todo-reminder", "text": "body" }])
    );
    assert!(message["id"].as_str().is_some_and(|id| !id.is_empty()));
}

/// The scripted host for the runtime read path.
struct ScriptHost {
    available: Vec<&'static str>,
    events: Vec<Value>,
    total: u64,
    reads: std::sync::Mutex<Vec<Value>>,
}

impl ScriptHost {
    fn new(available: Vec<&'static str>, events: Vec<Value>) -> Self {
        let total = u64::try_from(events.len()).unwrap_or(0);
        Self {
            available,
            events,
            total,
            reads: std::sync::Mutex::new(Vec::new()),
        }
    }
}

unsafe extern "C" fn script_require(
    host: *mut std::ffi::c_void,
    _service: *const u8,
    _service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked script double the test owns.
    let script = unsafe { &*host.cast::<ScriptHost>() };
    let request: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: the host contract guarantees `in_len` readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(in_data, in_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    let reply = if method == fr_wire::services::tools::METHOD_WIRE_SCHEMAS {
        serde_json::json!({ "availableNames": script.available })
    } else if method == fr_wire::services::session_persistence::METHOD_SESSION_READ {
        script
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(request);
        serde_json::json!({ "events": script.events, "total": script.total })
    } else {
        return dougong_abi::STATUS_FAILED;
    };
    let body = serde_json::to_vec(&reply).unwrap_or_default();
    if body.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: the host contract guarantees the `cap`-sized out-buffer and
    // the writable `len` slot; the checked body fits inside `cap`.
    unsafe {
        std::ptr::copy_nonoverlapping(body.as_ptr(), out, body.len());
        *out_len = body.len();
    }
    dougong_abi::STATUS_OK
}

fn script_link(host: &'static ScriptHost) -> HostLink {
    let mut exports = fr_wire::vtable::inert_host_exports();
    exports.host_handle = std::ptr::from_ref(host)
        .cast_mut()
        .cast::<std::ffi::c_void>();
    exports.require = script_require;
    HostLink::new(exports)
}

#[test]
fn runtime_injects_when_the_interval_elapsed_and_todo_write_is_visible() {
    let events = vec![
        todo_write(&[("open", "pending")]),
        serde_json::json!({ "type": "assistant/message", "data": {} }),
        serde_json::json!({ "type": "assistant/message", "data": {} }),
    ];
    let host = Box::leak(Box::new(ScriptHost::new(vec!["todo_write"], events)));
    let link = script_link(host);
    let runtime = ReminderRuntime::new(ReminderConfig {
        enabled: true,
        interval_steps: 2,
        max_reminder_chars: DEFAULT_MAX_REMINDER_CHARS,
    });
    let message = runtime.reminder_for(&link, "s1").expect("due");
    assert_eq!(message["source"]["kind"], "todo-reminder");
    assert!(
        message["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("1. [pending] \"open\""))
    );
    let reads = host
        .reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0]["types"][0], "todo/write");
    drop(reads);

    // The next read resumes at the previous total (no refold).
    let _ = runtime.reminder_for(&link, "s1");
    let reads = host
        .reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(reads[1]["from"], 3);
}

#[test]
fn runtime_skips_when_disabled_hidden_or_below_interval() {
    let events = vec![
        todo_write(&[("open", "pending")]),
        serde_json::json!({ "type": "assistant/message", "data": {} }),
    ];
    let host = Box::leak(Box::new(ScriptHost::new(
        vec!["todo_write"],
        events.clone(),
    )));
    let link = script_link(host);
    let disabled = ReminderRuntime::new(ReminderConfig::default());
    assert!(disabled.reminder_for(&link, "s1").is_none());

    let enabled = ReminderRuntime::new(ReminderConfig {
        enabled: true,
        interval_steps: 2,
        max_reminder_chars: DEFAULT_MAX_REMINDER_CHARS,
    });
    assert!(
        enabled.reminder_for(&link, "s1").is_none(),
        "one step is below the interval"
    );

    let hidden = Box::leak(Box::new(ScriptHost::new(vec!["read"], events)));
    let hidden_link = script_link(hidden);
    assert!(
        enabled.reminder_for(&hidden_link, "s1").is_none(),
        "a hidden todo_write skips the reminder"
    );
    assert!(
        hidden
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "the log is not read when the tool is unavailable"
    );
}

#[test]
fn the_reminder_constants_pin_the_wire_and_schema_contract() {
    assert_eq!(
        crate::service::METHOD_TODO_REMINDER_PRE_STEP,
        fr_wire::services::builtin::METHOD_TODO_REMINDER_PRE_STEP
    );
    assert_eq!(MIN_REMINDER_CHARS, 702);
}
