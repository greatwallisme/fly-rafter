// Rust guideline compliant 2026-11-26
//! The four schedule tool bodies' wire forwarding (the 2026-11-26 W4
//! ruling: `fr-schedule` is the migrated standalone plugin; the tools
//! forward over the wire).
//!
//! The dsh `tool-schedule` execution order is kept arm-for-arm: the
//! caller arms, the local input validation, and then the
//! `ctx.schedule` service face — here a `require` whose reply value is
//! the tool value verbatim.
//!
//! The model input validation stays local (the dsh tool module
//! validates its tool arguments before touching the service), so a
//! refusal here never crosses the wire. The list-then-catalog miss
//! arms of `schedule_update` read through the same forwarded faces
//! (the dsh code reads the service; the wire is fr's transport for
//! that read).

use serde_json::{Value, json};

use fr_wire::services::schedule as schedule_wire;

/// The unavailable-face error (dsh `internalError`; the dsh tool body
/// answers the same value when the composition keeps the schedule
/// service off).
#[must_use]
fn internal_error() -> Value {
    json!({
        "code": "internal_error",
        "message": "The schedule operation failed.",
    })
}

/// Validates the delegation face of the calling session (dsh
/// `subagentCallerRefusal`; the depth wiring rides the schedule service
/// seams and the M1 composition reports zero until the delegation
/// registry lands — the caller face never refuses, the service-side
/// reminder-target refusal keeps the same constant).
const fn subagent_caller_refusal(_session: Option<&str>) -> Option<Value> {
    None
}

/// One forwarded call's outcome: the reply value, or the internal
/// error when the schedule face is unreachable (a transport refusal is
/// not a business value; the dsh operationError keeps tool failures as
/// values but a missing service is the internal arm).
fn forward(link: &crate::plugin_shell::HostLink, method: u32, payload: &Value) -> Value {
    let Ok(bytes) = serde_json::to_vec(payload) else {
        return internal_error();
    };
    let reply = link.require(schedule_wire::SERVICE_NAME, method, &bytes);
    // A non-JSON reply body is the same unavailable-face arm (the
    // transport gave bytes no tool value can ride).
    reply.map_or_else(
        |_cause| internal_error(),
        |body| serde_json::from_slice(&body).unwrap_or_else(|_error| internal_error()),
    )
}

/// Validates the create selector/content arms the open parameter root
/// cannot express (dsh `validateCreateArgs`).
pub fn validate_create_args(arguments: &Value) -> Option<Value> {
    let selector_count = [
        "after_seconds",
        "at",
        "every_seconds",
        "daily",
        "weekly",
        "cron",
    ]
    .iter()
    .filter(|key| arguments.get(**key).is_some())
    .count();
    let known = [
        "prompt",
        "title",
        "after_seconds",
        "at",
        "every_seconds",
        "daily",
        "weekly",
        "cron",
    ];
    let unknown = arguments
        .as_object()
        .is_some_and(|object| object.keys().any(|key| !known.contains(&key.as_str())));
    if unknown || selector_count != 1 {
        return Some(json!({
            "code": "invalid_selector",
            "message": "schedule_create accepts exactly one of after_seconds, at, every_seconds, daily, weekly, or cron.",
        }));
    }
    let prompt = arguments
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or("");
    if prompt.trim().is_empty() {
        return Some(json!({
            "code": "invalid_prompt",
            "message": "prompt must be non-empty after trimming.",
        }));
    }
    let title = arguments.get("title").and_then(Value::as_str).unwrap_or("");
    if title.trim().is_empty() {
        return Some(json!({
            "code": "invalid_prompt",
            "message": crate::schedule_domain::REQUIRED_TITLE_MESSAGE,
        }));
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the title cap is a validated positive constant"
    )]
    let title_cap = crate::schedule_domain::MAX_TITLE_LENGTH as usize;
    if title.trim().encode_utf16().count() > title_cap {
        return Some(json!({
            "code": "invalid_prompt",
            "message": format!("title must be at most {} characters.", crate::schedule_domain::MAX_TITLE_LENGTH),
        }));
    }
    if arguments.get("after_seconds").is_some() {
        let after = arguments.get("after_seconds");
        let integral = after.and_then(Value::as_i64).is_some();
        let positive = after
            .and_then(Value::as_f64)
            .is_some_and(|value| value > 0.0);
        if !integral || !positive {
            return Some(json!({
                "code": "invalid_rule",
                "message": "after_seconds must be a positive safe integer.",
            }));
        }
    }
    if arguments.get("every_seconds").is_some() {
        let every = arguments.get("every_seconds");
        if every.and_then(Value::as_i64).is_none() {
            return Some(json!({
                "code": "invalid_rule",
                "message": "every_seconds must be a safe integer.",
            }));
        }
        if let Err(error) = crate::schedule_domain::invalid_interval(every.and_then(Value::as_i64))
        {
            return Some(json!({ "code": error.code, "message": error.message }));
        }
    }
    None
}

/// Validates the update content arms the open parameter root cannot
/// express (dsh `validateUpdateArgs` arm-for-arm: the selector cap, the
/// id grammar, the no-change refusal, and the title/prompt texts).
pub fn validate_update_args(arguments: &Value) -> Option<Value> {
    let selectors = ["at", "every_seconds", "daily", "weekly", "cron"]
        .iter()
        .filter(|key| arguments.get(**key).is_some())
        .count();
    let known = [
        "id",
        "title",
        "prompt",
        "at",
        "every_seconds",
        "daily",
        "weekly",
        "cron",
    ];
    let unknown = arguments
        .as_object()
        .is_some_and(|object| object.keys().any(|key| !known.contains(&key.as_str())));
    if unknown || selectors > 1 {
        return Some(json!({
            "code": "invalid_selector",
            "message": "schedule_update accepts at most one of at, every_seconds, daily, weekly, or cron.",
        }));
    }
    let id = arguments.get("id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() || id.trim() != id {
        return Some(json!({
            "code": "invalid_rule",
            "message": "schedule_update id must be non-empty without surrounding whitespace.",
        }));
    }
    let title = arguments.get("title").filter(|value| !value.is_null());
    let prompt = arguments.get("prompt").filter(|value| !value.is_null());
    if selectors == 0 && title.is_none() && prompt.is_none() {
        return Some(json!({
            "code": "invalid_selector",
            "message": "schedule_update needs a new title, prompt, or one of at, every_seconds, daily, weekly, or cron.",
        }));
    }
    if let Some(title) = title.and_then(Value::as_str) {
        if title.trim().is_empty() {
            return Some(json!({
                "code": "invalid_prompt",
                "message": crate::schedule_domain::REQUIRED_TITLE_MESSAGE,
            }));
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the title cap is a validated positive constant"
        )]
        let update_title_cap = crate::schedule_domain::MAX_TITLE_LENGTH as usize;
        if title.trim().encode_utf16().count() > update_title_cap {
            return Some(json!({
                "code": "invalid_prompt",
                "message": format!(
                    "title must be at most {} characters.",
                    crate::schedule_domain::MAX_TITLE_LENGTH
                ),
            }));
        }
    }
    if let Some(prompt) = prompt.and_then(Value::as_str)
        && prompt.trim().is_empty()
    {
        return Some(json!({
            "code": "invalid_prompt",
            "message": "prompt must be non-empty after trimming.",
        }));
    }
    if arguments.get("every_seconds").is_some() {
        let every = arguments.get("every_seconds");
        if every.and_then(Value::as_i64).is_none() {
            return Some(json!({
                "code": "invalid_rule",
                "message": "every_seconds must be a safe integer.",
            }));
        }
        if let Err(error) = crate::schedule_domain::invalid_interval(every.and_then(Value::as_i64))
        {
            return Some(json!({ "code": error.code, "message": error.message }));
        }
    }
    None
}

/// Names the timing change the update arguments carry (dsh
/// `timingChangeFrom`: exactly one selector key, `kind` first).
fn timing_change(arguments: &Value) -> Option<Value> {
    if arguments.get("at").is_some() {
        return Some(json!({ "kind": "at", "at": arguments["at"] }));
    }
    if arguments.get("every_seconds").is_some() {
        return Some(json!({ "kind": "every", "every_seconds": arguments["every_seconds"] }));
    }
    if arguments.get("daily").is_some() {
        return Some(json!({ "kind": "daily", "daily": arguments["daily"] }));
    }
    if arguments.get("weekly").is_some() {
        return Some(json!({ "kind": "weekly", "weekly": arguments["weekly"] }));
    }
    if arguments.get("cron").is_some() {
        return Some(json!({ "kind": "cron", "cron": arguments["cron"] }));
    }
    None
}

/// Executes one `schedule_create` (dsh execute): refusal, validation,
/// then the forwarded create.
///
/// The reply record is the view source: the service answers the record
/// and the dsh tool projects `scheduleView` over it, so the wire value
/// carries `state` through the same grammar.
#[must_use]
pub fn execute_create(
    link: Option<&crate::plugin_shell::HostLink>,
    arguments: &Value,
    session: Option<&str>,
) -> Value {
    if session.is_none() {
        return internal_error();
    }
    if let Some(refusal) = subagent_caller_refusal(session) {
        return refusal;
    }
    if let Some(invalid) = validate_create_args(arguments) {
        return invalid;
    }
    let Some(link) = link else {
        return internal_error();
    };
    let Some(session) = session else {
        return internal_error();
    };
    let mut request = arguments.clone();
    if let Some(object) = request.as_object_mut() {
        object.insert("sessionId".to_owned(), json!(session));
    }
    let reply = forward(link, schedule_wire::METHOD_CREATE, &request);
    // The create reply wraps the record in {record: …} (the shell's
    // success envelope); the model value is the view over that inner
    // record (the dsh `scheduleView(record, Date.now())` projection). A
    // value refusal ({code, message}, no record member) passes through
    // the projection unchanged.
    let record = reply
        .get("record")
        .cloned()
        .unwrap_or_else(|| reply.clone());
    crate::schedule_domain::schedule_view_from_wire(&record)
}

/// Executes one `schedule_list` (dsh execute).
#[must_use]
pub fn execute_list(link: Option<&crate::plugin_shell::HostLink>, session: Option<&str>) -> Value {
    if session.is_none() {
        return internal_error();
    }
    if let Some(refusal) = subagent_caller_refusal(session) {
        return refusal;
    }
    let Some(link) = link else {
        return internal_error();
    };
    let Some(session) = session else {
        return internal_error();
    };
    let reply = forward(
        link,
        schedule_wire::METHOD_LIST,
        &json!({ "sessionId": session }),
    );
    let records = reply
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let views: Vec<Value> = records
        .iter()
        .map(crate::schedule_domain::schedule_view_from_wire)
        .collect();
    json!(views)
}

/// Executes one `schedule_delete` (dsh execute): the id check precedes
/// the agent arms.
#[must_use]
pub fn execute_delete(
    link: Option<&crate::plugin_shell::HostLink>,
    arguments: &Value,
    session: Option<&str>,
) -> Value {
    let id = arguments.get("id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() || id.trim() != id {
        return json!({
            "code": "invalid_rule",
            "message": "schedule_delete id must be non-empty without surrounding whitespace.",
        });
    }
    if session.is_none() {
        return internal_error();
    }
    if let Some(refusal) = subagent_caller_refusal(session) {
        return refusal;
    }
    let Some(link) = link else {
        return internal_error();
    };
    let Some(session) = session else {
        return internal_error();
    };
    forward(
        link,
        schedule_wire::METHOD_DELETE,
        &json!({ "sessionId": session, "id": id }),
    )
}

/// Executes one `schedule_update` (dsh execute): the list-then-catalog
/// miss arms, then the forwarded compare-and-update.
#[must_use]
pub fn execute_update(
    link: Option<&crate::plugin_shell::HostLink>,
    arguments: &Value,
    session: Option<&str>,
) -> Value {
    if session.is_none() {
        return internal_error();
    }
    if let Some(refusal) = subagent_caller_refusal(session) {
        return refusal;
    }
    if let Some(invalid) = validate_update_args(arguments) {
        return invalid;
    }
    let Some(link) = link else {
        return internal_error();
    };
    let Some(session) = session else {
        return internal_error();
    };
    let id = arguments.get("id").and_then(Value::as_str).unwrap_or("");
    let listed = forward(
        link,
        schedule_wire::METHOD_LIST,
        &json!({ "sessionId": session }),
    );
    let records = listed
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let expected = records
        .iter()
        .find(|record| record.get("id").and_then(Value::as_str) == Some(id))
        .cloned();
    let Some(expected) = expected else {
        // The catalog also holds inactive reminders, which is the one
        // not-found case the model can act on: it has to create a new
        // reminder instead (the dsh arm verbatim over the forwarded
        // catalog read).
        let catalog = forward(link, schedule_wire::METHOD_CATALOG, &json!({}));
        let ended = catalog
            .get("entries")
            .and_then(Value::as_array)
            .is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry.get("sessionId").and_then(Value::as_str) == Some(session)
                        && entry.get("id").and_then(Value::as_str) == Some(id)
                })
            });
        return json!({
            "id": id,
            "updated": false,
            "code": if ended { "schedule_ended" } else { "schedule_not_found" },
        });
    };
    let mut request = json!({
        "id": id,
        "expected": expected,
        "sessionId": session,
    });
    if let Some(change) = timing_change(arguments) {
        request["change"] = change;
    }
    if arguments.get("title").is_some() {
        request["title"] = arguments["title"].clone();
    }
    if arguments.get("prompt").is_some() {
        request["prompt"] = arguments["prompt"].clone();
    }
    let result = forward(link, schedule_wire::METHOD_UPDATE, &request);
    // The committed record is projected onto the view (the dsh
    // `'record' in result ? scheduleView(result.record, …) : result`).
    let updated = result.get("updated").and_then(Value::as_bool) == Some(true);
    if let Some(record) = result.get("record").filter(|_| updated) {
        return crate::schedule_domain::schedule_view_from_wire(record);
    }
    result
}

/// Renders one canonical output value onto the model-facing text block
/// (dsh `renderValue`: the `JSON.stringify` of the view or error).
#[must_use]
pub fn render(_arguments: &Value, value: &Value) -> Vec<Value> {
    vec![json!({ "type": "text", "text": value.to_string() })]
}

/// The generic pending presentation (dsh `present`).
fn present(title: &str, kind: &str, raw_input: Option<&Value>) -> Value {
    let mut view = json!({ "card": "generic", "title": title, "kind": kind });
    if let Some(raw_input) = raw_input {
        view["rawInput"] = raw_input.clone();
    }
    view
}

/// The `schedule_create` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_create(arguments: &Value) -> Value {
    present("Create reminder", "other", arguments.get("prompt"))
}

/// The `schedule_list` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_list(_arguments: &Value) -> Value {
    present("List reminders", "read", None)
}

/// The `schedule_delete` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_delete(arguments: &Value) -> Value {
    present("Delete reminder", "other", arguments.get("id"))
}

/// The `schedule_update` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_update(arguments: &Value) -> Value {
    present("Update reminder", "other", arguments.get("id"))
}

#[cfg(test)]
mod tests {
    use super::{
        execute_create, execute_delete, execute_list, execute_update, internal_error,
        validate_create_args, validate_update_args,
    };
    use serde_json::{Value, json};

    /// A scripted schedule face: the replies by method, the require
    /// count (the local-validation pin asserts zero forwards), and the
    /// unreachability flag (the internal-error arm).
    #[derive(Debug, Default)]
    struct ScriptSchedule {
        replies: std::sync::Mutex<std::collections::BTreeMap<u32, Value>>,
        calls: std::sync::atomic::AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
    }

    impl ScriptSchedule {
        fn with(self, method: u32, reply: Value) -> Self {
            self.replies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(method, reply);
            self
        }
    }

    /// The `internal_error` value shape pins the dsh `internalError`
    /// text verbatim.
    #[test]
    fn the_internal_error_pins_the_dsh_text() {
        let error = internal_error();
        assert_eq!(error["code"], json!("internal_error"));
        assert_eq!(error["message"], json!("The schedule operation failed."));
    }

    /// The tool validates locally before forwarding: a double selector
    /// or a blank title refuses with no wire require at all (the dsh
    /// validateCreateArgs arm precedes the service call).
    #[test]
    fn schedule_tool_validates_locally_before_forwarding() {
        let script: &'static ScriptSchedule = Box::leak(Box::new(ScriptSchedule::default()));
        let link = crate::plugin_shell::HostLink::new(script_link(script));
        let no_session = None;
        // The session-missing arm refuses before any forward.
        let value = execute_create(
            Some(&link),
            &json!({ "title": "T", "prompt": "p", "after_seconds": 60 }),
            no_session,
        );
        assert_eq!(value["code"], json!("internal_error"));
        // The double selector refuses locally.
        let value = execute_create(
            Some(&link),
            &json!({ "title": "T", "prompt": "p", "after_seconds": 60, "every_seconds": 120 }),
            Some("s1"),
        );
        assert_eq!(value["code"], json!("invalid_selector"));
        // The blank title refuses locally.
        let value = execute_create(
            Some(&link),
            &json!({ "title": "  ", "prompt": "p", "after_seconds": 60 }),
            Some("s1"),
        );
        assert_eq!(value["code"], json!("invalid_prompt"));
        // The blank prompt refuses locally (the update arm).
        let value = execute_update(
            Some(&link),
            &json!({ "id": "schedule-1", "prompt": " " }),
            Some("s1"),
        );
        assert_eq!(value["code"], json!("invalid_prompt"));
        assert_eq!(
            script.calls.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "no wire require happened across the local refusals"
        );
    }

    /// The create success envelope: the {record: …} wrapper unwraps
    /// onto the view (a wrapper-shaped reply must not ride the
    /// passthrough arm — the code-review regression pin).
    #[test]
    fn schedule_create_projects_the_wrapped_record_onto_the_view() {
        let record = json!({
            "id": "schedule-1", "kind": "at", "title": "T", "prompt": "p",
            "scheduledAt": "2100-01-01T00:00:00.000Z",
        });
        let script: &'static ScriptSchedule = Box::leak(Box::new(ScriptSchedule::default().with(
            fr_wire::services::schedule::METHOD_CREATE,
            json!({ "record": record }),
        )));
        let link = crate::plugin_shell::HostLink::new(script_link(script));
        let value = execute_create(
            Some(&link),
            &json!({ "title": "T", "prompt": "p", "at": "2100-01-01T00:00:00.000Z" }),
            Some("s1"),
        );
        assert_eq!(value["state"], json!("scheduled"));
        assert_eq!(value["deliveryMode"], json!("host"));
        assert_eq!(value["kind"], json!("at"));
        assert_eq!(value["id"], json!("schedule-1"));
    }

    /// The schedule face being unreachable answers the internal error
    /// (the dsh unavailable-service arm; the inert link's require
    /// fails every call).
    #[test]
    fn schedule_tool_answers_internal_error_when_the_face_is_absent() {
        let script: &'static ScriptSchedule = Box::leak(Box::new(ScriptSchedule::default()));
        script.fail.store(true, std::sync::atomic::Ordering::SeqCst);
        let link = crate::plugin_shell::HostLink::new(script_link(script));
        let value = execute_create(
            Some(&link),
            &json!({ "title": "T", "prompt": "p", "after_seconds": 60 }),
            Some("s1"),
        );
        assert_eq!(value["code"], json!("internal_error"));
        // The None link answers the same value (the unbound state).
        let value = execute_create(
            None,
            &json!({ "title": "T", "prompt": "p", "after_seconds": 60 }),
            Some("s1"),
        );
        assert_eq!(value["code"], json!("internal_error"));
    }

    /// The update tool's miss arms rank over the forward: list misses
    /// the id, catalog names it bound to this session (the
    /// `schedule_ended` value; the dsh list-then-catalog order).
    #[test]
    fn schedule_update_tool_ranks_the_miss_arms_over_the_forward() {
        let script: &'static ScriptSchedule = Box::leak(Box::new(
            ScriptSchedule::default()
                .with(
                    fr_wire::services::schedule::METHOD_LIST,
                    json!({ "records": [] }),
                )
                .with(
                    fr_wire::services::schedule::METHOD_CATALOG,
                    json!({ "entries": [
                        { "id": "schedule-1", "kind": "at", "title": "T", "prompt": "p",
                          "scheduledAt": "2030-01-01T00:00:00.000Z",
                          "sessionId": "s1", "status": "inactive" },
                    ]}),
                ),
        ));
        let link = crate::plugin_shell::HostLink::new(script_link(script));
        let value = execute_update(
            Some(&link),
            &json!({ "id": "schedule-1", "prompt": "reworded" }),
            Some("s1"),
        );
        assert_eq!(value["updated"], json!(false));
        assert_eq!(value["code"], json!("schedule_ended"));
        // A catalog miss answers schedule_not_found instead.
        let script: &'static ScriptSchedule = Box::leak(Box::new(
            ScriptSchedule::default()
                .with(
                    fr_wire::services::schedule::METHOD_LIST,
                    json!({ "records": [] }),
                )
                .with(
                    fr_wire::services::schedule::METHOD_CATALOG,
                    json!({ "entries": [] }),
                ),
        ));
        let link = crate::plugin_shell::HostLink::new(script_link(script));
        let value = execute_update(
            Some(&link),
            &json!({ "id": "schedule-1", "prompt": "reworded" }),
            Some("s1"),
        );
        assert_eq!(value["code"], json!("schedule_not_found"));
        // The delete tool's id grammar precedes the forward too.
        let script: &'static ScriptSchedule = Box::leak(Box::new(ScriptSchedule::default()));
        let link = crate::plugin_shell::HostLink::new(script_link(script));
        let value = execute_delete(Some(&link), &json!({ "id": " padded " }), Some("s1"));
        assert_eq!(value["code"], json!("invalid_rule"));
        assert_eq!(
            script.calls.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "the id grammar refusal never crosses the wire"
        );
        let listed = execute_list(Some(&link), Some("s1"));
        assert_eq!(
            listed,
            json!([]),
            "the empty records project onto the empty view list"
        );
        let _ = validate_create_args;
        let _ = validate_update_args;
    }

    /// Builds a host vtable whose require rides the scripted double (the
    /// inert-export base + the require override; the approval
    /// `HostLink` test judgment).
    fn script_link(script: &'static ScriptSchedule) -> dougong_abi::HostExports {
        unsafe extern "C" fn require(
            host: *mut std::ffi::c_void,
            _service: *const u8,
            _service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the handle is the leaked script double the test
            // owns (the SetupHost judgment).
            let script = unsafe { &*host.cast::<ScriptSchedule>() };
            script
                .calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if script.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return dougong_abi::STATUS_FAILED;
            }
            let reply = script
                .replies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&method)
                .cloned();
            let Some(reply) = reply else {
                return dougong_abi::STATUS_FAILED;
            };
            let body = serde_json::to_vec(&reply).expect("reply json");
            if body.len() > cap {
                return dougong_abi::STATUS_CAPACITY;
            }
            // SAFETY: the host contract guarantees the `cap`-sized
            // out-buffer and the writable `len` slot; the checked body
            // fits inside `cap`.
            unsafe {
                std::ptr::copy_nonoverlapping(body.as_ptr(), out, body.len());
                *out_len = body.len();
            }
            dougong_abi::STATUS_OK
        }
        let mut exports = fr_wire::vtable::inert_host_exports();
        exports.host_handle = std::ptr::from_ref(script)
            .cast_mut()
            .cast::<std::ffi::c_void>();
        exports.require = require;
        exports
    }
}
