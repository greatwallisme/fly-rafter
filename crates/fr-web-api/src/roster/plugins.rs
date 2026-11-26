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
#[must_use]
pub fn inventory_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "list" => Some(call(
            services,
            inventory::SERVICE_NAME,
            inventory::METHOD_LIST,
            args,
        )),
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
