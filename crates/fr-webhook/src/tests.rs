// Rust guideline compliant 2026-12-18
//! Runtime and shell tests over one scripted host.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use fr_wire::services::{
    agent, agent_default_model, agent_presets, permission_presets, session_title, webhook_runtime,
    workspace,
};
use serde_json::{Value, json};

use crate::runtime::{Delivery, Host, Runtime, create_session_with};

type Handler = dyn Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync;

struct ScriptHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    handler: Box<Handler>,
    caller: Option<u64>,
}

impl std::fmt::Debug for ScriptHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptHost").finish_non_exhaustive()
    }
}

impl ScriptHost {
    fn new(
        handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            handler: Box::new(handler),
            caller: None,
        })
    }

    fn with_caller(
        caller: u64,
        handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            handler: Box::new(handler),
            caller: Some(caller),
        })
    }

    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn count(&self, service: &str, method: u32) -> usize {
        self.calls()
            .iter()
            .filter(|(name, selector, _)| name == service && *selector == method)
            .count()
    }
}

impl Host for ScriptHost {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((service.to_owned(), method, request.clone()));
        let reply = (self.handler)(service, method, &request)?;
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
    }

    fn caller_activation(&self) -> Option<u64> {
        self.caller
    }
}

fn delivery_json(id: &str) -> Value {
    json!({
        "kind": "github",
        "source": "primary",
        "deliveryId": id,
        "event": { "name": "pull_request", "payload": { "action": "ready_for_review" } },
        "receivedAt": 1,
    })
}

fn request_json() -> Value {
    json!({
        "workspacePath": "/workspace",
        "title": "Review PR",
        "prompt": "Review it",
        "agentPreset": "standard",
        "permissionPreset": "read-only",
    })
}

/// A scripted host whose rule endpoint returns `request`, and whose service
/// calls answer the webhook session-creation protocol.
fn session_host(request: Value) -> (Arc<ScriptHost>, mpsc::Receiver<()>) {
    let (followed_tx, followed_rx) = mpsc::channel();
    let follow_sender = Mutex::new(Some(followed_tx));
    let host = ScriptHost::new(move |service, method, payload| {
        let reply = match (service, method) {
            ("fixture-rule", 9) => request.clone(),
            (agent_default_model::SERVICE_NAME, agent_default_model::METHOD_CURRENT_SELECTION) => {
                json!({
                    "provider": "default-provider",
                    "model": "default-model",
                    "reasoningEffort": "high",
                })
            }
            (permission_presets::SERVICE_NAME, permission_presets::METHOD_RESOLVE) => {
                json!({ "sandbox": "read-only", "approval": "ask" })
            }
            (agent_presets::SERVICE_NAME, agent_presets::METHOD_RESOLVE) => {
                json!({ "agentPreset": "standard" })
            }
            (workspace::SERVICE_NAME, workspace::METHOD_CREATE) => json!({
                "workspace": { "workspaceId": "w1", "path": "/canonical" },
                "created": true,
            }),
            (agent::SERVICE_NAME, agent::METHOD_CREATE) => {
                json!({ "sessionId": payload.get("sessionId").cloned().unwrap_or(Value::Null) })
            }
            (session_title::SERVICE_NAME, session_title::METHOD_RENAME) => {
                json!({ "snapshot": {} })
            }
            (agent::SERVICE_NAME, agent::METHOD_FOLLOWUP) => {
                let sender = follow_sender
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(tx) = sender {
                    let _ = tx.send(());
                }
                json!({})
            }
            _ => json!({}),
        };
        Ok(reply)
    });
    (host, followed_rx)
}

fn request_rule(runtime: &Runtime, id: &str, kind: &str, service: &str) {
    runtime
        .register(&json!({
            "id": id,
            "kind": kind,
            "run": { "service": service, "method": 9 },
        }))
        .expect("rule registers");
}

#[test]
fn dispatch_snapshots_delivery_and_returns_before_rules_settle() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let entered = Mutex::new(Some(entered_tx));
    let release = Mutex::new(release_rx);
    let received = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&received);
    let host = ScriptHost::new(move |service, _method, payload| {
        if service == "fixture-rule" {
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(payload.clone());
            let sender = entered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(tx) = sender {
                let _ = tx.send(());
            }
            let _ = release
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .recv_timeout(Duration::from_secs(5));
        }
        Ok(Value::Null)
    });
    let dyn_host: Arc<dyn Host> = Arc::<ScriptHost>::clone(&host);
    let runtime = Arc::new(Runtime::new(dyn_host));
    request_rule(&runtime, "blocking", "github", "fixture-rule");
    let mut delivery = delivery_json("delivery-1");
    runtime
        .dispatch(&json!({ "delivery": delivery }))
        .expect("dispatch returns immediately");
    delivery["event"]["payload"]["action"] = json!("mutated-after-dispatch");
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("rule entered");
    let snapshots = received
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(
        snapshots[0]["delivery"]["event"]["payload"]["action"],
        json!("ready_for_review"),
        "the worker holds the detached delivery snapshot"
    );
    drop(release_tx);
    runtime.shutdown();
}

#[test]
fn matching_siblings_start_independently_and_repeated_delivery_reruns() {
    let calls = Arc::new(AtomicUsize::new(0));
    let other_calls = Arc::new(AtomicUsize::new(0));
    let good = Arc::clone(&calls);
    let other = Arc::clone(&other_calls);
    let host = ScriptHost::new(move |service, _, _| match service {
        "fails" => Err("fixture failure".to_owned()),
        "succeeds" => {
            good.fetch_add(1, Ordering::Acquire);
            Ok(Value::Null)
        }
        "other-kind" => {
            other.fetch_add(1, Ordering::Acquire);
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    });
    let runtime = Runtime::new(host);
    request_rule(&runtime, "fails", "github", "fails");
    request_rule(&runtime, "succeeds", "github", "succeeds");
    request_rule(&runtime, "other", "fixture", "other-kind");
    runtime
        .dispatch(&json!({ "delivery": delivery_json("delivery-1") }))
        .expect("dispatch");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while calls.load(Ordering::Acquire) < 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(calls.load(Ordering::Acquire), 1);
    runtime
        .dispatch(&json!({ "delivery": delivery_json("delivery-1") }))
        .expect("repeat dispatch");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while calls.load(Ordering::Acquire) < 2 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        calls.load(Ordering::Acquire),
        2,
        "repeated delivery reruns the rule"
    );
    assert_eq!(
        other_calls.load(Ordering::Acquire),
        0,
        "other kinds are skipped"
    );
    runtime.shutdown();
}

#[test]
fn register_and_dispatch_refuse_malformed_inputs_with_verbatim_texts() {
    let host = ScriptHost::new(|_, _, _| Ok(Value::Null));
    let runtime = Runtime::new(host);
    assert_eq!(
        runtime
            .register(&json!({ "id": "", "kind": "github", "run": {"service":"s","method":1} }))
            .unwrap_err(),
        "webhook rule id must be a non-empty string"
    );
    assert_eq!(
        runtime
            .register(&json!({ "id": "r", "kind": " ", "run": {"service":"s","method":1} }))
            .unwrap_err(),
        "webhook rule \"r\" kind must be a non-empty string"
    );
    assert_eq!(
        runtime
            .register(&json!({ "id": "r", "kind": "github" }))
            .unwrap_err(),
        "webhook rule \"r\" requires run()"
    );
    request_rule(&runtime, "same", "github", "s");
    assert_eq!(
        runtime
            .register(&json!({ "id": "same", "kind": "github", "run": {"service":"s","method":1} }))
            .unwrap_err(),
        "webhook rule \"same\" is already registered"
    );
    let bad = [
        (
            json!({"kind":"","source":"s","deliveryId":"d","event":{},"receivedAt":1}),
            "webhook delivery kind must be a non-empty string",
        ),
        (
            json!({"kind":"k","source":" ","deliveryId":"d","event":{},"receivedAt":1}),
            "webhook delivery source must be a non-empty string",
        ),
        (
            json!({"kind":"k","source":"s","deliveryId":"","event":{},"receivedAt":1}),
            "webhook delivery id must be a non-empty string",
        ),
        (
            json!({"kind":"k","source":"s","deliveryId":"d","event":{},"receivedAt":-1}),
            "webhook delivery receivedAt must be a non-negative safe integer",
        ),
        (
            json!({"kind":"k","source":"s","deliveryId":"d","receivedAt":1}),
            "webhook delivery must be lossless JSON",
        ),
    ];
    for (delivery, expected) in bad {
        assert_eq!(
            runtime
                .dispatch(&json!({ "delivery": delivery }))
                .unwrap_err(),
            expected
        );
    }
    runtime.shutdown();
    assert_eq!(
        runtime
            .register(&json!({ "id": "late", "kind": "github", "run": {"service":"s","method":1} }))
            .unwrap_err(),
        "webhook runtime is closing"
    );
    assert_eq!(
        runtime
            .dispatch(&json!({ "delivery": delivery_json("d") }))
            .unwrap_err(),
        "webhook runtime is closing"
    );
}

#[test]
fn release_by_owner_hides_cancels_and_drains_active_rules() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let entered = Mutex::new(Some(entered_tx));
    let release = Arc::new(Mutex::new(release_rx));
    let release_worker = Arc::clone(&release);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let host = ScriptHost::with_caller(7, move |service, _, _| {
        if service == "fixture-rule" {
            counter.fetch_add(1, Ordering::Acquire);
            let sender = entered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(tx) = sender {
                let _ = tx.send(());
            }
            let rx = release_worker
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        Ok(Value::Null)
    });
    let runtime = Arc::new(Runtime::new(host));
    request_rule(&runtime, "owned", "github", "fixture-rule");
    runtime
        .dispatch(&json!({ "delivery": delivery_json("d1") }))
        .expect("dispatch");
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("rule entered");
    assert_eq!(
        runtime
            .release_by_owner(&json!({ "owner": 8 }))
            .unwrap_err(),
        "webhook release for owner 8 refused: the caller is activation 7"
    );
    let release_runtime = Arc::clone(&runtime);
    let handle =
        std::thread::spawn(move || release_runtime.release_by_owner(&json!({ "owner": 7 })));
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        !handle.is_finished(),
        "release waits for the active invocation to drain"
    );
    let _ = release_tx.send(());
    handle
        .join()
        .expect("release thread joins")
        .expect("release succeeds");
    assert_eq!(calls.load(Ordering::Acquire), 1);
    runtime
        .dispatch(&json!({ "delivery": delivery_json("d2") }))
        .expect("dispatch after release");
    assert_eq!(calls.load(Ordering::Acquire), 1, "released rule is hidden");
    runtime
        .release_by_owner(&json!({ "owner": 7 }))
        .expect("release is idempotent");
    runtime.shutdown();
}

#[test]
fn session_creation_follows_the_dsh_order_and_message_shape() {
    let (host, followed) = session_host(request_json());
    let dyn_host: Arc<dyn Host> = Arc::<ScriptHost>::clone(&host);
    let runtime = Runtime::new(dyn_host);
    request_rule(&runtime, "review", "github", "fixture-rule");
    runtime
        .dispatch(&json!({ "delivery": delivery_json("delivery-1") }))
        .expect("dispatch");
    followed
        .recv_timeout(Duration::from_secs(5))
        .expect("followup call landed");
    let calls = host.calls();
    let sequence: Vec<(String, u32)> = calls
        .iter()
        .filter(|(service, _, _)| service != "fixture-rule")
        .map(|(service, method, _)| (service.clone(), *method))
        .collect();
    assert_eq!(
        sequence,
        vec![
            (
                agent_default_model::SERVICE_NAME.to_owned(),
                agent_default_model::METHOD_CURRENT_SELECTION
            ),
            (
                permission_presets::SERVICE_NAME.to_owned(),
                permission_presets::METHOD_RESOLVE
            ),
            (
                agent_presets::SERVICE_NAME.to_owned(),
                agent_presets::METHOD_RESOLVE
            ),
            (workspace::SERVICE_NAME.to_owned(), workspace::METHOD_CREATE),
            (agent::SERVICE_NAME.to_owned(), agent::METHOD_CREATE),
            (
                agent_presets::SERVICE_NAME.to_owned(),
                agent_presets::METHOD_SELECT
            ),
            (
                workspace::SERVICE_NAME.to_owned(),
                workspace::METHOD_ATTACH_SESSION
            ),
            (
                permission_presets::SERVICE_NAME.to_owned(),
                permission_presets::METHOD_SET
            ),
            (
                session_title::SERVICE_NAME.to_owned(),
                session_title::METHOD_RENAME
            ),
            (agent::SERVICE_NAME.to_owned(), agent::METHOD_FOLLOWUP),
        ]
    );
    let find = |service: &str, method: u32| -> Value {
        calls
            .iter()
            .find(|(name, selector, _)| name == service && *selector == method)
            .map(|(_, _, payload)| payload.clone())
            .expect("call recorded")
    };
    let create = find(agent::SERVICE_NAME, agent::METHOD_CREATE);
    assert_eq!(create["cwd"], json!("/canonical"));
    assert_eq!(create["meta"]["cwd"], json!("/canonical"));
    assert_eq!(create["meta"]["agentPreset"], json!("standard"));
    assert_eq!(create["provider"], json!("default-provider"));
    assert_eq!(create["model"], json!("default-model"));
    assert_eq!(create["reasoningEffort"], json!("high"));
    assert!(create.get("maxTokens").is_none());
    let session_id = create["sessionId"].as_str().expect("session id");
    assert!(session_id.starts_with("webhook-"));
    let _parsed = uuid::Uuid::parse_str(session_id.trim_start_matches("webhook-"))
        .expect("session id is a uuid");
    let followup = find(agent::SERVICE_NAME, agent::METHOD_FOLLOWUP);
    assert_eq!(followup["sessionId"], json!(session_id));
    assert_eq!(
        followup["message"]["content"][0]["text"],
        json!("Review it")
    );
    assert_eq!(followup["message"]["source"]["kind"], json!("webhook"));
    assert_eq!(followup["message"]["source"]["provider"], json!("github"));
    assert_eq!(followup["message"]["source"]["source"], json!("primary"));
    assert_eq!(
        followup["message"]["source"]["deliveryId"],
        json!("delivery-1")
    );
    assert_eq!(followup["message"]["source"]["ruleId"], json!("review"));
    assert_eq!(followup["message"]["source"]["form"], json!("notice"));
    assert_eq!(
        followup["message"]["source"]["summary"],
        json!("github webhook handled by review")
    );
    assert!(
        calls.iter().all(|(service, _, _)| service != "fixture-rule"
            || calls
                .iter()
                .filter(|(name, _, _)| name == "fixture-rule")
                .count()
                == 1),
        "rule invoked once"
    );
    runtime.shutdown();
}

#[test]
fn explicit_model_skips_default_and_preserves_max_tokens_only() {
    let mut request = request_json();
    request["model"] = json!({ "provider": "p", "model": "m", "maxTokens": 10 });
    let (host, followed) = session_host(request);
    let dyn_host: Arc<dyn Host> = Arc::<ScriptHost>::clone(&host);
    let runtime = Runtime::new(dyn_host);
    request_rule(&runtime, "review", "github", "fixture-rule");
    runtime
        .dispatch(&json!({ "delivery": delivery_json("delivery-1") }))
        .expect("dispatch");
    followed
        .recv_timeout(Duration::from_secs(5))
        .expect("followup call landed");
    assert_eq!(
        host.count(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION
        ),
        0,
        "explicit model skips the default selection"
    );
    let create = host
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("agent create recorded");
    assert_eq!(create.2["provider"], json!("p"));
    assert_eq!(create.2["model"], json!("m"));
    assert_eq!(create.2["maxTokens"], json!(10));
    assert!(create.2.get("reasoningEffort").is_none());
    runtime.shutdown();
}

#[test]
fn malformed_rule_results_are_rejected_before_any_side_effect() {
    let host = ScriptHost::new(|_, _, _| Ok(json!({})));
    let delivery = Delivery::parse(&delivery_json("d")).expect("delivery");
    let cases = [
        (
            Value::Null,
            "webhook rule result must be null or a Session request object",
        ),
        (
            json!([]),
            "webhook rule result must be null or a Session request object",
        ),
        (
            json!({}),
            "webhook Session request workspacePath must be a non-empty string",
        ),
        (
            json!({ "workspacePath": "relative", "title": "t", "prompt": "p", "agentPreset": "a", "permissionPreset": "x" }),
            "webhook Session request workspacePath must be absolute, got \"relative\"",
        ),
        (
            json!({ "workspacePath": "/w", "title": " ", "prompt": "p", "agentPreset": "a", "permissionPreset": "x" }),
            "webhook Session request title must be a non-empty string",
        ),
        (
            json!({ "workspacePath": "/w", "title": "t", "prompt": "", "agentPreset": "a", "permissionPreset": "x" }),
            "webhook Session request prompt must be a non-empty string",
        ),
        (
            json!({ "workspacePath": "/w", "title": "t", "prompt": "p", "agentPreset": "", "permissionPreset": "x" }),
            "webhook Session request agentPreset must be a non-empty string",
        ),
        (
            json!({ "workspacePath": "/w", "title": "t", "prompt": "p", "agentPreset": "a", "permissionPreset": "" }),
            "webhook Session request permissionPreset must be a non-empty string",
        ),
        (
            json!({ "workspacePath": "/w", "title": "t", "prompt": "p", "agentPreset": "a", "permissionPreset": "x", "model": null }),
            "webhook Session request model must be an object",
        ),
        (
            json!({ "workspacePath": "/w", "title": "t", "prompt": "p", "agentPreset": "a", "permissionPreset": "x", "model": {} }),
            "webhook Session request provider must be a non-empty string",
        ),
        (
            json!({ "workspacePath": "/w", "title": "t", "prompt": "p", "agentPreset": "a", "permissionPreset": "x", "model": { "provider": "p", "model": "m", "maxTokens": 0 } }),
            "webhook Session request model.maxTokens must be a positive safe integer",
        ),
    ];
    let cancelling = || false;
    let dyn_host: Arc<dyn Host> = Arc::<ScriptHost>::clone(&host);
    for (input, expected) in cases {
        let error = create_session_with(&dyn_host, &delivery, "rule", &input, &cancelling)
            .expect_err("malformed request rejects");
        assert_eq!(error, expected);
    }
    assert!(
        host.calls().is_empty(),
        "no side-effect call ran for malformed input"
    );
}

#[test]
fn pre_attach_failures_dispose_and_post_attach_failures_detach_and_dispose() {
    let fail_cases = [
        (
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_SELECT,
            false,
        ),
        (
            workspace::SERVICE_NAME,
            workspace::METHOD_ATTACH_SESSION,
            false,
        ),
        (
            permission_presets::SERVICE_NAME,
            permission_presets::METHOD_SET,
            true,
        ),
        (
            session_title::SERVICE_NAME,
            session_title::METHOD_RENAME,
            true,
        ),
        (agent::SERVICE_NAME, agent::METHOD_FOLLOWUP, true),
    ];
    for (fail_service, fail_method, attached) in fail_cases {
        let fail_host = ScriptHost::new(move |service, method, payload| {
            if service == fail_service && method == fail_method {
                return Err("injected failure".to_owned());
            }
            let reply = match (service, method) {
                (
                    agent_default_model::SERVICE_NAME,
                    agent_default_model::METHOD_CURRENT_SELECTION,
                ) => {
                    json!({ "provider": "p", "model": "m" })
                }
                (agent_presets::SERVICE_NAME, agent_presets::METHOD_RESOLVE) => {
                    json!({ "agentPreset": "standard" })
                }
                (workspace::SERVICE_NAME, workspace::METHOD_CREATE) => {
                    json!({ "workspace": { "workspaceId": "w1", "path": "/canonical" } })
                }
                (agent::SERVICE_NAME, agent::METHOD_CREATE) => json!({
                    "sessionId": payload.get("sessionId").cloned().unwrap_or(Value::Null)
                }),
                _ => json!({}),
            };
            Ok(reply)
        });
        let delivery = Delivery::parse(&delivery_json("d")).expect("delivery");
        let cancelling = || false;
        let dyn_fail_host: Arc<dyn Host> = Arc::<ScriptHost>::clone(&fail_host);
        let error = create_session_with(
            &dyn_fail_host,
            &delivery,
            "review",
            &request_json(),
            &cancelling,
        )
        .expect_err("injected failure propagates");
        assert_eq!(error, "injected failure");
        let calls = fail_host.calls();
        let detaches = calls
            .iter()
            .filter(|(service, method, _)| {
                service == workspace::SERVICE_NAME && *method == workspace::METHOD_DETACH_SESSION
            })
            .count();
        let disposes = calls
            .iter()
            .filter(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_DISPOSE
            })
            .count();
        assert_eq!(
            detaches,
            usize::from(attached),
            "detach only after attach: {calls:?}"
        );
        assert_eq!(
            disposes, 1,
            "the created agent is always disposed: {calls:?}"
        );
        let followups = calls
            .iter()
            .filter(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_FOLLOWUP
            })
            .count();
        let expected_followups = usize::from(
            fail_service == agent::SERVICE_NAME && fail_method == agent::METHOD_FOLLOWUP,
        );
        assert_eq!(
            followups, expected_followups,
            "a failure before followup never attempts it"
        );
    }
}

#[test]
fn cancellation_after_workspace_agent_or_attach_rolls_back_like_dsh() {
    for stage in ["workspace", "agent", "attach", "set", "title"] {
        let flag = Arc::new(AtomicBool::new(false));
        let setter = Arc::clone(&flag);
        let host = ScriptHost::new(move |service, method, payload| {
            let reply = match (service, method) {
                (
                    agent_default_model::SERVICE_NAME,
                    agent_default_model::METHOD_CURRENT_SELECTION,
                ) => {
                    json!({ "provider": "p", "model": "m" })
                }
                (agent_presets::SERVICE_NAME, agent_presets::METHOD_RESOLVE) => {
                    json!({ "agentPreset": "standard" })
                }
                (workspace::SERVICE_NAME, workspace::METHOD_CREATE) => {
                    if stage == "workspace" {
                        setter.store(true, Ordering::Release);
                    }
                    json!({ "workspace": { "workspaceId": "w1", "path": "/canonical" } })
                }
                (agent::SERVICE_NAME, agent::METHOD_CREATE) => {
                    if stage == "agent" {
                        setter.store(true, Ordering::Release);
                    }
                    json!({ "sessionId": payload.get("sessionId").cloned().unwrap_or(Value::Null) })
                }
                (workspace::SERVICE_NAME, workspace::METHOD_ATTACH_SESSION) => {
                    if stage == "attach" {
                        setter.store(true, Ordering::Release);
                    }
                    json!({})
                }
                (permission_presets::SERVICE_NAME, permission_presets::METHOD_SET) => {
                    if stage == "set" {
                        setter.store(true, Ordering::Release);
                    }
                    json!({})
                }
                (session_title::SERVICE_NAME, session_title::METHOD_RENAME) => {
                    if stage == "title" {
                        setter.store(true, Ordering::Release);
                    }
                    json!({})
                }
                _ => json!({}),
            };
            Ok(reply)
        });
        let delivery = Delivery::parse(&delivery_json("d")).expect("delivery");
        let cancelled = || flag.load(Ordering::Acquire);
        let dyn_host: Arc<dyn Host> = Arc::<ScriptHost>::clone(&host);
        let error =
            create_session_with(&dyn_host, &delivery, "review", &request_json(), &cancelled)
                .expect_err("cancellation aborts");
        assert!(error.contains("cancelled"), "cancellation error: {error}");
        let calls = host.calls();
        let detaches = calls
            .iter()
            .filter(|(service, method, _)| {
                service == workspace::SERVICE_NAME && *method == workspace::METHOD_DETACH_SESSION
            })
            .count();
        let disposes = calls
            .iter()
            .filter(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_DISPOSE
            })
            .count();
        let followers = calls
            .iter()
            .filter(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_FOLLOWUP
            })
            .count();
        match stage {
            "workspace" => {
                assert_eq!((detaches, disposes, followers), (0, 0, 0));
                assert!(
                    calls.iter().all(|(service, method, _)| {
                        !(service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE)
                    }),
                    "no agent is created after cancellation at workspace"
                );
            }
            "agent" => assert_eq!((detaches, disposes, followers), (0, 1, 0)),
            "attach" | "set" | "title" => {
                assert_eq!((detaches, disposes, followers), (1, 1, 0));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn bound_summary_truncates_to_120_units_and_adds_ellipsis() {
    let long = "a".repeat(130);
    let bounded = super::runtime::bound_context_summary(&long);
    assert_eq!(bounded.encode_utf16().count(), 120);
    assert!(bounded.ends_with('…'));
    assert_eq!(super::runtime::bound_context_summary("short"), "short");
    let emoji = "😀".repeat(130);
    let bounded = super::runtime::bound_context_summary(&emoji);
    assert_eq!(bounded.encode_utf16().count(), 120);
}

#[test]
fn runtime_selector_constants_match_the_wire_table() {
    assert_eq!(webhook_runtime::SERVICE_NAME, "webhookRuntime");
    assert_eq!(webhook_runtime::METHOD_DESCRIBE, 0);
    assert_eq!(webhook_runtime::METHOD_REGISTER, 1);
    assert_eq!(webhook_runtime::METHOD_DISPATCH, 2);
    assert_eq!(webhook_runtime::METHOD_RELEASE_BY_OWNER, 3);
}
