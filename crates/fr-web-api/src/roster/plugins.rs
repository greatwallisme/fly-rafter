// Rust guideline compliant 2026-11-26
//! The plugin roster faces (appendix v3 §11.5).
//!
//! Three namespaces: the `pluginInventory` read-only snapshot, the
//! `pluginManager` 12-method band, and the `pluginRegistryProbe.fastest`
//! dead arm — all forwarded verbatim to the `fr-plugin-inventory`
//! domain faces.
//!
//! The adapter is the pure transport seam (the schedule judgment): the
//! domain answers every business refusal on its own `ChangeResult` /
//! `ManagementError` shape, so this module maps only the transport
//! refusal and never fabricates a row.

use fr_wire::services::{plugin_inventory as inventory, plugin_manager as manager};
use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// Dispatches one `pluginInventory/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
///
/// The `list` face is a join, not a bare forward: the engine's
/// patch-view rows answer first, then the registry's declared
/// compositions join in (the dsh `agentPresets` snapshot field; the
/// deployment naming no preset rows keeps the field's empty list). A
/// registry read refusal is informational here — the inventory rows
/// stay truthful and the composition groups degrade to absent, never
/// fabricated.
#[must_use]
pub fn inventory_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "list" => {
            let mut value = call(
                services,
                inventory::SERVICE_NAME,
                inventory::METHOD_LIST,
                args,
            );
            let groups = services.call(
                fr_wire::services::agent_presets::SERVICE_NAME,
                fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
                &json!({}),
            );
            if let RpcResult::Ok(success) = &mut value
                && let Some(reply) = success.value.as_mut()
                && let Some(map) = reply.as_object_mut()
            {
                let groups = groups
                    .ok()
                    .and_then(|reply| reply.get("agentPresets").cloned())
                    .unwrap_or_else(|| json!([]));
                map.insert("agentPresets".to_owned(), groups);
            }
            Some(value)
        }
        _ => None,
    }
}

/// Dispatches one `pluginManager/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn manager_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    let (wire_method, requires) = match method {
        "listPlugins" | "listBundles" | "registries" | "listVersionExemptions" => match method {
            "listPlugins" => (manager::METHOD_LIST_PLUGINS, Vec::new()),
            "listBundles" => (manager::METHOD_LIST_BUNDLES, Vec::new()),
            "registries" => (manager::METHOD_REGISTRIES, Vec::new()),
            _ => (manager::METHOD_LIST_VERSION_EXEMPTIONS, Vec::new()),
        },
        "inspect" => (manager::METHOD_INSPECT, vec![("spec", true)]),
        "installBundle" => (manager::METHOD_INSTALL_BUNDLE, vec![("spec", true)]),
        "waitForInstall" => (manager::METHOD_WAIT_FOR_INSTALL, vec![("requestId", true)]),
        "cancelInstall" => (manager::METHOD_CANCEL_INSTALL, vec![("requestId", true)]),
        "setPluginEnabled" => (
            manager::METHOD_SET_PLUGIN_ENABLED,
            vec![("id", true), ("enabled", true)],
        ),
        "setBundleEnabled" => (
            manager::METHOD_SET_BUNDLE_ENABLED,
            vec![("name", true), ("enabled", true)],
        ),
        "setVersionExemption" => (
            manager::METHOD_SET_VERSION_EXEMPTION,
            vec![
                ("packageVersion", true),
                ("runtimeVersion", true),
                ("enabled", true),
            ],
        ),
        "removeBundle" => (manager::METHOD_REMOVE_BUNDLE, vec![("name", true)]),
        _ => return None,
    };
    // The dsh exact-named-args gate: every required field present with
    // the right scalar kind (strings non-empty, booleans actual).
    for (field, required) in &requires {
        let value = args.get(field);
        let valid = match (*field, value) {
            (_, None) => !*required,
            (_, Some(Value::Bool(_))) => true,
            ("enabled", _) => false,
            (_, Some(Value::String(text))) => !text.is_empty(),
            (_, Some(_)) => false,
        };
        if !valid {
            return Some(RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_BAD_REQUEST,
                format!("pluginManager.{method} requires the {field} field"),
                json!({ "field": field }),
            )));
        }
    }
    Some(call(services, manager::SERVICE_NAME, wire_method, args))
}

/// The `pluginRegistryProbe.fastest` dead arm: no registry carrier is
/// composed, so the probe answers the structured unavailability (the
/// dsh `ui-plugin-manager` probe over an absent registry).
#[must_use]
pub fn registry_probe_dispatch() -> Option<RpcResult> {
    Some(RpcResult::value(json!({
        "available": false,
        "latencyMs": Value::Null,
    })))
}

/// Calls one plugin face and maps only the transport refusal.
fn call(services: &dyn Services, service: &str, wire_method: u32, args: &Value) -> RpcResult {
    match services.call(service, wire_method, args) {
        Ok(reply) => RpcResult::value(reply),
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{inventory_dispatch, manager_dispatch};
    use crate::services::{FsTarget, Services};
    use fr_wire::services::{agent_presets, plugin_inventory};
    use fr_wire::web_rpc::{CODE_BAD_REQUEST, RpcResult};
    use serde_json::{Value, json};

    /// The scripted seam for the join faces: canned replies keyed by the
    /// service-plus-method pair (the `Scripted` shape in the
    /// `config_batch` module of this crate; the fs family answers its
    /// unused defaults).
    #[derive(Default)]
    struct Scripted {
        replies: std::collections::BTreeMap<(String, u32), Result<Value, String>>,
    }

    impl Scripted {
        fn with(mut self, service: &str, method: u32, reply: Result<Value, String>) -> Self {
            self.replies.insert((service.to_owned(), method), reply);
            self
        }
    }

    impl Services for Scripted {
        fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
            Ok(Ok(FsTarget {
                target_key: path.to_owned(),
                display_path: path.to_owned(),
            }))
        }

        fn fs_stat(
            &self,
            _target: &FsTarget,
        ) -> Result<Result<crate::services::FileInfo, String>, String> {
            Ok(Err("FS_NOT_FOUND".to_owned()))
        }

        fn fs_read_bytes(
            &self,
            _target: &FsTarget,
            _max_bytes: u64,
        ) -> Result<Result<Vec<u8>, String>, String> {
            Ok(Err("FS_NOT_FOUND".to_owned()))
        }

        fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
            Ok(())
        }

        fn fs_list_dir(
            &self,
            _target: &FsTarget,
        ) -> Result<Result<Vec<crate::services::DirEntryRow>, String>, String> {
            Ok(Ok(Vec::new()))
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

        fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
            Ok(Vec::new())
        }

        fn read_file_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }

        fn read_image_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }

        fn call(&self, service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
            self.replies
                .get(&(service.to_owned(), method))
                .cloned()
                .unwrap_or_else(|| Err(format!("no scripted reply for {service}.{method}")))
        }
    }

    fn unwrap(result: RpcResult) -> Value {
        let RpcResult::Ok(success) = result else {
            panic!("the join answers success");
        };
        success.value.expect("value")
    }

    #[test]
    fn the_list_face_joins_the_composition_groups() {
        let services = Scripted::default()
            .with(
                plugin_inventory::SERVICE_NAME,
                plugin_inventory::METHOD_LIST,
                Ok(json!({
                    "entries": [{"entryId": "web-entry", "moduleName": "fr-web",
                                "enabled": true, "fiberPhase": null}],
                    "managementAvailable": true
                })),
            )
            .with(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_COMPOSITIONS,
                Ok(json!({"agentPresets": [
                    {"id": "standard", "isDefault": true,
                     "rows": [{"entryId": "tool-fs", "moduleName": "fr-tools", "enabled": true}]}
                ]})),
            );
        let value = unwrap(inventory_dispatch(&services, "list", &json!({})).expect("owned"));
        assert_eq!(value["entries"][0]["entryId"], "web-entry");
        // The join overwrote the engine's empty placeholder.
        assert_eq!(value["agentPresets"][0]["id"], "standard");
        assert_eq!(
            value["agentPresets"][0]["rows"][0]["moduleName"],
            "fr-tools"
        );
    }

    #[test]
    fn the_list_face_degrades_the_groups_when_the_registry_fails() {
        let services = Scripted::default()
            .with(
                plugin_inventory::SERVICE_NAME,
                plugin_inventory::METHOD_LIST,
                Ok(json!({"entries": [], "agentPresets": []})),
            )
            .with(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_COMPOSITIONS,
                Err("registry transport failure".to_owned()),
            );
        let value = unwrap(inventory_dispatch(&services, "list", &json!({})).expect("owned"));
        assert_eq!(value["entries"], json!([]));
        // The informational degradation: empty groups, never fabricated.
        assert_eq!(value["agentPresets"], json!([]));
    }

    #[test]
    fn a_foreign_inventory_method_answers_none() {
        let services = Scripted::default();
        assert!(inventory_dispatch(&services, "noSuchMethod", &json!({})).is_none());
    }

    #[test]
    fn the_manager_gate_requires_the_exact_fields() {
        let services = Scripted::default();
        let RpcResult::Err(failure) =
            manager_dispatch(&services, "inspect", &json!({})).expect("owned")
        else {
            panic!("the gate refuses");
        };
        assert_eq!(failure.error.code, CODE_BAD_REQUEST);
    }
}
