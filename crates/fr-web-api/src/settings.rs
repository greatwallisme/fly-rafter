// Rust guideline compliant 2026-11-25
//! The `settings` namespace adapter (appendix v3 §11.3 rows 407-411; dsh
//! `api/settings-controller`): five unary endpoints that forward to the
//! `fr-settings` service and map its two-level failure onto the wire.
//!
//! The dsh controller adds no business logic beyond payload validation
//! (`ns.min(1)`) and the refusal classification — the fr-settings engine
//! carries both — so this adapter is one forwarder: it decodes the wire
//! payload verbatim, requires the service, and projects the structured
//! `{code, message, details}` refusal through unchanged. An unreachable
//! composed service answers `gateway/internal`.

use serde_json::{Value, json};

use fr_wire::services::settings as wire;
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// The one RPC namespace this adapter exports.
pub const NAMESPACE: &str = "settings";

/// The five methods (all unary; the payload shapes validate inside the
/// service, which answers the dsh verbatim texts).
pub const METHODS: &[&str] = &[
    "describe",
    "update",
    "replace",
    "mutate",
    "openSettingsDocument",
];

/// Dispatches one settings method; `None` when the endpoint belongs to a
/// different namespace.
pub fn dispatch(services: &dyn Services, endpoint: &str, args: &Value) -> Option<RpcResult> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(endpoint)?;
    if namespace != NAMESPACE {
        return None;
    }
    if !METHODS.contains(&method) {
        return Some(RpcResult::failure(RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            endpoint,
            format!("this build exports no such {NAMESPACE} method"),
        )));
    }
    Some(forward(services, method, args))
}

/// One method selector by name (the dispatch arms below).
fn selector(method: &str) -> u32 {
    match method {
        "update" => wire::METHOD_UPDATE,
        "replace" => wire::METHOD_REPLACE,
        "mutate" => wire::METHOD_MUTATE,
        "openSettingsDocument" => wire::METHOD_OPEN_DOCUMENT,
        // `describe` rides the face echo in the real dsh controller; the
        // wire describe the settings page consumes is `listNamespaces`.
        _ => wire::METHOD_LIST_NAMESPACES,
    }
}

/// Forwards one call to the `settings` service face and projects the reply.
/// The engine serves one JSON document per call; the wire payload is the
/// request document itself (the storage-domain face shape).
fn forward(services: &dyn Services, method: &str, args: &Value) -> RpcResult {
    match services.call(wire::SERVICE_NAME, selector(method), args) {
        Ok(reply) => RpcResult::value(reply),
        Err(text) => project_refusal(&text),
    }
}

/// Projects one service refusal: the structured `{error: {code, message,
/// details}}` document rides verbatim (the engine authors the dsh texts);
/// a transport failure (no status text) is `gateway/internal`.
///
/// The host's `require` wraps a callee's `STATUS_FAILED` body in its own
/// `service_error` document (`dylib call(method=N) failed: <body>`), so the
/// unwrapping extracts the innermost JSON object before reading the error.
fn project_refusal(text: &str) -> RpcResult {
    let mut candidate = serde_json::from_str::<Value>(text).ok();
    // Unwrap the host's `service_error` envelope: its `message` field names
    // the callee failure and carries the callee's own body verbatim after
    // the `failed: ` separator. One level of unwrapping covers the shape;
    // a body without an `error` key keeps the candidate as-is.
    if let Some(document) = candidate.as_ref()
        && document.get("error").is_none()
        && let Some(message) = document.get("message").and_then(Value::as_str)
    {
        if let Some(position) = message.find("failed: ") {
            candidate = serde_json::from_str(&message[position + "failed: ".len()..]).ok();
        } else if message.trim_start().starts_with('{') {
            candidate = serde_json::from_str(message).ok();
        }
    }
    if let Some(document) = candidate.as_ref() {
        // The engine's own refusal: {error: {code, message, details}} rides
        // verbatim.
        if let Some(error) = document.get("error") {
            let code = error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL);
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("settings service refused");
            let details = error.get("details").cloned().unwrap_or_else(|| json!({}));
            return RpcResult::failure(RpcError::new(code, message, details));
        }
        // The HOST's own refusal (inactive_dependency, undeclared_dependency,
        // …): a top-level {code, class, message} document. Project its
        // code/message as the wire failure instead of burying the raw JSON
        // dump in a gateway/internal message — the host code names the
        // assembly fault the operator must fix.
        if let Some(code) = document.get("code").and_then(Value::as_str) {
            let message = document
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("settings service refused");
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                format!("{code}: {message}"),
                json!({}),
            ));
        }
    }
    internal(text.to_owned())
}

/// A `gateway/internal` failure with empty details.
fn internal(message: String) -> RpcResult {
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_INTERNAL,
        message,
        json!({}),
    ))
}

#[cfg(test)]
mod tests {
    use super::dispatch;
    use crate::services::{DirEntryRow, FileInfo, FsTarget, Services, SessionHeaderRow};
    use fr_wire::services::settings as wire;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    /// The scripted seam: one canned settings reply plus a call log.
    struct Scripted {
        replies: std::collections::BTreeMap<(String, u32), Result<Value, String>>,
        calls: Mutex<Vec<(String, u32, Value)>>,
    }

    impl Scripted {
        fn with(mut self, method: u32, reply: Result<Value, String>) -> Self {
            self.replies
                .insert((wire::SERVICE_NAME.to_owned(), method), reply);
            self
        }

        fn last_call(&self) -> (String, u32, Value) {
            self.calls
                .lock()
                .expect("lock")
                .last()
                .cloned()
                .expect("a call recorded")
        }
    }

    impl Services for Scripted {
        fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
            Ok(Ok(FsTarget {
                target_key: path.to_owned(),
                display_path: path.to_owned(),
            }))
        }

        fn fs_stat(&self, _target: &FsTarget) -> Result<Result<FileInfo, String>, String> {
            Err("unused".to_owned())
        }

        fn fs_read_bytes(
            &self,
            _target: &FsTarget,
            _max_bytes: u64,
        ) -> Result<Result<Vec<u8>, String>, String> {
            Err("unused".to_owned())
        }

        fn max_file_bytes(&self) -> u64 {
            0
        }

        fn content_type(&self, _display_path: &str) -> String {
            "application/octet-stream".to_owned()
        }

        fn session_export_text(&self, _session_id: &str) -> Result<Option<String>, String> {
            Ok(None)
        }

        fn list_session_headers(&self) -> Result<Vec<SessionHeaderRow>, String> {
            Ok(Vec::new())
        }

        fn read_file_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }

        fn read_image_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }

        fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
            unimplemented!("unused arm")
        }

        fn fs_list_dir(
            &self,
            _target: &FsTarget,
        ) -> Result<Result<Vec<DirEntryRow>, String>, String> {
            Ok(Ok(Vec::new()))
        }

        fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
            self.calls
                .lock()
                .expect("lock")
                .push((service.to_owned(), method, payload.clone()));
            self.replies
                .get(&(service.to_owned(), method))
                .cloned()
                .unwrap_or_else(|| Err("settings service is absent".to_owned()))
        }
    }

    #[test]
    fn describe_forwards_to_the_list_namespaces_selector() {
        let services = Scripted {
            replies: std::collections::BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        }
        .with(
            wire::METHOD_LIST_NAMESPACES,
            Ok(json!({
                "writable": true,
                "hasDocument": true,
                "namespaces": [],
            })),
        );
        let result = dispatch(&services, "settings/describe", &json!({}))
            .expect("settings/describe claimed");
        assert!(matches!(result, fr_wire::web_rpc::RpcResult::Ok(_)));
        let (service, method, _payload) = services.last_call();
        assert_eq!(service, "settings");
        assert_eq!(method, wire::METHOD_LIST_NAMESPACES);
    }

    #[test]
    fn update_forwards_the_payload_verbatim() {
        let args = json!({ "ns": "web-entry", "patch": { "port": 3081 } });
        let services = Scripted {
            replies: std::collections::BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        }
        .with(wire::METHOD_UPDATE, Ok(json!({ "value": {} })));
        let result = dispatch(&services, "settings/update", &args).expect("claimed");
        assert!(matches!(result, fr_wire::web_rpc::RpcResult::Ok(_)));
        let (service, method, payload) = services.last_call();
        assert_eq!(service, "settings");
        assert_eq!(method, wire::METHOD_UPDATE);
        assert_eq!(payload, args);
    }

    #[test]
    fn the_structured_refusal_rides_verbatim() {
        let refusal = json!({
            "error": {
                "code": "settings/conflict",
                "message": "settings namespace \"web-entry\" changed since it was read (expected revision 0, now 1)",
                "details": { "ns": "web-entry", "expected": 0, "actual": 1 },
            },
        })
        .to_string();
        let services = Scripted {
            replies: std::collections::BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        }
        .with(wire::METHOD_REPLACE, Err(refusal));
        let result = dispatch(
            &services,
            "settings/replace",
            &json!({ "ns": "web-entry", "section": {} }),
        )
        .expect("claimed");
        let fr_wire::web_rpc::RpcResult::Err(failure) = result else {
            panic!("a refusal must stay a refusal");
        };
        assert_eq!(failure.error.code, "settings/conflict");
        assert_eq!(failure.error.details["expected"], json!(0));
        assert_eq!(failure.error.details["actual"], json!(1));
    }

    #[test]
    fn a_transport_failure_is_gateway_internal() {
        let services = Scripted {
            replies: std::collections::BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        }
        .with(
            wire::METHOD_OPEN_DOCUMENT,
            Err("settings service is absent".to_owned()),
        );
        let result =
            dispatch(&services, "settings/openSettingsDocument", &json!({})).expect("claimed");
        let fr_wire::web_rpc::RpcResult::Err(failure) = result else {
            panic!("an absent service refuses");
        };
        assert_eq!(failure.error.code, "gateway/internal");
    }

    #[test]
    fn a_host_transport_refusal_projects_its_own_code_not_a_raw_dump() {
        // inactive_dependency: a top-level {code, class, message} document
        // with no error key. The browser-visible failure carries the host's
        // code/message (naming the assembly fault), not a buried JSON dump.
        let host_refusal = json!({
            "code": "inactive_dependency",
            "class": "logic",
            "message": "cannot get required service \"settings\" in inactive context",
        })
        .to_string();
        let services = Scripted {
            replies: std::collections::BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        }
        .with(wire::METHOD_UPDATE, Err(host_refusal));
        let result = dispatch(
            &services,
            "settings/update",
            &json!({ "ns": "x", "patch": {} }),
        )
        .expect("claimed");
        let fr_wire::web_rpc::RpcResult::Err(failure) = result else {
            panic!("the host refusal must surface");
        };
        assert_eq!(failure.error.code, "gateway/internal");
        assert!(
            failure.error.message.starts_with("inactive_dependency: "),
            "{}",
            failure.error.message
        );
        assert!(
            !failure.error.message.starts_with('{'),
            "no raw JSON dump as the message"
        );
    }

    #[test]
    fn the_host_wrapped_service_error_unwraps_to_the_inner_refusal() {
        // The dougong host require wraps a callee STATUS_FAILED body:
        // dylib call(method=N) failed: {"error":{...}} (the body rides as a
        // JSON string inside the wrapper's message field). The adapter must
        // surface the engine's own refusal, not gateway/internal.
        let body = json!({
            "error": {
                "code": "settings/rejected",
                "message": "no configurable plugin entry \"no-such-row\"",
                "details": { "ns": "no-such-row" },
            },
        })
        .to_string();
        let wrapped = json!({
            "code": "service_error",
            "class": "logic",
            "message": format!("dylib call(method=2) failed: {body}"),
        })
        .to_string();
        let services = Scripted {
            replies: std::collections::BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        }
        .with(wire::METHOD_UPDATE, Err(wrapped));
        let result = dispatch(
            &services,
            "settings/update",
            &json!({ "ns": "no-such-row", "patch": {} }),
        )
        .expect("claimed");
        let fr_wire::web_rpc::RpcResult::Err(failure) = result else {
            panic!("the wrapped refusal must unwrap");
        };
        assert_eq!(failure.error.code, "settings/rejected");
        assert_eq!(failure.error.details["ns"], json!("no-such-row"));
    }

    #[test]
    fn an_unexported_settings_method_refuses_and_other_namespaces_pass() {
        let services = Scripted {
            replies: std::collections::BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        };
        let result = dispatch(&services, "settings/bogus", &json!({})).expect("claimed");
        let fr_wire::web_rpc::RpcResult::Err(failure) = result else {
            panic!("unexported refuses");
        };
        assert_eq!(
            failure.error.code,
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE
        );
        assert!(dispatch(&services, "session/list", &json!({})).is_none());
    }
}
