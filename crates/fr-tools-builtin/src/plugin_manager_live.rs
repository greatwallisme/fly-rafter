// Rust guideline compliant 2027-01-02
//! The live-apply face of the `plugin_manager` tool.
//!
//! The profile patch write plus the host assembly reconcile, so enabling or
//! disabling a row (the shipped experimental `session-auto-resume` bundle
//! included) takes effect without a restart.

use serde_json::{Value, json};
use serde_yaml_ng::Value as Yaml;

use crate::plugin_manager_tools::{
    ProfilePaths, change_result, composed_rows, literal_disabled, management_error, plugin_rows,
    row_string, write_plugin_enabled,
};
use crate::tools::BodyError;

/// Resolves a bundle-shipped row's module name (an optional bundle row such
/// as `session-auto-resume` is addressable before the profile patch names
/// it): scans the entry bundle, its extras, and the manifest bundles.
fn builtin_module_name(profile: &ProfilePaths, id: &str) -> Option<String> {
    fn collect(document: &Yaml, id: &str, found: &mut Option<String>) {
        match document {
            Yaml::Sequence(items) => {
                for item in items {
                    collect(item, id, found);
                }
            }
            Yaml::Mapping(_) => {
                if row_string(document, "id") == Some(id)
                    && let Some(name) = row_string(document, "name")
                {
                    *found = Some(name.to_owned());
                }
                if let Some(insert) = document.get("insert") {
                    collect(insert, id, found);
                }
                if document.get("group").and_then(Yaml::as_bool) == Some(true)
                    && let Some(config) = document.get("config")
                {
                    collect(config, id, found);
                }
            }
            _ => {}
        }
    }
    let profile_name = profile
        .dir
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default();
    let entry_name = fr_config::EntryKind::for_profile(profile_name).bundle_name();
    let mut bundles = vec![entry_name.to_owned()];
    bundles.extend(
        fr_config::builtin_bundle_extras(entry_name)
            .iter()
            .map(|name| (*name).to_owned()),
    );
    bundles.extend(fr_config::read_profile_manifest("fr", &profile.dir).unwrap_or_default());
    let mut found = None;
    for bundle in bundles {
        let Some(yaml) = fr_config::builtin_bundle_yaml(&bundle) else {
            continue;
        };
        let Ok(document) = serde_yaml_ng::from_str::<Yaml>(yaml) else {
            continue;
        };
        collect(&document, id, &mut found);
        if found.is_some() {
            break;
        }
    }
    found
}

/// Executes the `set_plugin` action (dsh `setPluginEnabled` over the
/// disk face): the list-row lookup, the unknown-plugin refusal, the
/// profile patch write, and the live host reconcile when the bridge link is
/// mounted.
///
/// # Errors
///
/// The patch view or write refusal.
pub(crate) fn set_plugin(
    profile: &ProfilePaths,
    target: &str,
    enabled: bool,
    link: Option<crate::plugin_shell::HostLink>,
) -> Result<Value, BodyError> {
    let rows = plugin_rows(profile)?;
    let name = if let Some(row) = rows.iter().find(|row| row["entryId"] == json!(target)) {
        row["moduleName"].as_str().unwrap_or_default().to_owned()
    } else if let Some(name) = builtin_module_name(profile, target) {
        name
    } else {
        return Ok(change_result(
            false,
            "enable",
            target,
            Some(enabled),
            Some(management_error("unknown-plugin", None)),
        ));
    };
    let changed = write_plugin_enabled(&profile.patch, target, &name, enabled)?;
    let mut result = change_result(changed, "enable", target, Some(enabled), None);
    let overridden = effective_enabled(profile, target).is_some_and(|current| current != enabled);
    if overridden {
        result["application"] = json!("overridden");
        if let Some(map) = result.as_object_mut() {
            map.remove("restartReason");
        }
        result["nextStep"] = json!(
            "Saved, but a higher-priority layer such as the agent preset overrides it; tell the user it is not in effect."
        );
    } else if let Some(link) = link {
        if changed {
            match request_assembly_reconcile(link) {
                Ok(()) => {
                    result["application"] = json!("applied");
                    if let Some(map) = result.as_object_mut() {
                        map.remove("restartReason");
                        map.remove("nextStep");
                    }
                }
                Err(message) => {
                    result["application"] = json!("failed");
                    result["error"] = management_error("operation-error", Some(message));
                    if let Some(map) = result.as_object_mut() {
                        map.remove("restartReason");
                    }
                    result["nextStep"] = json!(
                        "Report the diagnostic to the user; retry only after its cause is addressed."
                    );
                }
            }
        } else {
            result["application"] = json!("applied");
            if let Some(map) = result.as_object_mut() {
                map.remove("restartReason");
                map.remove("nextStep");
            }
        }
    }
    Ok(result)
}

/// Dispatches the host assembly reconcile waterfall from a plugin-owned
/// thread (the inbound tool execute runs on a foreign entry thread, which
/// dougong refuses for dispatch).
fn request_assembly_reconcile(link: crate::plugin_shell::HostLink) -> Result<(), String> {
    let reply = std::thread::scope(|scope| {
        scope
            .spawn(move || {
                link.dispatch(
                    fr_wire::services::ASSEMBLY_RECONCILE_EVENT,
                    dougong_abi::MODE_WATERFALL,
                    b"{}",
                )
            })
            .join()
            .unwrap_or_else(|_| Err("assembly reconcile dispatch thread panicked".to_owned()))
    })?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("assembly reconcile reply decode failed: {error}"))?;
    if let Some(error) = value.get("error").filter(|value| !value.is_null()) {
        return Err(error.to_string());
    }
    if value.get("inserted").is_none() {
        return Err("the host assembly reconcile bridge is unavailable".to_owned());
    }
    Ok(())
}

/// The effective enablement of one row in the composed patch view (winner by
/// id): `None` when no patch row names it.
fn effective_enabled(profile: &ProfilePaths, id: &str) -> Option<bool> {
    let rows = composed_rows(profile).ok()?;
    let row = rows
        .into_iter()
        .rev()
        .find(|row| row_string(row, "id") == Some(id))?;
    Some(literal_disabled(&row) != Some(true))
}
