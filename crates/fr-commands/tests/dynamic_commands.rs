// Rust guideline compliant 2026-12-23
//! Generic endpoint-backed dynamic command tests.

use std::sync::Mutex;

use serde_json::{Value, json};

use fr_commands::execute::Executor;
use fr_commands::service;
use fr_commands::types::{CommandDefinition, CommandHost, CommandResult};

#[derive(Debug, Default)]
struct FakeHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    appends: Mutex<Vec<(String, String, Value)>>,
    emits: Mutex<Vec<(String, Value)>>,
    caller: Mutex<Option<u64>>,
    alive: Mutex<Option<bool>>,
    endpoint_result: Mutex<Option<Value>>,
}

impl CommandHost for FakeHost {
    fn append(&self, session: &str, event_type: &str, data: Value) -> Result<(), String> {
        self.appends.lock().expect("appends").push((
            session.to_owned(),
            event_type.to_owned(),
            data,
        ));
        Ok(())
    }

    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let payload: Value = serde_json::from_slice(payload).map_err(|error| error.to_string())?;
        self.calls
            .lock()
            .expect("calls")
            .push((service.to_owned(), method, payload.clone()));
        if service == fr_wire::services::attachments::SERVICE_NAME
            && method == fr_wire::services::attachments::METHOD_SAVE_IMAGES
        {
            let count = payload["images"].as_array().map_or(0, Vec::len);
            let refs: Vec<Value> = (0..count)
                .map(|index| json!({ "id": format!("a{index}"), "mediaType": "image/png" }))
                .collect();
            return serde_json::to_vec(&json!({ "refs": refs })).map_err(|error| error.to_string());
        }
        let result = self
            .endpoint_result
            .lock()
            .expect("endpoint_result")
            .clone()
            .unwrap_or_else(|| json!({ "kind": "success", "text": "dynamic ok" }));
        serde_json::to_vec(&result).map_err(|error| error.to_string())
    }

    fn emit(&self, event: &str, payload: &Value) {
        self.emits
            .lock()
            .expect("emits")
            .push((event.to_owned(), payload.clone()));
    }

    fn caller_activation(&self) -> Option<u64> {
        *self.caller.lock().expect("caller")
    }

    fn activation_alive(&self, _activation: u64) -> Option<bool> {
        *self.alive.lock().expect("alive")
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "tests construct inline json! payloads for each table row"
)]
fn call(
    executor: &Executor,
    host: &FakeHost,
    method: u32,
    payload: Value,
) -> Result<Value, String> {
    let bytes = service::serve(
        executor,
        host,
        method,
        &serde_json::to_vec(&payload).expect("payload"),
    )?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn register_payload(name: &str) -> Value {
    json!({
        "name": name,
        "description": "Dynamic test command",
        "hint": "<arg>",
        "endpoint": { "service": "test-provider", "method": 7 },
    })
}

#[test]
fn register_list_execute_and_unregister_dynamic_command() {
    let host = FakeHost::default();
    let executor = Executor::new(true);
    let reply = call(
        &executor,
        &host,
        service::METHOD_REGISTER,
        register_payload("alpha"),
    )
    .expect("register");
    let token = reply["token"].as_u64().expect("token");
    assert!(
        host.emits
            .lock()
            .expect("emits")
            .iter()
            .any(|(event, _)| event == "commands/change")
    );

    let listed = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s1" }),
    )
    .expect("list");
    assert_eq!(listed["commands"][0]["name"], json!("alpha"));
    assert_eq!(
        listed["commands"][0]["description"],
        json!("Dynamic test command")
    );
    assert_eq!(listed["commands"][0]["hint"], json!("<arg>"));

    let executed = call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({ "agent": "s1", "rawInput": "/alpha hello world" }),
    )
    .expect("execute");
    assert_eq!(executed["matched"], json!(true));
    assert_eq!(executed["result"]["kind"], json!("success"));
    assert_eq!(executed["result"]["text"], json!("dynamic ok"));
    let calls = host.calls.lock().expect("calls").clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "test-provider");
    assert_eq!(calls[0].1, 7);
    assert_eq!(
        calls[0].2,
        json!({ "agent": "s1", "name": "alpha", "rawInput": " hello world" })
    );
    let appends = host.appends.lock().expect("appends").clone();
    assert_eq!(appends[0].1, "command/run");
    assert_eq!(appends[0].2["args"], json!(" hello world"));
    assert_eq!(appends[1].1, "command/done");
    assert_eq!(appends[1].2["kind"], json!("success"));
    assert!(
        host.emits
            .lock()
            .expect("emits")
            .iter()
            .any(
                |(event, payload)| event == "command/executed" && payload["name"] == json!("alpha")
            )
    );

    let removed = call(
        &executor,
        &host,
        service::METHOD_UNREGISTER,
        json!({ "token": token }),
    )
    .expect("unregister");
    assert_eq!(removed["removed"], json!(true));
    let listed = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s1" }),
    )
    .expect("list after unregister");
    assert_eq!(listed["commands"], json!([]));
    let unmatched = call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({ "agent": "s1", "rawInput": "/alpha" }),
    )
    .expect("unmatched");
    assert_eq!(unmatched["matched"], json!(false));
}

#[test]
fn dead_owner_registration_is_pruned_lazily() {
    let host = FakeHost::default();
    *host.caller.lock().expect("caller") = Some(42);
    *host.alive.lock().expect("alive") = Some(true);
    let executor = Executor::new(true);
    call(
        &executor,
        &host,
        service::METHOD_REGISTER,
        register_payload("alpha"),
    )
    .expect("register");
    *host.alive.lock().expect("alive") = Some(false);
    let listed = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s1" }),
    )
    .expect("list");
    assert_eq!(listed["commands"], json!([]));
    let unmatched = call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({ "agent": "s1", "rawInput": "/alpha" }),
    )
    .expect("unmatched");
    assert_eq!(unmatched["matched"], json!(false));
}

#[test]
fn endpoint_error_becomes_a_command_result_not_a_transport_throw() {
    let host = FakeHost::default();
    *host.endpoint_result.lock().expect("endpoint_result") =
        Some(json!({ "kind": "error", "text": "/alpha refused" }));
    let executor = Executor::new(true);
    call(
        &executor,
        &host,
        service::METHOD_REGISTER,
        register_payload("alpha"),
    )
    .expect("register");
    let executed = call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({ "agent": "s1", "rawInput": "/alpha" }),
    )
    .expect("execute");
    assert_eq!(executed["matched"], json!(true));
    assert_eq!(executed["result"]["kind"], json!("error"));
    assert_eq!(executed["result"]["text"], json!("/alpha refused"));
}

#[test]
fn dynamic_duplicate_registration_is_refused_and_rejected_attachments_settle() {
    let host = FakeHost::default();
    let executor = Executor::new(true);
    call(
        &executor,
        &host,
        service::METHOD_REGISTER,
        register_payload("alpha"),
    )
    .expect("register");
    let duplicate = call(
        &executor,
        &host,
        service::METHOD_REGISTER,
        register_payload("alpha"),
    )
    .expect_err("duplicate refused");
    assert!(duplicate.contains("already registered"), "{duplicate}");
    let executed = call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({
            "agent": "s1",
            "rawInput": "/alpha",
            "attachments": [{ "type": "text", "text": "x" }],
        }),
    )
    .expect("execute");
    assert_eq!(executed["result"]["kind"], json!("error"));
    assert_eq!(
        executed["result"]["text"],
        json!("/alpha does not accept attachments")
    );
    let calls = host.calls.lock().expect("calls").len();
    assert_eq!(
        calls, 0,
        "attachment refusal happens before the endpoint call"
    );
}

#[test]
fn scoped_dynamic_command_shadows_the_global_in_list_and_execute() {
    let host = FakeHost::default();
    let executor = Executor::new(true);
    let mut global = register_payload("shared");
    global["description"] = json!("global shared");
    global["endpoint"]["method"] = json!(7);
    let mut scoped = register_payload("shared");
    scoped["description"] = json!("scoped shared");
    scoped["agent"] = json!("s1");
    scoped["endpoint"]["method"] = json!(8);
    call(&executor, &host, service::METHOD_REGISTER, global).expect("global");
    call(&executor, &host, service::METHOD_REGISTER, scoped).expect("scoped");
    let listed = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s1" }),
    )
    .expect("list");
    assert_eq!(listed["commands"][0]["description"], json!("scoped shared"));
    let listed_other = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s2" }),
    )
    .expect("list other");
    assert_eq!(
        listed_other["commands"][0]["description"],
        json!("global shared")
    );
    call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({ "agent": "s1", "rawInput": "/shared" }),
    )
    .expect("execute scoped");
    let calls = host.calls.lock().expect("calls").clone();
    assert_eq!(calls[0].1, 8, "the scoped endpoint wins for s1");
    call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({ "agent": "s2", "rawInput": "/shared" }),
    )
    .expect("execute global");
    let calls = host.calls.lock().expect("calls").clone();
    assert_eq!(calls[1].1, 7, "the global endpoint serves s2");
}

fn static_definition(
    name: &str,
    description: &str,
    handler: impl Fn(&fr_commands::types::Invocation<'_>) -> Result<CommandResult, String>
    + Send
    + Sync
    + 'static,
) -> CommandDefinition {
    CommandDefinition {
        definition_id: None,
        name: name.to_owned(),
        description: description.to_owned(),
        hint: None,
        attachments: false,
        record_input: true,
        handler: std::sync::Arc::new(handler),
    }
}

#[test]
fn scoped_dynamic_cannot_shadow_a_static_global_command() {
    let host = FakeHost::default();
    let mut executor = Executor::new(true);
    executor
        .registry_mut()
        .register_global(static_definition("alpha", "static alpha", |_| {
            Ok(CommandResult::success("static"))
        }))
        .expect("register static");
    let mut scoped = register_payload("alpha");
    scoped["agent"] = json!("s1");
    let error = call(&executor, &host, service::METHOD_REGISTER, scoped)
        .expect_err("scoped dynamic over static global refused");
    assert!(error.contains("already registered"), "{error}");
    let listed = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s1" }),
    )
    .expect("list");
    assert_eq!(listed["commands"][0]["description"], json!("static alpha"));
}

#[test]
fn static_scoped_command_wins_over_dynamic_global_in_list_and_execute() {
    let host = FakeHost::default();
    let mut executor = Executor::new(true);
    executor
        .registry_mut()
        .register_scoped(
            "s1",
            static_definition("shared", "static scoped", |_| {
                Ok(CommandResult::success("static"))
            }),
        )
        .expect("register static scoped");
    let mut dynamic = register_payload("shared");
    dynamic["description"] = json!("dynamic global");
    call(&executor, &host, service::METHOD_REGISTER, dynamic).expect("dynamic global");
    let listed = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s1" }),
    )
    .expect("list s1");
    assert_eq!(listed["commands"][0]["description"], json!("static scoped"));
    let listed_other = call(
        &executor,
        &host,
        service::METHOD_LIST,
        json!({ "agent": "s2" }),
    )
    .expect("list s2");
    assert_eq!(
        listed_other["commands"][0]["description"],
        json!("dynamic global")
    );
    let executed = call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({ "agent": "s1", "rawInput": "/shared" }),
    )
    .expect("execute");
    assert_eq!(executed["result"]["text"], json!("static"));
    assert!(host.calls.lock().expect("calls").is_empty());
}

#[test]
fn dynamic_command_receives_admitted_attachment_blocks() {
    let host = FakeHost::default();
    let executor = Executor::new(true);
    let mut payload = register_payload("vision");
    payload["attachments"] = json!(true);
    call(&executor, &host, service::METHOD_REGISTER, payload).expect("register");
    let executed = call(
        &executor,
        &host,
        service::METHOD_EXECUTE,
        json!({
            "agent": "s1",
            "rawInput": "/vision inspect",
            "attachments": [{ "type": "image", "data": "AA", "mediaType": "image/png" }],
        }),
    )
    .expect("execute");
    assert_eq!(executed["matched"], json!(true));
    assert_eq!(executed["result"]["kind"], json!("success"));
    let calls = host.calls.lock().expect("calls").clone();
    assert_eq!(calls.len(), 2, "attachment admission then the endpoint");
    assert_eq!(
        calls[0].1,
        fr_wire::services::attachments::METHOD_SAVE_IMAGES
    );
    assert_eq!(calls[1].0, "test-provider");
    assert_eq!(
        calls[1].2["attachments"],
        json!([{ "type": "image", "attachment": { "id": "a0", "mediaType": "image/png" } }])
    );
}
