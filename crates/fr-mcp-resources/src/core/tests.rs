// Rust guideline compliant 2026-11-07
//! The hub domain tests: the registry lifecycle, the three tools'
//! first/last attachment, the request routing over scripted seams, the
//! verbatim refusals, and the render/section projections.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::{GLOBAL_REALM, HubSeams, RealmKey, ResourceHub};
use crate::wire::{
    ReplyEnvelope, duplicate_server_error, resource_servers_section, tool_registrations,
    unavailable_server_error,
};

/// The scripted seams (the fr-subagent `FakeSeams` judgment).
struct FakeSeams {
    /// The registered tool names, in order.
    registered: Mutex<Vec<String>>,
    /// The unregistered tool names, in order.
    unregistered: Mutex<Vec<String>>,
    /// Every resource-request payload the hub broadcast, in order.
    resource_frames: Mutex<Vec<Value>>,
    /// The scripted resource responder: `(server, op) -> reply bytes`.
    responder: Mutex<Responder>,
}

/// The scripted resource responder: `(server, op) -> reply bytes`.
type Responder = Box<dyn Fn(&str, &Value) -> Result<ReplyEnvelope, String> + Send>;

impl FakeSeams {
    /// One scripted seam set with a default success responder.
    fn new() -> Arc<Self> {
        Arc::new(Self {
            registered: Mutex::new(Vec::new()),
            unregistered: Mutex::new(Vec::new()),
            resource_frames: Mutex::new(Vec::new()),
            responder: Mutex::new(Box::new(|_, _| {
                Ok(ReplyEnvelope::success(json!({ "resources": [] })))
            })),
        })
    }

    /// The `session` field of every broadcast resource frame, in order.
    fn framed_sessions(&self) -> Vec<Value> {
        self.resource_frames
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|frame| frame.get("session").cloned().unwrap_or(Value::Null))
            .collect()
    }

    /// Installs one responder script.
    fn respond_with(
        self: &Arc<Self>,
        responder: impl Fn(&str, &Value) -> Result<ReplyEnvelope, String> + Send + 'static,
    ) {
        *self
            .responder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Box::new(responder);
    }

    /// The registered tool names snapshot.
    fn registered_names(&self) -> Vec<String> {
        self.registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The unregistered tool names snapshot.
    fn unregistered_names(&self) -> Vec<String> {
        self.unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl HubSeams for FakeSeams {
    fn register_tool(&self, registration: &Value) -> Result<(), String> {
        let name = registration
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(name);
        Ok(())
    }

    fn unregister_tool(&self, name: &str) -> Result<(), String> {
        self.unregistered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(name.to_owned());
        Ok(())
    }

    fn route_resources_request(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let parsed: Value =
            serde_json::from_slice(payload).map_err(|error| format!("payload decode: {error}"))?;
        self.resource_frames
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(parsed.clone());
        let server = parsed
            .get("server")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let op = parsed.get("op").cloned().unwrap_or(Value::Null);
        let envelope =
            (self
                .responder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner))(server, &op)?;
        serde_json::to_vec(&envelope).map_err(|error| format!("envelope encode: {error}"))
    }

    fn route_tool_call(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        // The default FakeSeams has no tool responder: the identity
        // continuation exercises the fail-closed arm.
        Ok(payload.to_vec())
    }
}

/// One hub over scripted seams.
fn hub(seams: &Arc<FakeSeams>) -> ResourceHub {
    let cloned = Arc::clone(seams);
    let dyn_seams: Arc<dyn super::HubSeams> = cloned;
    ResourceHub::new(dyn_seams)
}

/// The three tool names in registration order.
fn tool_names() -> Vec<String> {
    tool_registrations()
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

#[test]
fn duplicate_names_fail_with_the_verbatim_refusal() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("first register must succeed: {error}"));
    let refusal = hub
        .register(GLOBAL_REALM, "server-a")
        .err()
        .unwrap_or_else(|| panic!("duplicate register must refuse"));
    assert_eq!(refusal, duplicate_server_error("server-a"));
}

#[test]
fn tools_attach_on_first_server_and_detach_on_last() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    assert!(
        seams.registered_names().is_empty(),
        "no tools must exist before the first server"
    );
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let expected = tool_names();
    assert_eq!(
        seams.registered_names(),
        expected,
        "three tools must attach"
    );
    hub.register(GLOBAL_REALM, "server-b")
        .unwrap_or_else(|error| panic!("second register must succeed: {error}"));
    assert_eq!(
        seams.registered_names(),
        expected,
        "the shared tools must stay single across servers"
    );
    hub.unregister(GLOBAL_REALM, "server-a");
    assert!(
        seams.unregistered_names().is_empty(),
        "one server left must keep the tools"
    );
    hub.unregister(GLOBAL_REALM, "server-b");
    assert_eq!(
        seams.unregistered_names(),
        expected,
        "the last withdrawal must detach all three"
    );
}

#[test]
fn registration_failure_rolls_back_the_partial_tools() {
    /// Fails the second tool registration (the conflict arm).
    struct FaultingSeams {
        /// The counting delegation target.
        inner: Arc<FakeSeams>,
        /// The attempt counter.
        attempts: Mutex<u32>,
    }

    impl HubSeams for FaultingSeams {
        fn register_tool(&self, registration: &Value) -> Result<(), String> {
            let attempts = {
                let mut guard = self
                    .attempts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *guard += 1;
                *guard
            };
            if attempts == 2 {
                return Err("registry conflict".to_owned());
            }
            self.inner.register_tool(registration)
        }

        fn unregister_tool(&self, name: &str) -> Result<(), String> {
            self.inner.unregister_tool(name)
        }

        fn route_resources_request(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
            self.inner.route_resources_request(payload)
        }

        fn route_tool_call(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
            self.inner.route_tool_call(payload)
        }
    }

    let inner = FakeSeams::new();
    let faulting = Arc::new(FaultingSeams {
        inner: Arc::clone(&inner),
        attempts: Mutex::new(0),
    });
    let hub = ResourceHub::new(faulting);
    let refusal = hub
        .register(GLOBAL_REALM, "server-a")
        .err()
        .unwrap_or_else(|| panic!("faulted registration must refuse"));
    assert_eq!(refusal, "registry conflict");
    assert_eq!(
        inner.registered_names(),
        vec!["list_mcp_resources".to_owned()],
        "the first tool must attach before the fault"
    );
    assert_eq!(
        inner.unregistered_names(),
        vec!["list_mcp_resources".to_owned()],
        "the partial batch must unwind"
    );
    assert!(
        !hub.has_server(GLOBAL_REALM, "server-a"),
        "the server must not announce on failure"
    );
}

#[test]
fn unknown_servers_answer_the_verbatim_unavailable_error() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let reply = hub.request(&json!({
        "name": "list_mcp_resources",
        "arguments": { "server": "server-z" },
    }));
    let message = reply
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(message, unavailable_server_error("server-z"));
}

#[test]
fn requests_route_to_the_owning_connection_by_name() {
    let seams = FakeSeams::new();
    seams.respond_with(|server, op| {
        assert_eq!(server, "server-a");
        match op.get("method").and_then(Value::as_str) {
            Some("resources/list") => Ok(ReplyEnvelope::success(json!({
                "resources": [{ "uri": "mem://one" }],
            }))),
            Some("resources/templates/list") => Ok(ReplyEnvelope::success(json!({
                "resourceTemplates": [],
            }))),
            Some("resources/read") => {
                assert_eq!(op.get("uri").and_then(Value::as_str), Some("mem://one"));
                Ok(ReplyEnvelope::success(json!({
                    "contents": [{ "uri": "mem://one", "blob": "aGVsbG8=" }],
                })))
            }
            other => Err(format!("unexpected op {other:?}")),
        }
    });
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    for (tool, arguments) in [
        ("list_mcp_resources", json!({ "server": "server-a" })),
        (
            "list_mcp_resource_templates",
            json!({ "server": "server-a" }),
        ),
        (
            "read_mcp_resource",
            json!({ "server": "server-a", "uri": "mem://one" }),
        ),
    ] {
        let reply = hub.request(&json!({
            "name": tool,
            "arguments": arguments,
        }));
        assert!(
            reply.get("value").is_some(),
            "{tool} must answer a value, got {reply}"
        );
    }
}

#[test]
fn routed_failures_surface_as_body_errors() {
    let seams = FakeSeams::new();
    seams.respond_with(|server, _| {
        assert_eq!(server, "server-a");
        Ok(ReplyEnvelope::failure(
            "mcp-client(server-a): server is disconnected".to_owned(),
        ))
    });
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let reply = hub.request(&json!({
        "name": "read_mcp_resource",
        "arguments": { "server": "server-a", "uri": "mem://one" },
    }));
    let message = reply
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(message, "mcp-client(server-a): server is disconnected");
}

#[test]
fn an_untouched_chain_fails_closed() {
    /// Answers with the documented identity continuation (the request
    /// bytes come back exactly).
    struct UntouchedSeams;

    impl HubSeams for UntouchedSeams {
        fn register_tool(&self, _registration: &Value) -> Result<(), String> {
            Ok(())
        }

        fn unregister_tool(&self, _name: &str) -> Result<(), String> {
            Ok(())
        }

        fn route_resources_request(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
            Ok(payload.to_vec())
        }

        fn route_tool_call(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
            Ok(payload.to_vec())
        }
    }

    let hub = ResourceHub::new(Arc::new(UntouchedSeams));
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let reply = hub.request(&json!({
        "name": "list_mcp_resources",
        "arguments": { "server": "server-a" },
    }));
    let message = reply
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        message.contains("no connection answered"),
        "unexpected message: {message}"
    );
}

#[test]
fn render_attributes_the_server_and_guards_blobs() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    let reply = hub.render(&json!({
        "args": { "server": "server-a" },
        "value": {
            "contents": [
                { "uri": "mem://one", "blob": "aGVsbG8=" },
                { "blob": "d29ybGQ=" }
            ]
        },
    }));
    let blocks = reply.as_array().cloned().unwrap_or_default();
    assert_eq!(blocks.len(), 1);
    let text = blocks
        .first()
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        text.starts_with("MCP server: server-a\n"),
        "attribution prefix must open the block: {text}"
    );
    assert!(
        text.contains("[binary resource: 8 base64 characters; available to programmatic callers]"),
        "every blob member must carry the guard notice: {text}"
    );
    assert!(text.contains("mem://one"));
    assert!(
        !text.contains("aGVsbG8="),
        "the raw blob must never leak into the model-visible text"
    );
}

#[test]
fn section_text_lists_the_sorted_servers_verbatim() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    assert_eq!(hub.section_text(GLOBAL_REALM), "");
    hub.register(GLOBAL_REALM, "beta")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    hub.register(GLOBAL_REALM, "alpha")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    assert_eq!(
        hub.section_text(GLOBAL_REALM),
        resource_servers_section(&["alpha".to_owned(), "beta".to_owned()]),
    );
    assert_eq!(
        hub.section_text(GLOBAL_REALM),
        "## MCP resource servers\n\nUse list_mcp_resources, list_mcp_resource_templates, or read_mcp_resource with one of these names as the server argument: [\"alpha\",\"beta\"]."
    );
}

#[test]
fn unregister_of_an_unknown_server_is_a_noop() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    hub.unregister(GLOBAL_REALM, "never-announced");
    assert!(!hub.has_server(GLOBAL_REALM, "never-announced"));
}

#[test]
fn per_realm_registries_stay_independent() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    let realm: RealmKey = 7;
    hub.register(realm, "scoped")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    assert!(hub.has_server(realm, "scoped"));
    assert!(!hub.has_server(GLOBAL_REALM, "scoped"));
    assert_eq!(
        hub.section_text(GLOBAL_REALM),
        "",
        "the global realm must stay empty"
    );
}

#[test]
fn dispatcher_round_trip_survives_concurrent_requests() {
    let seams = FakeSeams::new();
    seams.respond_with(|server, op| {
        let _ = op;
        Ok(ReplyEnvelope::success(json!({ "server": server })))
    });
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..8 {
            handles.push(scope.spawn(|| {
                hub.request(&json!({
                    "name": "list_mcp_resources",
                    "arguments": { "server": "server-a" },
                }))
            }));
        }
        for handle in handles {
            let reply = handle
                .join()
                .unwrap_or_else(|_| panic!("worker must not panic"));
            assert!(
                reply.get("value").is_some(),
                "every reply must carry its value: {reply}"
            );
        }
    });
    hub.shutdown();
}

#[test]
fn dispatcher_stop_is_idempotent() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let reply = hub.request(&json!({
        "name": "list_mcp_resources",
        "arguments": { "server": "server-a" },
    }));
    assert!(reply.get("value").is_some());
    hub.shutdown();
    hub.shutdown();
}

/// Answers tool routes with the owner's final bytes (the shared fake for
/// the route tests).
struct ToolRouteSeams {
    /// The captured payloads.
    captured: Mutex<Vec<Value>>,
}

impl HubSeams for ToolRouteSeams {
    fn register_tool(&self, _registration: &Value) -> Result<(), String> {
        Ok(())
    }
    fn unregister_tool(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
    fn route_resources_request(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        Ok(payload.to_vec())
    }
    fn route_tool_call(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let parsed: Value =
            serde_json::from_slice(payload).map_err(|error| format!("payload decode: {error}"))?;
        self.captured
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(parsed);
        // The owner answers the WireBodyReply final bytes.
        Ok(serde_json::to_vec(&json!({ "value": { "content": [] } })).unwrap_or_default())
    }
}

/// Builds one hub over the shared route-capturing seams.
fn route_hub() -> (Arc<ToolRouteSeams>, ResourceHub) {
    let seams = Arc::new(ToolRouteSeams {
        captured: Mutex::new(Vec::new()),
    });
    let cloned = Arc::clone(&seams);
    let dyn_seams: Arc<dyn super::HubSeams> = cloned;
    (Arc::clone(&seams), ResourceHub::new(dyn_seams))
}

#[test]
fn tool_routes_allocate_triples_and_pass_replies_through() {
    let (seams, hub) = route_hub();
    let first = hub
        .register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let second = hub
        .register(GLOBAL_REALM, "server-b")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    assert_eq!(
        (
            first.execute_method,
            first.render_method,
            first.project_method
        ),
        (
            crate::wire::METHOD_TOOL_ROUTE_BASE,
            crate::wire::METHOD_TOOL_ROUTE_BASE + 1,
            crate::wire::METHOD_TOOL_ROUTE_BASE + 2
        ),
    );
    assert_eq!(
        (
            second.execute_method,
            second.render_method,
            second.project_method
        ),
        (
            crate::wire::METHOD_TOOL_ROUTE_BASE + 3,
            crate::wire::METHOD_TOOL_ROUTE_BASE + 4,
            crate::wire::METHOD_TOOL_ROUTE_BASE + 5
        ),
        "each server must receive its own triple"
    );
    let reply = hub.route_tool(
        first.execute_method,
        &json!({
            "call": { "name": "mcp__server-a__tool", "arguments": {} },
        }),
    );
    assert!(
        reply.get("value").is_some(),
        "the owner's bytes must pass through: {reply}"
    );
    let captured = seams
        .captured
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        captured
            .first()
            .and_then(|frame| frame.get("server"))
            .and_then(Value::as_str),
        Some("server-a")
    );
    assert_eq!(
        captured
            .first()
            .and_then(|frame| frame.get("kind"))
            .and_then(Value::as_str),
        Some("execute")
    );
    let projection = hub.route_tool(
        first.project_method,
        &json!({
            "call": { "name": "mcp__server-a__tool", "arguments": {} },
            "result": { "success": { "content": [] } },
        }),
    );
    assert!(
        projection.get("value").is_some(),
        "the owner's projection bytes must pass through: {projection}"
    );
    let projection_captured = seams
        .captured
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        projection_captured
            .get(1)
            .and_then(|frame| frame.get("kind"))
            .and_then(Value::as_str),
        Some("project-content"),
        "the third member must carry the projection kind"
    );
    let unknown = hub.route_tool(9_999, &json!({}));
    assert!(
        unknown.get("error").is_some(),
        "an unknown method must fail closed"
    );
    hub.unregister(GLOBAL_REALM, "server-a");
    let orphaned = hub.route_tool(first.execute_method, &json!({}));
    assert!(
        orphaned.get("error").is_some(),
        "a freed route must fail closed after withdrawal"
    );
    hub.shutdown();
}

#[test]
fn route_tool_distinguishes_unknown_methods_from_unowned_routes() {
    let (_seams, hub) = route_hub();
    // A method below the route base names no route at all.
    let below_base = hub.route_tool(crate::wire::METHOD_TOOL_ROUTE_BASE - 1, &json!({}));
    assert!(
        below_base.to_string().contains("names no tool route"),
        "a below-base method is an unknown method, not an unowned route: {below_base}"
    );
    // An unallocated method above the base names a route nobody owns
    // (a withdrawn or never-announced connection).
    let above_base = hub.route_tool(crate::wire::METHOD_TOOL_ROUTE_BASE + 30, &json!({}));
    assert!(
        above_base
            .to_string()
            .contains("no connection owns tool route"),
        "an unallocated above-base method names an unowned route: {above_base}"
    );
    hub.shutdown();
}

#[test]
fn render_route_resolves_owner_and_carries_render_kind() {
    let (seams, hub) = route_hub();
    let first = hub
        .register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let render_reply = hub.route_tool(
        first.render_method,
        &json!({
            "args": { "server": "server-a" },
            "value": { "content": [] },
        }),
    );
    assert!(
        render_reply.get("value").is_some(),
        "the owner's render bytes must pass through: {render_reply}"
    );
    let render_captured = seams
        .captured
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        render_captured
            .first()
            .and_then(|frame| frame.get("server"))
            .and_then(Value::as_str),
        Some("server-a"),
        "the render route must resolve the same owner"
    );
    assert_eq!(
        render_captured
            .first()
            .and_then(|frame| frame.get("kind"))
            .and_then(Value::as_str),
        Some("render"),
        "the odd method must carry the render kind"
    );
    hub.unregister(GLOBAL_REALM, "server-a");
    let orphaned_render = hub.route_tool(first.render_method, &json!({}));
    assert!(
        orphaned_render.get("error").is_some(),
        "a freed render route must fail closed after withdrawal"
    );
    hub.shutdown();
}

#[test]
fn resource_tools_route_and_render() {
    let seams = FakeSeams::new();
    seams.respond_with(
        |_server, op| match op.get("method").and_then(Value::as_str) {
            Some("resources/list") => Ok(ReplyEnvelope::success(json!({
                "resources": [{ "uri": "mem://docs" }],
            }))),
            Some("resources/templates/list") => Ok(ReplyEnvelope::success(json!({
                "resourceTemplates": [{ "uriTemplate": "mem://{name}" }],
            }))),
            Some("resources/read") => Ok(ReplyEnvelope::success(json!({
                "contents": [{ "uri": "mem://docs", "blob": "aGVsbG8=" }],
            }))),
            other => Err(format!("unexpected op {other:?}")),
        },
    );
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "docs")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));

    let listed = hub.request(&json!({
        "name": "list_mcp_resources",
        "arguments": { "server": "docs" },
    }));
    let listed_value = listed.get("value").cloned().expect("list answers a value");
    let rendered = hub.render(&json!({
        "args": { "server": "docs" },
        "value": listed_value,
    }));
    let rendered = rendered
        .as_array()
        .expect("the render answers blocks")
        .first()
        .cloned()
        .expect("one block");
    let text = rendered
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        text.starts_with("MCP server: docs\n"),
        "the verbatim attributed prefix: {text}"
    );

    let read = hub.request(&json!({
        "name": "read_mcp_resource",
        "arguments": { "server": "docs", "uri": "mem://docs" },
    }));
    let read_value = read.get("value").cloned().expect("read answers a value");
    let rendered = hub.render(&json!({
        "args": { "server": "docs" },
        "value": read_value,
    }));
    let text = rendered[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        text.contains("[binary resource: 8 base64 characters; available to programmatic callers]"),
        "the blob guard rides the render: {text}"
    );

    let templates = hub.request(&json!({
        "name": "list_mcp_resource_templates",
        "arguments": { "server": "docs" },
    }));
    assert!(
        templates.get("value").is_some(),
        "templates answer a value: {templates}"
    );
    hub.shutdown();
}

#[test]
fn unavailable_server_and_prompt_section() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "visible")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    let reply = hub.request(&json!({
        "name": "read_mcp_resource",
        "arguments": { "server": "ghost", "uri": "mem://x" },
    }));
    assert_eq!(
        reply["error"]["message"],
        json!("MCP resource server \"ghost\" is unavailable in this agent's scope")
    );
    // The prompt section names the visible servers and stays silent
    // about the unannounced one.
    assert_eq!(
        hub.section_text(GLOBAL_REALM),
        "## MCP resource servers\n\nUse list_mcp_resources, list_mcp_resource_templates, or read_mcp_resource with one of these names as the server argument: [\"visible\"]."
    );
    hub.shutdown();
}

/// Session-scoped registrations: independent namespaces, scoped request
/// admission, and per-session section text (the M3 ACP runtime mounts).
#[test]
fn scoped_names_are_independent_across_sessions() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    hub.register_scoped(GLOBAL_REALM, Some("s1"), "scoped-a")
        .expect("the first session registers");
    hub.register_scoped(GLOBAL_REALM, Some("s2"), "scoped-a")
        .expect("an independent session may reuse the name");
    hub.register(GLOBAL_REALM, "shared")
        .expect("the shared namespace is independent too");
    assert!(hub.has_server_scoped(GLOBAL_REALM, Some("s1"), "scoped-a"));
    assert!(hub.has_server_scoped(GLOBAL_REALM, Some("s2"), "scoped-a"));
    assert!(hub.has_server(GLOBAL_REALM, "shared"));
    assert!(!hub.has_server_scoped(GLOBAL_REALM, Some("s3"), "scoped-a"));
    assert_eq!(
        hub.servers_of_scoped(GLOBAL_REALM, Some("s1")),
        vec!["scoped-a".to_owned(), "shared".to_owned()]
    );
    assert_eq!(
        hub.servers_of_scoped(GLOBAL_REALM, Some("s3")),
        vec!["shared".to_owned()]
    );

    let route = hub
        .register_scoped(GLOBAL_REALM, Some("s1"), "second")
        .expect("a second scoped server");
    assert_eq!(
        hub.route_owner_scoped(route.execute_method),
        Some(("second".to_owned(), Some("s1".to_owned())))
    );

    let owned = hub.request(&json!({
        "name": "list_mcp_resources",
        "arguments": { "server": "scoped-a" },
        "agent": "s1",
    }));
    assert!(
        owned.get("value").is_some(),
        "the owning session routes: {owned}"
    );
    let foreign = hub.request(&json!({
        "name": "list_mcp_resources",
        "arguments": { "server": "scoped-a" },
        "agent": "s3",
    }));
    assert!(
        foreign.get("error").is_some(),
        "a session without the mount refuses: {foreign}"
    );
    let shared = hub.request(&json!({
        "name": "list_mcp_resources",
        "arguments": { "server": "shared" },
        "agent": "s3",
    }));
    assert!(
        shared.get("value").is_some(),
        "the shared server serves every session: {shared}"
    );

    hub.unregister_scoped(GLOBAL_REALM, Some("s1"), "scoped-a");
    assert!(!hub.has_server_scoped(GLOBAL_REALM, Some("s1"), "scoped-a"));
    assert!(hub.has_server_scoped(GLOBAL_REALM, Some("s2"), "scoped-a"));
    assert!(hub.has_server(GLOBAL_REALM, "shared"));
    assert!(
        !seams.registered_names().is_empty(),
        "the shared tools stay attached while any server remains"
    );
}

/// The routing frame carries the **owner scope**, not the caller's
/// session: only the owner's shell accepts the frame, so a session
/// calling a globally configured server must address the global
/// connection (whose scope is `null`), and a session-scoped name shadows
/// the global one of the same name.
#[test]
fn resource_frames_carry_the_owner_scope_not_the_caller_session() {
    let seams = FakeSeams::new();
    let hub = hub(&seams);
    hub.register(GLOBAL_REALM, "shared")
        .expect("the global server registers");
    hub.register_scoped(GLOBAL_REALM, Some("s1"), "scoped-a")
        .expect("the session server registers");
    hub.register(GLOBAL_REALM, "dup")
        .expect("the global duplicate registers");
    hub.register_scoped(GLOBAL_REALM, Some("s2"), "dup")
        .expect("the session shadow registers");

    for (session, server) in [("s1", "shared"), ("s3", "shared")] {
        let reply = hub.request(&json!({
            "name": "list_mcp_resources",
            "arguments": { "server": server },
            "agent": session,
        }));
        assert!(reply.get("value").is_some(), "{server}: {reply}");
    }
    for (session, server) in [("s1", "scoped-a"), ("s2", "dup"), ("s3", "dup")] {
        let reply = hub.request(&json!({
            "name": "list_mcp_resources",
            "arguments": { "server": server },
            "agent": session,
        }));
        assert!(reply.get("value").is_some(), "{server}/{session}: {reply}");
    }

    let framed = seams.framed_sessions();
    assert_eq!(
        framed,
        vec![
            Value::Null,
            Value::Null,
            json!("s1"),
            json!("s2"),
            Value::Null,
        ],
        "a global owner frames null; a session mount frames its own id"
    );
}
#[test]
fn the_registry_lock_is_not_held_across_tool_attachment() {
    /// Re-enters the hub from inside a registration seam.
    ///
    /// The shared-tool attachment is a cross-plugin `require` in
    /// production, so a seam callback that re-enters the hub is a real
    /// shape (the 8b `reentrancy_cycle` lesson). If `register_scoped`
    /// still held the `servers` lock here, this call would block forever
    /// and the test would hang rather than fail.
    struct ReentrantSeams {
        /// The hub handle, installed after construction.
        hub: Mutex<Option<Arc<ResourceHub>>>,
        /// The re-entry observation: the server seen from inside the seam.
        reentered: Mutex<Option<bool>>,
    }

    impl HubSeams for ReentrantSeams {
        fn register_tool(&self, _registration: &Value) -> Result<(), String> {
            let observed = {
                let guard = self
                    .hub
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard
                    .as_ref()
                    .map(|hub| hub.has_server(GLOBAL_REALM, "server-a"))
            };
            *self
                .reentered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = observed;
            Ok(())
        }

        fn unregister_tool(&self, _name: &str) -> Result<(), String> {
            Ok(())
        }

        fn route_resources_request(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
            Ok(payload.to_vec())
        }

        fn route_tool_call(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
            Ok(payload.to_vec())
        }
    }

    let seams = Arc::new(ReentrantSeams {
        hub: Mutex::new(None),
        reentered: Mutex::new(None),
    });
    let hub = Arc::new(ResourceHub::new(Arc::clone(&seams) as Arc<dyn HubSeams>));
    *seams
        .hub
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&hub));
    hub.register(GLOBAL_REALM, "server-a")
        .unwrap_or_else(|error| panic!("register must succeed: {error}"));
    assert_eq!(
        *seams
            .reentered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        Some(true),
        "the seam must reach the hub while the name is reserved, \
         which is only possible when the registry lock is released"
    );
}
