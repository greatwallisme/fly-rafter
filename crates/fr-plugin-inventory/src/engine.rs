// Rust guideline compliant 2026-11-26
//! The plugin inventory/manager engine (the dsh `host/plugin-inventory`
//! read-only snapshot + `boot/plugin-manager` disk face over the fr
//! patch/profile rows; PRD 19.2 items 26/29/30/31).
//!
//! The fr facts differ from the dsh loader rows by ruling: the row
//! source is the composed patch view (the profile patch rows first,
//! the home-root rows last, winner-by-id), the enablement is the
//! literal `disabled` value (`!!js` rows read enabled), `fiberPhase`
//! is always `null`, the display metadata is always absent, and the
//! read-only-reason arms are not built (each patch row is its own
//! write target). The bundle face lists nothing (the bundle carrier is
//! invisible) and the install/exemption family refuses with the
//! fr-authored diagnostics verbatim.
//!
//! The wire face answers every business refusal on the OK channel (the
//! `ChangeResult` / `ManagementError` shapes the dsh Remote carries),
//! so the engine returns values, not wire failures.

use fr_config::resolve_home;
use serde_json::{Value, json};

use fr_wire::services::plugin_inventory as inventory;
use fr_wire::services::plugin_manager as manager;

/// The bundle carrier is invisible: the install diagnostic (the dsh
/// `installBundle`'s fr face, PRD 19.2 item 31 fr 自创文案).
const INSTALL_NO_CARRIER: &str = "bundle installation has no carrier in fr: plugins are static \
Rust artifacts assembled at startup, with no npm runtime, no package registry, and no live reload";

/// The exemptions read refusal (PRD 19.2 item 31).
const EXEMPTIONS_READ_NO_CARRIER: &str = "version exemptions have no carrier in fr: there is no \
runtime compatibility machinery to query";

/// The exemptions write diagnostic (PRD 19.2 item 31).
const EXEMPTIONS_WRITE_NO_CARRIER: &str = "version exemptions have no carrier in fr: plugins are \
static Rust artifacts with no runtime compatibility machinery";

/// The registries refusal (the pnpm carrier is structurally absent).
const REGISTRIES_NO_CARRIER: &str = "registries have no carrier in fr: there is no npm runtime, \
no package registry, and no live reload";

/// The inspect refusal (the same carrierless face).
const INSPECT_NO_CARRIER: &str = "spec inspection has no carrier in fr: plugins are static Rust \
artifacts assembled at startup, with no npm runtime and no package registry";

/// One composed patch-view profile (the launcher facts).
#[derive(Debug, Clone)]
pub struct Profile {
    /// The profile directory.
    pub dir: std::path::PathBuf,
    /// The profile patch file the set operations write.
    pub patch: std::path::PathBuf,
    /// The home-root patch file the list view composes last.
    pub home_patch: std::path::PathBuf,
    /// The profile manifest the bundle selection rides.
    pub manifest: std::path::PathBuf,
}

/// Resolves the profile from the launcher facts: `None` without an
/// active `FR_PROFILE` (the dsh profileContext is always present, so
/// the callers refuse with the fr-authored profile-required text).
///
/// # Errors
///
/// The home resolution failure.
pub fn resolve_profile() -> Result<Option<Profile>, String> {
    let home = resolve_home(None).map_err(|error| error.to_string())?;
    let Ok(profile) = fr_config::process::var("FR_PROFILE") else {
        return Ok(None);
    };
    if profile.is_empty() {
        return Ok(None);
    }
    let dir = home.join("profiles").join(&profile);
    Ok(Some(Profile {
        patch: dir.join("fr.patch.yml"),
        home_patch: home.join("fr.patch.yml"),
        manifest: dir.join("profile.yml"),
        dir,
    }))
}

/// Reads one patch layer as a row sequence (the dsh
/// `loadOptionalPatches` shape: a missing file composes nothing, any
/// other read or parse failure refuses).
fn read_patch_rows(path: &std::path::Path) -> Result<Vec<serde_yaml_ng::Value>, String> {
    let text = match fr_fs_util::read_to_string_bounded(
        path,
        fr_fs_util::CONFIG_LIMIT,
        "plugin inventory read",
    ) {
        Ok(text) => text,
        Err(error) if error.is_not_found() => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let document: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&text).map_err(|error| error.to_string())?;
    match document {
        serde_yaml_ng::Value::Sequence(rows) => Ok(rows),
        _ => Err("Profile patch must be a YAML sequence".to_owned()),
    }
}

/// Flattens the group containers depth-first (the dsh `flatten`: each
/// row precedes its `group: true` children).
fn flatten_rows(rows: Vec<serde_yaml_ng::Value>) -> Vec<serde_yaml_ng::Value> {
    let mut out = Vec::new();
    for row in rows {
        let children = row
            .get("group")
            .and_then(serde_yaml_ng::Value::as_bool)
            .filter(|group| *group)
            .and_then(|_| row.get("config"))
            .and_then(serde_yaml_ng::Value::as_sequence)
            .map(|children| flatten_rows(children.clone()));
        out.push(row);
        if let Some(children) = children {
            out.extend(children);
        }
    }
    out
}

/// The composed patch view: the profile patch rows first, the
/// home-root rows last (the dsh `readProfilePatches` order minus the
/// invisible layers — the bundle patches and the launch overlays).
fn composed_rows(profile: &Profile) -> Result<Vec<serde_yaml_ng::Value>, String> {
    let mut rows = Vec::new();
    for layer in [
        read_patch_rows(&profile.patch)?,
        read_patch_rows(&profile.home_patch)?,
    ] {
        for row in layer {
            match row
                .get("insert")
                .and_then(serde_yaml_ng::Value::as_sequence)
                .cloned()
            {
                Some(children) => rows.extend(children),
                None => rows.push(row),
            }
        }
    }
    Ok(flatten_rows(rows))
}

/// Reads one string field off a patch row.
fn row_string<'a>(row: &'a serde_yaml_ng::Value, key: &str) -> Option<&'a str> {
    row.get(key).and_then(serde_yaml_ng::Value::as_str)
}

/// The patch view's winner rows: first-insertion order, the last row
/// per id winning the values (the fr-config composition semantics).
fn winner_rows(rows: Vec<serde_yaml_ng::Value>) -> Vec<(String, serde_yaml_ng::Value)> {
    let mut order: Vec<String> = Vec::new();
    let mut winners: std::collections::HashMap<String, serde_yaml_ng::Value> =
        std::collections::HashMap::new();
    for row in rows {
        let Some(id) = row_string(&row, "id").map(str::to_owned) else {
            continue;
        };
        if !order.iter().any(|seen| seen == &id) {
            order.push(id.clone());
        }
        winners.insert(id, row);
    }
    order
        .into_iter()
        .filter_map(|id| winners.remove(&id).map(|row| (id, row)))
        .collect()
}

/// One plugin row shaped for the list face (the dsh `PluginInfo`
/// fields minus the invisible ones — `fiberPhase` null, no display
/// metadata, and no `readOnlyReason` arm; PRD 19.2 item 29). The
/// literal-only enablement mirrors the composition winner.
fn plugin_row(id: &str, row: &serde_yaml_ng::Value, fallback_name: Option<&str>) -> Option<Value> {
    let name = row_string(row, "name").or(fallback_name)?;
    let disabled = row.get("disabled").and_then(serde_yaml_ng::Value::as_bool) == Some(true);
    Some(json!({
        "entryId": id,
        "moduleName": name,
        "enabled": !disabled,
        "fiberPhase": Value::Null,
        "patchId": id,
    }))
}

/// Collects row id → module names from a built-in bundle document.
fn collect_row_names(
    value: &serde_yaml_ng::Value,
    names: &mut std::collections::HashMap<String, String>,
) {
    match value {
        serde_yaml_ng::Value::Sequence(items) => {
            for item in items {
                collect_row_names(item, names);
            }
        }
        serde_yaml_ng::Value::Mapping(_) => {
            if let (Some(id), Some(name)) = (
                value.get("id").and_then(serde_yaml_ng::Value::as_str),
                value.get("name").and_then(serde_yaml_ng::Value::as_str),
            ) {
                names.insert(id.to_owned(), name.to_owned());
            }
            if let Some(insert) = value.get("insert") {
                collect_row_names(insert, names);
            }
            if value.get("group").and_then(serde_yaml_ng::Value::as_bool) == Some(true)
                && let Some(config) = value.get("config")
            {
                collect_row_names(config, names);
            }
        }
        _ => {}
    }
}

/// Resolves module names for patch rows that only override enablement.
///
/// The profile/home patch view may carry a switch-only row (`id` +
/// `disabled`) with no `name`; the boot composition still knows the
/// module from the entry and manifest bundle layers.
fn bundle_module_names(profile: &Profile) -> std::collections::HashMap<String, String> {
    use fr_config::{EntryKind, builtin_bundle_extras, builtin_bundle_yaml, read_profile_manifest};

    fn collect_bundle(bundle: &str, names: &mut std::collections::HashMap<String, String>) {
        if let Some(yaml) = builtin_bundle_yaml(bundle)
            && let Ok(document) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml)
        {
            collect_row_names(&document, names);
        }
    }

    let mut names = std::collections::HashMap::new();
    let profile_name = profile
        .dir
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default();
    let entry = EntryKind::for_profile(profile_name);
    let entry_name = entry.bundle_name();
    collect_bundle(entry_name, &mut names);
    for extra in builtin_bundle_extras(entry_name) {
        collect_bundle(extra, &mut names);
    }
    for bundle in read_profile_manifest("fr", &profile.dir).unwrap_or_default() {
        collect_bundle(&bundle, &mut names);
    }
    names
}

/// The list rows for the patch view, in composition order.
///
/// A switch-only patch row borrows its module name from the earlier patch
/// rows or the boot bundle layers so the inventory does not silently drop
/// the disablement.
fn plugin_rows(profile: &Profile) -> Result<Vec<Value>, String> {
    let rows = composed_rows(profile)?;
    let mut names = bundle_module_names(profile);
    for row in &rows {
        if let (Some(id), Some(name)) = (row_string(row, "id"), row_string(row, "name")) {
            names.insert(id.to_owned(), name.to_owned());
        }
    }
    let winners = winner_rows(rows);
    Ok(winners
        .into_iter()
        .filter_map(|(id, row)| {
            let fallback = names.get(&id).map(String::as_str);
            plugin_row(&id, &row, fallback)
        })
        .collect())
}

/// Whether the row holds only scalar `id`/`disabled` switches (the dsh
/// `onlySwitch` minus the anchor half).
fn only_switch(row: &serde_yaml_ng::Value) -> bool {
    let Some(mapping) = row.as_mapping() else {
        return false;
    };
    mapping.iter().all(|(key, value)| {
        key.as_str()
            .is_some_and(|key| key == "id" || key == "disabled")
            && !matches!(
                value,
                serde_yaml_ng::Value::Sequence(_)
                    | serde_yaml_ng::Value::Mapping(_)
                    | serde_yaml_ng::Value::Tagged(_)
            )
    })
}

/// The row's literal `disabled` value (`!!js` rows never match, so
/// their override is kept — the dsh comment, carried).
fn literal_disabled(row: &serde_yaml_ng::Value) -> Option<bool> {
    row.get("disabled").and_then(serde_yaml_ng::Value::as_bool)
}

/// Whether the profile patch rows without the skipped one (or all of
/// them) already leave the id disabled exactly as requested. The
/// bundle patches are invisible to the disk face, so the composition
/// is the profile rows alone (the dsh `implied` minus the bundle
/// layers).
fn implied_disabled(
    rows: &[serde_yaml_ng::Value],
    skip: Option<usize>,
    id: &str,
    enabled: bool,
) -> bool {
    rows.iter()
        .enumerate()
        .rev()
        .filter(|(index, _)| Some(*index) != skip)
        .find(|(_, row)| row_string(row, "id") == Some(id))
        .and_then(|(_, row)| literal_disabled(row))
        .is_some_and(|disabled| disabled != enabled)
}

/// Replaces the last matching override or appends one after the
/// existing rows (dsh `writePluginEnabled`, minus the comment- and
/// anchor-preserving half — PRD 19.2 item 30). Returns whether the
/// file changed.
///
/// # Errors
///
/// The read, parse, or write refusal.
fn write_plugin_enabled(
    patch: &std::path::Path,
    id: &str,
    name: &str,
    enabled: bool,
) -> Result<bool, String> {
    let text = match fr_fs_util::read_to_string_bounded(
        patch,
        fr_fs_util::CONFIG_LIMIT,
        "plugin inventory read",
    ) {
        Ok(text) => text,
        Err(error) if error.is_not_found() => "[]\n".to_owned(),
        Err(error) => return Err(error.to_string()),
    };
    let mut document: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&text).map_err(|error| error.to_string())?;
    let Some(rows) = document.as_sequence_mut() else {
        return Err("Profile patch must be a YAML sequence".to_owned());
    };
    let mut target: Option<usize> = None;
    for (index, row) in rows.iter().enumerate() {
        let matched = row_string(row, "id") == Some(id)
            && row.get("insert").is_none()
            && row_string(row, "name").is_none_or(|found| found == name);
        if matched {
            target = Some(index);
        }
    }
    let changed = match target {
        Some(index) => {
            let row = rows[index].clone();
            if only_switch(&row) && implied_disabled(rows, Some(index), id, enabled) {
                rows.remove(index);
                true
            } else if literal_disabled(&row) == Some(!enabled) {
                false
            } else {
                if let Some(mapping) = rows[index].as_mapping_mut() {
                    mapping.insert(
                        serde_yaml_ng::Value::String("disabled".to_owned()),
                        serde_yaml_ng::Value::Bool(!enabled),
                    );
                }
                true
            }
        }
        None => {
            if implied_disabled(rows, None, id, enabled) {
                false
            } else {
                let mut row = serde_yaml_ng::Mapping::new();
                row.insert(
                    serde_yaml_ng::Value::String("id".to_owned()),
                    serde_yaml_ng::Value::String(id.to_owned()),
                );
                row.insert(
                    serde_yaml_ng::Value::String("disabled".to_owned()),
                    serde_yaml_ng::Value::Bool(!enabled),
                );
                rows.push(serde_yaml_ng::Value::Mapping(row));
                true
            }
        }
    };
    if !changed {
        return Ok(false);
    }
    let rendered = serde_yaml_ng::to_string(&document).map_err(|error| error.to_string())?;
    std::fs::write(patch, rendered).map_err(|error| error.to_string())?;
    Ok(true)
}

/// One whole change result with the no-HMR application (the dsh
/// `change()` initial value) and the restart reason under
/// `restart-required`.
#[must_use]
pub fn change_result(
    changed: bool,
    stage: &str,
    target: &str,
    enabled: Option<bool>,
    error: Option<Value>,
) -> Value {
    let mut result = json!({
        "changed": changed,
        "application": if error.is_some() { "failed" } else { "restart-required" },
        "stage": stage,
        "target": target,
    });
    if let Some(enabled) = enabled {
        result["enabled"] = json!(enabled);
    }
    match error {
        Some(error) => result["error"] = error,
        None => result["restartReason"] = json!("no-hmr"),
    }
    result
}

/// One `ManagementError` value (the 13-code union; fr never emits
/// `incompatible-version`).
#[must_use]
pub fn management_error(code: &str, diagnostic: Option<String>) -> Value {
    let mut error = json!({ "code": code });
    if let Some(diagnostic) = diagnostic {
        error["diagnostic"] = json!(diagnostic);
    }
    error
}

/// The `pluginInventory.list` face (the dsh `@Remote list`).
///
/// The read-only assembly snapshot; the `managementAvailable` flag
/// rides the manager service's presence, which the caller supplies
/// (the web assembly mounts it). The `agentPresets` groups are the
/// adapter's join (the registry compositions read; this engine answers
/// the empty list placeholder the adapter overwrites).
///
/// # Errors
///
/// The patch-view refusal.
pub fn inventory_list(profile: Option<&Profile>) -> Result<Value, String> {
    let Some(profile) = profile else {
        return Ok(json!({ "entries": [], "agentPresets": [] }));
    };
    let entries = plugin_rows(profile)?
        .into_iter()
        .map(|mut entry| {
            // The inventory row drops the patchId (the manager-only
            // write-target field).
            if let Some(map) = entry.as_object_mut() {
                map.remove("patchId");
            }
            entry
        })
        .collect::<Vec<_>>();
    Ok(json!({ "entries": entries, "agentPresets": [] }))
}

/// The `pluginManager.listPlugins` face (the dsh `@Remote` over the
/// disk rows; the offset/limit gate rides the adapter).
///
/// # Errors
///
/// The patch-view refusal.
pub fn manager_list_plugins(profile: Option<&Profile>) -> Result<Value, String> {
    let Some(profile) = profile else {
        return Ok(json!({ "rows": [] }));
    };
    Ok(json!({ "rows": plugin_rows(profile)? }))
}

/// The `pluginManager.setPluginEnabled` face (the dsh `@Remote` over
/// the profile patch write): the unknown-plugin refusal, then the
/// row write.
///
/// # Errors
///
/// The patch-view or write refusal.
pub fn manager_set_plugin_enabled(
    profile: Option<&Profile>,
    id: &str,
    enabled: bool,
) -> Result<Value, String> {
    let Some(profile) = profile else {
        return Ok(change_result(
            false,
            "enable",
            id,
            Some(enabled),
            Some(management_error(
                "unknown-plugin",
                Some(String::from(
                    "plugin_manager requires an active profile: set FR_PROFILE",
                )),
            )),
        ));
    };
    let rows = plugin_rows(profile)?;
    let name = if let Some(row) = rows.iter().find(|row| row["entryId"] == json!(id)) {
        row["moduleName"].as_str().unwrap_or_default().to_owned()
    } else if let Some(name) = bundle_module_names(profile).get(id).cloned() {
        // A bundle-shipped row (an optional bundle such as
        // `session-auto-resume`) is addressable before the patch names it:
        // the shipped bundle layer supplies the module name.
        name
    } else {
        return Ok(change_result(
            false,
            "enable",
            id,
            Some(enabled),
            Some(management_error("unknown-plugin", None)),
        ));
    };
    let changed = write_plugin_enabled(&profile.patch, id, &name, enabled)?;
    let mut result = change_result(changed, "enable", id, Some(enabled), None);
    // The higher home layer can override the profile patch row: the saved
    // write is then not in effect (the dsh `overridden` application outcome).
    let effective = plugin_rows(profile)?
        .into_iter()
        .find(|row| row["entryId"] == json!(id))
        .and_then(|row| row["enabled"].as_bool());
    if effective.is_some_and(|current| current != enabled) {
        result["application"] = json!("overridden");
        if let Some(map) = result.as_object_mut() {
            map.remove("restartReason");
        }
        result["nextStep"] = json!(
            "Saved, but a higher-priority layer such as the agent preset overrides it; tell the user it is not in effect."
        );
    }
    Ok(result)
}

/// The `pluginManager.setBundleEnabled` face: every enable — and every
/// disable of an unselected name — refuses through the dsh not-bundle
/// arm (the step-5 ruling).
///
/// # Errors
///
/// The manifest read refusal.
pub fn manager_set_bundle_enabled(
    profile: Option<&Profile>,
    name: &str,
    enabled: bool,
) -> Result<Value, String> {
    let selected = profile.map_or_else(Vec::new, |profile| {
        let text = fr_fs_util::read_to_string_bounded(
            &profile.manifest,
            fr_fs_util::CONFIG_LIMIT,
            "plugin inventory read",
        )
        .unwrap_or_default();
        let document: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&text).unwrap_or(serde_yaml_ng::Value::Null);
        document
            .get("bundles")
            .and_then(serde_yaml_ng::Value::as_sequence)
            .into_iter()
            .flatten()
            .filter_map(serde_yaml_ng::Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    let not_bundle = enabled || !selected.iter().any(|seen| seen == name);
    Ok(change_result(
        false,
        "enable",
        name,
        Some(enabled),
        not_bundle.then(|| management_error("not-bundle", None)),
    ))
}

/// The `pluginManager.removeBundle` face: the bundle carrier is
/// invisible, so the dsh not-removable arm is constant.
#[must_use]
pub fn manager_remove_bundle(name: &str) -> Value {
    change_result(
        false,
        "remove",
        name,
        None,
        Some(management_error("not-removable", None)),
    )
}

/// The install/exemption/registries/inspect structured refusals (the
/// carrierless faces; PRD 19.2 item 31).
#[must_use]
pub fn refuse_kind(kind: &str, target: &str) -> Value {
    let (diagnostic, code) = match kind {
        "installBundle" => (INSTALL_NO_CARRIER, "operation-error"),
        "setVersionExemption" => (EXEMPTIONS_WRITE_NO_CARRIER, "operation-error"),
        "listVersionExemptions" => (EXEMPTIONS_READ_NO_CARRIER, "operation-error"),
        "registries" => (REGISTRIES_NO_CARRIER, "operation-error"),
        _ => (INSPECT_NO_CARRIER, "operation-error"),
    };
    if kind == "listVersionExemptions" {
        // The read action has no ChangeResult shape: the dsh read
        // answers a plain refusal (the step-5 shape ruling).
        return json!({ "ok": false, "error": { "code": code, "diagnostic": diagnostic } });
    }
    change_result(
        false,
        if kind == "installBundle" {
            "install"
        } else {
            "enable"
        },
        target,
        None,
        Some(management_error(code, Some(diagnostic.to_owned()))),
    )
}

/// Whether one method name is a `pluginManager` face this engine owns.
#[must_use]
pub const fn manager_owns(method: u32) -> bool {
    matches!(
        method,
        manager::METHOD_LIST_PLUGINS
            | manager::METHOD_SET_PLUGIN_ENABLED
            | manager::METHOD_SET_BUNDLE_ENABLED
            | manager::METHOD_LIST_BUNDLES
            | manager::METHOD_REMOVE_BUNDLE
            | manager::METHOD_INSTALL_BUNDLE
            | manager::METHOD_WAIT_FOR_INSTALL
            | manager::METHOD_CANCEL_INSTALL
            | manager::METHOD_LIST_VERSION_EXEMPTIONS
            | manager::METHOD_SET_VERSION_EXEMPTION
            | manager::METHOD_REGISTRIES
            | manager::METHOD_INSPECT
    )
}

/// Whether one method name is an `pluginInventory` face this engine owns.
#[must_use]
pub const fn inventory_owns(method: u32) -> bool {
    method == inventory::METHOD_LIST
}

#[cfg(test)]
mod tests {
    use super::{Profile, inventory_list};
    use std::path::PathBuf;

    fn profile_with_patch(patch: &str) -> (PathBuf, Profile) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "fr-plugin-inventory-{}-{unique}",
            std::process::id()
        ));
        let dir = root.join("profiles").join("tui");
        std::fs::create_dir_all(&dir).expect("profile directory");
        let manifest = dir.join("profile.yml");
        std::fs::write(&manifest, "bundles: []\n").expect("profile manifest");
        let patch_path = dir.join("fr.patch.yml");
        std::fs::write(&patch_path, patch).expect("profile patch");
        let profile = Profile {
            dir,
            patch: patch_path,
            home_patch: root.join("fr.patch.yml"),
            manifest,
        };
        (root, profile)
    }

    #[test]
    fn bundle_shipped_optional_row_is_addressable_before_the_patch_names_it() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "fr-plugin-inventory-web-{}-{unique}",
            std::process::id()
        ));
        let dir = root.join("profiles").join("web");
        std::fs::create_dir_all(&dir).expect("profile directory");
        let manifest = dir.join("profile.yml");
        std::fs::write(&manifest, "bundles: []\n").expect("profile manifest");
        let patch = dir.join("fr.patch.yml");
        std::fs::write(&patch, "[]\n").expect("profile patch");
        let profile = Profile {
            dir,
            patch: patch.clone(),
            home_patch: root.join("fr.patch.yml"),
            manifest,
        };
        let reply = super::manager_set_plugin_enabled(Some(&profile), "session-auto-resume", true)
            .expect("set answer");
        assert_eq!(reply["changed"], serde_json::json!(true), "{reply}");
        assert!(reply.get("error").is_none(), "{reply}");
        let text = std::fs::read_to_string(&patch).expect("patch read");
        assert!(text.contains("session-auto-resume"), "{text}");
        assert!(text.contains("disabled: false"), "{text}");
        // A home-layer override wins over the profile patch write.
        std::fs::write(
            &profile.home_patch,
            "- id: session-auto-resume\n  disabled: true\n",
        )
        .expect("home patch");
        let overridden =
            super::manager_set_plugin_enabled(Some(&profile), "session-auto-resume", true)
                .expect("overridden answer");
        assert_eq!(
            overridden["application"],
            serde_json::json!("overridden"),
            "{overridden}"
        );
        assert!(
            overridden["nextStep"]
                .as_str()
                .is_some_and(|text| text.contains("higher-priority layer")),
            "{overridden}"
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn switch_only_patch_row_keeps_its_bundle_module_name() {
        let (root, profile) = profile_with_patch("- id: workflow-ptc\n  disabled: true\n");
        let value = inventory_list(Some(&profile)).expect("inventory list");
        let entries = value["entries"].as_array().expect("entries");
        let row = entries
            .iter()
            .find(|row| row["entryId"] == "workflow-ptc")
            .expect("switch-only row is listed");
        assert_eq!(row["moduleName"], "fr-workflow-ptc");
        assert_eq!(row["enabled"], false);
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
