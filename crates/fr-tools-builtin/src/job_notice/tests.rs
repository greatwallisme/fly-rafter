// Rust guideline compliant 2026-12-29
//! The job notice module tests.

use super::*;
use crate::job_tools::{BAKED_DELIVERY, BAKED_WAKE_BUDGET};

fn settled_view() -> Value {
    json!({
        "id": "bash-abc123",
        "kind": "bash",
        "label": "long build",
        "status": "completed",
        "detail": "exit 0",
        "startedAt": 1.0,
        "finishedAt": 2.0,
        "output": { "total": 4, "earliest": 0 },
    })
}

fn channel_state(inline_bytes: usize) -> (NoticeState, mpsc::Receiver<NoticeTask>) {
    let (sender, receiver) = mpsc::channel();
    (
        NoticeState::new(sender, BAKED_DELIVERY, BAKED_WAKE_BUDGET, inline_bytes),
        receiver,
    )
}

#[test]
fn notice_detail_uses_the_first_label_line_and_bounds_it() {
    let job = json!({
        "id": "j1",
        "kind": "bash",
        "label": "  first line\nsecond line",
        "status": "completed",
        "startedAt": 1.0,
    });
    assert_eq!(
        notice_detail(&job),
        " (bash: first line\u{2026}) finished [status: completed]"
    );
    let long = json!({
        "id": "j1",
        "kind": "bash",
        "label": "x".repeat(200),
        "status": "completed",
        "startedAt": 1.0,
    });
    let detail = notice_detail(&long);
    assert!(detail.contains('\u{2026}'));
    assert!(
        detail.chars().count() <= 165,
        "the bounded label caps the detail: {}",
        detail.chars().count()
    );
}

#[test]
fn completion_notice_ladder_walks_every_rung() {
    let complete = json!({
        "id": "j1",
        "kind": "bash",
        "label": "build",
        "status": "completed",
        "startedAt": 1.0,
    });
    assert_eq!(
        fit_completion_notice(&complete),
        "background job j1 (bash: build) finished [status: completed]. Read its output with job_output."
    );
    let mut capped = complete.clone();
    capped["output_limit_bytes"] = json!(40.0);
    assert_eq!(
        fit_completion_notice(&capped),
        "background job j1\nDone; job_output."
    );
    capped["output_limit_bytes"] = json!(20.0);
    assert_eq!(fit_completion_notice(&capped), "job_list");

    let mut long = complete;
    long["id"] = json!("bash-0123456789abcdef");
    long["output_limit_bytes"] = json!(42.0);
    assert_eq!(
        fit_completion_notice(&long),
        "background job ended; use job_list for id."
    );
}

#[test]
fn completion_notice_fixed_rung_retains_the_detail_head() {
    let detail = format!(
        " (bash: build) finished [status: completed, {}]",
        "x".repeat(120)
    );
    let prefix = "background job j1";
    let fixed = format!("{prefix}\n[notice truncated]\nDone; job_output.");
    let retained = 80 - fixed.len();
    let fitted = fit_completion_notice(&json!({
        "id": "j1",
        "kind": "bash",
        "label": "build",
        "status": "completed",
        "detail": "x".repeat(120),
        "startedAt": 1.0,
        "output_limit_bytes": json!(80.0),
    }));
    let expected = format!(
        "{prefix}{}\n[notice truncated]\nDone; job_output.",
        &detail[..retained]
    );
    assert_eq!(fitted, expected);
}

#[test]
fn notice_message_carries_the_source_and_form() {
    let message = notice_message(&settled_view());
    assert_eq!(message["role"], "user");
    assert_eq!(message["source"]["kind"], "tool-jobs");
    assert_eq!(message["source"]["form"], "notice");
    assert_eq!(
        message["source"]["summary"],
        "bash long build [status: completed, exit 0]"
    );
    assert_eq!(
        message["content"][0]["text"],
        "background job bash-abc123 (bash: long build) finished [status: completed, exit 0]. Read its output with job_output."
    );
}

#[test]
fn inline_notice_carries_output_when_it_fits_both_caps() {
    let job = json!({
        "id": "j1",
        "kind": "bash",
        "label": "build",
        "status": "completed",
        "startedAt": 1.0,
        "output": { "total": 4, "earliest": 0 },
    });
    assert_eq!(
        inline_completion_notice(&job, "done\n", 2048).as_deref(),
        Some("background job j1 (bash: build) finished [status: completed]. Output:\ndone")
    );
    assert_eq!(
        inline_completion_notice(&job, "", 2048).as_deref(),
        Some("background job j1 (bash: build) finished [status: completed]. No new output.")
    );
    assert_eq!(inline_completion_notice(&job, "done", 10), None);
    let mut limited = job;
    limited["output_limit_bytes"] = json!(10.0);
    assert_eq!(inline_completion_notice(&limited, "done", 2048), None);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the three delivery arms each need their own scripted closures; splitting them would hide the budget's spend-exhaust-reset arc"
)]
fn delivery_walks_the_wakeup_inject_and_budget_arms() {
    let (state, _receiver) = channel_state(2048);
    let message = json!({ "id": "m1" });
    let calls = Mutex::new(Vec::new());
    state.deliver(
        "s1",
        &message,
        |session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("followup", session.to_owned()));
            true
        },
        |_session, _message| false,
    );
    let calls = calls.lock().expect("lock");
    assert_eq!(calls.len(), 1, "the idle wakeup arm followups: {calls:?}");
    drop(calls);

    let (sender, _receiver) = mpsc::channel();
    let budgeted = NoticeState::new(sender, CompletionDelivery::Wakeup, Some(1), 2048);
    let calls = Mutex::new(Vec::new());
    budgeted.deliver(
        "s1",
        &message,
        |session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("followup", session.to_owned()));
            true
        },
        |session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("inject", session.to_owned()));
            true
        },
    );
    budgeted.deliver(
        "s1",
        &message,
        |session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("followup", session.to_owned()));
            true
        },
        |session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("inject", session.to_owned()));
            true
        },
    );
    budgeted.reset_wake_budget("s1");
    budgeted.deliver(
        "s1",
        &message,
        |session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("followup", session.to_owned()));
            true
        },
        |session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("inject", session.to_owned()));
            true
        },
    );
    let calls = calls.lock().expect("lock");
    assert_eq!(
        calls.as_slice(),
        [
            ("followup", "s1".to_owned()),
            ("inject", "s1".to_owned()),
            ("followup", "s1".to_owned()),
        ],
        "the first wake spends, the second injects, the reset restores: {calls:?}"
    );
    drop(calls);

    let (sender, _receiver) = mpsc::channel();
    let quiet = NoticeState::new(sender, CompletionDelivery::Quiet, None, 2048);
    let calls = Mutex::new(Vec::new());
    quiet.deliver(
        "s1",
        &message,
        |_session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("followup", "s1".to_owned()));
            true
        },
        |_session, _message| {
            calls
                .lock()
                .expect("lock")
                .push(("inject", "s1".to_owned()));
            true
        },
    );
    assert_eq!(
        calls.lock().expect("lock").as_slice(),
        [("inject", "s1".to_owned())],
        "quiet delivery never follows up"
    );
}

#[test]
fn pending_notices_resolve_by_logged_message_and_inline_flag() {
    let (state, _receiver) = channel_state(2048);
    state.record_pending(
        "inline-job",
        PendingNotice {
            owner: "s1".to_owned(),
            message_id: "m-inline".to_owned(),
            inline: true,
            held: Some("read".to_owned()),
        },
    );
    state.record_pending(
        "held-job",
        PendingNotice {
            owner: "s1".to_owned(),
            message_id: "m-held".to_owned(),
            inline: false,
            held: Some("read".to_owned()),
        },
    );
    state.record_pending(
        "bare-job",
        PendingNotice {
            owner: "s1".to_owned(),
            message_id: "m-bare".to_owned(),
            inline: false,
            held: None,
        },
    );
    // A foreign owner or message id leaves every entry alone.
    state.resolve_logged_notice("s2", "m-inline");
    state.resolve_logged_notice("s1", "m-other");
    assert!(state.take_pending("inline-job").is_some());
    state.record_pending(
        "inline-job",
        PendingNotice {
            owner: "s1".to_owned(),
            message_id: "m-inline".to_owned(),
            inline: true,
            held: Some("read".to_owned()),
        },
    );
    state.resolve_logged_notice("s1", "m-inline");
    assert!(state.take_pending("inline-job").is_none());
    state.resolve_logged_notice("s1", "m-bare");
    assert!(state.take_pending("bare-job").is_none());
    // The held-only notice stays for job_output.
    state.resolve_logged_notice("s1", "m-held");
    assert_eq!(
        state
            .take_pending("held-job")
            .and_then(|notice| notice.held),
        Some("read".to_owned())
    );
}

/// The scripted host for the consuming-read and inbox-removal requires.
struct ScriptHost {
    read_body: Value,
    calls: Mutex<Vec<(String, Value)>>,
}

unsafe extern "C" fn script_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked script double the test owns.
    let script = unsafe { &*host.cast::<ScriptHost>() };
    // SAFETY: the host contract guarantees `service_len` readable bytes.
    let service = unsafe { std::slice::from_raw_parts(service, service_len) };
    let service = String::from_utf8_lossy(service).into_owned();
    let request: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: the host contract guarantees `in_len` readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(in_data, in_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    script
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((service, request));
    let reply = if method == fr_wire::services::jobs::METHOD_READ {
        script.read_body.clone()
    } else {
        json!({ "accepted": true, "found": true })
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
fn build_notice_inlines_a_small_read() {
    let read = json!({
        "chunks": [{ "at": 0.0, "text": "ok" }],
        "lossy": false,
        "job": settled_view(),
    });
    let host = Box::leak(Box::new(ScriptHost {
        read_body: read,
        calls: Mutex::new(Vec::new()),
    }));
    let link = script_link(host);
    let (state, _receiver) = channel_state(2048);
    let job = json!({
        "id": "bash-abc123",
        "kind": "bash",
        "label": "long build",
        "owner": "s1",
        "status": "completed",
        "detail": "exit 0",
        "startedAt": 1.0,
        "output": { "total": 2, "earliest": 0 },
    });
    let message = build_notice(
        &state,
        &link,
        &NoticeTask {
            session_id: "s1".to_owned(),
            job,
        },
    );
    let text = message["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("Output:\nok"), "inline text: {text}");
    let pending = state.take_pending("bash-abc123").expect("pending recorded");
    assert!(pending.inline);
    assert_eq!(pending.held.as_deref(), Some("ok"));
    let calls = host
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "jobs");
    assert_eq!(calls[0].1["caller"], "s1");
}

#[test]
fn build_notice_holds_the_read_when_the_notice_exceeds_the_inline_cap() {
    let read = json!({
        "chunks": [{ "at": 0.0, "text": "ok" }],
        "lossy": false,
        "job": settled_view(),
    });
    let host = Box::leak(Box::new(ScriptHost {
        read_body: read,
        calls: Mutex::new(Vec::new()),
    }));
    let link = script_link(host);
    // The read is taken (total 2 <= 20) but the complete notice is longer
    // than the inline cap, so it stays on the ladder and holds the read.
    let (state, _receiver) = channel_state(20);
    let job = json!({
        "id": "bash-abc123",
        "kind": "bash",
        "label": "long build",
        "owner": "s1",
        "status": "completed",
        "detail": "exit 0",
        "startedAt": 1.0,
        "output": { "total": 2, "earliest": 0 },
    });
    let message = build_notice(
        &state,
        &link,
        &NoticeTask {
            session_id: "s1".to_owned(),
            job,
        },
    );
    let text = message["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.ends_with("Read its output with job_output."));
    let pending = state.take_pending("bash-abc123").expect("pending recorded");
    assert!(!pending.inline);
    assert_eq!(pending.held.as_deref(), Some("ok"));
}

#[test]
fn consume_pending_notice_withdraws_the_message_and_prepends_the_held_read() {
    let host = Box::leak(Box::new(ScriptHost {
        read_body: Value::Null,
        calls: Mutex::new(Vec::new()),
    }));
    let link = script_link(host);
    let (state, _receiver) = channel_state(2048);
    state.record_pending(
        "j1",
        PendingNotice {
            owner: "s1".to_owned(),
            message_id: "m1".to_owned(),
            inline: false,
            held: Some("held\n".to_owned()),
        },
    );
    let mut value = json!({ "text": "tail", "job": settled_view() });
    consume_pending_notice(&state, Some(&link), &json!({ "job_id": "j1" }), &mut value);
    assert_eq!(value["text"], "held\ntail");
    let calls = host
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "agent");
    assert_eq!(calls[0].1["sessionId"], "s1");
    assert_eq!(calls[0].1["itemId"], "m1");
    assert_eq!(calls[0].1["action"]["kind"], "remove");
}
