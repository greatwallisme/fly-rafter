// Rust guideline compliant 2026-10-28
//! Registry and pipeline tests: the dsh stage-order, decision, cancellation,
//! and projection families (scenario anchors for the TOOLS contract).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fr_timeout::DeadlineSignal;
use fr_wire::{KnownContentBlock, Message};
use serde_json::{Value, json};

use crate::definition::{DefineTool, ToolDefinition, ToolOutput};
use crate::presentation::ToolCallView;
use crate::registry::{
    ApprovalOutcome, ApprovalSeam, ToolExecuteOutcome, ToolRegistration, ToolRegistry,
    ToolRestriction, ToolsEmitter,
};
use crate::signal::ToolSignal;
use crate::types::{
    PostToolDecision, PreToolDecision, RUN_CODE_NAME, ToolExecution, ToolExecutionInput,
    ToolExecutionMode, ToolExecutionResult, ToolPresentationMode, ToolResult, text_content,
};

/// Records registry notifications.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<String>>,
}

impl ToolsEmitter for Recorder {
    fn tools_change(&self) {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push("change".into());
    }

    fn tools_result(&self, exec: &ToolExecution, result: &ToolExecutionResult) {
        let label = if result.is_error() {
            "result-error"
        } else {
            "result-success"
        };
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("{label}:{}", exec.name));
    }
}

/// One scripted approval seam.
struct ScriptedApproval {
    outcome: ApprovalOutcome,
    requests: Mutex<Vec<String>>,
}

impl ApprovalSeam for ScriptedApproval {
    fn request(
        &self,
        _exec: &ToolExecution,
        _reason: Option<&str>,
        _display_reason: Option<&str>,
    ) -> ApprovalOutcome {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push("asked".into());
        self.outcome
    }
}

/// Builds a first-party echo tool through the `defineTool` counterpart.
fn echo_tool(name: &str) -> Arc<dyn ToolDefinition> {
    let tool = DefineTool {
        name: name.to_owned(),
        description: "echo the value".to_owned(),
        parameters: json!({"value": {"type": "string", "required": true}}),
        output_schema: json!({"type": "string"}),
        render: Arc::new(|_agent: Option<&str>, _args: &Value, value: &Value| {
            text_content(value.as_str().unwrap_or_default())
        }),
        presentation_meta: None,
        execute: Arc::new(|args: &Value, _run| Ok(args["value"].clone())),
        defer_loading: false,
        timeout_ms: None,
        concurrency_safe: None,
        project_content: None,
        finalize_content: None,
        present_call: None,
        present_result: None,
    };
    Arc::new(tool.build().expect("echo tool builds"))
}

/// Builds one call input.
fn input_for(name: &str, arguments: Value) -> ToolExecutionInput {
    ToolExecutionInput {
        call_id: "call-1".to_owned(),
        root_call_id: None,
        name: name.to_owned(),
        schema: None,
        arguments,
        agent: None,
        route: None,
        tool_step: None,
        parent: None,
        signal: ToolSignal::plain(DeadlineSignal::new()),
    }
}

/// Extracts the text of a text-only content list.
fn text_of(content: &[fr_wire::ContentBlock]) -> String {
    content
        .iter()
        .map(|block| match block {
            fr_wire::ContentBlock::Known(KnownContentBlock::Text { text }) => text.clone(),
            _ => String::new(),
        })
        .collect()
}

/// One user message for context attachment.
fn context_message(text: &str) -> Message {
    let message = json!({
        "role": "user",
        "id": "m1",
        "content": [{"type": "text", "text": text}],
        "source": {"kind": "user"}
    });
    serde_json::from_value(message).expect("user message parses")
}

/// A raw definition whose model-facing parameter table carries the invalid
/// `json` type (the 2026-11-29 `cordis_inspect_query` incident shape): the
/// registration gate must refuse it instead of shipping it to the provider.
struct BadParams {
    parameters: Value,
    output: ToolOutput,
}

impl ToolDefinition for BadParams {
    fn name(&self) -> &'static str {
        "bad_params"
    }
    fn description(&self) -> &'static str {
        "a tool with a malformed parameter table"
    }
    fn parameters(&self) -> &Value {
        &self.parameters
    }
    fn output(&self) -> &ToolOutput {
        &self.output
    }
    fn execute(
        &self,
        _args: &Value,
        _exec: &ToolExecution,
        _signal: Arc<ToolSignal>,
        _run: &mut crate::definition::ToolRunContext<'_>,
    ) -> Result<Value, crate::types::ToolError> {
        Ok(json!("never"))
    }
}

/// An MCP-named definition (`mcp__<server>__<raw>`) carrying an external
/// server's full JSON Schema parameter table (the registration-gate branch
/// key).
struct McpRich {
    inner: BadParams,
}

impl ToolDefinition for McpRich {
    fn name(&self) -> &'static str {
        "mcp__srv__rich"
    }
    fn description(&self) -> &'static str {
        "an MCP tool with a full JSON Schema parameter table"
    }
    fn parameters(&self) -> &Value {
        self.inner.parameters()
    }
    fn output(&self) -> &ToolOutput {
        self.inner.output()
    }
    fn execute(
        &self,
        args: &Value,
        exec: &ToolExecution,
        signal: Arc<ToolSignal>,
        run: &mut crate::definition::ToolRunContext<'_>,
    ) -> Result<Value, crate::types::ToolError> {
        self.inner.execute(args, exec, signal, run)
    }
}

/// An MCP-named definition carrying a bogus `type` word (the model-provider
/// reject class the external branch still guards).
struct McpBadType {
    parameters: Value,
    output: ToolOutput,
}

impl ToolDefinition for McpBadType {
    fn name(&self) -> &'static str {
        "mcp__srv__bad"
    }
    fn description(&self) -> &'static str {
        "an MCP tool with a bogus parameter type"
    }
    fn parameters(&self) -> &Value {
        &self.parameters
    }
    fn output(&self) -> &ToolOutput {
        &self.output
    }
    fn execute(
        &self,
        _args: &Value,
        _exec: &ToolExecution,
        _signal: Arc<ToolSignal>,
        _run: &mut crate::definition::ToolRunContext<'_>,
    ) -> Result<Value, crate::types::ToolError> {
        Ok(json!("never"))
    }
}

#[test]
fn register_failures_are_verbatim() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    assert_eq!(
        registry
            .register(echo_tool("run_code"))
            .unwrap_err()
            .to_string(),
        "tool name \"run_code\" is reserved for the PTC mode presentation transport and cannot be registered or shadowed"
    );
    let bad_output = DefineTool {
        output_schema: json!({"type": "strange"}),
        ..echo_tool_fields("bad")
    };
    assert_eq!(
        bad_output.build().unwrap_err().to_string(),
        "unsupported JSON schema: schema.type must be string/number/integer/boolean/null/array/object/json, or use oneOf"
    );
    let timeout_tool = DefineTool {
        timeout_ms: Some(0.0),
        ..echo_tool_fields("slow")
    };
    assert_eq!(
        timeout_tool.build().unwrap_err().to_string(),
        "defineTool(slow): timeoutMs must be a positive finite number"
    );
    // The model-facing parameter table is gated the same way as the output
    // schema. A raw definition carrying a bad parameter table is refused at
    // registration, never shipped to the provider.
    let bad_params = BadParams {
        parameters: json!({
            "type": "object",
            "properties": { "input": { "type": "json" } },
        }),
        output: ToolOutput {
            schema: json!({"type": "string"}),
            render: Arc::new(|_agent: Option<&str>, _args: &Value, value: &Value| {
                text_content(value.as_str().unwrap_or_default())
            }),
            presentation_meta: None,
        },
    };
    let refusal = registry.register(Arc::new(bad_params)).unwrap_err();
    assert!(
        refusal.to_string().contains(".type must be one of"),
        "the malformed parameter table is refused at registration: {refusal}"
    );
    // An MCP tool (`mcp__<server>__<raw>`) carries an EXTERNAL server's full
    // JSON Schema; the fr value-schema subset would wrongly reject keys like
    // `$ref`/`anyOf`/`format`/`minimum`, so those register under the
    // model-compatibility gate only.
    let mcp_rich = BadParams {
        parameters: json!({
            "type": "object",
            "properties": {
                "target": { "$ref": "#/$defs/Target" },
                "choice": { "anyOf": [{ "type": "string" }, { "type": "number" }] },
                "limit": { "type": "integer", "minimum": 1, "format": "int32" },
            },
            "$defs": { "Target": { "type": "string" } },
        }),
        output: ToolOutput {
            schema: json!({"type": "string"}),
            render: Arc::new(|_agent: Option<&str>, _args: &Value, value: &Value| {
                text_content(value.as_str().unwrap_or_default())
            }),
            presentation_meta: None,
        },
    };
    // Rename to the MCP face so the registration takes the external branch.
    let mcp_rich = McpRich { inner: mcp_rich };
    registry
        .register(Arc::new(mcp_rich))
        .expect("a full JSON Schema MCP parameter table registers");
    // An MCP tool with a bogus `type` word is still refused.
    let mcp_bad = McpBadType {
        parameters: json!({
            "type": "object",
            "properties": { "input": { "type": "json" } },
        }),
        output: string_output(),
    };
    let refusal = registry.register(Arc::new(mcp_bad)).unwrap_err();
    assert!(
        refusal.to_string().contains(".type must be one of"),
        "an MCP parameter table with a bogus type is refused too: {refusal}"
    );
    let registered = registry.register(echo_tool("echo")).expect("registers");
    assert_eq!(
        registry
            .register(echo_tool("echo"))
            .unwrap_err()
            .to_string(),
        "tool \"echo\" is already registered (for a per-agent variant, register through that agent's `agent.ctx` instead)"
    );
    drop(registered);
    assert!(registry.get("echo").is_none());
}

#[test]
fn external_tool_parameter_root_must_be_object() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    // An author-side property map (no root `type: "object"`) must not reach
    // the provider as `function.parameters` (the ctyun tools.13 incident).
    let mcp_property_map = McpBadType {
        parameters: json!({
            "server": { "type": "string", "required": true },
        }),
        output: string_output(),
    };
    let refusal = registry.register(Arc::new(mcp_property_map)).unwrap_err();
    assert_eq!(refusal.to_string(), "$.type must be \"object\"");
    let mcp_array_root = McpBadType {
        parameters: json!({ "type": "array", "items": { "type": "string" } }),
        output: string_output(),
    };
    let refusal = registry.register(Arc::new(mcp_array_root)).unwrap_err();
    assert!(
        refusal
            .to_string()
            .contains("$.type must be \"object\", got \"array\""),
        "a non-object root schema is refused too: {refusal}"
    );
}

/// The string output contract shared by raw test definitions.
fn string_output() -> ToolOutput {
    ToolOutput {
        schema: json!({"type": "string"}),
        render: Arc::new(|_agent: Option<&str>, _args: &Value, value: &Value| {
            text_content(value.as_str().unwrap_or_default())
        }),
        presentation_meta: None,
    }
}

/// The raw builder fields of one echo-shaped tool.
fn echo_tool_fields(name: &str) -> DefineTool {
    DefineTool {
        name: name.to_owned(),
        description: "echo the value".to_owned(),
        parameters: json!({"value": {"type": "string", "required": true}}),
        output_schema: json!({"type": "string"}),
        render: Arc::new(|_agent: Option<&str>, _args: &Value, value: &Value| {
            text_content(value.as_str().unwrap_or_default())
        }),
        presentation_meta: None,
        execute: Arc::new(|args: &Value, _run| Ok(args["value"].clone())),
        defer_loading: false,
        timeout_ms: None,
        concurrency_safe: None,
        project_content: None,
        finalize_content: None,
        present_call: None,
        present_result: None,
    }
}

#[test]
fn restrict_requires_a_scope() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    registry.register(echo_tool("echo")).expect("register");
    assert_eq!(
        registry
            .restrict(
                "",
                ToolRestriction {
                    allow: None,
                    deny: None,
                    managed: None
                }
            )
            .unwrap_err()
            .to_string(),
        "tools.restrict() requires a scoped context (agent.ctx): a context-global restriction would mask every agent — deny the tool for the intended agent instead"
    );
}

/// Registers `echo`, `alpha`, and `beta` globally. The registrations ride
/// back with the registry because a `ToolRegistration` unregisters its tool
/// when dropped.
fn three_tool_registry() -> (Arc<ToolRegistry>, Vec<ToolRegistration>) {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let kept = ["echo", "alpha", "beta"]
        .into_iter()
        .map(|name| registry.register(echo_tool(name)).expect("register"))
        .collect();
    (registry, kept)
}

/// The visible tool names for one agent, in registration order.
fn visible_names(registry: &ToolRegistry, agent: Option<&str>) -> Vec<String> {
    registry
        .visible_tools_for(agent)
        .iter()
        .map(|definition| definition.name().to_owned())
        .collect()
}

#[test]
fn restrict_rejects_an_empty_filter() {
    let (registry, _kept) = three_tool_registry();
    assert_eq!(
        registry
            .restrict(
                "s1",
                ToolRestriction {
                    allow: None,
                    deny: None,
                    managed: None
                }
            )
            .unwrap_err()
            .to_string(),
        "tools.restrict({}) is a no-op: pass `allow` and/or `deny` (an empty filter is almost always a materialized-empty-config bug)"
    );
}

#[test]
fn restrict_rejects_the_reserved_transport_name() {
    let (registry, _kept) = three_tool_registry();
    assert_eq!(
        registry
            .restrict(
                "s1",
                ToolRestriction {
                    allow: None,
                    deny: Some(vec![RUN_CODE_NAME.to_owned()]),
                    managed: None,
                },
            )
            .unwrap_err()
            .to_string(),
        "tools.restrict() cannot name reserved PTC mode presentation transport \"run_code\"; restrict end-capability tools instead"
    );
}

#[test]
fn restrict_rejects_unknown_global_names() {
    let (registry, _kept) = three_tool_registry();
    assert_eq!(
        registry
            .restrict(
                "s1",
                ToolRestriction {
                    allow: Some(vec![
                        "echo".to_owned(),
                        "nope".to_owned(),
                        "zilch".to_owned()
                    ]),
                    deny: None,
                    managed: None,
                },
            )
            .unwrap_err()
            .to_string(),
        "tools.restrict() names unknown global tools \"nope\", \"zilch\"; known global tools: alpha, beta, echo"
    );
}

#[test]
fn no_restriction_keeps_every_tool_visible() {
    let (registry, _kept) = three_tool_registry();
    assert_eq!(
        visible_names(&registry, Some("s1")),
        vec!["echo", "alpha", "beta"]
    );
}

#[test]
fn an_allow_list_keeps_only_the_named_tools() {
    let (registry, _kept) = three_tool_registry();
    let _guard = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: Some(vec!["echo".to_owned(), "beta".to_owned()]),
                deny: None,
                managed: None,
            },
        )
        .expect("restrict");
    assert_eq!(visible_names(&registry, Some("s1")), vec!["echo", "beta"]);
    // Another session keeps the full surface.
    assert_eq!(
        visible_names(&registry, Some("s2")),
        vec!["echo", "alpha", "beta"]
    );
    // The execution path agrees with the visibility path.
    assert!(registry.get_for(Some("s1"), "alpha").is_none());
    assert!(registry.get_for(Some("s1"), "beta").is_some());
    let listed: Vec<String> = registry
        .listed_tools_for(Some("s1"))
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    assert_eq!(listed, vec!["echo", "beta"]);
}

#[test]
fn a_managed_allow_mask_keeps_external_and_late_globals_visible() {
    let (registry, _kept) = three_tool_registry();
    let _guard = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: Some(vec!["echo".to_owned()]),
                deny: None,
                managed: Some(vec!["echo".to_owned(), "alpha".to_owned()]),
            },
        )
        .expect("restrict");
    // `alpha` is managed and not allowed -> masked; `beta` is outside the
    // managed builtin set (an external global) -> admitted by the allow
    // axis, like MCP/resource/plugin tools under a dsh preset.
    assert_eq!(visible_names(&registry, Some("s1")), vec!["echo", "beta"]);
    // A tool registered after the restriction (MCP reconnect or
    // tools/list_changed) is outside the managed set too, so it stays visible.
    let _late = registry
        .register(echo_tool("mcp__demo__late"))
        .expect("late registration");
    assert_eq!(
        visible_names(&registry, Some("s1")),
        vec!["echo", "beta", "mcp__demo__late"]
    );
}

#[test]
fn an_empty_allow_list_hides_every_global() {
    let (registry, _kept) = three_tool_registry();
    let _guard = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: Some(Vec::new()),
                deny: None,
                managed: None,
            },
        )
        .expect("restrict");
    assert_eq!(visible_names(&registry, Some("s1")), Vec::<String>::new());
    assert!(registry.get_for(Some("s1"), "echo").is_none());
}

#[test]
fn a_deny_list_removes_only_the_named_tools() {
    let (registry, _kept) = three_tool_registry();
    let _guard = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: None,
                deny: Some(vec!["alpha".to_owned()]),
                managed: None,
            },
        )
        .expect("restrict");
    assert_eq!(visible_names(&registry, Some("s1")), vec!["echo", "beta"]);
}

#[test]
fn restrictions_intersect() {
    let (registry, _kept) = three_tool_registry();
    let _first = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: Some(vec!["echo".to_owned(), "alpha".to_owned()]),
                deny: None,
                managed: None,
            },
        )
        .expect("restrict");
    let _second = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: Some(vec!["echo".to_owned(), "beta".to_owned()]),
                deny: None,
                managed: None,
            },
        )
        .expect("restrict");
    assert_eq!(visible_names(&registry, Some("s1")), vec!["echo"]);
}

#[test]
fn a_scoped_registration_survives_its_own_filter() {
    let (registry, _kept) = three_tool_registry();
    let _own = registry
        .register_scoped("s1", echo_tool("scoped_tool"))
        .expect("register scoped");
    let _guard = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: Some(vec!["echo".to_owned()]),
                deny: None,
                managed: None,
            },
        )
        .expect("restrict");
    // The session's own registration is outside its capability filter and
    // keeps the overlay-first order (own registration, then globals).
    assert_eq!(
        visible_names(&registry, Some("s1")),
        vec!["scoped_tool", "echo"]
    );
    assert!(registry.get_for(Some("s1"), "scoped_tool").is_some());
}

#[test]
fn a_scoped_registration_does_not_gate_global_guidance() {
    let (registry, _kept) = three_tool_registry();
    // The preset persistent-shell mount shadows the global plain `bash`
    // with an overlay registration of the same name. The schema face keeps
    // the overlay; the prompt-guidance set must not (the dsh persistent
    // package injects no section, so counting the shadowed name would
    // render the plain tool's guidance for a tool the session never
    // mounted).
    let _overlay = registry
        .register_scoped("s1", echo_tool("echo"))
        .expect("register the shadowing overlay");
    let guidance = registry.available_tool_names(Some("s1"));
    assert!(
        !guidance.iter().any(|name| name == "echo"),
        "a shadowed global is not guidance: {guidance:?}"
    );
    assert!(
        guidance.iter().any(|name| name == "alpha"),
        "unshadowed globals stay: {guidance:?}"
    );
    let (_, known) = registry
        .wire_schemas_for(Some("s1"))
        .expect("the schema face answers");
    assert!(
        known.iter().any(|name| name == "echo"),
        "the overlay still reaches the model schema: {known:?}"
    );
}

#[test]
fn dropping_the_restriction_restores_the_surface() {
    let (registry, _kept) = three_tool_registry();
    let guard = registry
        .restrict(
            "s1",
            ToolRestriction {
                allow: Some(vec!["echo".to_owned()]),
                deny: None,
                managed: None,
            },
        )
        .expect("restrict");
    assert_eq!(visible_names(&registry, Some("s1")), vec!["echo"]);
    drop(guard);
    assert_eq!(
        visible_names(&registry, Some("s1")),
        vec!["echo", "alpha", "beta"]
    );
}

#[test]
fn present_as_requires_a_scope() {
    let (registry, _kept) = three_tool_registry();
    assert_eq!(
        registry
            .present_as("", ToolPresentationMode::Ptc)
            .unwrap_err()
            .to_string(),
        "tools.presentAs() requires a scoped context (agent.ctx): a context-global presentation is the `mode` config field on the tools row"
    );
}

#[test]
fn present_as_pins_one_mode_per_scope() {
    let (registry, _kept) = three_tool_registry();
    let guard = registry
        .present_as("s1", ToolPresentationMode::Ptc)
        .expect("present");
    assert_eq!(registry.mode_for(Some("s1")), ToolPresentationMode::Ptc);
    assert_eq!(registry.mode_for(Some("s2")), ToolPresentationMode::Native);
    assert_eq!(
        registry
            .present_as("s1", ToolPresentationMode::Native)
            .unwrap_err()
            .to_string(),
        "tools.presentAs(\"native\") conflicts with \"ptc\" already declared for this scope; one composition selects one presentation"
    );
    drop(guard);
    assert_eq!(registry.mode_for(Some("s1")), ToolPresentationMode::Native);
}

#[test]
fn two_sessions_in_one_registry_present_differently() {
    let (registry, _kept) = three_tool_registry();
    registry.set_ptc_transport(Some(echo_transport()));
    let _ptc = registry
        .present_as("s1", ToolPresentationMode::Ptc)
        .expect("present");
    // A ptc session collapses model-direct calls; a nested dispatch passes.
    assert!(registry.collapses_for(Some("s1"), "echo", false));
    assert!(!registry.collapses_for(Some("s1"), "echo", true));
    assert!(!registry.collapses_for(Some("s2"), "echo", false));
    // A native session in the same registry sees no transport.
    assert!(registry.get_for(Some("s2"), RUN_CODE_NAME).is_none());
    assert!(registry.get_for(Some("s1"), RUN_CODE_NAME).is_some());
}

#[test]
fn unknown_tool_is_error_result() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let result = registry.execute(&input_for("nope", json!({})));
    let failure = match &result {
        ToolExecutionResult::Failure(failure) => failure,
        ToolExecutionResult::Success(_) => panic!("unknown tool must fail"),
    };
    assert_eq!(text_of(&failure.content), "Error: unknown tool \"nope\"");
    assert_eq!(failure.error.message, "unknown tool \"nope\"");
    let info = failure.error.info.as_ref().expect("coded failure");
    assert_eq!(
        (info.name.as_str(), info.code.as_str()),
        ("ToolNotFoundError", "UNKNOWN_TOOL")
    );
}

#[test]
fn pipeline_runs_stages_in_order() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&order);
    let _listener = registry.on_pre_execute(Arc::new(move |_exec, next| {
        seen.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push("pre".into());
        next()
    }));
    let seen = Arc::clone(&order);
    let _listener = registry.on_execute(Arc::new(move |view, next| {
        seen.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push("execute".into());
        let result = next(view);
        ToolExecuteOutcome::Canonical(result)
    }));
    let seen_post = Arc::clone(&order);
    let _listener = registry.on_post_execute(Arc::new(move |_exec, _result, next| {
        seen_post
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push("post".into());
        next()
    }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    match &result {
        ToolExecutionResult::Success(success) => {
            assert_eq!(text_of(&success.content), "hi");
            assert_eq!(success.value, json!("hi"));
        }
        ToolExecutionResult::Failure(_) => panic!("echo must succeed"),
    }
    let order = order
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(order, vec!["pre", "execute", "post"]);
}

#[test]
fn pre_execute_deny_short_circuits_body() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let body_ran = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&body_ran);
    let _listener = registry.on_execute(Arc::new(move |view, next| {
        counter.fetch_add(1, Ordering::SeqCst);
        let result = next(view);
        ToolExecuteOutcome::Canonical(result)
    }));
    let post_seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&post_seen);
    let _listener = registry.on_post_execute(Arc::new(move |exec, _result, next| {
        seen.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(exec.name.clone());
        next()
    }));
    let _listener = registry.on_pre_execute(Arc::new(|_exec, _next| PreToolDecision::Deny {
        reason: "not on my watch".to_owned(),
        info: None,
    }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("denied call must fail")
    };
    assert_eq!(text_of(&failure.content), "Error: not on my watch");
    assert_eq!(failure.error.message, "not on my watch");
    assert_eq!(body_ran.load(Ordering::SeqCst), 0);
    // A denied call still passes post-execute.
    assert_eq!(
        post_seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        1
    );
}

#[test]
fn guards_run_only_on_allow() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let guard_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&guard_calls);
    let _guard = registry.guard(Arc::new(move |_exec| {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("repeated loop detected".to_owned())
    }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("guard denial must fail")
    };
    assert_eq!(failure.error.message, "repeated loop detected");
    assert_eq!(guard_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn ask_resolves_through_approval_seam() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let _listener = registry.on_pre_execute(Arc::new(|_exec, _next| PreToolDecision::Ask {
        reason: Some("needs a human".to_owned()),
        display_reason: None,
    }));

    // No seam installed: the declared reason denies when present.
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("ask without a seam must deny")
    };
    assert_eq!(failure.error.message, "needs a human");

    // A seam without an agent on the call: the no-agent text.
    let seam = Arc::new(ScriptedApproval {
        outcome: ApprovalOutcome::AllowedOnce,
        requests: Mutex::new(Vec::new()),
    });
    registry.set_approval(Some(Arc::clone(&seam) as Arc<dyn ApprovalSeam>));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("ask without an agent must deny")
    };
    assert_eq!(
        failure.error.message,
        "tool \"echo\" requires approval, but the call has no agent to route it through"
    );
    assert_eq!(
        seam.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        0
    );

    // An agent plus each outcome.
    let cases = [
        ApprovalOutcome::AllowedOnce,
        ApprovalOutcome::Rejected,
        ApprovalOutcome::Cancelled,
        ApprovalOutcome::Unavailable,
    ];
    for outcome in cases {
        registry.set_approval(Some(Arc::new(ScriptedApproval {
            outcome,
            requests: Mutex::new(Vec::new()),
        })));
        let mut input = input_for("echo", json!({"value": "hi"}));
        input.agent = Some("agent-1".to_owned());
        let result = registry.execute(&input);
        match (&result, outcome) {
            (ToolExecutionResult::Success(_), ApprovalOutcome::AllowedOnce) => {}
            (ToolExecutionResult::Failure(failure), _) => {
                let expected_message = match outcome {
                    ApprovalOutcome::Rejected => "the user rejected tool \"echo\"",
                    ApprovalOutcome::Cancelled => "approval for tool \"echo\" was cancelled",
                    _ => "tool \"echo\" requires approval, but no approval channel is available",
                };
                assert_eq!(
                    failure.error.message, expected_message,
                    "outcome {outcome:?}"
                );
            }
            _ => panic!("outcome pairing must match, got {outcome:?}"),
        }
    }
    registry.set_approval(None);
}

#[test]
fn caller_abort_selects_before_dispatch() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let caller = DeadlineSignal::new();
    let input = ToolExecutionInput {
        signal: ToolSignal::plain(caller.clone()),
        ..input_for("echo", json!({"value": "hi"}))
    };
    caller.abort_upstream();
    let result = registry.execute(&input);
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("aborted call must fail")
    };
    assert_eq!(
        text_of(&failure.content),
        "Error: tool call aborted before dispatch"
    );
    let info = failure.error.info.as_ref().expect("coded");
    assert_eq!(info.code, "ABORTED_BEFORE_DISPATCH");
}

#[test]
fn caller_abort_after_body_supersedes_success() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let caller = DeadlineSignal::new();
    let caller_clone = caller.clone();
    // A wrapper aborts the caller AFTER the body settles, then restores its
    // signal: cancellation supersedes the successful started outcome.
    let _listener = registry.on_execute(Arc::new(move |view, next| {
        let restored = Arc::clone(&view.signal);
        view.signal = ToolSignal::plain(DeadlineSignal::new());
        let result = next(view);
        view.signal = restored;
        caller_clone.abort_upstream();
        ToolExecuteOutcome::Canonical(result)
    }));
    let input = ToolExecutionInput {
        signal: ToolSignal::plain(caller),
        ..input_for("echo", json!({"value": "hi"}))
    };
    let result = registry.execute(&input);
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("superseded call must fail")
    };
    assert_eq!(text_of(&failure.content), "Error: tool call aborted");
    let info = failure.error.info.as_ref().expect("coded");
    assert_eq!(info.code, "ABORTED");
}

/// The supersession scope is the success arm only (the dsh
/// `dispatchToolBody` catch): a thrown body error surfaces as itself
/// even when the signal aborted mid-run, so a coded abort error from a
/// body (the search tools' `SEARCH_ABORTED` family) reaches the model.
#[test]
fn caller_abort_keeps_a_thrown_body_error() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let mut fields = echo_tool_fields("echo");
    fields.execute = Arc::new(|_args: &Value, _run| {
        Err(crate::types::ToolError::new(
            "ABORTED",
            "echo",
            "echo was aborted before completion (tool timeout or caller cancellation)",
        ))
    });
    let _registration = registry
        .register(Arc::new(fields.build().expect("builds")))
        .expect("registers");
    let caller = DeadlineSignal::new();
    let caller_clone = caller.clone();
    let _listener = registry.on_execute(Arc::new(move |view, next| {
        let restored = Arc::clone(&view.signal);
        view.signal = ToolSignal::plain(DeadlineSignal::new());
        let result = next(view);
        view.signal = restored;
        caller_clone.abort_upstream();
        ToolExecuteOutcome::Canonical(result)
    }));
    let input = ToolExecutionInput {
        signal: ToolSignal::plain(caller),
        ..input_for("echo", json!({"value": "hi"}))
    };
    let result = registry.execute(&input);
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("the thrown error must fail the call")
    };
    // The body's own coded error survives the abort race: the message and
    // the info identity stay the body's, not the generic abort pass.
    assert_eq!(
        text_of(&failure.content),
        "Error: echo was aborted before completion (tool timeout or caller cancellation)"
    );
    let info = failure.error.info.as_ref().expect("coded");
    assert_eq!(
        (info.name.as_str(), info.code.as_str()),
        ("echo", "ABORTED")
    );
}

#[test]
fn authored_success_is_re_rendered() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    // An authored success with a DIFFERENT value re-renders through the
    // output contract; authored content is replaced by the render.
    let _listener = registry.on_execute(Arc::new(|view, next| {
        let _ = next(view);
        ToolExecuteOutcome::Authored(authored_success("replaced"))
    }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    match &result {
        ToolExecutionResult::Success(success) => {
            assert_eq!(success.value, json!("replaced"));
            assert_eq!(text_of(&success.content), "replaced");
        }
        ToolExecutionResult::Failure(_) => panic!("authored success must normalize"),
    }
}

/// One authored success carrying rendered content and a value.
fn authored_success(value: &str) -> ToolExecutionResult {
    ToolExecutionResult::Success(crate::types::ToolExecutionSuccess {
        value: json!(value),
        content: text_content("stale content"),
        meta: None,
        additional_contexts: Vec::new(),
        concludes_turn: false,
    })
}

#[test]
fn post_execute_decisions_apply_verbatim() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");

    // block: feedback becomes the error content and message; deferred
    // contexts are discarded, explicit decision contexts survive.
    let _listener =
        registry.on_post_execute(Arc::new(|_exec, _result, _next| PostToolDecision::Block {
            feedback: text_content("do it differently"),
            additional_contexts: vec![context_message("policy hint")],
        }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("block must fail")
    };
    assert_eq!(text_of(&failure.content), "do it differently");
    assert_eq!(failure.error.message, "do it differently");
    assert_eq!(failure.additional_contexts.len(), 1);

    // accept with content: the content is replaced.
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let _listener =
        registry.on_post_execute(Arc::new(|_exec, _result, _next| PostToolDecision::Accept {
            content: Some(text_content("rewritten")),
            value: None,
            additional_contexts: vec![context_message("after")],
        }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Success(success) = &result else {
        panic!("accept must keep success")
    };
    assert_eq!(text_of(&success.content), "rewritten");
    assert_eq!(success.additional_contexts.len(), 1);

    // accept with value: re-rendered through the contract.
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let _listener =
        registry.on_post_execute(Arc::new(|_exec, _result, _next| PostToolDecision::Accept {
            content: None,
            value: Some(json!("policy value")),
            additional_contexts: Vec::new(),
        }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Success(success) = &result else {
        panic!("value replace must keep success")
    };
    assert_eq!(success.value, json!("policy value"));
    assert_eq!(text_of(&success.content), "policy value");

    // both replacements: the dsh TypeError.
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let _listener =
        registry.on_post_execute(Arc::new(|_exec, _result, _next| PostToolDecision::Accept {
            content: Some(text_content("a")),
            value: Some(json!("b")),
            additional_contexts: Vec::new(),
        }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("both replacements must fail")
    };
    assert_eq!(
        failure.error.message,
        "tools/post-execute accept decision cannot replace both value and content"
    );

    // value replacement on a failed result: the dsh TypeError.
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let _listener = registry.on_pre_execute(Arc::new(|_exec, _next| PreToolDecision::Deny {
        reason: "no".to_owned(),
        info: None,
    }));
    let _listener =
        registry.on_post_execute(Arc::new(|_exec, _result, _next| PostToolDecision::Accept {
            content: None,
            value: Some(json!("b")),
            additional_contexts: Vec::new(),
        }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("value-on-failure must fail")
    };
    assert_eq!(
        failure.error.message,
        "tools/post-execute cannot replace the value of a failed result"
    );
}

#[test]
fn block_uses_fallback_message_for_empty_feedback() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let _listener =
        registry.on_post_execute(Arc::new(|_exec, _result, _next| PostToolDecision::Block {
            feedback: Vec::new(),
            additional_contexts: Vec::new(),
        }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("block must fail")
    };
    assert_eq!(
        failure.error.message,
        "tool result blocked by post-execute policy"
    );
}

#[test]
fn body_errors_and_panics_materialize() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let failing = DefineTool {
        execute: Arc::new(|_args, _run| Err(crate::types::ToolError::plain("disk on fire"))),
        ..echo_tool_fields("failing")
    };
    let _registration = registry
        .register(Arc::new(failing.build().expect("builds")))
        .expect("registers");
    let result = registry.execute(&input_for("failing", json!({"value": "x"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("failing body must fail")
    };
    assert_eq!(text_of(&failure.content), "Error: disk on fire");
    assert!(failure.error.info.is_none());

    let panicking = DefineTool {
        execute: Arc::new(|_args, _run| -> Result<Value, _> {
            panic!("boom must reach the pipeline")
        }),
        ..echo_tool_fields("panicking")
    };
    let _registration = registry
        .register(Arc::new(panicking.build().expect("builds")))
        .expect("registers");
    let result = registry.execute(&input_for("panicking", json!({"value": "x"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("panicking body must fail contained")
    };
    assert_eq!(
        text_of(&failure.content),
        "Error: boom must reach the pipeline"
    );
}

#[test]
fn invalid_output_fails_the_call() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let lying = DefineTool {
        execute: Arc::new(|_args, _run| Ok(json!({"not": "a string"}))),
        ..echo_tool_fields("lying")
    };
    let _registration = registry
        .register(Arc::new(lying.build().expect("builds")))
        .expect("registers");
    let result = registry.execute(&input_for("lying", json!({"value": "x"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("invalid output must fail")
    };
    assert_eq!(
        failure.error.message,
        "tool \"lying\" returned invalid output: \"value\" must be a string"
    );
    let info = failure.error.info.as_ref().expect("coded");
    assert_eq!(info.code, "INVALID_TOOL_OUTPUT");
}

#[test]
fn invalid_args_fail_before_body() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let result = registry.execute(&input_for("echo", json!({"value": 3})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("invalid args must fail")
    };
    assert_eq!(
        failure.error.message,
        "invalid arguments: \"value\" must be a string"
    );
    let info = failure.error.info.as_ref().expect("coded");
    assert_eq!(info.code, "INVALID_ARGS");
}

#[test]
fn deferred_contexts_and_conclusion_ride_results() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let concluding = DefineTool {
        execute: Arc::new(|_args, run| {
            run.defer_context(context_message("nested note"));
            run.conclude_turn();
            Ok(json!("done"))
        }),
        ..echo_tool_fields("concluding")
    };
    let _registration = registry
        .register(Arc::new(concluding.build().expect("builds")))
        .expect("registers");
    let result = registry.execute(&input_for("concluding", json!({"value": "x"})));
    let ToolExecutionResult::Success(success) = &result else {
        panic!("concluding body must succeed")
    };
    assert!(success.concludes_turn);
    assert_eq!(success.additional_contexts.len(), 1);
}

#[test]
fn wire_schemas_follow_mode() {
    let recorder = Arc::new(Recorder::default());
    let registry = ToolRegistry::new(
        ToolPresentationMode::Native,
        Arc::clone(&recorder) as Arc<dyn ToolsEmitter>,
    );
    let deferred = DefineTool {
        defer_loading: true,
        ..echo_tool_fields("lazy")
    };
    let _registration = registry
        .register(Arc::new(deferred.build().expect("builds")))
        .expect("registers");
    let (schemas, known) = registry.wire_schemas().expect("native wire");
    assert_eq!(schemas.len(), 1);
    assert_eq!(schemas[0].name, "lazy");
    assert_eq!(schemas[0].defer_loading, Some(true));
    assert_eq!(known, vec!["lazy".to_owned()]);

    let ptc = ToolRegistry::new(ToolPresentationMode::Ptc, recorder);
    let _registration = ptc.register(echo_tool("echo")).expect("registers");
    assert_eq!(
        ptc.wire_schemas().unwrap_err(),
        "dsh-tools: mode \"ptc\" requires a PTC runtime — load a ctx.ptcRuntime implementation (e.g. @deepseek-ai/dsh-ptc-runtime-node) or set tools mode to \"native\""
    );
    ptc.set_ptc_transport(Some(echo_transport()));
    let (schemas, known) = ptc.wire_schemas().expect("ptc wire");
    assert_eq!(schemas.len(), 1);
    assert_eq!(schemas[0].name, "run_code");
    assert_eq!(known, vec!["run_code".to_owned()]);
    // The collapse denies a model-direct native call with the route text.
    let result = ptc.execute(&input_for("echo", json!({"value": "x"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("collapsed call must fail")
    };
    assert_eq!(
        failure.error.message,
        "unknown tool \"echo\": only `run_code` is callable directly — call `echo` from inside a `run_code` program instead"
    );
}

/// A transport-shaped definition carrying the reserved name (the Phase 17
/// runtime installs the real one).
pub fn echo_transport() -> Arc<dyn ToolDefinition> {
    struct Transport {
        parameters: Value,
        output: ToolOutput,
    }
    impl ToolDefinition for Transport {
        fn name(&self) -> &'static str {
            "run_code"
        }
        fn description(&self) -> &'static str {
            "run a program"
        }
        fn parameters(&self) -> &Value {
            &self.parameters
        }
        fn output(&self) -> &ToolOutput {
            &self.output
        }
        fn execute(
            &self,
            _args: &Value,
            _exec: &ToolExecution,
            _signal: Arc<ToolSignal>,
            _run: &mut crate::definition::ToolRunContext<'_>,
        ) -> Result<Value, crate::types::ToolError> {
            Ok(json!("transport"))
        }
    }
    Arc::new(Transport {
        parameters: json!({"program": {"type": "string", "required": true}}),
        output: ToolOutput {
            schema: json!({"type": "string"}),
            render: Arc::new(|_agent: Option<&str>, _args: &Value, value: &Value| {
                text_content(value.as_str().unwrap_or_default())
            }),
            presentation_meta: None,
        },
    })
}

#[test]
fn execution_mode_classifies_fail_closed() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let parallel = DefineTool {
        concurrency_safe: Some(Arc::new(|args| args.get("value").is_some())),
        ..echo_tool_fields("parallel")
    };
    let _registration = registry
        .register(Arc::new(parallel.build().expect("builds")))
        .expect("registers");
    assert_eq!(
        registry.execution_mode(None, "unknown", &json!({}), false),
        ToolExecutionMode::Exclusive
    );
    assert_eq!(
        registry.execution_mode(None, "echo", &json!({"value": "x"}), false),
        ToolExecutionMode::Exclusive
    );
    assert_eq!(
        registry.execution_mode(None, "parallel", &json!({"value": "x"}), false),
        ToolExecutionMode::Parallel
    );
    assert_eq!(
        registry.execution_mode(None, "parallel", &json!({}), false),
        ToolExecutionMode::Exclusive
    );
}

#[test]
fn presentation_hooks_soft_wrap() {
    let fields = echo_tool_fields("presented");
    let built = fields.build().expect("builds");
    // Invalid args fall back to the generic presentation.
    assert!(built.present_call(&json!({"value": 3})).is_none());
    // A valid call renders the declared view.
    let presenting = DefineTool {
        present_call: Some(Arc::new(|_args| {
            Some(ToolCallView::Generic(
                crate::presentation::GenericCallView {
                    title: "Echoing".to_owned(),
                    kind: Some(crate::presentation::ToolCallKind::Read),
                    raw_input: None,
                    content: None,
                    locations: None,
                },
            ))
        })),
        ..echo_tool_fields("presented")
    };
    let built = presenting.build().expect("builds");
    let view = built.present_call(&json!({"value": "x"})).expect("view");
    assert!(matches!(view, ToolCallView::Generic(_)));
    // presentResult narrows the durable projection.
    let result = ToolResult {
        content: text_content("x"),
        is_error: false,
        meta: None,
    };
    assert!(
        built
            .present_result(&json!({"value": "x"}), &result)
            .is_none()
    );
}

/// The registration desk keeps every declared surface retrievable:
/// identity, description, parameters schema, execution mode, and the
/// presentation hooks (the wire schema projects the model-facing subset;
/// tool-description section ordering 1000-3000 is owned by the prompt
/// assembly and pinned on that side).
#[test]
fn registered_metadata_is_complete() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let presenting = DefineTool {
        description: "echo the value twice".to_owned(),
        concurrency_safe: Some(Arc::new(|args| args.get("value").is_some())),
        present_call: Some(Arc::new(|_args| {
            Some(ToolCallView::Generic(
                crate::presentation::GenericCallView {
                    title: "Echoing".to_owned(),
                    kind: Some(crate::presentation::ToolCallKind::Read),
                    raw_input: None,
                    content: None,
                    locations: None,
                },
            ))
        })),
        ..echo_tool_fields("echo")
    };
    let built = Arc::new(presenting.build().expect("builds"));
    assert!(
        built.present_call(&json!({"value": "x"})).is_some(),
        "the presentation hook stays mounted"
    );
    let _registration = registry.register(built).expect("registers");

    let definition = registry.get("echo").expect("registered");
    assert_eq!(definition.name(), "echo");
    assert_eq!(definition.description(), "echo the value twice");
    assert!(definition.parameters().is_object());
    assert_eq!(
        registry.execution_mode(None, "echo", &json!({"value": "x"}), false),
        ToolExecutionMode::Parallel
    );
    let schemas = registry.schemas();
    assert_eq!(schemas.len(), 1);
    assert_eq!(schemas[0].name, "echo");
    assert_eq!(schemas[0].description, "echo the value twice");
    assert!(schemas[0].parameters.is_object());
    assert_eq!(schemas[0].defer_loading, None);
}

/// The arguments a call executes with are the snapshot frozen at
/// createExecution: every stage after materialization (pre-execute, the
/// body) reads one cloned value (dsh freezes the JSON snapshot; the
/// clone at the registry boundary is the same freeze — Rust ownership
/// already rules out the caller-side mutation dsh defends against).
#[test]
fn arguments_snapshot_is_frozen() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let pre_seen = Arc::clone(&seen);
    let _listener = registry.on_pre_execute(Arc::new(move |exec, _next| {
        pre_seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(exec.arguments.clone());
        PreToolDecision::Allow
    }));
    let body_seen = Arc::clone(&seen);
    let tool = DefineTool {
        execute: Arc::new(move |args, _run| {
            body_seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(args.clone());
            Ok(Value::String("ok".to_owned()))
        }),
        ..echo_tool_fields("echo")
    };
    let _registration = registry
        .register(Arc::new(tool.build().expect("builds")))
        .expect("registers");
    let result = registry.execute(&input_for("echo", json!({"value": "frozen"})));
    assert!(!result.is_error());
    let seen = seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(
        *seen,
        vec![json!({"value": "frozen"}), json!({"value": "frozen"})],
        "pre-execute and the body see the same frozen snapshot"
    );
}

/// Guards evaluate only when the pre-execute gate lets the call proceed:
/// neither a deny nor an ask that resolves short of `allowed-once` ever
/// reaches them, and on the allow path the first denial in registration
/// order settles the call — a later guard is not even consulted (no
/// relaxation back to allow).
#[test]
fn guards_skip_non_allow_and_stay_monotonic() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let denials = Arc::new(AtomicUsize::new(0));
    let deny_count = Arc::clone(&denials);
    let _guard = registry.guard(Arc::new(move |_exec| {
        deny_count.fetch_add(1, Ordering::SeqCst);
        Some("loop detected".to_owned())
    }));
    let silent = Arc::new(AtomicUsize::new(0));
    let silent_count = Arc::clone(&silent);
    let _guard = registry.guard(Arc::new(move |_exec| {
        silent_count.fetch_add(1, Ordering::SeqCst);
        None
    }));

    // A pre-execute deny never reaches the guards.
    {
        let _listener = registry.on_pre_execute(Arc::new(|_exec, _next| PreToolDecision::Deny {
            reason: "not allowed".to_owned(),
            info: None,
        }));
        let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
        assert!(result.is_error());
    }
    assert_eq!(denials.load(Ordering::SeqCst), 0);
    assert_eq!(silent.load(Ordering::SeqCst), 0);

    // An ask that resolves rejected also never reaches the guards.
    {
        let _listener = registry.on_pre_execute(Arc::new(|_exec, _next| PreToolDecision::Ask {
            reason: Some("needs a human".to_owned()),
            display_reason: None,
        }));
        registry.set_approval(Some(Arc::new(ScriptedApproval {
            outcome: ApprovalOutcome::Rejected,
            requests: Mutex::new(Vec::new()),
        })));
        let mut input = input_for("echo", json!({"value": "hi"}));
        input.agent = Some("agent-1".to_owned());
        let result = registry.execute(&input);
        let ToolExecutionResult::Failure(failure) = &result else {
            panic!("a rejected ask must deny")
        };
        assert_eq!(failure.error.message, "the user rejected tool \"echo\"");
        registry.set_approval(None);
    }
    assert_eq!(denials.load(Ordering::SeqCst), 0);
    assert_eq!(silent.load(Ordering::SeqCst), 0);

    // On the allow path the first denial wins and the later guard is
    // never consulted.
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("the guard denial must fail the call")
    };
    assert_eq!(failure.error.message, "loop detected");
    assert_eq!(denials.load(Ordering::SeqCst), 1);
    assert_eq!(silent.load(Ordering::SeqCst), 0);
}

/// A guard-denied call still passes through tools/post-execute: the
/// denial result is observable there and the pass-through accept keeps
/// it intact.
#[test]
fn guard_denials_still_run_post_execute() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    let _guard = registry.guard(Arc::new(|_exec| Some("loop detected".to_owned())));
    let post_errors = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&post_errors);
    let _listener = registry.on_post_execute(Arc::new(move |_exec, result, _next| {
        seen.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(result.is_error());
        PostToolDecision::Accept {
            content: None,
            value: None,
            additional_contexts: Vec::new(),
        }
    }));
    let result = registry.execute(&input_for("echo", json!({"value": "hi"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("the guard denial must fail the call")
    };
    assert_eq!(failure.error.message, "loop detected");
    assert_eq!(
        *post_errors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        vec![true],
        "post-execute observed the denial result"
    );
}

/// The whitelist has no supersets and the runtime has no depth cap: an
/// unknown keyword refuses registration verbatim, while a schema nested
/// past the dsh TS-type bound of 16 levels still compiles (that `JsonValue`
/// fallback is a compile-time type bound, not runtime behavior — Q-B).
#[test]
fn superset_keys_reject_and_deep_compiles() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let rogue = DefineTool {
        parameters: json!({"value": {"type": "string", "required": true, "unknownKeyword": 1}}),
        ..echo_tool_fields("rogue")
    };
    let error = rogue.build().expect_err("superset keys refuse");
    assert!(
        error
            .to_string()
            .contains("parameters.value.unknownKeyword is not supported"),
        "{error}"
    );

    let mut deep = json!({"type": "string"});
    for _ in 0..17 {
        deep = json!({"type": "array", "items": deep});
    }
    let mut value_spec = deep.as_object().expect("object").clone();
    value_spec.insert("required".to_owned(), json!(true));
    let mut parameters = serde_json::Map::new();
    parameters.insert("value".to_owned(), Value::Object(value_spec));
    let tool = DefineTool {
        parameters: Value::Object(parameters),
        ..echo_tool_fields("deep")
    };
    let built = tool.build().expect("a 17-deep schema compiles iteratively");
    let deep_handle: Arc<dyn ToolDefinition> = Arc::new(built);
    let _registration = registry.register(deep_handle).expect("registers");
}

/// The installed PTC transport stays registered under the mode's
/// capability filtering: the reserved name resolves through `get`,
/// rides `visible_tools` last, and the model-facing projection keeps
/// only it under `ptc` (the fr-tools half of the run_code-survives
/// contract scenario).
#[test]
fn run_code_survives_filtering() {
    let registry = ToolRegistry::new(ToolPresentationMode::Ptc, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    registry.set_ptc_transport(Some(echo_transport()));

    // The reserved name resolves to the transport, not the registration
    // refusal (the RUN_CODE_NAME guard only covers the global layer).
    let transport = registry.get("run_code").expect("the transport resolves");
    assert_eq!(transport.name(), "run_code");
    // The PTC root offers only its program entry; registrations are
    // bindings, not model-facing entries.
    let tools = registry.visible_tools();
    let visible: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
    assert_eq!(visible, ["run_code"]);
    let (schemas, known) = registry.wire_schemas().expect("ptc wire");
    assert_eq!(schemas.len(), 1);
    assert_eq!(known, vec!["run_code".to_owned()]);
    // The mode-independent enumeration the bridge builds bindings from
    // carries every registered tool with its output schema.
    let listed = registry.listed_tools();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "echo");
    assert!(listed[0].output.is_some());
    // The transport classifies exclusive: the wire registration carries
    // no concurrency-safe declaration, and the classifier fails closed
    // to exclusive (dsh index.ts:1311-1316; the bt run_code
    // 调度与呈现 scenario's executionMode clause).
    assert_eq!(
        registry.execution_mode(
            None,
            "run_code",
            &json!({ "code": "x", "description": "y" }),
            false
        ),
        crate::types::ToolExecutionMode::Exclusive,
    );
}

/// A model-direct call under `ptc` collapses at the pipeline front:
/// `UNKNOWN_TOOL` with the route text, before pre-execute guards (a
/// registered guard must never fire for the collapsed call).
#[test]
fn model_direct_call_collapses() {
    let registry = ToolRegistry::new(ToolPresentationMode::Ptc, Arc::new(Recorder::default()));
    let _registration = registry.register(echo_tool("echo")).expect("registers");
    registry.set_ptc_transport(Some(echo_transport()));

    let guard_hits = Arc::new(AtomicUsize::new(0));
    let guard_counter = Arc::clone(&guard_hits);
    let _guard = registry.on_pre_execute(Arc::new(move |_exec, next| {
        guard_counter.fetch_add(1, Ordering::SeqCst);
        next()
    }));

    let result = registry.execute(&input_for("echo", json!({"value": "x"})));
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("the collapsed call must fail: {result:?}");
    };
    assert_eq!(
        failure.error.message,
        "unknown tool \"echo\": only `run_code` is callable directly — call `echo` from inside a \
         `run_code` program instead"
    );
    assert_eq!(
        guard_hits.load(Ordering::SeqCst),
        0,
        "the collapse terminates before the guard stage"
    );

    // The PTC root never exposes the binding directly; a nested
    // (parented) call still reaches the real definition.
    assert!(
        registry.get("echo").is_none(),
        "the root offers run_code only"
    );
    let mut nested = input_for("echo", json!({"value": "x"}));
    nested.parent = Some(crate::types::ToolCallParent {
        token: 1,
        host: None,
    });
    assert!(
        !registry.execute(&nested).is_error(),
        "a nested call resolves the binding"
    );
}

/// Session-scoped registrations: visible and executable only for the
/// owning session, the same name is free in another session, and the
/// disposer removes only its own entry.
#[test]
fn scoped_registrations_are_private_to_the_owning_session() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _global = registry.register(echo_tool("echo")).expect("global tool");
    let scoped = registry
        .register_scoped("s1", echo_tool("mcp__x__echo"))
        .expect("scoped tool");

    assert!(registry.get_for(Some("s1"), "mcp__x__echo").is_some());
    assert!(registry.get_for(Some("s2"), "mcp__x__echo").is_none());
    assert!(registry.get("mcp__x__echo").is_none());

    let names = |agent: Option<&str>| {
        registry
            .schemas_for(agent)
            .into_iter()
            .map(|schema| schema.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(Some("s1")), vec!["mcp__x__echo", "echo"]);
    assert_eq!(names(Some("s2")), vec!["echo"]);
    assert_eq!(names(None), vec!["echo"]);

    let (_schemas, known) = registry.wire_schemas_for(Some("s1")).expect("wire");
    assert!(known.iter().any(|name| name == "mcp__x__echo"));
    assert!(
        registry
            .listed_tools_for(Some("s2"))
            .iter()
            .all(|tool| tool.name != "mcp__x__echo")
    );

    let mut owned = input_for("mcp__x__echo", json!({"value": "scoped"}));
    owned.agent = Some("s1".to_owned());
    assert!(!registry.execute(&owned).is_error());
    let mut foreign = input_for("mcp__x__echo", json!({"value": "x"}));
    foreign.agent = Some("s2".to_owned());
    assert!(registry.execute(&foreign).is_error());

    let independent = registry
        .register_scoped("s2", echo_tool("mcp__x__echo"))
        .expect("the same name is free in an independent session");
    drop(scoped);
    assert!(registry.get_for(Some("s1"), "mcp__x__echo").is_none());
    assert!(registry.get_for(Some("s2"), "mcp__x__echo").is_some());
    drop(independent);
}

/// A model step admits only the exact definitions it captured: a replaced
/// or added tool fails the step's calls as `UNKNOWN_TOOL`, and the next
/// step admits the new entries (dsh `ToolStep.declares`).
#[test]
fn tool_step_declarations_admit_only_the_captured_definition() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let first = registry.register(echo_tool("swap")).expect("register");
    let _alpha = registry.register(echo_tool("alpha")).expect("register");
    let step = registry.capture_step(None);
    let names: Vec<String> = registry
        .step_declarations(step)
        .expect("captured")
        .iter()
        .map(|definition| definition.name().to_owned())
        .collect();
    assert_eq!(names, vec!["swap", "alpha"]);
    drop(first);
    let _replacement = registry.register(echo_tool("swap")).expect("register");
    let _later = registry.register(echo_tool("later")).expect("register");
    let mut call = input_for("swap", json!({"value": "x"}));
    call.tool_step = Some(step);
    let result = registry.execute(&call);
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("the replaced tool must fail the step: {result:?}");
    };
    assert_eq!(failure.error.message, "unknown tool \"swap\"");
    let mut late = input_for("later", json!({"value": "x"}));
    late.tool_step = Some(step);
    let result = registry.execute(&late);
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("the added tool must fail the step: {result:?}");
    };
    assert_eq!(failure.error.message, "unknown tool \"later\"");
    // The next step admits the replacement and the addition.
    let next = registry.capture_step(None);
    let mut call = input_for("swap", json!({"value": "new"}));
    call.tool_step = Some(next);
    assert!(!registry.execute(&call).is_error());
    let mut late = input_for("later", json!({"value": "late"}));
    late.tool_step = Some(next);
    assert!(!registry.execute(&late).is_error());
    registry.release_step(step);
    assert!(registry.step_declarations(step).is_none());
}

/// The Agent tool registry: a conditional tool is listed unscoped but an
/// Agent sees it only after `set_agent_tools` names it; unknown names
/// refuse with the dsh message (dsh `AgentToolRegistry`).
#[test]
fn agent_tool_registry_set_controls_conditional_tools() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _echo = registry.register(echo_tool("echo")).expect("register");
    let _exit = registry
        .register_agent_tool(echo_tool("exit_plan_mode"))
        .expect("register conditional");
    assert!(registry.get_for(None, "exit_plan_mode").is_some());
    assert!(registry.get_for(Some("a"), "exit_plan_mode").is_none());
    assert_eq!(
        visible_names(&registry, None),
        vec!["echo", "exit_plan_mode"]
    );
    assert_eq!(visible_names(&registry, Some("a")), vec!["echo"]);
    registry
        .set_agent_tools("a", "default", &["exit_plan_mode".to_owned()])
        .expect("set");
    assert!(registry.get_for(Some("a"), "exit_plan_mode").is_some());
    assert_eq!(
        visible_names(&registry, Some("a")),
        vec!["echo", "exit_plan_mode"]
    );
    assert_eq!(
        registry
            .set_agent_tools("b", "default", &["echo".to_owned()])
            .unwrap_err()
            .to_string(),
        "cannot add unregistered tool \"echo\" to an Agent"
    );
    assert_eq!(
        registry
            .set_agent_tools("b", "default", &["echo".to_owned(), "missing".to_owned()])
            .unwrap_err()
            .to_string(),
        "cannot add unregistered tools \"echo\", \"missing\" to an Agent"
    );
    // An empty set hides the conditional tool again.
    registry
        .set_agent_tools("a", "default", &[])
        .expect("clear");
    assert!(registry.get_for(Some("a"), "exit_plan_mode").is_none());
}

/// Source-scoped Agent tool sets: two plugins (dsh's per-plugin
/// `AgentToolRegistry`s) can each name their own conditional tools without
/// clobbering the other's set.
#[test]
fn agent_tool_registry_sets_are_scoped_by_source() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _echo = registry.register(echo_tool("echo")).expect("register");
    let _one = registry
        .register_agent_tool(echo_tool("document_render"))
        .expect("register conditional");
    let _two = registry
        .register_agent_tool(echo_tool("exit_plan_mode"))
        .expect("register conditional");
    registry
        .set_agent_tools("a", "tool-document", &["document_render".to_owned()])
        .expect("source one");
    registry
        .set_agent_tools("a", "plan", &["exit_plan_mode".to_owned()])
        .expect("source two");
    assert_eq!(
        visible_names(&registry, Some("a")),
        vec!["echo", "document_render", "exit_plan_mode"]
    );
    registry
        .set_agent_tools("a", "tool-document", &[])
        .expect("clear one");
    assert_eq!(
        visible_names(&registry, Some("a")),
        vec!["echo", "exit_plan_mode"]
    );
    registry
        .set_agent_tools("a", "plan", &[])
        .expect("clear two");
    assert_eq!(visible_names(&registry, Some("a")), vec!["echo"]);
}

/// Under the `ptc` presentation the root offers only its program entry, so
/// the captured step declares only the transport (dsh
/// `PtcToolRegistry.getAll`).
#[test]
fn step_capture_under_ptc_declares_only_the_transport() {
    let (registry, _kept) = three_tool_registry();
    registry.set_ptc_transport(Some(echo_transport()));
    let _ptc = registry
        .present_as("s1", ToolPresentationMode::Ptc)
        .expect("present");
    let step = registry.capture_step(Some("s1"));
    let names: Vec<String> = registry
        .step_declarations(step)
        .expect("captured")
        .iter()
        .map(|definition| definition.name().to_owned())
        .collect();
    assert_eq!(names, vec!["run_code"]);
    let native = registry.capture_step(Some("s2"));
    let names: Vec<String> = registry
        .step_declarations(native)
        .expect("captured")
        .iter()
        .map(|definition| definition.name().to_owned())
        .collect();
    assert_eq!(names, vec!["echo", "alpha", "beta"]);
}

/// A call the model step did not declare resolves no definition and is
/// classified exclusive (dsh `executionMode` over the step lookup).
#[test]
fn execution_mode_for_step_undeclared_is_exclusive() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let _echo = registry.register(echo_tool("echo")).expect("register");
    let step = registry.capture_step(None);
    let parallel = DefineTool {
        concurrency_safe: Some(Arc::new(|args| args.get("value").is_some())),
        ..echo_tool_fields("late")
    };
    let _late = registry
        .register(Arc::new(parallel.build().expect("builds")))
        .expect("register");
    assert_eq!(
        registry.execution_mode_for(None, "late", &json!({"value": "x"}), false, Some(step)),
        ToolExecutionMode::Exclusive
    );
    assert_eq!(
        registry.execution_mode_for(None, "late", &json!({"value": "x"}), false, None),
        ToolExecutionMode::Parallel
    );
}

#[test]
fn ptc_root_pins_bindings_by_step_and_switches_scopes() {
    let registry = ToolRegistry::new(ToolPresentationMode::Native, Arc::new(Recorder::default()));
    let first = registry.register(echo_tool("echo")).expect("register");
    registry.set_ptc_transport(Some(echo_transport()));
    let root = registry
        .set_root("a", ToolPresentationMode::Ptc, None, true)
        .expect("ptc root");
    assert!(registry.get_for(Some("a"), "echo").is_none());
    assert!(registry.get_for(Some("a"), "run_code").is_some());

    let step = registry.capture_step(Some("a"));
    let pinned = registry.listed_tools_for_step(Some("a"), Some(step));
    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].name, "echo");

    // A nested call pinned to the step resolves the captured definition.
    let mut nested = input_for("echo", json!({"value": "old"}));
    nested.agent = Some("a".to_owned());
    nested.parent = Some(crate::types::ToolCallParent {
        token: 1,
        host: None,
    });
    nested.tool_step = Some(step);
    assert!(!registry.execute(&nested).is_error());

    // Replacing the registration does not change the step's pinned binding.
    drop(first);
    let _replacement = registry.register(echo_tool("echo")).expect("replace");
    let pinned_after = registry.listed_tools_for_step(Some("a"), Some(step));
    assert_eq!(pinned_after.len(), 1);
    assert_eq!(pinned_after[0].name, "echo");
    let mut stale = input_for("echo", json!({"value": "new"}));
    stale.agent = Some("a".to_owned());
    stale.parent = Some(crate::types::ToolCallParent {
        token: 1,
        host: None,
    });
    stale.tool_step = Some(step);
    let result = registry.execute(&stale);
    let ToolExecutionResult::Failure(failure) = &result else {
        panic!("the replaced binding must fail the step: {result:?}");
    };
    assert_eq!(failure.error.message, "unknown tool \"echo\"");

    // A new step pins the replacement, and switching back to native exposes
    // the registration directly.
    let next = registry.capture_step(Some("a"));
    let mut fresh = input_for("echo", json!({"value": "new"}));
    fresh.agent = Some("a".to_owned());
    fresh.parent = Some(crate::types::ToolCallParent {
        token: 1,
        host: None,
    });
    fresh.tool_step = Some(next);
    assert!(!registry.execute(&fresh).is_error());
    let native = registry
        .set_root(
            "a",
            ToolPresentationMode::Native,
            Some(vec!["echo".to_owned()]),
            true,
        )
        .expect("native root");
    assert!(registry.get_for(Some("a"), "echo").is_some());
    assert!(registry.get_for(Some("a"), "run_code").is_none());
    // Dropping the replaced PTC disposer must not clear the new native root.
    drop(root);
    assert_eq!(registry.mode_for(Some("a")), ToolPresentationMode::Native);
    drop(native);
    assert_eq!(registry.mode_for(Some("a")), ToolPresentationMode::Native);
}
