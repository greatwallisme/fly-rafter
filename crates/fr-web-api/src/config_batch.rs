// Rust guideline compliant 2026-11-25
//! The W3-b configuration-batch adapters (appendix v3 §11.3 rows
//! 412-420): three unary namespaces forwarded to their domain services.
//!
//! - `credentials` — the batch masked reads and the writes.
//! - `llm` — the provider directory and the draft discovery.
//! - `agentPresets` — the roster, the document, and the selection.
//! - `models` — the deployment model catalog and default-model initialization
//!   (dsh 0.4 moved both out of the `session` namespace).
//!
//! The dsh controllers add payload validation and the refusal mapping; the
//! services carry the business logic — this adapter is the same forwarder
//! shape the settings adapter rides, with the dsh verbatim texts.

use fr_wire::services::{
    agent_presets as presets_wire, credentials as credentials_wire, llm as llm_wire,
};
use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// The credential reference grammar (the dsh `credentialRefSchema`
/// verbatim; fr-credentials `is_credential_ref_name` is the same rule).
fn is_credential_ref_name(value: &str) -> bool {
    let mut characters = value.chars();
    match characters.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// The fan-out bound on one remote `describe` batch (the dsh
/// `MAX_DESCRIBE_REFS`).
const MAX_DESCRIBE_REFS: usize = 64;

/// Validates one batch describe payload (the dsh `describeRequestSchema`):
/// `refs` is an array of at most 64 grammar-valid reference names.
fn validate_refs(args: &Value) -> Result<Vec<String>, RpcError> {
    let bad = || {
        RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            "invalid payload for credentials.describe",
            json!({}),
        )
    };
    let Some(rows) = args.get("refs").and_then(Value::as_array) else {
        return Err(bad());
    };
    if rows.len() > MAX_DESCRIBE_REFS {
        return Err(bad());
    }
    let mut refs = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(text) = row.as_str() else {
            return Err(bad());
        };
        if !is_credential_ref_name(text) {
            return Err(bad());
        }
        refs.push(text.to_owned());
    }
    Ok(refs)
}

/// Validates one reference write payload (the dsh `setRequestSchema` /
/// `unsetRequestSchema`): the grammar-valid ref, the non-empty value.
fn validate_write(
    args: &Value,
    method: &str,
    needs_value: bool,
) -> Result<(String, String), RpcError> {
    let bad = || {
        RpcError::new(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            format!("invalid payload for credentials.{method}"),
            json!({}),
        )
    };
    let reference = args
        .get("ref")
        .and_then(Value::as_str)
        .filter(|text| is_credential_ref_name(text))
        .ok_or_else(bad)?;
    let value = if needs_value {
        args.get("value")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .ok_or_else(bad)?
            .to_owned()
    } else {
        String::new()
    };
    Ok((reference.to_owned(), value))
}

/// The `credentials` namespace: describe/set/unset (the dsh
/// `CredentialsController`; the masked facts never carry a value back).
pub fn credentials_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    let outcome = match method {
        "describe" => {
            let refs = match validate_refs(args) {
                Ok(refs) => refs,
                Err(error) => return Some(RpcResult::failure(error)),
            };
            // The batch projects one masked view per reference (the dsh
            // Promise.all map; the fr carrier is sequential require calls
            // — the answers are independent).
            let mut entries = serde_json::Map::new();
            for reference in &refs {
                let payload = json!({ "ref": reference });
                match services.call(
                    credentials_wire::SERVICE_NAME,
                    credentials_wire::METHOD_DESCRIBE,
                    &payload,
                ) {
                    Ok(reply) => {
                        entries.insert(reference.clone(), reply);
                    }
                    Err(text) => return Some(internal(text)),
                }
            }
            RpcResult::value(Value::Object(entries))
        }
        "set" => {
            let (reference, value) = match validate_write(args, "set", true) {
                Ok(pair) => pair,
                Err(error) => return Some(RpcResult::failure(error)),
            };
            match services.call(
                credentials_wire::SERVICE_NAME,
                credentials_wire::METHOD_SET,
                &json!({ "ref": reference, "value": value }),
            ) {
                Ok(_) => RpcResult::value(json!({})),
                Err(text) => return Some(credential_rejected(text, &reference)),
            }
        }
        "unset" => {
            let (reference, _) = match validate_write(args, "unset", false) {
                Ok(pair) => pair,
                Err(error) => return Some(RpcResult::failure(error)),
            };
            match services.call(
                credentials_wire::SERVICE_NAME,
                credentials_wire::METHOD_UNSET,
                &json!({ "ref": reference }),
            ) {
                Ok(_) => RpcResult::value(json!({})),
                Err(text) => return Some(credential_rejected(text, &reference)),
            }
        }
        _ => {
            return Some(RpcResult::failure(RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                &format!("credentials/{method}"),
                "this build exports no such credentials method",
            )));
        }
    };
    Some(outcome)
}

/// The `credential/rejected` failure (the dsh write mapping: the seam's
/// own message rides; the details name only the reference).
fn credential_rejected(text: String, reference: &str) -> RpcResult {
    if let Some(inner) = unwrap_service_error(&text) {
        return RpcResult::failure(RpcError::new(
            "credential/rejected",
            inner.message,
            json!({ "ref": reference }),
        ));
    }
    internal(text)
}

/// The `llm` namespace: listProviders/listConfigurableProviders/
/// remoteDiscoverModels (the dsh `LlmRuntime` remotes; the discovery
/// refusal maps to `llm/model-discovery-rejected`).
pub fn llm_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    let outcome = match method {
        "listProviders" => services
            .call(
                llm_wire::SERVICE_NAME,
                llm_wire::METHOD_LIST_PROVIDERS,
                &json!({}),
            )
            .map_or_else(internal, RpcResult::value),
        "listConfigurableProviders" => services
            .call(
                llm_wire::SERVICE_NAME,
                llm_wire::METHOD_LIST_CONFIGURABLE,
                &json!({}),
            )
            .map_or_else(internal, RpcResult::value),
        "remoteDiscoverModels" => {
            let Some(settings_ns) = args.get("settingsNs").and_then(Value::as_str) else {
                return Some(RpcResult::failure(RpcError::new(
                    fr_wire::web_rpc::CODE_BAD_REQUEST,
                    "invalid payload for llm.remoteDiscoverModels",
                    json!({}),
                )));
            };
            let draft = args.get("request").cloned().unwrap_or(Value::Null);
            let payload = json!({ "settingsNs": settings_ns, "request": draft });
            match services.call(
                llm_wire::SERVICE_NAME,
                llm_wire::METHOD_DISCOVER_MODELS,
                &payload,
            ) {
                Ok(reply) => RpcResult::value(reply),
                Err(text) => {
                    // The dsh mapping: the LlmError rides as
                    // `llm/model-discovery-rejected` with the namespace
                    // and the optional baseURL.
                    let base_url = draft.get("baseURL").and_then(Value::as_str);
                    if let Some(inner) = unwrap_service_error(&text) {
                        let mut details = json!({ "settingsNs": settings_ns });
                        if let Some(base_url) = base_url {
                            details["baseURL"] = json!(base_url);
                        }
                        return Some(RpcResult::failure(RpcError::new(
                            fr_wire::services::llm::CODE_MODEL_DISCOVERY_REJECTED,
                            inner.message,
                            details,
                        )));
                    }
                    internal(text)
                }
            }
        }
        _ => {
            return Some(RpcResult::failure(RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                &format!("llm/{method}"),
                "this build exports no such llm method",
            )));
        }
    };
    Some(outcome)
}

/// The `agentPresets` namespace: remoteExportList/readDocument/select
/// (the dsh registry remotes; the refusals are the registry's own
/// structured documents and ride verbatim).
pub fn agent_presets_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    let outcome = match method {
        "remoteExportList" => services
            .call(
                presets_wire::SERVICE_NAME,
                presets_wire::METHOD_ROSTER,
                &json!({}),
            )
            .map_or_else(internal, RpcResult::value),
        "compositionInventory" => services
            .call(
                presets_wire::SERVICE_NAME,
                presets_wire::METHOD_COMPOSITIONS,
                &json!({}),
            )
            .map_or_else(internal, RpcResult::value),
        "readDocument" => {
            let Some(agent_preset) = args.get("agentPreset").and_then(Value::as_str) else {
                return Some(RpcResult::failure(RpcError::new(
                    fr_wire::web_rpc::CODE_BAD_REQUEST,
                    "invalid payload for agentPresets.readDocument",
                    json!({}),
                )));
            };
            match services.call(
                presets_wire::SERVICE_NAME,
                presets_wire::METHOD_READ_DOCUMENT,
                &json!({ "agentPreset": agent_preset }),
            ) {
                Ok(reply) => RpcResult::value(reply),
                Err(text) => project_or_internal(text),
            }
        }
        "select" => {
            let (Some(agent_id), Some(agent_preset)) = (
                args.get("agentId").and_then(Value::as_str),
                args.get("agentPreset").and_then(Value::as_str),
            ) else {
                return Some(RpcResult::failure(RpcError::new(
                    fr_wire::web_rpc::CODE_BAD_REQUEST,
                    "invalid payload for agentPresets.select",
                    json!({}),
                )));
            };
            match services.call(
                presets_wire::SERVICE_NAME,
                presets_wire::METHOD_SELECT,
                &json!({ "agentId": agent_id, "agentPreset": agent_preset }),
            ) {
                Ok(reply) => RpcResult::value(reply),
                Err(text) => project_or_internal(text),
            }
        }
        _ => {
            return Some(RpcResult::failure(RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                &format!("agentPresets/{method}"),
                "this build exports no such agentPresets method",
            )));
        }
    };
    Some(outcome)
}

/// The aggregate config-batch dispatch (the `settings::dispatch` shape):
/// the three namespaces ride one seat; a foreign namespace answers
/// `None` so the aggregate chain keeps walking.
pub fn dispatch(services: &dyn Services, endpoint: &str, args: &Value) -> Option<RpcResult> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(endpoint)?;
    match namespace {
        "credentials" => credentials_dispatch(services, method, args),
        "llm" => llm_dispatch(services, method, args),
        "agentPresets" => agent_presets_dispatch(services, method, args),
        "models" => crate::models::dispatch(services, method, args),
        _ => None,
    }
}

/// A `gateway/internal` failure with empty details (the transport arm).
fn internal(message: String) -> RpcResult {
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_INTERNAL,
        message,
        json!({}),
    ))
}

/// Projects the structured service refusal (the host `service_error`
/// envelope unwrapping the settings adapter pins) and keeps a transport
/// failure as `gateway/internal`.
fn project_or_internal(text: String) -> RpcResult {
    if let Some(inner) = unwrap_service_error(&text) {
        return RpcResult::failure(RpcError::new(
            inner.code.as_str(),
            inner.message.as_str(),
            inner.details,
        ));
    }
    internal(text)
}

/// One unwrapped service refusal.
struct InnerRefusal {
    code: String,
    message: String,
    details: Value,
}

/// Unwraps one failure text into the service's own `{error: {...}}`
/// document (the settings adapter's envelope judgment: the host wraps a
/// callee `STATUS_FAILED` body in `dylib call(method=N) failed: <body>`).
fn unwrap_service_error(text: &str) -> Option<InnerRefusal> {
    let mut candidate = serde_json::from_str::<Value>(text).ok();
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
    let error = candidate?.get("error")?.clone();
    let code = error.get("code").and_then(Value::as_str)?.to_owned();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("the service refused")
        .to_owned();
    Some(InnerRefusal {
        code,
        message,
        details: error.get("details").cloned().unwrap_or_else(|| json!({})),
    })
}

#[cfg(test)]
mod tests {
    use super::dispatch;
    use crate::services::Services;
    use fr_wire::services::{agent_presets, credentials, llm};
    use serde_json::{Value, json};
    use std::sync::Mutex;

    /// The scripted seam: canned replies plus a call log (the settings
    /// adapter's Scripted shape).
    struct Scripted {
        replies: std::collections::BTreeMap<(String, u32), Result<Value, String>>,
        calls: Mutex<Vec<(String, u32, Value)>>,
    }

    impl Scripted {
        fn with(mut self, service: &str, method: u32, reply: Result<Value, String>) -> Self {
            self.replies.insert((service.to_owned(), method), reply);
            self
        }

        fn calls_of(&self, service: &str) -> Vec<(u32, Value)> {
            self.calls
                .lock()
                .expect("lock")
                .iter()
                .filter(|(service_called, _, _)| service_called == service)
                .map(|(_, method, payload)| (*method, payload.clone()))
                .collect()
        }
    }

    impl Default for Scripted {
        fn default() -> Self {
            Self {
                replies: std::collections::BTreeMap::new(),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl Services for Scripted {
        fn fs_resolve(
            &self,
            path: &str,
        ) -> Result<Result<crate::services::FsTarget, String>, String> {
            Ok(Ok(crate::services::FsTarget {
                target_key: path.to_owned(),
                display_path: path.to_owned(),
            }))
        }

        fn fs_stat(
            &self,
            _target: &crate::services::FsTarget,
        ) -> Result<Result<crate::services::FileInfo, String>, String> {
            Ok(Err("FS_NOT_FOUND".to_owned()))
        }

        fn fs_read_bytes(
            &self,
            _target: &crate::services::FsTarget,
            _max_bytes: u64,
        ) -> Result<Result<Vec<u8>, String>, String> {
            Ok(Err("FS_NOT_FOUND".to_owned()))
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

        fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
            unimplemented!("unused arm")
        }

        fn fs_list_dir(
            &self,
            _target: &crate::services::FsTarget,
        ) -> Result<Result<Vec<crate::services::DirEntryRow>, String>, String> {
            Ok(Ok(Vec::new()))
        }

        fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
            Ok(Vec::new())
        }

        fn read_file_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }

        fn read_image_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }

        fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
            self.calls
                .lock()
                .expect("lock")
                .push((service.to_owned(), method, payload.clone()));
            self.replies
                .get(&(service.to_owned(), method))
                .cloned()
                .unwrap_or_else(|| Err(format!("no scripted reply for {service}.{method}")))
        }
    }

    fn run(services: &Scripted, endpoint: &str, args: &Value) -> Result<Value, Value> {
        use fr_wire::web_rpc::RpcResult as Arms;
        match dispatch(services, endpoint, args) {
            None => panic!("the endpoint is not claimed: {endpoint}"),
            Some(Arms::Ok(success)) => Ok(success.value.unwrap_or(Value::Null)),
            Some(Arms::Err(failure)) => Err(json!({
                "code": failure.error.code,
                "message": failure.error.message,
                "details": failure.error.details,
            })),
        }
    }

    #[test]
    fn describe_projects_masked_facts_per_reference() {
        // The canned replies are per (service, method): the batch replays
        // one reply per call, so the pin is the forwarding shape and the
        // per-reference keying.
        let services = Scripted::default().with(
            credentials::SERVICE_NAME,
            credentials::METHOD_DESCRIBE,
            Ok(json!({"configured": true, "source": "file", "writable": true})),
        );
        let value = run(
            &services,
            "credentials/describe",
            &json!({"refs": ["DEEPSEEK_API_KEY", "OTHER"]}),
        )
        .expect("describe");
        let entries = value.as_object().expect("object");
        assert_eq!(entries.len(), 2, "one entry per reference");
        assert_eq!(
            entries["DEEPSEEK_API_KEY"],
            json!({"configured": true, "source": "file", "writable": true})
        );
        assert_eq!(
            entries["OTHER"],
            json!({"configured": true, "source": "file", "writable": true})
        );
        let calls = services.calls_of(credentials::SERVICE_NAME);
        assert_eq!(calls.len(), 2, "one require per reference");
        assert_eq!(calls[0].0, credentials::METHOD_DESCRIBE);
        assert_eq!(calls[0].1, json!({"ref": "DEEPSEEK_API_KEY"}));
        assert_eq!(calls[1].1, json!({"ref": "OTHER"}));
    }

    #[test]
    fn invalid_refs_refuse_with_the_verbatim_payload_message() {
        let services = Scripted::default();
        let error = run(
            &services,
            "credentials/describe",
            &json!({"refs": ["WITH-DASH"]}),
        )
        .expect_err("bad grammar");
        assert_eq!(error["code"], "gateway/bad-request");
        assert_eq!(error["message"], "invalid payload for credentials.describe");
        let long: Vec<String> = (0..65).map(|index| format!("K{index}")).collect();
        let error = run(&services, "credentials/describe", &json!({"refs": long}))
            .expect_err("over the bound");
        assert_eq!(error["message"], "invalid payload for credentials.describe");
        let error = run(&services, "credentials/describe", &json!({})).expect_err("missing refs");
        assert_eq!(error["message"], "invalid payload for credentials.describe");
        let error = run(
            &services,
            "credentials/set",
            &json!({"ref": "K", "value": ""}),
        )
        .expect_err("empty value");
        assert_eq!(error["message"], "invalid payload for credentials.set");
        assert!(
            !serde_json::to_string(&error).expect("json").contains("sk-"),
            "no value ever rides back"
        );
    }

    #[test]
    fn a_credential_write_refusal_rides_as_credential_rejected() {
        let services = Scripted::default().with(
            credentials::SERVICE_NAME,
            credentials::METHOD_SET,
            Err("{\"error\":{\"code\":\"E\",\"message\":\"stored document no longer parses\",\"details\":{}}}".to_owned()),
        );
        let error = run(
            &services,
            "credentials/set",
            &json!({"ref": "NEW_KEY", "value": "sk-1"}),
        )
        .expect_err("refused");
        assert_eq!(error["code"], "credential/rejected");
        assert_eq!(error["details"], json!({ "ref": "NEW_KEY" }));
        let details = serde_json::to_string(&error["details"]).expect("json");
        assert!(!details.contains("sk-1"), "the value never rides back");
    }

    #[test]
    fn a_successful_write_answers_the_empty_object() {
        let services = Scripted::default().with(
            credentials::SERVICE_NAME,
            credentials::METHOD_UNSET,
            Ok(json!({})),
        );
        let value = run(&services, "credentials/unset", &json!({"ref": "K"})).expect("unset");
        assert_eq!(value, json!({}));
        let calls = services.calls_of(credentials::SERVICE_NAME);
        assert_eq!(calls[0].0, credentials::METHOD_UNSET);
    }

    #[test]
    fn the_llm_faces_forward_the_three_methods() {
        let services = Scripted::default()
            .with(
                llm::SERVICE_NAME,
                llm::METHOD_LIST_PROVIDERS,
                Ok(json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]})),
            )
            .with(
                llm::SERVICE_NAME,
                llm::METHOD_LIST_CONFIGURABLE,
                Ok(json!({"providers": [{"provider": "deepseek", "displayName": "DeepSeek", "settingsNs": "llm-primary", "settingsPath": []}]})),
            );
        let value = run(&services, "llm/listProviders", &json!({})).expect("providers");
        assert_eq!(value["providers"][0]["id"], "deepseek-official");
        let value = run(&services, "llm/listConfigurableProviders", &json!({})).expect("directory");
        assert_eq!(value["providers"][0]["settingsNs"], "llm-primary");
    }

    #[test]
    fn a_discovery_refusal_maps_to_model_discovery_rejected() {
        let services = Scripted::default().with(
            llm::SERVICE_NAME,
            llm::METHOD_DISCOVER_MODELS,
            Err("{\"error\":{\"code\":\"NO_DISCOVERY\",\"message\":\"no model discovery is registered for \\\"other\\\"\",\"details\":{}}}".to_owned()),
        );
        let error = run(
            &services,
            "llm/remoteDiscoverModels",
            &json!({"settingsNs": "other", "request": {"baseURL": "http://x"}}),
        )
        .expect_err("refused");
        assert_eq!(error["code"], "llm/model-discovery-rejected");
        assert_eq!(
            error["message"],
            "no model discovery is registered for \"other\""
        );
        assert_eq!(
            error["details"],
            json!({"settingsNs": "other", "baseURL": "http://x"})
        );
    }

    #[test]
    fn the_agent_preset_faces_forward_the_three_methods() {
        let services = Scripted::default()
            .with(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_ROSTER,
                Ok(json!({"presets": [{"id": "standard", "isDefault": true}]})),
            )
            .with(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_READ_DOCUMENT,
                Ok(json!({"agentPreset": "standard", "content": "plugins: []"})),
            )
            .with(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_SELECT,
                Ok(json!({"agentPreset": "ptc"})),
            );
        let value = run(&services, "agentPresets/remoteExportList", &json!({})).expect("roster");
        assert_eq!(value["presets"][0]["isDefault"], true);
        let value = run(
            &services,
            "agentPresets/readDocument",
            &json!({"agentPreset": "standard"}),
        )
        .expect("document");
        assert_eq!(value["agentPreset"], "standard");
        let value = run(
            &services,
            "agentPresets/select",
            &json!({"agentId": "session-x", "agentPreset": "ptc"}),
        )
        .expect("select");
        assert_eq!(value["agentPreset"], "ptc");
        let calls = services.calls_of(agent_presets::SERVICE_NAME);
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, agent_presets::METHOD_ROSTER);
        assert_eq!(calls[1].0, agent_presets::METHOD_READ_DOCUMENT);
        assert_eq!(calls[2].0, agent_presets::METHOD_SELECT);
        assert_eq!(
            calls[2].1,
            json!({"agentId": "session-x", "agentPreset": "ptc"})
        );
    }

    #[test]
    fn the_composition_inventory_face_forwards_verbatim() {
        let services = Scripted::default().with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_COMPOSITIONS,
            Ok(json!({"agentPresets": [
                {"id": "standard", "isDefault": true,
                 "rows": [{"entryId": "time-context", "moduleName": "fr-time-context", "enabled": true}]}
            ]})),
        );
        let value =
            run(&services, "agentPresets/compositionInventory", &json!({})).expect("compositions");
        assert_eq!(value["agentPresets"][0]["id"], "standard");
        assert_eq!(
            value["agentPresets"][0]["rows"][0]["entryId"],
            "time-context"
        );
        let calls = services.calls_of(agent_presets::SERVICE_NAME);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, agent_presets::METHOD_COMPOSITIONS);
    }

    #[test]
    fn an_unexported_composition_method_refuses() {
        let services = Scripted::default();
        let error =
            run(&services, "agentPresets/noSuchMethod", &json!({})).expect_err("unavailable");
        assert_eq!(error["code"], "gateway/invocation-unavailable");
        assert_eq!(
            error["message"],
            "this build exports no such agentPresets method"
        );
    }

    #[test]
    fn an_agent_preset_not_found_refusal_rides_verbatim() {
        let services = Scripted::default().with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Err("{\"error\":{\"code\":\"agent-preset/not-found\",\"message\":\"Unknown agent preset: no-such\",\"details\":{\"agentPreset\":\"no-such\",\"available\":[]}}}".to_owned()),
        );
        let error = run(
            &services,
            "agentPresets/readDocument",
            &json!({"agentPreset": "no-such"}),
        )
        .expect_err("unknown");
        assert_eq!(error["code"], "agent-preset/not-found");
        assert_eq!(error["message"], "Unknown agent preset: no-such");
        assert_eq!(error["details"]["available"], json!([]));
    }

    #[test]
    fn unexported_methods_refuse_and_foreign_namespaces_pass_through() {
        let services = Scripted::default();
        let error = run(&services, "credentials/bogus", &json!({})).expect_err("unexported");
        assert_eq!(error["code"], "gateway/invocation-unavailable");
        let error = run(&services, "llm/bogus", &json!({})).expect_err("unexported");
        assert_eq!(error["code"], "gateway/invocation-unavailable");
        let error = run(&services, "agentPresets/bogus", &json!({})).expect_err("unexported");
        assert_eq!(error["code"], "gateway/invocation-unavailable");
        // A foreign namespace is not claimed (the aggregate chain keeps
        // walking).
        assert!(dispatch(&services, "session/list", &json!({})).is_none());
    }
}
