// Rust guideline compliant 2026-12-18
//! Config, handler, and shell tests for the GitHub webhook adapter.

use std::ffi::c_void;
use std::sync::Mutex;

use base64::Engine as _;
use dougong_abi::{HostExports, STATUS_OK};
use fr_wire::services::{credentials, webhook_runtime};
use fr_wire::web::{RouteReply, RouteRequest};
use hmac::{Hmac, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::config::GitHubConfig;
use crate::handler::{Host, handle};
use crate::plugin_shell::{INJECTED_SERVICES, PROVIDED_SERVICES};

struct TestHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    warnings: Mutex<Vec<String>>,
    secret: Mutex<Option<String>>,
    credential_error: Mutex<Option<String>>,
    dispatch_error: Mutex<Option<String>>,
}

impl TestHost {
    fn new(secret: Option<&str>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            warnings: Mutex::new(Vec::new()),
            secret: Mutex::new(secret.map(str::to_owned)),
            credential_error: Mutex::new(None),
            dispatch_error: Mutex::new(None),
        }
    }

    fn set_secret(&self, secret: Option<&str>) {
        *self.secret.lock().expect("secret") = secret.map(str::to_owned);
    }

    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("calls").clone()
    }

    fn dispatch_count(&self) -> usize {
        self.calls
            .lock()
            .expect("calls")
            .iter()
            .filter(|(service, method, _)| {
                service == webhook_runtime::SERVICE_NAME
                    && *method == webhook_runtime::METHOD_DISPATCH
            })
            .count()
    }

    fn warnings(&self) -> Vec<String> {
        self.warnings.lock().expect("warnings").clone()
    }
}

impl Host for TestHost {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
        self.calls
            .lock()
            .expect("calls")
            .push((service.to_owned(), method, request));
        if service == credentials::SERVICE_NAME && method == credentials::METHOD_RESOLVE {
            let failure = self.credential_error.lock().expect("err").clone();
            if let Some(error) = failure {
                return Err(error);
            }
            let secret = self.secret.lock().expect("secret").clone();
            let reply = secret.map_or_else(
                || Value::Null,
                |value| json!({ "value": value, "source": "environment" }),
            );
            return serde_json::to_vec(&reply).map_err(|error| error.to_string());
        }
        if service == webhook_runtime::SERVICE_NAME && method == webhook_runtime::METHOD_DISPATCH {
            let failure = self.dispatch_error.lock().expect("err").clone();
            if let Some(error) = failure {
                return Err(error);
            }
            return Ok(b"{}".to_vec());
        }
        Err(format!("unscripted {service}/{method}"))
    }

    fn warn(&self, message: &str) {
        self.warnings
            .lock()
            .expect("warnings")
            .push(message.to_owned());
    }
}

fn config(max_body_bytes: usize) -> GitHubConfig {
    GitHubConfig {
        source: "primary".to_owned(),
        path: "/github".to_owned(),
        secret_env: "FR_WEBHOOK_GITHUB_SECRET".to_owned(),
        max_body_bytes,
    }
}

fn signature(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac");
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    let mut out = String::from("sha256=");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn request(
    method: &str,
    content_type: Option<&str>,
    headers: Vec<(&str, &str)>,
    body: &[u8],
) -> RouteRequest {
    let mut all: Vec<(String, String)> = Vec::new();
    if let Some(content_type) = content_type {
        all.push(("content-type".to_owned(), content_type.to_owned()));
    }
    for (name, value) in headers {
        all.push((name.to_owned(), value.to_owned()));
    }
    RouteRequest {
        method: method.to_owned(),
        path: "/github".to_owned(),
        query: String::new(),
        headers: all,
        body: base64::engine::general_purpose::STANDARD.encode(body),
        peer: None,
    }
}

fn signed_request(body: &str, secret: &str) -> RouteRequest {
    let sig = signature(secret, body.as_bytes());
    request(
        "POST",
        Some("application/json"),
        vec![
            ("x-hub-signature-256", sig.as_str()),
            ("x-github-delivery", "delivery-1"),
            ("x-github-event", "pull_request"),
        ],
        body.as_bytes(),
    )
}

fn reply_text(reply: &RouteReply) -> String {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(reply.body.as_bytes())
        .expect("reply body base64");
    String::from_utf8_lossy(&bytes).into_owned()
}

fn header<'a>(reply: &'a RouteReply, name: &str) -> Option<&'a str> {
    reply
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[test]
fn config_validation_pins_source_path_secret_and_body_rules() {
    let valid = json!({
        "source": "primary-github",
        "path": "/github",
        "secret-env": "FR_WEBHOOK_GITHUB_SECRET",
        "max-body-bytes": 1024,
    });
    let parsed = crate::config::parse(&valid).expect("valid config");
    assert_eq!(parsed.source, "primary-github");
    assert_eq!(parsed.path, "/github");
    assert_eq!(parsed.secret_env, "FR_WEBHOOK_GITHUB_SECRET");
    assert_eq!(parsed.max_body_bytes, 1024);

    let cases = [
        (
            json!({"source": "", "path": "/github", "secret-env": "A", "max-body-bytes": 1}),
            "webhook-github source must be a non-empty trimmed string",
        ),
        (
            json!({"source": " primary", "path": "/github", "secret-env": "A", "max-body-bytes": 1}),
            "webhook-github source must be a non-empty trimmed string",
        ),
        (
            json!({"source": "primary", "path": "github", "secret-env": "A", "max-body-bytes": 1}),
            "webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment",
        ),
        (
            json!({"source": "primary", "path": "/", "secret-env": "A", "max-body-bytes": 1}),
            "webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment",
        ),
        (
            json!({"source": "primary", "path": "/github/", "secret-env": "A", "max-body-bytes": 1}),
            "webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment",
        ),
        (
            json!({"source": "primary", "path": "/github?q=1", "secret-env": "A", "max-body-bytes": 1}),
            "webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment",
        ),
        (
            json!({"source": "primary", "path": "/github#x", "secret-env": "A", "max-body-bytes": 1}),
            "webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment",
        ),
        (
            json!({"source": "primary", "path": "/github", "secret-env": "not valid", "max-body-bytes": 1}),
            "credential ref \"not valid\" must match ^[A-Za-z_][A-Za-z0-9_]*$",
        ),
        (
            json!({"source": "primary", "path": "/github", "secret-env": "A", "max-body-bytes": 0}),
            "webhook-github max-body-bytes must be a positive safe integer",
        ),
        (
            json!({"source": "primary", "path": "/github", "secret-env": "A", "max-body-bytes": 1.5}),
            "webhook-github max-body-bytes must be a positive safe integer",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(crate::config::parse(&input).unwrap_err(), expected);
    }
    assert_eq!(
        crate::config::parse(&json!({})).unwrap_err(),
        "webhook-github config requires string source"
    );
    assert_eq!(
        crate::config::parse(&json!({
            "source": "primary", "path": "/github", "secret-env": "A"
        }))
        .unwrap_err(),
        "webhook-github config requires max-body-bytes"
    );
}

#[test]
fn signed_request_dispatches_and_answers_202() {
    let host = TestHost::new(Some("fixture-secret"));
    let body = r#"{"action":"ready_for_review","number":1}"#;
    let mut req = signed_request(body, "fixture-secret");
    req.headers[0].1 = "application/json; charset=UTF-8".to_owned();
    let reply = handle(&req, &config(1024), &host);
    assert_eq!(reply.status, 202);
    assert!(reply.body.is_empty(), "202 has an empty body");
    assert_eq!(host.dispatch_count(), 1);
    let calls = host.calls();
    assert_eq!(calls.len(), 2, "one credential resolve and one dispatch");
    assert_eq!(calls[0].0, credentials::SERVICE_NAME);
    assert_eq!(calls[0].2["ref"], json!("FR_WEBHOOK_GITHUB_SECRET"));
    assert_eq!(calls[1].0, webhook_runtime::SERVICE_NAME);
    let delivery = &calls[1].2["delivery"];
    assert_eq!(delivery["kind"], json!("github"));
    assert_eq!(delivery["source"], json!("primary"));
    assert_eq!(delivery["deliveryId"], json!("delivery-1"));
    assert_eq!(delivery["event"]["name"], json!("pull_request"));
    assert_eq!(
        delivery["event"]["payload"]["action"],
        json!("ready_for_review")
    );
    assert_eq!(delivery["event"]["payload"]["number"], json!(1));
    assert!(delivery["receivedAt"].as_u64().is_some());
    assert_eq!(host.warnings(), Vec::<String>::new());
}

#[test]
fn secret_rotation_affects_the_next_request() {
    let host = TestHost::new(Some("first"));
    let body = r#"{"ping":true}"#;
    assert_eq!(
        handle(&signed_request(body, "first"), &config(1024), &host).status,
        202
    );
    host.set_secret(Some("second"));
    assert_eq!(
        handle(&signed_request(body, "first"), &config(1024), &host).status,
        401
    );
    assert_eq!(
        handle(&signed_request(body, "second"), &config(1024), &host).status,
        202
    );
    assert_eq!(host.dispatch_count(), 2);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one table-driven test pins every HTTP refusal status and verbatim text"
)]
fn invalid_methods_content_types_headers_and_payloads_are_rejected() {
    let host = TestHost::new(Some("fixture-secret"));
    let cfg = config(1024);
    let valid_sig = signature("fixture-secret", b"{}");
    let cases: Vec<(RouteRequest, u16, &str)> = vec![
        (
            request(
                "GET",
                Some("application/json"),
                vec![
                    ("x-hub-signature-256", valid_sig.as_str()),
                    ("x-github-delivery", "d"),
                    ("x-github-event", "ping"),
                ],
                b"{}",
            ),
            405,
            "method not allowed",
        ),
        (
            request(
                "POST",
                Some("text/plain"),
                vec![
                    ("x-hub-signature-256", valid_sig.as_str()),
                    ("x-github-delivery", "d"),
                    ("x-github-event", "ping"),
                ],
                b"{}",
            ),
            415,
            "content type must be application/json",
        ),
        (
            request(
                "POST",
                Some("application/json; boundary=x"),
                vec![
                    ("x-hub-signature-256", valid_sig.as_str()),
                    ("x-github-delivery", "d"),
                    ("x-github-event", "ping"),
                ],
                b"{}",
            ),
            415,
            "content type must be application/json",
        ),
        (
            request(
                "POST",
                Some("application/json; charset=utf-8; boundary=x"),
                vec![
                    ("x-hub-signature-256", valid_sig.as_str()),
                    ("x-github-delivery", "d"),
                    ("x-github-event", "ping"),
                ],
                b"{}",
            ),
            415,
            "content type must be application/json",
        ),
        (
            request(
                "POST",
                Some("application/json"),
                vec![("x-github-delivery", "d"), ("x-github-event", "ping")],
                b"{}",
            ),
            400,
            "missing x-hub-signature-256 header",
        ),
        (
            request(
                "POST",
                Some("application/json"),
                vec![
                    ("x-hub-signature-256", valid_sig.as_str()),
                    ("x-github-delivery", ""),
                    ("x-github-event", "ping"),
                ],
                b"{}",
            ),
            400,
            "missing x-github-delivery header",
        ),
        (
            request(
                "POST",
                Some("application/json"),
                vec![
                    ("x-hub-signature-256", valid_sig.as_str()),
                    ("x-hub-signature-256", valid_sig.as_str()),
                    ("x-github-delivery", "d"),
                    ("x-github-event", "ping"),
                ],
                b"{}",
            ),
            400,
            "missing x-hub-signature-256 header",
        ),
        (
            signed_request("{}", "wrong-secret"),
            401,
            "invalid webhook signature",
        ),
        (
            signed_request("{", "fixture-secret"),
            400,
            "request body is not valid JSON",
        ),
        (
            signed_request("[]", "fixture-secret"),
            400,
            "GitHub webhook payload must be a JSON object",
        ),
        (
            signed_request(r#"{"value":1e400}"#, "fixture-secret"),
            400,
            "GitHub webhook payload is not lossless JSON",
        ),
        (
            signed_request(r#"{"value":-0}"#, "fixture-secret"),
            400,
            "GitHub webhook payload is not lossless JSON",
        ),
    ];
    for (req, status, text) in cases {
        let reply = handle(&req, &cfg, &host);
        assert_eq!(reply.status, status, "body: {}", reply_text(&reply));
        assert_eq!(reply_text(&reply), text);
        if status == 405 {
            assert_eq!(header(&reply, "allow"), Some("POST"));
        }
        if status >= 400 {
            assert_eq!(
                header(&reply, "content-type"),
                Some("text/plain; charset=utf-8")
            );
        }
    }
    assert_eq!(host.dispatch_count(), 0, "no rejected request dispatched");
}

#[test]
fn body_cap_utf8_and_transport_failures_answer_the_contract_texts() {
    let host = TestHost::new(Some("fixture-secret"));
    let mut leading_zero = signed_request("{}", "fixture-secret");
    leading_zero
        .headers
        .push(("content-length".to_owned(), "01".to_owned()));
    let invalid_length = handle(&leading_zero, &config(1024), &host);
    assert_eq!(invalid_length.status, 400);
    assert_eq!(reply_text(&invalid_length), "invalid Content-Length");

    let mut huge = signed_request("{}", "fixture-secret");
    huge.headers.push((
        "content-length".to_owned(),
        "999999999999999999999".to_owned(),
    ));
    let huge_reply = handle(&huge, &config(1024), &host);
    assert_eq!(huge_reply.status, 413);
    assert_eq!(reply_text(&huge_reply), "request body is too large");

    let mut declared_over = signed_request("{}", "fixture-secret");
    declared_over
        .headers
        .push(("content-length".to_owned(), "2048".to_owned()));
    let over_reply = handle(&declared_over, &config(1024), &host);
    assert_eq!(over_reply.status, 413);
    assert_eq!(reply_text(&over_reply), "request body is too large");

    let capped = handle(&signed_request("{} ", "fixture-secret"), &config(2), &host);
    assert_eq!(capped.status, 413);
    assert_eq!(reply_text(&capped), "request body is too large");

    let mut invalid_utf8 = request(
        "POST",
        Some("application/json"),
        vec![
            ("x-hub-signature-256", "sha256=unused"),
            ("x-github-delivery", "d"),
            ("x-github-event", "ping"),
        ],
        &[0xff],
    );
    invalid_utf8.body = base64::engine::general_purpose::STANDARD.encode([0xff]);
    let invalid = handle(&invalid_utf8, &config(1024), &host);
    assert_eq!(invalid.status, 400);
    assert_eq!(reply_text(&invalid), "request body is not valid UTF-8");

    let body = r#"{"private":"payload-secret"}"#;
    let signed = signed_request(body, "fixture-secret");

    let missing_secret = TestHost::new(None);
    let reply = handle(&signed, &config(1024), &missing_secret);
    assert_eq!(reply.status, 503);
    assert_eq!(reply_text(&reply), "GitHub webhook secret is unavailable");

    let empty_secret = TestHost::new(Some(""));
    let reply = handle(&signed, &config(1024), &empty_secret);
    assert_eq!(reply.status, 503);
    assert_eq!(reply_text(&reply), "GitHub webhook secret is unavailable");

    let credential_failure = TestHost::new(Some("fixture-secret"));
    *credential_failure.credential_error.lock().expect("err") =
        Some("credential store unavailable: super-secret".to_owned());
    let reply = handle(&signed, &config(1024), &credential_failure);
    assert_eq!(reply.status, 503);
    assert_eq!(reply_text(&reply), "webhook ingress is unavailable");
    assert_eq!(
        credential_failure.warnings(),
        vec!["webhook-github: request failed".to_owned()]
    );

    let dispatch_failure = TestHost::new(Some("fixture-secret"));
    *dispatch_failure.dispatch_error.lock().expect("err") =
        Some("webhook runtime is closing".to_owned());
    let reply = handle(&signed, &config(1024), &dispatch_failure);
    assert_eq!(reply.status, 503);
    assert_eq!(reply_text(&reply), "webhook runtime is unavailable");
    assert_eq!(
        dispatch_failure.warnings(),
        vec!["webhook-github: dispatch unavailable".to_owned()]
    );
    let diagnostics = format!(
        "{:?}{:?}",
        credential_failure.warnings(),
        dispatch_failure.warnings()
    );
    assert!(!diagnostics.contains("super-secret"));
    assert!(!diagnostics.contains("payload-secret"));
    assert!(!diagnostics.contains("fixture-secret"));
}

#[test]
fn plugin_descriptor_pins_its_provide_and_inject_sets() {
    assert_eq!(PROVIDED_SERVICES, &["webhook-github"]);
    assert_eq!(
        INJECTED_SERVICES,
        &["webServer", "webhookRuntime", "credentials"]
    );
}

static SHELL_CALLS: Mutex<Vec<(String, u32, Value)>> = Mutex::new(Vec::new());
static SHELL_GRANTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn shell_write(bytes: &[u8], out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    // SAFETY: the test harness follows the caller-owned out-buffer protocol.
    if unsafe { dougong_abi::write_out(bytes, out, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

unsafe extern "C" fn shell_require(
    _host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the host passes readable service name and payload buffers.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = String::from_utf8_lossy(service).into_owned();
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: the host passes a readable input buffer of in_len bytes.
        let bytes = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    SHELL_CALLS
        .lock()
        .expect("calls")
        .push((service, method, payload));
    let reply = b"{}";
    shell_write(reply, out, cap, out_len)
}

unsafe extern "C" fn shell_grant(
    _host: *mut c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: the host passes readable name buffers.
    let target = unsafe { fr_host_link::read_host_slice(target, target_len) };
    // SAFETY: the host passes readable granted-name bytes.
    let granted = unsafe { fr_host_link::read_host_slice(granted, granted_len) };
    SHELL_GRANTS.lock().expect("grants").push((
        String::from_utf8_lossy(target).into_owned(),
        String::from_utf8_lossy(granted).into_owned(),
    ));
    STATUS_OK
}

fn shell_host() -> HostExports {
    HostExports {
        require: shell_require,
        grant: shell_grant,
        ..fr_wire::vtable::inert_host_exports()
    }
}

#[test]
fn config_validation_and_deferred_route_registration() {
    SHELL_CALLS.lock().expect("calls").clear();
    SHELL_GRANTS.lock().expect("grants").clear();
    let host = shell_host();
    let invalid = br#"{"source":"","path":"/github","secret-env":"A","max-body-bytes":1024}"#;
    // SAFETY: setup receives the copied vtable pointer and a readable config
    // buffer for the duration of the call.
    let refused =
        unsafe { crate::plugin_shell::setup(&raw const host, invalid.as_ptr(), invalid.len()) };
    assert!(refused.is_null(), "invalid config declines activation");
    assert!(SHELL_CALLS.lock().expect("calls").is_empty());
    assert!(SHELL_GRANTS.lock().expect("grants").is_empty());

    let valid = br#"{"source":"primary","path":"/github","secret-env":"FR_WEBHOOK_GITHUB_SECRET","max-body-bytes":1024}"#;
    // SAFETY: same activation contract as the invalid call above.
    let handle =
        unsafe { crate::plugin_shell::setup(&raw const host, valid.as_ptr(), valid.len()) };
    assert!(!handle.is_null(), "valid config activates");
    assert_eq!(
        SHELL_GRANTS.lock().expect("grants").clone(),
        vec![("webServer".to_owned(), "webhook-github".to_owned())]
    );
    assert!(SHELL_CALLS.lock().expect("calls").is_empty());
    let mut out = [0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: handle is live and the out-buffer is caller-owned.
    let status = unsafe {
        crate::plugin_shell::on_event(
            handle,
            crate::plugin_shell::EVENT_ATTACH,
            0,
            std::ptr::null(),
            0,
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(status, STATUS_OK);
    let calls = SHELL_CALLS.lock().expect("calls").clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        (
            fr_wire::services::web_server::SERVICE_NAME.to_owned(),
            fr_wire::services::web_server::METHOD_REGISTER_ROUTE,
            json!({
                "kind": "exact",
                "path": "/github",
                "handler": { "service": "webhook-github", "method": 1 },
                "maxBodyBytes": 1024,
            }),
        )
    );
    // Second attach delivery is idempotent (no duplicate registration).
    // SAFETY: handle is still live; out-buffer is caller-owned.
    let again = unsafe {
        crate::plugin_shell::on_event(
            handle,
            crate::plugin_shell::EVENT_ATTACH,
            0,
            std::ptr::null(),
            0,
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    assert_eq!(again, STATUS_OK);
    assert_eq!(SHELL_CALLS.lock().expect("calls").len(), 1);
    // SAFETY: teardown consumes the setup handle exactly once.
    unsafe { crate::plugin_shell::teardown(handle) };
    let calls = SHELL_CALLS.lock().expect("calls").clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1],
        (
            fr_wire::services::web_server::SERVICE_NAME.to_owned(),
            fr_wire::services::web_server::METHOD_UNREGISTER_ROUTE,
            json!({ "kind": "exact", "path": "/github" }),
        )
    );
}
