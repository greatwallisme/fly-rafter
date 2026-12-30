// Rust guideline compliant 2026-11-07
//! The connection supervisor's unit tests: the scripted transport and
//! fake seams drive every contract scenario the spec binds here — the
//! sync registration, the startup dual modes, the dispose quiescence,
//! the instructions publication and cap, the backoff ladder with the
//! stability window, the reconnect exhaustion disposal, the
//! disconnected-window semantics, the two-phase resync judgments, the
//! duplicate-name refusal, the list-changed resync, the timeout and
//! isError projections, the invalid-result and task-required refusals,
//! the non-object argument collapse, and the image admission gate.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{
    ConnSeams, Connection, ConnectionStatus, Control, ResolvedReconnectPolicy, ServerConfig,
    Snapshot,
};
use crate::protocol::{NotificationListener, Transport};

/// One scripted transport responder outcome.
type Responder = Box<dyn Fn(&str, &Value) -> Result<Value, (i64, String)> + Send + Sync>;

/// The in-memory transport the fake seams hand out.
pub(super) struct ConnTransport {
    /// The responder for request frames.
    responder: Mutex<Responder>,
    /// The installed notification listener.
    listener: Mutex<Option<NotificationListener>>,
    /// The generation-down hook.
    down_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The observed close signal.
    closed: AtomicBool,
    /// The per-request delay (the timeout arm).
    delay: Mutex<Duration>,
    /// The initialize calls observed (the retry accounting).
    initialize_calls: Arc<AtomicUsize>,
    /// The thread each `tools/list` request ran on (the resync-thread
    /// judgment: the refresh must never run on the notifying thread,
    /// which in production is the transport reader itself).
    list_threads: Mutex<Vec<std::thread::ThreadId>>,
    /// Every request method in call order (the capability gate and
    /// resync judgments read this).
    requested_methods: Mutex<Vec<String>>,
}

impl ConnTransport {
    /// One transport with a responder.
    fn new(
        responder: impl Fn(&str, &Value) -> Result<Value, (i64, String)> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            responder: Mutex::new(Box::new(responder)),
            listener: Mutex::new(None),
            down_hook: Mutex::new(None),
            closed: AtomicBool::new(false),
            delay: Mutex::new(Duration::ZERO),
            initialize_calls: Arc::new(AtomicUsize::new(0)),
            list_threads: Mutex::new(Vec::new()),
            requested_methods: Mutex::new(Vec::new()),
        })
    }

    /// The request methods this transport observed, in order.
    fn requested(&self) -> Vec<String> {
        self.requested_methods
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The initialize calls this transport observed.
    pub(super) fn initialize_counter(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.initialize_calls)
    }

    /// Arms the per-request delay.
    pub(super) fn set_delay(self: &Arc<Self>, delay: Duration) {
        *self
            .delay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = delay;
    }

    /// Fires the generation-down hook at most once.
    fn fire_down_hook(&self) {
        let hook = self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Delivers one notification through the installed listener.
    fn push_notification(self: &Arc<Self>, method: &str, params: &Value) {
        let listener = self
            .listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(listener) = listener {
            listener(method, params);
        }
    }
}

impl Transport for ConnTransport {
    fn set_down_hook(&self, hook: Box<dyn FnOnce() + Send>) {
        *self
            .down_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook);
    }

    fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        canceled: &Arc<AtomicBool>,
    ) -> Result<Value, crate::protocol::ProtocolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(crate::protocol::ProtocolError::Transport(
                "the server is disconnected".to_owned(),
            ));
        }
        if method == "initialize" {
            self.initialize_calls.fetch_add(1, Ordering::SeqCst);
        }
        self.requested_methods
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(method.to_owned());
        if method == "tools/list" {
            self.list_threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(std::thread::current().id());
        }
        let delay = *self
            .delay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !delay.is_zero() {
            std::thread::sleep(delay.min(timeout));
        }
        if canceled.load(Ordering::SeqCst) {
            return Err(crate::protocol::ProtocolError::Canceled);
        }
        if delay > timeout {
            return Err(crate::protocol::ProtocolError::Timeout);
        }
        let responder = self
            .responder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match responder(method, &params) {
            Ok(result) => Ok(result),
            Err((code, message)) => Err(crate::protocol::ProtocolError::Rpc { code, message }),
        }
    }

    fn notify(&self, _method: &str, _params: Value) -> Result<(), crate::protocol::ProtocolError> {
        Ok(())
    }

    fn set_listener(&self, listener: NotificationListener) {
        *self
            .listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(listener);
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.fire_down_hook();
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// The scripted registration guard (the conflict arm).
type RegisterGuard = Box<dyn Fn(&Value) -> Result<(), String> + Send>;
/// The scripted unregister guard (the exclusive-registry arm).
type UnregisterGuard = Box<dyn Fn(&str) -> Result<(), String> + Send>;
/// The scripted save-image handler.
type SaveImageHandler = Box<dyn Fn(&Value) -> Result<Value, String> + Send>;
/// The scripted resolve-model-info handler.
type ModelInfoHandler = Box<dyn Fn(&str, &str) -> Result<Value, String> + Send>;

/// The scripted seams the connection consumes.
pub(super) struct FakeSeams {
    /// The queued transports per spawn attempt.
    transports: Mutex<VecDeque<Result<Arc<ConnTransport>, String>>>,
    /// The observed tool registrations.
    registered: Mutex<Vec<Value>>,
    /// The observed tool unregistrations.
    pub(super) unregistered: Mutex<Vec<String>>,
    /// The observed hub announcements.
    pub(super) hub_registered: Mutex<Vec<String>>,
    /// The observed hub withdrawals.
    pub(super) hub_unregistered: Mutex<Vec<String>>,
    /// The live hub announcements (a name set): `hub_register` refuses a
    /// name already present, so a re-announce violates the real hub's
    /// duplicate-server refusal instead of passing a tautological log.
    hub_live: Mutex<std::collections::BTreeSet<String>>,
    /// The observed section publications.
    pub(super) sections: Mutex<Vec<(String, String)>>,
    /// The observed section removals.
    pub(super) unsections: Mutex<Vec<String>>,
    /// How many upcoming `register_section` calls refuse (the retry arm).
    pub(super) section_refusals: Mutex<usize>,
    /// The scripted registration guard (the conflict arm).
    register_tool_guard: Mutex<RegisterGuard>,
    /// The scripted unregister guard (the exclusive-registry arm).
    unregister_tool_guard: Mutex<UnregisterGuard>,
    /// The scripted save-image handler.
    save_image_handler: Mutex<SaveImageHandler>,
    /// The scripted resolve-model-info handler.
    model_info_handler: Mutex<ModelInfoHandler>,
    /// The abort-state probe's answer (the caller-signal script).
    abort_state: Arc<AtomicBool>,
    /// The tokens the abort probe was asked about.
    abort_tokens: Mutex<Vec<u64>>,
}

impl FakeSeams {
    /// One empty seams set.
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            transports: Mutex::new(VecDeque::new()),
            registered: Mutex::new(Vec::new()),
            unregistered: Mutex::new(Vec::new()),
            hub_registered: Mutex::new(Vec::new()),
            hub_unregistered: Mutex::new(Vec::new()),
            hub_live: Mutex::new(std::collections::BTreeSet::new()),
            sections: Mutex::new(Vec::new()),
            unsections: Mutex::new(Vec::new()),
            section_refusals: Mutex::new(0),
            register_tool_guard: Mutex::new(Box::new(|_| Ok(()))),
            unregister_tool_guard: Mutex::new(Box::new(|_| Ok(()))),
            save_image_handler: Mutex::new(Box::new(|_| Err("save-image not scripted".to_owned()))),
            model_info_handler: Mutex::new(Box::new(|_, _| {
                Err("resolve-model-info not scripted".to_owned())
            })),
            abort_state: Arc::new(AtomicBool::new(false)),
            abort_tokens: Mutex::new(Vec::new()),
        })
    }

    /// Queues one scripted transport the next spawn attempt receives;
    /// answers the transport and its initialize counter.
    pub(super) fn queue_transport(
        self: &Arc<Self>,
        responder: impl Fn(&str, &Value) -> Result<Value, (i64, String)> + Send + Sync + 'static,
    ) -> Arc<ConnTransport> {
        let transport = ConnTransport::new(responder);
        self.transports
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(Ok(Arc::clone(&transport)));
        transport
    }

    /// Queues one spawn refusal.
    fn queue_spawn_failure(self: &Arc<Self>, error: &str) {
        self.transports
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(Err(error.to_owned()));
    }

    /// The type-erased seam handle the connection consumes.
    pub(super) fn erased(self: &Arc<Self>) -> Arc<dyn ConnSeams> {
        let cloned: Arc<Self> = Arc::clone(self);
        let erased: Arc<dyn ConnSeams> = cloned;
        erased
    }

    /// The registered tool names in order.
    pub(super) fn registered_names(&self) -> Vec<String> {
        self.registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|registration| {
                registration
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }
}

impl ConnSeams for FakeSeams {
    fn register_tool(&self, registration: &Value, _scope: Option<&str>) -> Result<String, String> {
        (self
            .register_tool_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))(registration)?;
        self.registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(registration.clone());
        let id = registration
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(id)
    }

    fn unregister_tool(&self, id: &str) -> Result<(), String> {
        (self
            .unregister_tool_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))(id)?;
        self.unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(id.to_owned());
        Ok(())
    }

    fn hub_register(&self, server: &str, _scope: Option<&str>) -> Result<(u32, u32, u32), String> {
        // Mirror the real hub's active-server-name reservation: a second
        // announcement of a live name is refused (the connection caches the
        // routing triple exactly so a reconnect never re-announces, and
        // this refusal is what catches a regression that re-announces).
        if !self
            .hub_live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(server.to_owned())
        {
            return Err(format!(
                "mcp-client: serverName \"{server}\" is already in use by another mcp-client instance"
            ));
        }
        self.hub_registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(server.to_owned());
        Ok((100, 101, 102))
    }

    fn hub_unregister(&self, server: &str, _scope: Option<&str>) -> Result<(), String> {
        self.hub_live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(server);
        self.hub_unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(server.to_owned());
        Ok(())
    }

    fn register_section(
        &self,
        server: &str,
        text: &str,
        _scope: Option<&str>,
    ) -> Result<(), String> {
        let mut refusals = self
            .section_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *refusals > 0 {
            *refusals -= 1;
            return Err(format!(
                "mcp:{server}: scripted refusal (duplicate id or provider restart)"
            ));
        }
        drop(refusals);
        self.sections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((server.to_owned(), text.to_owned()));
        Ok(())
    }

    fn unregister_section(&self, server: &str, _scope: Option<&str>) -> Result<(), String> {
        self.unsections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(server.to_owned());
        Ok(())
    }

    fn spawn_stdio(
        &self,
        _command: &str,
        _args: &[String],
        _env: &HashMap<String, String>,
        _cwd: Option<&str>,
        _label: &str,
    ) -> Result<Arc<dyn Transport>, String> {
        self.transports
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| Err("no transport scripted".to_owned()))
            .map(|transport| -> Arc<dyn Transport> { transport })
    }

    fn open_http(
        &self,
        _url: &str,
        _headers: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Transport>, String> {
        self.transports
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| Err("no transport scripted".to_owned()))
            .map(|transport| -> Arc<dyn Transport> { transport })
    }

    fn save_image(&self, input: &Value) -> Result<Value, String> {
        (self
            .save_image_handler
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))(input)
    }

    fn resolve_model_info(&self, provider: &str, model: &str) -> Result<Value, String> {
        (self
            .model_info_handler
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))(provider, model)
    }

    fn abort_state(&self, token: u64) -> (bool, Option<String>) {
        self.abort_tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(token);
        (self.abort_state.load(Ordering::SeqCst), None)
    }
}

/// One stdio config with the test's knobs.
pub(super) fn stdio_config(
    server: &str,
    fail_on_startup_error: bool,
    timeout_ms: f64,
) -> ServerConfig {
    ServerConfig::Stdio {
        server_name: server.to_owned(),
        command: "fake-server".to_owned(),
        args: Vec::new(),
        env: BTreeMap::new(),
        cwd: None,
        tool_call_timeout_ms: timeout_ms,
        startup_timeout_ms: None,
        close_timeout_ms: None,
        fail_on_startup_error,
        max_instruction_bytes: 32_768,
        reconnect: crate::config::ReconnectConfig::default(),
        tool_loading: crate::config::ToolLoading::Eager,
    }
}

/// One reconnect policy with the test's knobs.
pub(super) fn policy(
    enabled: bool,
    initial_delay_ms: f64,
    max_attempts: u64,
) -> ResolvedReconnectPolicy {
    ResolvedReconnectPolicy {
        enabled,
        initial_delay_ms,
        max_delay_ms: 30_000.0,
        max_attempts,
    }
}

/// The happy-path responder: one tool `alpha` plus the requested
/// variant tools, with optional instructions.
pub(super) fn happy_responder(
    tools: Vec<Value>,
    instructions: Option<&str>,
) -> impl Fn(&str, &Value) -> Result<Value, (i64, String)> {
    move |method, _params| match method {
        "initialize" => {
            let mut reply = json!({
                "protocolVersion": crate::protocol::PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "fake", "version": "1.0.0" },
            });
            if let Some(text) = instructions {
                reply["instructions"] = Value::String(text.to_owned());
            }
            Ok(reply)
        }
        "tools/list" => Ok(json!({ "tools": tools })),
        "tools/call" => Ok(json!({ "content": [{ "type": "text", "text": "done" }] })),
        _ => Err((-32_601, format!("method not found: {method}"))),
    }
}

/// One tool list with a single plain tool.
pub(super) fn single_tool_list() -> Vec<Value> {
    vec![json!({
        "name": "alpha",
        "description": "does alpha",
        "inputSchema": { "type": "object", "properties": { "x": { "type": "string" } } },
    })]
}

#[test]
fn sync_registers_namespaced_tools() {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(
        vec![
            json!({
                "name": "alpha",
                "description": "does alpha",
                "inputSchema": { "type": "object" },
            }),
            json!({
                "name": "beta",
                "description": "",
                "inputSchema": { "type": "object" },
                "outputSchema": { "type": "object" },
            }),
        ],
        Some("Fake MCP server instructions."),
    ));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    let outcome = connection.startup();
    assert!(outcome.error.is_none(), "startup succeeds: {outcome:?}");

    let names = seams.registered_names();
    assert_eq!(names, ["mcp__demo__alpha", "mcp__demo__beta"]);
    let registrations = seams
        .registered
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for registration in &registrations {
        assert_eq!(
            registration["output"]["render"]["service"],
            json!("mcp-resources")
        );
        assert_eq!(registration["execute"]["service"], json!("mcp-resources"));
        assert_eq!(
            registration["projectContent"]["service"],
            json!("mcp-resources")
        );
        let distinct = [
            registration["execute"]["method"].as_u64(),
            registration["output"]["render"]["method"].as_u64(),
            registration["projectContent"]["method"].as_u64(),
        ];
        assert_eq!(distinct, [Some(100), Some(101), Some(102)]);
        // description defaults to the empty string verbatim.
        if registration["name"] == json!("mcp__demo__beta") {
            assert_eq!(registration["description"], json!(""));
        }
    }
    assert_eq!(
        seams
            .hub_registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"]
    );
    // The section publication itself is the shell's act (the e2e
    // covers it); the connection captures the attributed text.
    assert_eq!(
        connection.instructions(),
        "### MCP server: demo\n\nFake MCP server instructions."
    );
    connection.dispose();
}

#[test]
fn tools_capability_gates_the_list_request() {
    // A server that never declares the `tools` capability must not be
    // asked to list tools (dsh tools.ts:119-121 answers `{tools: []}`
    // without a request): the connection still goes live, and a later
    // `tools/list_changed` resync re-reads the same capability instead
    // of issuing `tools/list` the server never advertised.
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(|method, _params| match method {
        "initialize" => Ok(json!({
            "protocolVersion": crate::protocol::PROTOCOL_VERSION,
            "capabilities": { "resources": {} },
            "serverInfo": { "name": "fake", "version": "1.0.0" },
        })),
        "tools/list" => Err((-32_601, "method not found: tools/list".to_owned())),
        _ => Err((-32_601, format!("method not found: {method}"))),
    });
    let connection = Connection::start(
        stdio_config("resources-only", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    let outcome = connection.startup();
    assert!(
        outcome.error.is_none(),
        "a tools-less server still connects: {outcome:?}"
    );
    assert!(
        seams.registered_names().is_empty(),
        "no tool is registered without the tools capability"
    );
    assert_eq!(
        transport.requested(),
        ["initialize"],
        "the tools/list request never rides a tools-less handshake"
    );
    transport.push_notification(crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED, &json!({}));
    // The tools-less resync runs on the supervisor and re-reads the
    // capability instead of listing: wait for the live generation to
    // stabilize, then assert no `tools/list` ever rode the wire. The gate
    // is a *wait for divergence to be impossible*: with a live generation
    // and a consumed resync flag, a spurious list would already be on the
    // wire, so a short settle only guards a scheduling window.
    wait_until(Duration::from_secs(2), "a live generation", || {
        connection.live_generation().is_some()
    });
    wait_until(Duration::from_secs(2), "an idle resync flag", || {
        !resync_pending_of(&connection)
    });
    assert_eq!(
        transport.requested(),
        ["initialize"],
        "the resync re-reads the capability instead of listing"
    );
    connection.dispose();
}

#[test]
fn startup_failure_dual_modes() {
    // fail-on-startup-error=false (the reconnect-policy arm): the first
    // failure reaches startup(), the supervisor keeps retrying while the
    // policy runs. The fail-on-startup-error=true arm's throw lives in
    // the plugin shell (the diagnostic line plus the refused
    // activation); the connection layer carries both configs alike.
    let failing = || {
        move |method: &str, _params: &Value| -> Result<Value, (i64, String)> {
            if method == "initialize" {
                Err((-32_000, "boom".to_owned()))
            } else {
                Err((-32_601, "method not found".to_owned()))
            }
        }
    };
    let seams = FakeSeams::new();
    let counter = Arc::new(AtomicUsize::new(0));
    {
        let mut queue = seams
            .transports
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for _ in 0..9 {
            let counter = Arc::clone(&counter);
            queue.push_back(Ok(ConnTransport::new(move |method, params| {
                if method == "initialize" {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
                failing()(method, params)
            })));
        }
    }
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 0.0, 10),
        seams,
    );
    let outcome = connection.startup();
    assert!(
        outcome.error.is_some(),
        "the refused first attempt reaches startup"
    );
    // The supervisor retried under the zero-delay policy.
    wait_for(Duration::from_secs(2), || {
        counter.load(Ordering::SeqCst) >= 2
    });
    assert!(
        counter.load(Ordering::SeqCst) >= 2,
        "reconnect keeps attempting while the policy runs"
    );
    connection.dispose();

    // Reconnect disabled: exactly one attempt, then the supervisor
    // parks (the fail-soft assembly judgment).
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(failing());
    let counter = transport.initialize_counter();
    let connection = Connection::start(
        stdio_config("demo", true, 60_000.0),
        policy(false, 1.0, 10),
        seams,
    );
    let outcome = connection.startup();
    assert!(
        outcome.error.is_some(),
        "fail-on-startup-error=true still reports the first error here"
    );
    // A disabled policy registers exactly one attempt and then parks the
    // supervisor: a second initialize would have to come within one
    // backoff. The counter is asserted after the supervisor reports
    // `done` (it notifies), so no fixed sleep is needed to "give it a
    // chance" to misbehave.
    wait_until(Duration::from_secs(2), "the supervisor to park", || {
        control_done_of(&connection)
    });
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "a disabled policy never retries"
    );
    assert!(
        matches!(
            connection.status(),
            ConnectionStatus::Failed {
                reason: "reconnect-disabled",
                ..
            }
        ),
        "the terminal failure status survives the supervisor parking: {:?}",
        connection.status()
    );
    connection.dispose();
}

#[test]
fn fake_hub_refuses_a_duplicate_announcement() {
    // The real hub rejects a second announcement of a live server name;
    // the fake must mirror that or a regression that re-announces would
    // pass silently (the P2-35 finding). Pin the refusal directly so the
    // harness behavior itself is guarded, not just its effect on a test.
    let seams = FakeSeams::new();
    let erased = seams.erased();
    erased
        .hub_register("demo", None)
        .expect("the first announcement succeeds");
    let error = erased
        .hub_register("demo", None)
        .expect_err("the second announcement is refused");
    assert!(error.contains("already in use"), "{error}");
    erased.hub_unregister("demo", None).expect("withdrawal");
    erased
        .hub_register("demo", None)
        .expect("the name is free again after withdrawal");
}

#[test]
fn startup_settles_on_the_first_attempt_like_the_ready_promise() {
    // The dsh `ready` promise settles once, on the first attempt, whatever
    // its outcome (`connection.ts:351-357`). A failed first attempt must
    // report its error even when a later reconnect commits a generation,
    // so `fail-on-startup-error` stays deterministic instead of depending
    // on whether the waiter woke before or after the retry.
    let seams = FakeSeams::new();
    let _first = seams.queue_transport(|method: &str, _params: &Value| {
        if method == "initialize" {
            Err((-32_000, "boom".to_owned()))
        } else {
            Err((-32_601, "method not found".to_owned()))
        }
    });
    let _second = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("recover", false, 60_000.0),
        policy(true, 0.0, 10),
        seams.erased(),
    );
    let outcome = connection.startup();
    assert!(
        outcome.error.is_some(),
        "the first attempt failed, so startup reports the error: {outcome:?}"
    );
    // Even after the retry commits a live generation, the startup answer
    // stays the first attempt's verdict (it was settled once, not
    // overwritten).
    wait_until(Duration::from_secs(2), "a live generation", || {
        connection.live_generation().is_some()
    });
    let again = connection.startup();
    assert!(
        again.error.is_some(),
        "the startup verdict never flips after settling: {again:?}"
    );
    connection.dispose();
}

#[test]
fn a_successful_first_attempt_answers_a_clean_startup() {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("clean", false, 60_000.0),
        policy(true, 0.0, 10),
        seams.erased(),
    );
    assert!(
        connection.startup().error.is_none(),
        "a live first attempt is a clean startup"
    );
    connection.dispose();
}

#[test]
fn every_failed_attempt_reports_its_reason() {
    // The dsh `connection attempt failed` warn (`connection.ts:328`): a
    // fail-soft activation (the default) keeps retrying with zero tools,
    // so each failed attempt must name its reason or the operator sees a
    // silent no-tools session.
    let seams = FakeSeams::new();
    for _ in 0..3 {
        let _transport = seams.queue_transport(|method: &str, _params: &Value| {
            if method == "initialize" {
                Err((-32_000, "boom".to_owned()))
            } else {
                Err((-32_601, "method not found".to_owned()))
            }
        });
    }
    let transport = seams.queue_transport(|method: &str, _params: &Value| {
        if method == "initialize" {
            Err((-32_000, "boom".to_owned()))
        } else {
            Err((-32_601, "method not found".to_owned()))
        }
    });
    crate::diagnostics::capture::start();
    let connection = Connection::start(
        stdio_config("attemptwarn", false, 60_000.0),
        policy(true, 0.0, 10),
        seams,
    );
    let outcome = connection.startup();
    wait_for(Duration::from_secs(2), || {
        transport.initialize_counter().load(Ordering::SeqCst) >= 1
    });
    connection.dispose();
    let lines = crate::diagnostics::capture::lines();

    assert!(
        outcome.error.is_some(),
        "the refused first attempt still reaches startup"
    );
    assert!(
        lines.iter().any(|line| {
            line.starts_with("fr: mcp-client(attemptwarn): connection attempt failed: ")
                && line.contains("boom")
        }),
        "the per-attempt diagnostic must name the reason: {lines:?}"
    );
}

#[test]
fn reconnect_reuses_the_hub_routing_triple() {
    // The hub rejects a second announcement of the same server name. A
    // reconnect that re-announced would fail every attempt after the
    // first and never come back up; the triple is allocated once.
    let seams = FakeSeams::new();
    let first = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    let generation = connection.live_generation().expect("live after startup");
    assert!(generation.tools.lock().is_ok_and(|tools| tools.len() == 1));

    // The first generation dies; a fresh one is scripted for the retry.
    let _second = seams.queue_transport(happy_responder(single_tool_list(), None));
    first.close();
    wait_for(Duration::from_secs(5), || {
        seams
            .registered_names()
            .iter()
            .filter(|name| name.as_str() == "mcp__demo__alpha")
            .count()
            >= 2
    });
    let generation = connection
        .live_generation()
        .expect("the reconnect came back up");
    assert!(
        generation.tools.lock().is_ok_and(|tools| tools.len() == 1),
        "the reconnected generation serves the tool set"
    );
    assert_eq!(
        seams
            .hub_registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"],
        "the reconnect reuses the first announcement"
    );
    assert!(
        seams
            .hub_unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "a live reconnect never withdraws the announcement"
    );
    connection.dispose();
}

#[test]
fn dispose_is_bounded_when_the_supervisor_is_parked() {
    // The close barrier: a supervisor stuck in a transport handshake must
    // never wedge host teardown. Script one transport whose every request
    // outlives the barrier, then require dispose to return inside the
    // bound and still unregister the generation's tools.
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(|method, _params| {
        if method == "initialize" {
            Ok(json!({
                "protocolVersion": crate::protocol::PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "fake", "version": "1.0.0" },
            }))
        } else {
            Ok(json!({ "tools": [] }))
        }
    });
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(false, 1.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    // Stall `tools/list` far past the close barrier so the supervisor is
    // provably inside a request when dispose runs.
    transport.set_delay(Duration::from_secs(30));
    transport.push_notification(crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED, &json!({}));
    // Give the supervisor a moment to enter the stalled request.
    wait_for(Duration::from_secs(2), || {
        transport
            .list_threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
            >= 2
    });
    let started = Instant::now();
    let result = connection.dispose();
    assert!(
        started.elapsed() < Duration::from_millis(super::GENERATION_CLOSE_TIMEOUT_MS + 2_000),
        "dispose returns inside the close barrier instead of joining a parked supervisor"
    );
    assert!(!result.close_confirmed);
    assert_eq!(
        result.cleanup_error.as_deref(),
        Some("MCP cleanup did not settle")
    );
}

#[test]
fn dispose_reports_the_configured_close_budget_result() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let mut config = stdio_config("demo", false, 60_000.0);
    if let ServerConfig::Stdio {
        close_timeout_ms, ..
    } = &mut config
    {
        *close_timeout_ms = Some(50);
    }
    let connection = Connection::start(config, policy(false, 1.0, 10), seams.erased());
    assert!(connection.startup().error.is_none());
    transport.set_delay(Duration::from_secs(30));
    transport.push_notification(crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED, &json!({}));
    wait_for(Duration::from_secs(2), || {
        transport
            .list_threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
            >= 2
    });
    let started = Instant::now();
    let result = connection.dispose();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the configured close budget bounds the barrier"
    );
    assert!(!result.close_confirmed);
    assert_eq!(
        result.cleanup_error.as_deref(),
        Some("MCP cleanup did not settle")
    );
    assert!(
        matches!(
            connection.status(),
            ConnectionStatus::Closed { result } if !result.close_confirmed
        ),
        "the closed status carries the cleanup result"
    );
}

#[test]
fn a_configured_startup_budget_times_out_the_attempt() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    transport.set_delay(Duration::from_secs(30));
    let mut config = stdio_config("demo", false, 60_000.0);
    if let ServerConfig::Stdio {
        startup_timeout_ms, ..
    } = &mut config
    {
        *startup_timeout_ms = Some(50);
    }
    let connection = Connection::start(config, policy(false, 1.0, 10), seams.erased());
    let started = Instant::now();
    let outcome = connection.startup();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the startup budget bounds the first attempt"
    );
    let error = outcome.error.expect("the budget fails the attempt");
    assert!(error.contains("startup timed out"), "{error}");
    let _ = connection.dispose();
}

#[test]
fn dispose_quiesces_and_unregisters() {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    let result = connection.dispose();
    assert!(result.close_confirmed);
    assert_eq!(result.cleanup_error, None);
    assert_eq!(seams.registered_names(), ["mcp__demo__alpha"]);
    assert_eq!(
        seams
            .unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["mcp__demo__alpha"]
    );
    assert_eq!(
        seams
            .hub_unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"]
    );
    assert_eq!(
        seams
            .unsections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"]
    );
}

#[test]
fn instructions_captured_published_and_capped() {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(
        single_tool_list(),
        Some("  Instructions with trailing whitespace  \n\n"),
    ));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams,
    );
    assert!(connection.startup().error.is_none());
    assert_eq!(
        connection.instructions(),
        "### MCP server: demo\n\n  Instructions with trailing whitespace"
    );
    connection.dispose();

    // The cap: an over-long instructions body fails the attempt with
    // the verbatim exceedance text and registers nothing.
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(
        single_tool_list(),
        Some("this instruction body is far too long for the tiny cap"),
    ));
    let mut config = stdio_config("demo", false, 60_000.0);
    if let ServerConfig::Stdio {
        max_instruction_bytes,
        ..
    } = &mut config
    {
        *max_instruction_bytes = 16;
    }
    let connection = Connection::start(config, policy(false, 1.0, 10), seams.erased());
    let outcome = connection.startup();
    let error = outcome.error.expect("the cap fails the attempt");
    assert!(
        error.contains("server instructions exceed maxInstructionBytes (16)"),
        "verbatim exceedance text: {error}"
    );
    assert_eq!(seams.registered_names(), [] as [std::string::String; 0]);
    connection.dispose();
}

/// The deferred activation (the 2026-12-27 non-blocking form): the
/// supervisor publishes the `mcp:<server>` section once the first live
/// generation carries instructions — a healthy server lands inside the
/// bounded wait, a stalled one lands later; either way exactly once.
#[test]
fn a_deferred_connection_publishes_the_section_when_the_generation_goes_live() {
    // Inside the grace: the settled attempt answers and the section is up.
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(
        single_tool_list(),
        Some("Use the demo tools."),
    ));
    let connection = Connection::start_deferred(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    let outcome = connection
        .startup_within(Duration::from_secs(2))
        .expect("a healthy server settles inside the grace");
    assert!(
        outcome.error.is_none(),
        "the first attempt is live: {outcome:?}"
    );
    wait_until(Duration::from_secs(2), "the section publish", || {
        !seams
            .sections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    });
    assert_eq!(
        seams
            .sections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        [(
            "demo".to_owned(),
            "### MCP server: demo\n\nUse the demo tools.".to_owned()
        )],
        "the attributed instructions publish once, verbatim"
    );
    connection.dispose();

    // Past the grace: the wait answers `None` while the attempt is in
    // flight, the activation proceeds, and the section lands with the
    // generation when the stalled handshake finally completes.
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(
        single_tool_list(),
        Some("Late but welcome."),
    ));
    transport.set_delay(Duration::from_millis(400));
    let connection = Connection::start_deferred(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    assert!(
        connection
            .startup_within(Duration::from_millis(50))
            .is_none(),
        "a stalled first attempt outlives the grace without an outcome"
    );
    wait_until(Duration::from_secs(5), "the late section publish", || {
        !seams
            .sections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    });
    assert_eq!(
        seams
            .sections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        1,
        "the late generation publishes the section once"
    );
    connection.dispose();
    assert_eq!(
        seams
            .unsections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"],
        "dispose withdraws the section the supervisor published"
    );
}

/// The awaiting callers (`fail-on-startup-error`, the runtime mounts) keep
/// the dsh activation shape: they publish the section themselves, so the
/// supervisor must not publish it for them.
#[test]
fn an_awaiting_caller_publishes_nothing_from_the_supervisor() {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(
        single_tool_list(),
        Some("Published by the caller."),
    ));
    let connection = Connection::start(
        stdio_config("demo", true, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    // The supervisor publishes (when asked) before it settles `startup`,
    // so a wrong publish would already be visible here.
    assert!(
        seams
            .sections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "the supervisor leaves the section to the awaiting caller"
    );
    assert_eq!(
        connection.instructions(),
        "### MCP server: demo\n\nPublished by the caller.",
        "the caller still reads the captured text to publish"
    );
    connection.dispose();
}

#[test]
fn backoff_doubles_and_stable_window_resets() {
    let ladder = policy(true, 500.0, 10);
    assert_eq!(ladder.delay_after(1), 500.0);
    assert_eq!(ladder.delay_after(2), 1_000.0);
    assert_eq!(ladder.delay_after(3), 2_000.0);
    assert_eq!(ladder.delay_after(64), 30_000.0);

    // The stability window: a zero ceiling makes any uptime qualify, so
    // the budget resets before the next increment.
    let seams = FakeSeams::new();
    let connection = detached_connection(
        seams,
        ResolvedReconnectPolicy {
            enabled: true,
            initial_delay_ms: 0.0,
            max_delay_ms: 0.0,
            max_attempts: 10,
        },
    );
    let mut attempts = 5_u64;
    let mut connected_at = Some(Instant::now());
    assert!(
        connection.schedule_or_stop(&mut attempts, &mut connected_at, "boom"),
        "the policy continues the loop"
    );
    assert_eq!(attempts, 1, "a stable window resets the budget");

    // Without the window fact the budget accumulates.
    let mut attempts = 5_u64;
    let mut connected_at: Option<Instant> = None;
    assert!(connection.schedule_or_stop(&mut attempts, &mut connected_at, "boom"));
    assert_eq!(attempts, 6);

    // A stopping supervisor never continues.
    let connection = detached_connection(FakeSeams::new(), policy(true, 0.0, 10));
    connection
        .control
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .stopping = true;
    let mut attempts = 1_u64;
    let mut connected_at = None;
    assert!(!connection.schedule_or_stop(&mut attempts, &mut connected_at, "boom"));
}

#[test]
fn exhaustion_unregisters_with_give_up_log() {
    let seams = FakeSeams::new();
    let first = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 0.0, 2),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());

    // The server dies; every retry refuses; the give-up arm disposes.
    first.close();
    seams.queue_spawn_failure("gone");
    seams.queue_spawn_failure("gone");
    seams.queue_spawn_failure("gone");
    wait_for(Duration::from_secs(5), || {
        !seams
            .hub_unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    });
    assert_eq!(
        seams
            .hub_unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"],
        "the give-up arm withdraws the hub announcement"
    );
    assert_eq!(
        seams
            .unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["mcp__demo__alpha"],
        "the give-up arm unregisters every tool"
    );
    assert_eq!(
        seams
            .unsections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"],
        "the give-up arm clears the instructions section"
    );
    let call = json!({ "name": "mcp__demo__alpha", "arguments": {}, "token": 1 });
    let reply = connection.execute_tool(&call);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("server is disconnected"),
        "post-give-up calls fail closed: {reply}"
    );
    connection.dispose();
}

#[test]
fn disconnected_window_call_semantics() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());

    // The server dies; the retry sleeps on its long backoff, so the
    // registered tools keep failing their calls while the window lasts.
    transport.close();
    let call = json!({ "name": "mcp__demo__alpha", "arguments": {}, "token": 1 });
    let reply = connection.execute_tool(&call);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("server is disconnected"),
        "calls fail while the dead generation lingers: {reply}"
    );
    let resource = connection.resource_answer(crate::protocol::ResourceOp::List, None, None);
    assert_eq!(resource["ok"], json!(false));
    assert!(
        resource["error"]
            .as_str()
            .unwrap_or_default()
            .contains("mcp-client(demo):"),
        "resources answer the disconnected envelope: {resource}"
    );
    connection.dispose();

    // No generation at all (the give-up state): the verbatim
    // disconnected refusal.
    let connection = detached_connection(seams, policy(false, 1.0, 10));
    let resource = connection.resource_answer(crate::protocol::ResourceOp::List, None, None);
    assert_eq!(
        resource["error"],
        json!("mcp-client(demo): server is disconnected")
    );
}

#[test]
fn fetch_failure_keeps_old_and_conflict_rolls_back() {
    // A failed re-fetch keeps the previous set live.
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    let mut failing = transport
        .responder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *failing = Box::new(|method, params| {
        if method == "tools/list" {
            Err((-32_000, "list exploded".to_owned()))
        } else {
            happy_responder(single_tool_list(), None)(method, params)
        }
    });
    drop(failing);
    transport.push_notification(crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED, &json!({}));
    assert_eq!(
        seams.registered_names(),
        ["mcp__demo__alpha"],
        "a failed resync leaves the previous set untouched"
    );
    connection.dispose();

    // A registration conflict rolls the partial set back; the old set
    // stays live.
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(
        vec![
            json!({ "name": "one", "description": "", "inputSchema": { "type": "object" } }),
            json!({ "name": "two", "description": "", "inputSchema": { "type": "object" } }),
        ],
        None,
    ));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(false, 1.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    // The resync: the first registration lands, the second refuses, the
    // partial set unwinds.
    *seams
        .register_tool_guard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Box::new(|registration| {
        if registration["name"] == json!("mcp__demo__two") {
            return Err("tool \"mcp__demo__two\" is already registered in this scope".to_owned());
        }
        Ok(())
    });
    let live = connection
        .snapshot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .generation
        .clone()
        .expect("a generation is live");
    let resync = connection.resync(&live);
    assert!(resync.is_err(), "the conflicted resync refuses: {resync:?}");
    assert!(
        resync
            .unwrap_err()
            .contains("tool registration failed, no tools registered"),
        "the rollback judgment"
    );
    let unregistered = seams
        .unregistered
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    // The dsh swap order: the previous generation (one, two) disposes
    // first, then the new registrations run and the conflicted partial
    // set unwinds. The hub announcement stays (dsh's resync conflict
    // path never withdraws the server).
    assert_eq!(
        unregistered,
        ["mcp__demo__one", "mcp__demo__two", "mcp__demo__one"],
        "previous disposes first, then the partial set unwinds"
    );
    assert_eq!(
        seams
            .hub_unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        0,
        "the resync conflict never withdraws the hub announcement"
    );
    connection.dispose();
}

#[test]
fn duplicate_raw_name_rejects_sync() {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(
        vec![
            json!({ "name": "same", "description": "", "inputSchema": { "type": "object" } }),
            json!({ "name": "same", "description": "", "inputSchema": { "type": "object" } }),
        ],
        None,
    ));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(false, 1.0, 10),
        seams,
    );
    let outcome = connection.startup();
    let error = outcome.error.expect("the sync refuses");
    assert!(
        error.contains(
            "mcp-client(demo): server listed tool \"same\" more than once — invalid tool list"
        ),
        "verbatim refusal: {error}"
    );
    connection.dispose();
}

/// The registry is name-exclusive: a second registration of a live
/// name refuses (fr-tools `register_scope`). The swap therefore must
/// dispose the previous generation BEFORE registering the next one — a
/// register-first order makes every refresh and every reconnect of the
/// same server hit the duplicate refusal and take the whole server's
/// tools offline. This test arms a registry-faithful guard (a name
/// refuses while its id is still live) and drives a reconnect AND a
/// resync of the same tool name through it.
#[test]
fn the_swap_disposes_the_previous_generation_before_registering() {
    let seams = FakeSeams::new();
    // Name-exclusivity straight from fr-tools `register_scope`: a name
    // refuses while its registration is live, unregisters free it.
    let live: Arc<Mutex<std::collections::BTreeSet<String>>> =
        Arc::new(Mutex::new(std::collections::BTreeSet::new()));
    let guard_live = Arc::clone(&live);
    *seams
        .register_tool_guard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Box::new(move |registration| {
        let name = registration["name"].as_str().unwrap_or_default().to_owned();
        let refusal = {
            let mut names = fr_wire::sync::lock(&guard_live);
            if names.insert(name.clone()) {
                None
            } else {
                Some(format!(
                    "tool \"{name}\" is already registered in this scope"
                ))
            }
        };
        refusal.map_or(Ok(()), Err)
    });
    let free_live = Arc::clone(&live);
    *seams
        .unregister_tool_guard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Box::new(move |id| {
        fr_wire::sync::lock(&free_live).remove(id);
        Ok(())
    });

    // Reconnect: the first generation registers `alpha` and dies; the
    // retry registers the SAME name. Only a dispose-first swap survives
    // the exclusive registry.
    let first = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    let second = seams.queue_transport(happy_responder(single_tool_list(), None));
    first.close();
    wait_for(Duration::from_secs(5), || {
        seams
            .registered_names()
            .iter()
            .filter(|name| name.as_str() == "mcp__demo__alpha")
            .count()
            >= 2
    });
    assert_eq!(
        connection
            .live_generation()
            .expect("the reconnect came back up")
            .tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        1,
        "the reconnected generation serves the tool set through the exclusive registry"
    );

    // Resync: the refreshed list carries the same `alpha` plus `gamma`;
    // the swap must dispose the live `alpha` before re-registering it.
    let mut responder = second
        .responder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *responder = Box::new(happy_responder(
        vec![
            json!({ "name": "alpha", "description": "", "inputSchema": { "type": "object" } }),
            json!({ "name": "gamma", "description": "", "inputSchema": { "type": "object" } }),
        ],
        None,
    ));
    drop(responder);
    second.push_notification(crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED, &json!({}));
    wait_for(Duration::from_secs(5), || {
        seams
            .registered_names()
            .contains(&"mcp__demo__gamma".to_owned())
    });
    assert!(
        connection
            .live_generation()
            .expect("still live after the resync")
            .tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|tool| tool.public_name == "mcp__demo__gamma"),
        "the refreshed set serves"
    );
    connection.dispose();
}

#[test]
fn list_changed_triggers_serial_resync() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    assert_eq!(seams.registered_names(), ["mcp__demo__alpha"]);

    // The refreshed list carries a second tool. The notification only
    // raises the resync flag (it runs on the transport reader, which
    // could never answer its own request); the supervisor thread
    // consumes it and swaps the set.
    let mut responder = transport
        .responder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *responder = Box::new(|method, params| {
        happy_responder(
            vec![
                json!({ "name": "alpha", "description": "", "inputSchema": { "type": "object" } }),
                json!({ "name": "gamma", "description": "", "inputSchema": { "type": "object" } }),
            ],
            None,
        )(method, params)
    });
    drop(responder);
    transport.push_notification(crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED, &json!({}));
    wait_for(Duration::from_secs(5), || {
        seams
            .registered_names()
            .contains(&"mcp__demo__gamma".to_owned())
    });
    // The refresh must run on the supervisor thread, never on the thread
    // that delivered the notification: in production that thread is the
    // transport reader, and the reader is the only carrier that could
    // answer the `tools/list` it would be waiting on.
    let pusher = std::thread::current().id();
    assert!(
        !transport
            .list_threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&pusher),
        "the resync never runs on the notifying thread"
    );
    assert_eq!(
        seams.registered_names(),
        ["mcp__demo__alpha", "mcp__demo__alpha", "mcp__demo__gamma"],
        "the register log records the swapped generation as a whole"
    );
    assert_eq!(
        seams
            .unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["mcp__demo__alpha"],
        "the swap withdraws the previous generation before the new one serves"
    );
    // The resync must NOT re-announce the server. The fake hub now refuses
    // a duplicate name (the real hub's rule), so a re-announce would fail
    // the resync and leave the old set live; the refreshed gamma proves
    // the announcement was reused, while this log pins it to exactly once.
    assert_eq!(
        seams
            .hub_registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["demo"],
        "the routing triple is allocated once per connection"
    );
    let live = connection.live_generation().expect("a generation is live");
    let names: Vec<String> = live
        .tools
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|tool| tool.public_name.clone())
        .collect();
    assert_eq!(
        names,
        ["mcp__demo__alpha", "mcp__demo__gamma"],
        "the live generation serves exactly the refreshed set"
    );
    connection.dispose();
}

#[test]
fn cancellation_reaches_an_in_flight_mcp_call() {
    // The caller's signal lives in the tools registry, not in this
    // process: the connection can only learn about it through the
    // `abort-state` probe. Script the probe as already canceled and
    // prove the in-flight request ends on the cancellation arm instead
    // of running to its deadline.
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    seams.abort_state.store(true, Ordering::SeqCst);
    let connection = Connection::start(
        stdio_config("demo", false, 5_000.0),
        policy(true, 60_000.0, 10),
        Arc::<FakeSeams>::clone(&seams),
    );
    assert!(connection.startup().error.is_none());
    transport.set_delay(Duration::from_millis(400));
    let call = json!({ "name": "mcp__demo__alpha", "arguments": {}, "token": 11 });
    let reply = connection.execute_tool(&call);
    assert_eq!(
        reply["error"]["message"],
        json!("the tool call was canceled"),
        "the caller's cancellation surfaces as the canceled arm: {reply}"
    );
    let probed = seams
        .abort_tokens
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(
        probed.contains(&11),
        "the probe is consulted with this call's token: {probed:?}"
    );
    assert!(
        connection
            .canceled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "the settled call's cancellation row is reclaimed"
    );
    connection.dispose();
}

#[test]
fn token_less_calls_do_not_share_a_cancellation_slot() {
    // A frame without a token carries no execution identity: it must not
    // land on a shared zero slot (where one caller's cancellation would
    // cancel every other token-less call), and it must not stage a
    // projection nobody can address.
    let seams = FakeSeams::new();
    let transport = seams.queue_transport({
        let image_result = json!({
            "content": [
                { "type": "text", "text": "shot follows" },
                { "type": "image", "mimeType": "image/png", "data": "QUJD" },
            ],
        });
        move |method, params| {
            if method == "tools/call" {
                return Ok(image_result.clone());
            }
            happy_responder(
                vec![json!({
                    "name": "shot",
                    "description": "",
                    "inputSchema": { "type": "object" },
                })],
                None,
            )(method, params)
        }
    });
    // The probe answers "canceled" for every token: a token-less call
    // must still settle, because no probe can speak for it.
    seams.abort_state.store(true, Ordering::SeqCst);
    let connection = Connection::start(
        stdio_config("demo", false, 5_000.0),
        policy(true, 60_000.0, 10),
        Arc::<FakeSeams>::clone(&seams),
    );
    assert!(connection.startup().error.is_none());
    transport.set_delay(Duration::from_millis(100));
    let call = json!({ "name": "mcp__demo__shot", "arguments": {} });
    let reply = connection.execute_tool(&call);
    assert!(
        reply.get("value").is_some(),
        "a token-less call has no cancellation identity: {reply}"
    );
    assert!(
        connection
            .projections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "a token-less image call stages no unaddressable projection"
    );
    assert!(
        connection
            .canceled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "no shared zero slot is minted"
    );
    connection.dispose();
}

#[test]
fn timeout_and_iserror_projections() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 50.0),
        policy(true, 60_000.0, 10),
        seams,
    );
    assert!(connection.startup().error.is_none());
    transport.set_delay(Duration::from_millis(200));
    let call = json!({ "name": "mcp__demo__alpha", "arguments": {}, "token": 1 });
    let reply = connection.execute_tool(&call);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("timed out after 50 ms"),
        "the timeout arm names the deadline: {reply}"
    );
    transport.set_delay(Duration::ZERO);
    let mut responder = transport
        .responder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *responder = Box::new(|method, params| {
        if method == "tools/call" {
            Ok(json!({
                "content": [{ "type": "text", "text": "upstream exploded" }],
                "isError": true,
            }))
        } else {
            happy_responder(single_tool_list(), None)(method, params)
        }
    });
    drop(responder);
    let reply = connection.execute_tool(&call);
    assert_eq!(
        reply["error"]["message"],
        json!("upstream exploded"),
        "an isError result surfaces the extracted text as the error"
    );
    connection.dispose();
}

#[test]
fn invalid_result_and_task_required_errors() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(
        vec![
            json!({ "name": "broken", "description": "", "inputSchema": { "type": "object" } }),
            json!({
                "name": "tasky",
                "description": "",
                "inputSchema": { "type": "object" },
                "execution": { "taskSupport": "required" },
            }),
        ],
        None,
    ));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams,
    );
    assert!(connection.startup().error.is_none());
    let mut responder = transport
        .responder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *responder = Box::new(|method, params| {
        if method == "tools/call" {
            Ok(json!({ "unexpected": true }))
        } else {
            happy_responder(single_tool_list(), None)(method, params)
        }
    });
    drop(responder);
    let call = json!({ "name": "mcp__demo__broken", "arguments": {}, "token": 1 });
    let reply = connection.execute_tool(&call);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Tool \"broken\" returned an invalid MCP result: content: required"),
        "verbatim invalid-result refusal: {reply}"
    );
    let call = json!({ "name": "mcp__demo__tasky", "arguments": {}, "token": 2 });
    let reply = connection.execute_tool(&call);
    assert_eq!(
        reply["error"]["message"],
        json!("Tool \"tasky\" requires task-based execution, which this bridge does not support")
    );
    connection.dispose();
}

#[test]
fn non_object_arguments_collapse_to_empty() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport({
        let seen = Arc::new(Mutex::new(Value::Null));
        move |method, params| {
            if method == "tools/call" {
                *seen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = params.clone();
            }
            happy_responder(single_tool_list(), None)(method, params)
        }
    });
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams,
    );
    assert!(connection.startup().error.is_none());
    let call = json!({ "name": "mcp__demo__alpha", "arguments": [1, 2, 3], "token": 1 });
    let reply = connection.execute_tool(&call);
    assert!(reply.get("value").is_some(), "the call settles: {reply}");
    // Collapse proof: re-arm the responder with a capture and call with
    // a string argument.
    let captured = Arc::new(Mutex::new(Value::Null));
    let captured_for_responder = Arc::clone(&captured);
    let mut responder = transport
        .responder
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *responder = Box::new(move |method, params| {
        if method == "tools/call" {
            *captured_for_responder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = params.clone();
        }
        happy_responder(single_tool_list(), None)(method, params)
    });
    drop(responder);
    let call = json!({ "name": "mcp__demo__alpha", "arguments": "not-an-object", "token": 2 });
    // Enable the diagnostic recorder for this call only: relying on a
    // sibling test having started it would make this assertion order-
    // dependent (false green in isolation).
    crate::diagnostics::capture::start();
    let _reply = connection.execute_tool(&call);
    let captured = captured
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        captured["arguments"],
        json!({}),
        "non-object model arguments collapse to {{}} on the wire: {captured}"
    );
    // The collapse must not be silent: the diagnostic sink names the tool
    // and the offending JSON type, so an operator can tell a model that
    // emitted a bare string from a genuinely empty call.
    let lines = crate::diagnostics::capture::lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("tool \"alpha\" received non-object arguments (string)")),
        "the collapse must reach the sink: {lines:?}"
    );
    connection.dispose();
}

#[test]
fn routing_frames_classify_by_kind_and_refuse_unrecognized_ones() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams,
    );
    assert!(connection.startup().error.is_none());
    let call_frame = json!({
        "call": { "name": "mcp__demo__alpha", "arguments": { "x": "1" }, "token": 7 },
    });

    // Execute is the only label that reaches `tools/call`.
    let reply = connection.route_tool_frame(Some("execute"), &call_frame);
    assert!(reply.get("value").is_some(), "the call settles: {reply}");
    assert!(
        transport
            .requested()
            .iter()
            .any(|method| method == "tools/call"),
        "the execute label must reach the server"
    );

    // An absent or unknown label is refused, and — the defect this test
    // pins — it never falls through to a tool call.
    let before = transport
        .requested()
        .iter()
        .filter(|method| *method == "tools/call")
        .count();
    for kind in [None, Some("dispatch"), Some("Execute"), Some("")] {
        let reply = connection.route_tool_frame(kind, &call_frame);
        assert_eq!(
            reply,
            crate::wire::body_error("mcp-client: unknown tool route kind"),
            "kind {kind:?} must be refused"
        );
    }
    let after = transport
        .requested()
        .iter()
        .filter(|method| *method == "tools/call")
        .count();
    assert_eq!(
        before, after,
        "a refused kind must not execute the frame's call"
    );

    // The other two labels reach their own endpoints.
    let render = connection.route_tool_frame(
        Some("render"),
        &json!({ "args": { "server": "demo" }, "value": { "content": [{ "type": "text", "text": "rendered" }] } }),
    );
    assert_eq!(
        render,
        json!([{ "type": "text", "text": "rendered" }]),
        "the render label projects the result text"
    );
    let projection = connection.route_tool_frame(Some("project-content"), &call_frame);
    assert_eq!(
        projection,
        Value::Null,
        "a token-less projection answers the unprojected result"
    );
    connection.dispose();
}

#[test]
fn resource_frames_refuse_unknown_operations_in_the_envelope_shape() {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams,
    );
    assert!(connection.startup().error.is_none());
    let reply = connection.route_resources_frame(&json!({ "method": "resources/subscribe" }));
    assert_eq!(
        reply,
        json!({ "ok": false, "error": "mcp-client: unknown resource operation" }),
        "the refusal rides the reply envelope the hub decodes"
    );
    connection.dispose();
}

/// Builds the image-tool connection both projection tests consume:
/// one `shot` tool answering a text+image result, the save-image seam
/// scripted to the durable reference.
fn image_fixture() -> (Arc<FakeSeams>, Arc<Connection>) {
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport({
        let image_result = json!({
            "content": [
                { "type": "text", "text": "shot follows" },
                { "type": "image", "mimeType": "image/png", "data": "QUJD" },
            ],
        });
        move |method, params| {
            if method == "tools/call" {
                return Ok(image_result.clone());
            }
            happy_responder(
                vec![json!({
                    "name": "shot",
                    "description": "",
                    "inputSchema": { "type": "object" },
                })],
                None,
            )(method, params)
        }
    });
    *seams
        .save_image_handler
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Box::new(|input| {
        assert_eq!(input["mediaType"], json!("image/png"));
        Ok(json!({
            "attachmentId": "a-1",
            "mediaType": "image/png",
            "bytes": 3,
            "width": 1,
            "height": 1,
        }))
    });
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    (seams, connection)
}

/// Scripts the model-info seam to one input-modalities answer.
fn arm_model_info(seams: &Arc<FakeSeams>, modalities: &[&str]) {
    let modalities: Vec<Value> = modalities.iter().map(|modality| json!(modality)).collect();
    *seams
        .model_info_handler
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Box::new(move |provider, model| {
        Ok(json!({
            "provider": provider,
            "id": model,
            "name": model,
            "inputModalities": modalities,
        }))
    });
}

/// Runs one execute + project-content round against the fixture.
fn project_once(connection: &Arc<Connection>, token: u64) -> Vec<Value> {
    let call = json!({
        "name": "mcp__demo__shot",
        "arguments": {},
        "token": token,
        "route": { "provider": "deepseek-official", "model": "deepseek-chat" },
    });
    let reply = connection.execute_tool(&call);
    let value = reply.get("value").cloned().expect("the call settles");
    let fallback = connection.render_tool(&json!({ "value": value }));
    let projected = connection.project_content_route(&json!({
        "call": call,
        "result": { "kind": "success", "value": value, "content": fallback },
    }));
    projected
        .as_array()
        .expect("the projection answers blocks")
        .clone()
}

#[test]
fn image_admission_and_refusal_projection() {
    let (seams, connection) = image_fixture();

    // Admission: the model route declares image input; the projection
    // swaps the image block for the durable reference.
    arm_model_info(&seams, &["text", "image"]);
    let blocks = project_once(&connection, 7);
    assert_eq!(blocks[0], json!({ "type": "text", "text": "shot follows" }));
    assert_eq!(
        blocks[1],
        json!({
            "type": "image",
            "attachment": {
                "attachmentId": "a-1",
                "mediaType": "image/png",
                "bytes": 3,
                "width": 1,
                "height": 1,
            },
        }),
        "the admitted image becomes the durable reference"
    );
    connection.dispose();
}

#[test]
fn image_save_keys_by_the_blocks_own_index_not_a_parallel_vector() {
    // The save loop keys each durable reference by the content-array
    // index its image block actually occupied. Leading text blocks push
    // the images off index 0, so a parallel "k-th image -> k-th index"
    // vector (or a raw enumerate over the decoded slice) would mislabel
    // them. This fixture leads with text and a second image so the keys
    // must be the real positions (1 and 3).
    let seams = FakeSeams::new();
    let _transport = seams.queue_transport({
        let image_result = json!({
            "content": [
                { "type": "text", "text": "intro" },
                { "type": "image", "mimeType": "image/png", "data": "QUJD" },
                { "type": "text", "text": "between" },
                { "type": "image", "mimeType": "image/png", "data": "QUJD" },
            ],
        });
        move |method, params| {
            if method == "tools/call" {
                return Ok(image_result.clone());
            }
            happy_responder(
                vec![json!({
                    "name": "shot",
                    "description": "",
                    "inputSchema": { "type": "object" },
                })],
                None,
            )(method, params)
        }
    });
    let saved = Arc::new(Mutex::new(Vec::new()));
    let saved_for_handler = Arc::clone(&saved);
    *seams
        .save_image_handler
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Box::new(move |_input| {
        let count = {
            let mut saved = saved_for_handler
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            saved.push(0);
            saved.len()
        };
        Ok(json!({
            "attachmentId": format!("a-{count}"),
            "mediaType": "image/png",
            "bytes": 3,
            "width": 1,
            "height": 1,
        }))
    });
    arm_model_info(&seams, &["text", "image"]);
    let connection = Connection::start(
        stdio_config("demo", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    let blocks = project_once(&connection, 11);
    assert_eq!(blocks[0], json!({ "type": "text", "text": "intro" }));
    assert_eq!(
        blocks[1]["attachment"]["attachmentId"],
        json!("a-1"),
        "the first image sits at content index 1: {blocks:?}"
    );
    assert_eq!(
        blocks[3]["attachment"]["attachmentId"],
        json!("a-2"),
        "the second image sits at content index 3: {blocks:?}"
    );
    connection.dispose();
}

#[test]
fn image_refusal_projection_carries_the_verbatim_notice() {
    let (seams, connection) = image_fixture();

    // Refusal: the route declares no image input; every image block
    // projects the verbatim notice with the route reason.
    arm_model_info(&seams, &["text"]);
    let blocks = project_once(&connection, 8);
    assert_eq!(
        blocks[1],
        json!({
            "type": "text",
            "text": "[image unavailable: image/png; model \"deepseek-chat\" does not declare image input; raw image data remains available to programmatic callers]",
        }),
        "the verbatim refusal notice rides the projection"
    );
    connection.dispose();
}

/// Builds a supervisor-less connection (private-field access for the
/// pure schedule tests; no thread spawns).
pub(super) fn detached_connection(
    seams: Arc<FakeSeams>,
    policy: ResolvedReconnectPolicy,
) -> Arc<Connection> {
    Arc::new(Connection {
        config: stdio_config("demo", false, 60_000.0),
        policy,
        seams,
        scope: None,
        publish_on_live: false,
        section_published: AtomicBool::new(false),
        snapshot: Mutex::new(Snapshot {
            generation: None,
            instructions: String::new(),
            startup: None,
        }),
        control: Mutex::new(Control {
            stopping: false,
            down: false,
            done: false,
            resync_pending: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }),
        wakeup: Condvar::new(),
        thread: Mutex::new(None),
        routes: Mutex::new(None),
        canceled: Mutex::new(HashMap::new()),
        projections: Mutex::new(HashMap::new()),
        degraded_render_reports: AtomicUsize::new(0),
        status: Mutex::new(crate::connection::ConnectionStatus::Connecting { attempt: 0 }),
        status_listener: Mutex::new(None),
    })
}

/// Polls one predicate until it holds or the budget expires.
pub(super) fn wait_for(budget: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Waits for one predicate to hold within `budget`, failing the test with
/// `label` when it never does (the supervisor notifies on every state
/// flip, so an observed effect lands long before this budget; the wait
/// only exists to tolerate thread scheduling, never a real delay).
pub(super) fn wait_until(budget: Duration, label: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + budget;
    let mut held = false;
    while Instant::now() < deadline {
        if condition() {
            held = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(held, "timed out waiting for {label}");
}

/// Whether one connection's pending `tools/list_changed` resync flag is
/// still set (the supervisor has not consumed it yet).
fn resync_pending_of(connection: &Connection) -> bool {
    connection
        .control
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .resync_pending
        .load(Ordering::SeqCst)
}

/// Whether one connection's supervisor has parked or exited.
pub(super) fn control_done_of(connection: &Connection) -> bool {
    connection
        .control
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .done
}

#[test]
fn render_projects_the_empty_content_notice_with_the_tool_name() {
    // The dsh render twin closes over the raw tool name: an empty
    // content array projects "(<raw> returned no model-visible
    // content)", not the anonymous "( returned ...)" — the render frame
    // must therefore carry the public name (the fr-tools closure
    // writes it) and the connection must resolve its raw twin from the
    // generation's tool table. The args stay the model's arguments:
    // they never carry the name.
    let (seams, connection) = image_fixture();
    arm_model_info(&seams, &["text"]);
    // The fixture's scripted transport lists one tool `tool-a` (raw)
    // under its server-qualified public name.
    let public = crate::naming::public_tool_name("demo", "shot");
    let rendered = connection.render_tool(&json!({
        "args": {},
        "value": { "content": [] },
        "name": public,
    }));
    assert_eq!(
        rendered,
        json!([{
            "type": "text",
            "text": "(shot returned no model-visible content)",
        }]),
        "the empty-content notice names the raw tool"
    );
    // An unknown public name degrades to the anonymous notice (no
    // fabrication) instead of panicking.
    let rendered = connection.render_tool(&json!({
        "args": {},
        "value": { "content": [] },
        "name": "mcp__demo__absent",
    }));
    assert_eq!(
        rendered,
        json!([{ "type": "text", "text": "( returned no model-visible content)" }]),
    );
    connection.dispose();
}

#[test]
fn a_render_without_a_live_raw_name_reports_the_degradation() {
    // The dsh render closes over the raw name, so it can never be absent.
    // This wire face resolves it from the live generation: after a
    // disconnect the tools stay registered while no generation is live, so
    // the lookup misses. Falling back to an empty string silently produced
    // "( returned no model-visible content)", which reads as a genuine
    // empty result — the fallback must name itself on the diagnostic sink.
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(Vec::new(), None));
    let connection = Connection::start(
        stdio_config("raw-name-probe", false, 60_000.0),
        policy(true, 60_000.0, 10),
        seams.erased(),
    );
    assert!(connection.startup().error.is_none());
    crate::diagnostics::capture::start();
    // Down the generation without disposing the connection: the tools stay
    // registered, so a render can still arrive.
    transport.close();
    let rendered = connection.render_tool(&json!({
        "args": {},
        "value": { "content": [] },
        "name": crate::naming::public_tool_name("raw-name-probe", "absent"),
    }));
    assert_eq!(
        rendered,
        json!([{ "type": "text", "text": "( returned no model-visible content)" }]),
        "the degraded projection still answers one text block"
    );
    let lines = crate::diagnostics::capture::lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("raw-name-probe")
                && line.contains("resolved no raw tool name")),
        "the degraded render must name itself: {lines:?}"
    );
    connection.dispose();
}
