// Rust guideline compliant 2026-12-18
//! The webhook runtime state machine: rule registry, fire-and-forget
//! dispatch, and the Workspace-backed Session creation transaction.
//!
//! A rule callback is a fr plugin endpoint (`{service, method}`) invoked with
//! `{"delivery": <VerifiedWebhookDelivery>}`; its reply is `null` (no action)
//! or a `WebhookSessionRequest`. Cancellation rides a per-rule atomic flag set
//! by owner release or runtime shutdown and checked at every asynchronous
//! boundary (the dsh `AbortSignal.throwIfAborted()` twin).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use fr_wire::services::{
    agent, agent_default_model, agent_presets, permission_presets, session_title, workspace,
};
use serde_json::{Map, Value, json};

/// The largest safe JSON integer (the JS `Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// The context-summary bound (dsh `CONTEXT_SUMMARY_MAX_CHARS`).
const CONTEXT_SUMMARY_MAX_CHARS: usize = 120;

/// The copied-vtable outbound face the runtime depends on.
pub trait Host: Send + Sync {
    /// One synchronous cross-plugin call; the error is the display text.
    ///
    /// # Errors
    ///
    /// The target service's refusal or transport failure text.
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String>;

    /// The inbound call's caller activation id, when one exists.
    fn caller_activation(&self) -> Option<u64> {
        None
    }
}

/// One rule callback endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Providing service name.
    pub service: String,
    /// Method selector.
    pub method: u32,
}

/// One verified delivery's validated scalar fields plus the original JSON.
#[derive(Debug, Clone)]
pub(crate) struct Delivery {
    raw: Value,
    kind: String,
    source: String,
    id: String,
}

impl Delivery {
    /// Validates one delivery synchronously with the dsh verbatim texts.
    pub(crate) fn parse(value: &Value) -> Result<Self, String> {
        let object = value.as_object();
        let field = |name: &str| -> Option<&Value> { object.and_then(|map| map.get(name)) };
        let kind = field("kind")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| "webhook delivery kind must be a non-empty string".to_owned())?
            .to_owned();
        let source = field("source")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| "webhook delivery source must be a non-empty string".to_owned())?
            .to_owned();
        let id = field("deliveryId")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| "webhook delivery id must be a non-empty string".to_owned())?
            .to_owned();
        let received_at = field("receivedAt").and_then(safe_non_negative_integer);
        if received_at.is_none() {
            return Err(
                "webhook delivery receivedAt must be a non-negative safe integer".to_owned(),
            );
        }
        if !object.is_some_and(|map| map.contains_key("event")) {
            return Err("webhook delivery must be lossless JSON".to_owned());
        }
        Ok(Self {
            raw: value.clone(),
            kind,
            source,
            id,
        })
    }
}

/// Reads a JSON number that JS `Number.isSafeInteger` would accept and is
/// non-negative.
fn safe_non_negative_integer(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return (number <= MAX_SAFE_INTEGER).then_some(number);
    }
    let float = value.as_f64()?;
    let integral = float.is_finite()
        && float.fract() == 0.0
        && (0.0..=f64_of(MAX_SAFE_INTEGER)).contains(&float);
    integral.then_some(float_to_u64(float))
}

/// Casts one range-checked non-negative integral float to u64.
const fn float_to_u64(value: f64) -> u64 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the caller checked the integral non-negative safe-integer range before the cast"
    )]
    let result = value as u64;
    result
}

/// Converts the one safe-integer bound to its exact f64 value.
const fn f64_of(value: u64) -> f64 {
    // 2^53 - 1 is exactly representable as an f64.
    #[expect(
        clippy::cast_precision_loss,
        reason = "MAX_SAFE_INTEGER is exactly representable in f64"
    )]
    let result = value as f64;
    result
}

/// Per-rule cancellation state shared with its in-flight workers.
struct RuleState {
    cancelled: AtomicBool,
}

impl RuleState {
    /// Creates one live rule state.
    const fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
        }
    }

    /// Whether this rule was released or the runtime is shutting down.
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Marks this rule cancelled (idempotent).
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}
impl std::fmt::Debug for RuleState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuleState")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

/// One registered rule.
#[derive(Debug, Clone)]
struct Rule {
    serial: u64,
    id: String,
    kind: String,
    run: Endpoint,
    owner: Option<u64>,
    state: Arc<RuleState>,
}

/// One tracked rule invocation worker.
struct Worker {
    rule_serial: u64,
    finished: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}
impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker")
            .field("rule_serial", &self.rule_serial)
            .field("finished", &self.finished.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

/// The mutable runtime state under one lock.
#[derive(Debug, Default)]
struct State {
    closed: bool,
    next_rule_serial: u64,
    rules: Vec<Rule>,
    workers: Vec<Worker>,
}

/// The webhook runtime service (`webhookRuntime`).
pub struct Runtime {
    host: Arc<dyn Host>,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("rules", &self.lock().rules.len())
            .finish_non_exhaustive()
    }
}

impl Runtime {
    /// Assembles a runtime over one copied outbound host face.
    #[must_use]
    pub fn new(host: Arc<dyn Host>) -> Self {
        Self {
            host,
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    /// Locks the runtime state, tolerating a poisoned holder.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers one rule (`{id, kind, run:{service, method}}`).
    ///
    /// # Errors
    ///
    /// Closing runtime, malformed identity/endpoint, or a duplicate id.
    pub fn register(&self, payload: &Value) -> Result<(), String> {
        let mut state = self.lock();
        if state.closed {
            return Err("webhook runtime is closing".to_owned());
        }
        let object = payload
            .as_object()
            .ok_or_else(|| "webhook register payload must be an object".to_owned())?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| "webhook rule id must be a non-empty string".to_owned())?
            .to_owned();
        let kind = object
            .get("kind")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| format!("webhook rule \"{id}\" kind must be a non-empty string"))?
            .to_owned();
        let run = object
            .get("run")
            .and_then(parse_endpoint)
            .ok_or_else(|| format!("webhook rule \"{id}\" requires run()"))?;
        if state.rules.iter().any(|rule| rule.id == id) {
            return Err(format!("webhook rule \"{id}\" is already registered"));
        }
        prune_finished(&mut state);
        state.next_rule_serial += 1;
        let serial = state.next_rule_serial;
        let owner = self.host.caller_activation();
        state.rules.push(Rule {
            serial,
            id,
            kind,
            run,
            owner,
            state: Arc::new(RuleState::new()),
        });
        drop(state);
        Ok(())
    }

    /// Dispatches one delivery (`{delivery}` → schedules matching rules and
    /// returns before any callback settles).
    ///
    /// # Errors
    ///
    /// Closing runtime or a malformed delivery.
    pub fn dispatch(&self, payload: &Value) -> Result<(), String> {
        let mut state = self.lock();
        if state.closed {
            return Err("webhook runtime is closing".to_owned());
        }
        let delivery_value = payload
            .get("delivery")
            .ok_or_else(|| "webhook dispatch payload requires a delivery".to_owned())?;
        let delivery = Delivery::parse(delivery_value)?;
        prune_finished(&mut state);
        let matching: Vec<Rule> = state
            .rules
            .iter()
            .filter(|rule| rule.kind == delivery.kind && !rule.state.is_cancelled())
            .cloned()
            .collect();
        for rule in matching {
            let host = Arc::clone(&self.host);
            let state_handle = Arc::clone(&rule.state);
            let finished = Arc::new(AtomicBool::new(false));
            let finished_worker = Arc::clone(&finished);
            let invocation = invocation_label(&delivery, &rule.id);
            let delivery_clone = delivery.clone();
            let rule_id = rule.id.clone();
            let run = rule.run.clone();
            let spawned = std::thread::Builder::new()
                .name("fr-webhook-rule".to_owned())
                .spawn(move || {
                    let outcome =
                        invoke_rule(&host, &state_handle, &run, &rule_id, &delivery_clone);
                    if let Err((message, cancelled)) = outcome
                        && !cancelled
                    {
                        eprintln!("{invocation} failed: {message}");
                    }
                    finished_worker.store(true, Ordering::Release);
                });
            match spawned {
                Ok(join) => state.workers.push(Worker {
                    rule_serial: rule.serial,
                    finished,
                    join: Some(join),
                }),
                Err(error) => {
                    eprintln!("webhook: failed to schedule rule worker: {error}");
                }
            }
        }
        Ok(())
    }

    /// Releases every rule owned by one disposed activation (`{owner}` → `{}`).
    ///
    /// # Errors
    ///
    /// A malformed owner or a non-kernel caller naming another owner.
    pub fn release_by_owner(&self, payload: &Value) -> Result<(), String> {
        let owner = payload
            .get("owner")
            .and_then(Value::as_u64)
            .ok_or_else(|| "webhook release payload requires an owner integer".to_owned())?;
        if let Some(caller) = self.host.caller_activation()
            && caller != owner
        {
            return Err(format!(
                "webhook release for owner {owner} refused: the caller is activation {caller}"
            ));
        }
        let to_join = {
            let mut state = self.lock();
            prune_finished(&mut state);
            let mut removed = Vec::new();
            state.rules.retain(|rule| {
                if rule.owner == Some(owner) {
                    rule.state.cancel();
                    removed.push(rule.serial);
                    false
                } else {
                    true
                }
            });
            let mut join = Vec::new();
            let mut kept = Vec::new();
            for worker in state.workers.drain(..) {
                if removed.contains(&worker.rule_serial) {
                    join.push(worker.join);
                } else {
                    kept.push(worker);
                }
            }
            state.workers = kept;
            drop(state);
            join
        };
        for handle in to_join.into_iter().flatten() {
            join_worker(handle);
        }
        Ok(())
    }

    /// Shuts the runtime down: refuses later work, cancels every rule, and
    /// joins every in-flight invocation worker.
    pub fn shutdown(&self) {
        let workers = {
            let mut state = self.lock();
            state.closed = true;
            for rule in &state.rules {
                rule.state.cancel();
            }
            state.rules.clear();
            state
                .workers
                .drain(..)
                .filter_map(|mut worker| worker.join.take())
                .collect::<Vec<_>>()
        };
        for handle in workers {
            join_worker(handle);
        }
    }
}

/// Joins one invocation worker unless the caller is that worker itself (a
/// rule callback releasing its own owner); dropping the handle lets the
/// current callback return without a self-join deadlock.
fn join_worker(handle: JoinHandle<()>) {
    if handle.thread().id() != std::thread::current().id() {
        let _ = handle.join();
    }
}

/// Prunes workers that already finished (joining them is immediate).
fn prune_finished(state: &mut State) {
    let mut kept = Vec::new();
    for mut worker in state.workers.drain(..) {
        if worker.finished.load(Ordering::Acquire) {
            if let Some(join) = worker.join.take() {
                join_worker(join);
            }
        } else {
            kept.push(worker);
        }
    }
    state.workers = kept;
}

/// Parses `{service, method}` into one endpoint.
fn parse_endpoint(value: &Value) -> Option<Endpoint> {
    let object = value.as_object()?;
    let service = object
        .get("service")?
        .as_str()
        .filter(|name| !name.trim().is_empty())?;
    let method = object.get("method")?.as_u64()?;
    let method = u32::try_from(method).ok()?;
    Some(Endpoint {
        service: service.to_owned(),
        method,
    })
}

/// The dsh-shaped invocation label used by failure warnings.
fn invocation_label(delivery: &Delivery, rule_id: &str) -> String {
    let quoted =
        |value: &str| serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""));
    format!(
        "webhook: provider={} source={} delivery={} rule={}",
        quoted(&delivery.kind),
        quoted(&delivery.source),
        quoted(&delivery.id),
        quoted(rule_id)
    )
}

/// Runs one rule callback and, when it returns a Session request, creates the
/// Session. Errors carry whether the rule was already cancelled (silent).
fn invoke_rule(
    host: &Arc<dyn Host>,
    rule_state: &Arc<RuleState>,
    run: &Endpoint,
    rule_id: &str,
    delivery: &Delivery,
) -> Result<(), (String, bool)> {
    if rule_state.is_cancelled() {
        return Err(("aborted".to_owned(), true));
    }
    let request = json!({ "delivery": delivery.raw });
    let bytes = serde_json::to_vec(&request)
        .map_err(|error| (format!("rule request encode failed: {error}"), false))?;
    let reply = host
        .require(&run.service, run.method, &bytes)
        .map_err(|error| (error, rule_state.is_cancelled()))?;
    if rule_state.is_cancelled() {
        return Err(("aborted".to_owned(), true));
    }
    let value: Value = serde_json::from_slice(&reply).map_err(|error| {
        (
            format!("rule reply decode failed: {error}"),
            rule_state.is_cancelled(),
        )
    })?;
    if value.is_null() {
        return Ok(());
    }
    create_session_with(host, delivery, rule_id, &value, &|| {
        rule_state.is_cancelled()
    })
    .map_err(|error| (error, rule_state.is_cancelled()))
}

/// One resolved model selection for the created Agent.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedModel {
    provider: String,
    model: String,
    reasoning_effort: Option<String>,
    max_tokens: Option<u64>,
}

/// One validated Session request.
#[derive(Debug, Clone)]
struct ResolvedRequest {
    workspace_path: String,
    title: String,
    prompt: String,
    agent_preset: String,
    permission_preset: String,
    model: ResolvedModel,
}

/// Reads one non-empty (trimmed) string field, keeping the original spelling.
fn required_string(object: &Map<String, Value>, field: &str) -> Result<String, String> {
    object
        .get(field)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("webhook Session request {field} must be a non-empty string"))
}

/// Validates one rule result and resolves its model selection.
fn resolve_request(host: &Arc<dyn Host>, input: &Value) -> Result<ResolvedRequest, String> {
    let object = input
        .as_object()
        .ok_or_else(|| "webhook rule result must be null or a Session request object".to_owned())?;
    let workspace_path = required_string(object, "workspacePath")?;
    if !Path::new(&workspace_path).is_absolute() {
        let quoted = serde_json::to_string(&workspace_path)
            .unwrap_or_else(|_| format!("\"{workspace_path}\""));
        return Err(format!(
            "webhook Session request workspacePath must be absolute, got {quoted}"
        ));
    }
    let title = required_string(object, "title")?;
    let prompt = required_string(object, "prompt")?;
    let agent_preset = required_string(object, "agentPreset")?;
    let permission_preset = required_string(object, "permissionPreset")?;
    let model = resolve_model(host, object)?;
    Ok(ResolvedRequest {
        workspace_path,
        title,
        prompt,
        agent_preset,
        permission_preset,
        model,
    })
}

/// Resolves the explicit model or snapshots the current default selection.
fn resolve_model(
    host: &Arc<dyn Host>,
    object: &Map<String, Value>,
) -> Result<ResolvedModel, String> {
    let Some(model_value) = object.get("model") else {
        let reply = host
            .require(
                agent_default_model::SERVICE_NAME,
                agent_default_model::METHOD_CURRENT_SELECTION,
                b"{}",
            )
            .map_err(|error| format!("default model selection unavailable: {error}"))?;
        let selection: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("default model selection decode failed: {error}"))?;
        let provider = selection
            .get("provider")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| "default model selection requires provider".to_owned())?;
        let model = selection
            .get("model")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| "default model selection requires model".to_owned())?;
        let reasoning_effort = match selection.get("reasoningEffort") {
            None | Some(Value::Null) => None,
            Some(Value::String(effort)) if !effort.is_empty() => Some(effort.clone()),
            Some(_) => {
                return Err("default model selection reasoningEffort must be a string".to_owned());
            }
        };
        return Ok(ResolvedModel {
            provider: provider.to_owned(),
            model: model.to_owned(),
            reasoning_effort,
            max_tokens: None,
        });
    };
    let model_object = model_value
        .as_object()
        .ok_or_else(|| "webhook Session request model must be an object".to_owned())?;
    let provider = required_string(model_object, "provider")?;
    let model = required_string(model_object, "model")?;
    let max_tokens = match model_object.get("maxTokens") {
        None => None,
        Some(value) => Some(
            safe_non_negative_integer(value)
                .filter(|value| *value > 0)
                .ok_or_else(|| {
                    "webhook Session request model.maxTokens must be a positive safe integer"
                        .to_owned()
                })?,
        ),
    };
    Ok(ResolvedModel {
        provider,
        model,
        reasoning_effort: None,
        max_tokens,
    })
}

/// Bounds one notice summary to 120 UTF-16 code units (the dsh
/// `boundContextSummary`).
pub(crate) fn bound_context_summary(summary: &str) -> String {
    if summary.encode_utf16().count() <= CONTEXT_SUMMARY_MAX_CHARS {
        return summary.to_owned();
    }
    let units: Vec<u16> = summary
        .encode_utf16()
        .take(CONTEXT_SUMMARY_MAX_CHARS - 1)
        .collect();
    let mut bounded = String::from_utf16_lossy(&units);
    bounded.push('…');
    bounded
}

/// Checks the cancellation predicate at one async boundary.
fn check_cancel(cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("webhook rule was cancelled".to_owned())
    } else {
        Ok(())
    }
}

/// Creates one Session transaction with an injected cancellation predicate
/// (the public runtime uses the owning rule's cancellation flag).
#[expect(
    clippy::too_many_lines,
    reason = "the session-creation transaction keeps the dsh preflight/mount/attach/rollback order in one readable sequence"
)]
pub(crate) fn create_session_with(
    host: &Arc<dyn Host>,
    delivery: &Delivery,
    rule_id: &str,
    input: &Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let request = resolve_request(host, input)?;
    // The dsh acquireScope validation: the fr registry is static, so the
    // resolve response's `broken` diagnostic is the preflight refusal.
    require_ok(
        host,
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_RESOLVE,
        &json!({ "name": request.permission_preset }),
    )?;
    let preset_reply = host.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_RESOLVE,
        &serde_json::to_vec(&json!({ "agentPreset": request.agent_preset }))
            .map_err(|error| format!("preset resolve encode failed: {error}"))?,
    )?;
    let preset_value: Value = serde_json::from_slice(&preset_reply)
        .map_err(|error| format!("preset resolve decode failed: {error}"))?;
    if let Some(broken) = preset_value.get("broken").and_then(Value::as_str) {
        return Err(broken.to_owned());
    }
    let preset_id = preset_value
        .get("agentPreset")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "preset resolve reply carries no agentPreset".to_owned())?
        .to_owned();
    check_cancel(cancelled)?;

    let workspace_reply = host.require(
        workspace::SERVICE_NAME,
        workspace::METHOD_CREATE,
        &serde_json::to_vec(&json!({ "path": request.workspace_path }))
            .map_err(|error| format!("workspace create encode failed: {error}"))?,
    )?;
    let workspace_value: Value = serde_json::from_slice(&workspace_reply)
        .map_err(|error| format!("workspace create decode failed: {error}"))?;
    let workspace_view = workspace_value
        .get("workspace")
        .ok_or_else(|| "workspace create reply carries no workspace".to_owned())?;
    let workspace_id = workspace_view
        .get("workspaceId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "workspace create reply carries no workspaceId".to_owned())?
        .to_owned();
    let workspace_path = workspace_view
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| "workspace create reply carries no path".to_owned())?
        .to_owned();
    check_cancel(cancelled)?;

    let session_id = format!("webhook-{}", uuid::Uuid::new_v4());
    let mut create = json!({
        "sessionId": session_id,
        "cwd": workspace_path,
        "meta": { "cwd": workspace_path, "agentPreset": preset_id },
        "provider": request.model.provider,
        "model": request.model.model,
    });
    if let Some(effort) = &request.model.reasoning_effort {
        create["reasoningEffort"] = json!(effort);
    }
    if let Some(max_tokens) = request.model.max_tokens {
        create["maxTokens"] = json!(max_tokens);
    }
    host.require(
        agent::SERVICE_NAME,
        agent::METHOD_CREATE,
        &serde_json::to_vec(&create)
            .map_err(|error| format!("agent create encode failed: {error}"))?,
    )?;

    let mut attached = false;
    let result = (|| -> Result<(), String> {
        check_cancel(cancelled)?;
        require_ok(
            host,
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_SELECT,
            &json!({ "agentId": session_id, "agentPreset": preset_id }),
        )?;
        check_cancel(cancelled)?;
        require_ok(
            host,
            workspace::SERVICE_NAME,
            workspace::METHOD_ATTACH_SESSION,
            &json!({ "workspaceId": workspace_id, "sessionId": session_id }),
        )?;
        attached = true;
        check_cancel(cancelled)?;
        require_ok(
            host,
            permission_presets::SERVICE_NAME,
            permission_presets::METHOD_SET,
            &json!({ "session": session_id, "name": request.permission_preset }),
        )?;
        check_cancel(cancelled)?;
        require_ok(
            host,
            session_title::SERVICE_NAME,
            session_title::METHOD_RENAME,
            &json!({ "id": session_id, "title": request.title }),
        )?;
        check_cancel(cancelled)?;
        require_ok(
            host,
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            &followup_payload(delivery, rule_id, &session_id, &request.prompt),
        )?;
        Ok(())
    })();
    if let Err(error) = result {
        rollback(host, &workspace_id, &session_id, attached);
        return Err(error);
    }
    Ok(())
}

/// Encodes one wire call and discards the reply.
fn require_ok(
    host: &Arc<dyn Host>,
    service: &str,
    method: u32,
    payload: &Value,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("{service} request encode failed: {error}"))?;
    host.require(service, method, &bytes).map(|_| ())
}

/// Builds the durable user message carrying the webhook notice source.
fn followup_payload(delivery: &Delivery, rule_id: &str, session_id: &str, prompt: &str) -> Value {
    let summary =
        bound_context_summary(&format!("{} webhook handled by {}", delivery.kind, rule_id));
    json!({
        "sessionId": session_id,
        "message": {
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": [{ "type": "text", "text": prompt }],
            "source": {
                "kind": "webhook",
                "provider": delivery.kind,
                "source": delivery.source,
                "deliveryId": delivery.id,
                "ruleId": rule_id,
                "form": "notice",
                "summary": summary,
            },
        },
    })
}

/// Best-effort rollback after a post-create failure; warnings preserve the
/// original failure.
fn rollback(host: &Arc<dyn Host>, workspace_id: &str, session_id: &str, attached: bool) {
    if attached {
        let payload = json!({ "workspaceId": workspace_id, "sessionId": session_id });
        if let Err(error) = require_ok(
            host,
            workspace::SERVICE_NAME,
            workspace::METHOD_DETACH_SESSION,
            &payload,
        ) {
            eprintln!(
                "webhook: Workspace detach for Session \"{session_id}\" rollback failed: {error}"
            );
        }
    }
    let payload = json!({ "sessionId": session_id });
    if let Err(error) = require_ok(host, agent::SERVICE_NAME, agent::METHOD_DISPOSE, &payload) {
        eprintln!("webhook: Agent disposal for Session \"{session_id}\" rollback failed: {error}");
    }
}
