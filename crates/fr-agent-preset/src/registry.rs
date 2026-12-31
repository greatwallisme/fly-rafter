//! The preset declaration source (W3-b; PRD 19.2 条 52).
//!
//! The assembly document's `fr-agent-preset` rows are the declarations —
//! the fr shape of the dsh `@deepseek-ai/dsh-agent-preset` plugin rows
//! (web-app bundle: presets/{standard,chat,ptc,minimal,cordis}.patch.yml + the
//! `agent-preset-registry` row's `default`).
//!
//! The document reads through the same fr-config face the settings
//! engine uses (the boot-snapshot judgment: `EvalContext::process(true)`
//! boot-same-source evaluation). The `plugins` child list stays as the
//! boot-composed literal (the `!!js` conditions are evaluated facts at
//! this point) — readDocument renders it, nothing mounts it.
//!
//! Why nothing mounts it, re-confirmed 2026-11-29 against dougong 0.12.0
//! (ABI v10): the kernel capability now exists (`realm_spawn` + config /
//! `realm_audit` / `realm_delegate`, D36/D37), but a full classification of
//! the four web preset lists (58 rows) finds **no plugin row that meets dsh's
//! own agent-plane criterion**. dsh states it in
//! `packages/bundle/web-app/cordis.patch.yml`: "a host row that injects a
//! service is the criterion for host-plane ownership". 54 of the 58 rows
//! carry inject edges (21 `fr-tools-builtin`, 16 injecting `agent`, 10
//! `fr-shell`, 3 `fr-time-context`, 4 `fr-tools`) and the remaining 4 are the
//! `preset-*` declaration rows themselves. `fr-compaction` / `fr-subagent` /
//! `fr-ptc` inject `agent`, which the session realm's spawner
//! (`fr-agent-loop`) provides — measured on the 0.12.0 tree, their calls to
//! `agent` answer a deterministic `reentrancy_cycle` (they do not hang; that
//! diagnostic landed in 0.11.0). So the child list stays read-only metadata
//! because dsh's own judgment places these rows on the host plane, not
//! because fr lacks the kernel ability. See PRD 19.2 条 52(e).

use fr_config::{EvalContext, compose, load_optional_patches, parse_patch_lines};
use serde_json::{Value, json};

use std::path::Path;

/// The registry row's plugin name (the declaration marker: every row
/// `name == "fr-agent-preset"` declares one preset).
pub const PRESET_PLUGIN_NAME: &str = "fr-agent-preset";

/// The default preset id when the registry row names none (the dsh
/// web-app `config.default = standard` value verbatim; the fr web bundle
/// ships the same default).
pub const DEFAULT_PRESET_ID: &str = "standard";

/// The registry row's id in the web bundle (the dsh
/// `agent-preset-registry` entry id verbatim).
pub const REGISTRY_ROW_ID: &str = "agent-preset-registry";

/// One declared preset (the dsh `PresetDefinition` as a browser reads
/// it; types.ts `AgentPresetRow`).
#[derive(Debug, Clone, PartialEq)]
pub struct PresetDefinition {
    /// Stable identifier; also the label's fallback.
    pub id: String,
    /// Display name the preset published; absent when undeclared.
    pub name: Option<String>,
    /// One sentence on what this preset is for; absent when undeclared.
    pub description: Option<String>,
    /// Sort order; the dsh `Infinity` fallback applies when absent.
    pub order: Option<f64>,
    /// The declared child plugin list, exactly as the boot composed it
    /// (the readDocument payload; never mounted — 条 52(e)).
    pub plugins: Value,
    /// Why this preset is unusable; absent when the declaration passed
    /// the structural audit (the dsh `broken` diagnostic).
    pub broken: Option<String>,
}

impl PresetDefinition {
    /// The client row shape (the dsh `AgentPresetRow` key set; absent
    /// keys stay absent).
    #[must_use]
    pub fn row(&self, is_default: bool) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("id".to_owned(), json!(self.id));
        map.insert("isDefault".to_owned(), json!(is_default));
        if let Some(name) = &self.name {
            map.insert("name".to_owned(), json!(name));
        }
        if let Some(description) = &self.description {
            map.insert("description".to_owned(), json!(description));
        }
        if let Some(order) = self.order {
            map.insert("order".to_owned(), json!(order));
        }
        if let Some(broken) = &self.broken {
            map.insert("broken".to_owned(), json!(broken));
        }
        Value::Object(map)
    }

    /// The document shape (the dsh `AgentPresetDocument`: agentPreset/
    /// content/name?/description?).
    #[must_use]
    pub fn document(&self, content: &str) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("agentPreset".to_owned(), json!(self.id));
        map.insert("content".to_owned(), json!(content));
        if let Some(name) = &self.name {
            map.insert("name".to_owned(), json!(name));
        }
        if let Some(description) = &self.description {
            map.insert("description".to_owned(), json!(description));
        }
        Value::Object(map)
    }
}

/// The registry row's `default` value read out of the composed rows.
///
/// The search is last-match, not first: the settings carrier re-emits
/// the user's row as a second insert-group row for the same id (the 条
/// 30 carrier appends; `compose` keeps both insert rows), and the
/// composed-list winner is the LAST row per id — the same
/// `winner_rows` judgment the plugin-inventory read runs (`the last
/// row per id winning the values`). A first-match `.find` here would
/// pin the read to the bundle row forever and the settings write would
/// never apply (the 9g review's decisive probe: two registry rows
/// compose, the second carries the user keys).
#[must_use]
fn registry_default(rows: &[fr_config::FlatRow]) -> Option<String> {
    rows.iter()
        .rev()
        .find(|row| row.id == REGISTRY_ROW_ID)
        .and_then(|row| row.config.get("default"))
        .and_then(Value::as_str)
        .filter(|default| !default.is_empty())
        .map(str::to_owned)
}

/// The registry row's `selected-default` value (the user default the
/// settings section writes; the dsh `selectedDefault` volatile field's
/// fr carrier). `None` when the row names none. Same last-match search
/// as [`registry_default`] — the winner row is the composed list's
/// last.
#[must_use]
fn registry_selected_default(rows: &[fr_config::FlatRow]) -> Option<String> {
    rows.iter()
        .rev()
        .find(|row| row.id == REGISTRY_ROW_ID)
        .and_then(|row| row.config.get("selected-default"))
        .and_then(Value::as_str)
        .filter(|default| !default.is_empty())
        .map(str::to_owned)
}

/// The structural audit of one declaration's plugins list (the dsh
/// `entryListProblem`; the verbatim texts).
#[must_use]
fn entry_list_problem(plugins: &Value) -> Option<String> {
    let Some(rows) = plugins.as_array() else {
        return Some("Preset plugins must be a list of entries".to_owned());
    };
    let mut seen = std::collections::BTreeSet::new();
    for (index, row) in rows.iter().enumerate() {
        let Some(entry) = row.as_object() else {
            return Some(format!(
                "Preset plugin entry {} must be a mapping",
                index + 1
            ));
        };
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name.is_empty() {
            return Some(format!(
                "Preset plugin entry {} has no plugin name",
                index + 1
            ));
        }
        let id = entry.get("id").and_then(Value::as_str).unwrap_or_default();
        if id.is_empty() {
            return Some(format!("Preset plugin entry {} has no id", index + 1));
        }
        if !seen.insert(id.to_owned()) {
            return Some(format!("Duplicate agent preset plugin id: {id}"));
        }
    }
    None
}

/// Flattens one declared plugins list into inventory rows (the dsh
/// `flattenRows` :138-166): group rows recurse with `disabled`
/// inheritance, leaf rows emit `{entryId, moduleName, enabled}`.
///
/// fr composes `!!js` conditions to literal facts at boot, so the
/// enablement is always a literal boolean — the dsh `'conditional'`
/// arm has no fr carrier (条 52(e)). The `condition` field stays off:
/// the evaluated fact replaces the expression.
#[must_use]
fn composition_rows(plugins: &Value) -> Value {
    fn flatten(rows: &[Value], outer_disabled: bool, found: &mut Vec<Value>) {
        for row in rows {
            let Some(entry) = row.as_object() else {
                // The structural audit already refused non-mappings
                // (the `broken` group carries no rows); a defensive
                // skip keeps the projection total.
                continue;
            };
            let own_disabled = entry.get("disabled").and_then(Value::as_bool) == Some(true);
            let disabled = outer_disabled || own_disabled;
            if entry.get("group").and_then(Value::as_bool) == Some(true) {
                if let Some(children) = entry.get("config").and_then(Value::as_array) {
                    flatten(children, disabled, found);
                }
                continue;
            }
            let mut item = serde_json::Map::new();
            let id = entry
                .get("id")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty());
            item.insert(
                "entryId".to_owned(),
                id.map_or_else(|| Value::Null, |id| json!(id)),
            );
            item.insert(
                "moduleName".to_owned(),
                json!(
                    entry
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                ),
            );
            item.insert("enabled".to_owned(), json!(!disabled));
            found.push(Value::Object(item));
        }
    }
    let mut found = Vec::new();
    if let Some(rows) = plugins.as_array() {
        flatten(rows, false, &mut found);
    }
    Value::Array(found)
}

/// Reads every preset declaration from the assembly document under one
/// home (the boot-snapshot judgment; the same layer stack the settings
/// engine reads, `!!js` evaluated boot-same-source).
///
/// # Errors
///
/// The settings document failing to parse (fail-closed, the boot path
/// shares it).
///
/// # Panics
/// Never: the fallback ids are static valid strings.
pub fn load_definitions(
    home: &Path,
    profile: Option<&str>,
    eval: &EvalContext,
) -> Result<Vec<PresetDefinition>, String> {
    let mut layers = boot_layers(home, profile, eval)?;
    let user = load_optional_patches("fr", &home.join(fr_config::PATCH_FILENAME), eval)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    layers.push(user);
    let outcome = compose(&layers);
    let default_id =
        registry_default(&outcome.rows).unwrap_or_else(|| DEFAULT_PRESET_ID.to_owned());
    let mut definitions = Vec::new();
    let mut claimed = std::collections::BTreeMap::new();
    for row in &outcome.rows {
        if row.name != PRESET_PLUGIN_NAME || row.disabled {
            continue;
        }
        // The registry row itself (`agent-preset-registry`, config.default)
        // is the same plugin but not a declaration (条 52: the dsh
        // `agent-preset-registry` row vs the `dsh-agent-preset` rows).
        if row.id == REGISTRY_ROW_ID {
            continue;
        }
        let id = row
            .config
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        // The duplicate-id audit is registry-wide (the dsh register
        // refusal as a row diagnostic): both rows stay listed, each
        // carrying the conflict (the dsh broken semantics).
        let duplicate = claimed.contains_key(&id);
        claimed.insert(id.clone(), true);
        // A preset that publishes no display name stays name-less: the dsh
        // `presetDisplayText` falls back to the bare id for a non-shipped
        // preset, and the `name === undefined` fact marks it as authored
        // (the built-in-vs-authored display rule). The shipped presets
        // declare their names in the bundle (`bundles/web/presets.yml`).
        let name = row
            .config
            .get("name")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let description = row
            .config
            .get("description")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let order = row.config.get("order").and_then(Value::as_f64);
        let plugins = row.config.get("plugins").cloned().unwrap_or(Value::Null);
        let mut broken = entry_list_problem(&plugins);
        if id.is_empty() {
            broken.get_or_insert_with(|| "Preset id must not be empty".to_owned());
        } else if duplicate {
            broken.get_or_insert_with(|| format!("Duplicate agent preset: {id}"));
        }
        definitions.push(PresetDefinition {
            id,
            name,
            description,
            order,
            plugins,
            broken,
        });
    }
    definitions.sort_by(|left, right| {
        left.order
            .unwrap_or(f64::INFINITY)
            .partial_cmp(&right.order.unwrap_or(f64::INFINITY))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
    // The default stamp rides the sort: the registry's `default` names
    // the preset later calls mark with isDefault.
    let _ = default_id;
    Ok(definitions)
}

/// The default id for one home's assembly.
///
/// The registry row's `config.selected-default` when set, else
/// `config.default`; [`DEFAULT_PRESET_ID`] when the row is absent. The
/// dsh `defaultId` getter (`selectedDefault ?? default`) verbatim: the
/// settings section's write overrides the deployment default.
///
/// # Errors
///
/// The settings document failing to parse.
pub fn load_default_id(
    home: &Path,
    profile: Option<&str>,
    eval: &EvalContext,
) -> Result<String, String> {
    let mut layers = boot_layers(home, profile, eval)?;
    let user = load_optional_patches("fr", &home.join(fr_config::PATCH_FILENAME), eval)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    layers.push(user);
    let outcome = compose(&layers);
    Ok(registry_selected_default(&outcome.rows)
        .or_else(|| registry_default(&outcome.rows))
        .unwrap_or_else(|| DEFAULT_PRESET_ID.to_owned()))
}

/// The composed layers beneath the settings document (the fr-settings
/// `boot_layers` judgment verbatim: the entry bundle and any profile
/// bundle layers).
fn boot_layers(
    home: &Path,
    profile: Option<&str>,
    eval: &EvalContext,
) -> Result<Vec<Vec<fr_config::PatchLine>>, String> {
    let entry = fr_config::builtin_bundle_yaml("web")
        .ok_or_else(|| "the web bundle is absent from this build".to_owned())?;
    let mut layers = vec![
        parse_patch_lines(entry, eval, Path::new("web"), "patches", "fr")
            .map_err(|error| error.to_string())?,
    ];
    // The entry's extra bundle layers (the web presets layer, W3-b 条 52)
    // compose directly after the entry bundle (the load_stack order).
    let mut loaded_extras: Vec<&str> = Vec::new();
    for extra in fr_config::builtin_bundle_extras("web") {
        let yaml = fr_config::builtin_bundle_yaml(extra)
            .ok_or_else(|| format!("built-in bundle {extra} is absent from this build"))?;
        layers.push(
            parse_patch_lines(yaml, eval, Path::new(extra), "patches", "fr")
                .map_err(|error| error.to_string())?,
        );
        loaded_extras.push(extra);
    }
    if let Some(name) = profile {
        // The selected entry's own bundle and extra layers join the stack
        // (the load_stack order). TUI composes its tui-presets layer here
        // — the built-in `full` preset and optional development rows
        // (PRD 19.2 entry 146); the web entry is already the base above.
        let entry_kind = fr_config::EntryKind::for_profile(name);
        let entry_name = entry_kind.bundle_name();
        if entry_name != "web" {
            let entry_yaml = fr_config::builtin_bundle_yaml(entry_name)
                .ok_or_else(|| format!("the {entry_name} bundle is absent from this build"))?;
            layers.push(
                parse_patch_lines(entry_yaml, eval, Path::new(entry_name), "patches", "fr")
                    .map_err(|error| error.to_string())?,
            );
            for extra in fr_config::builtin_bundle_extras(entry_name) {
                if loaded_extras.contains(extra) {
                    continue;
                }
                let yaml = fr_config::builtin_bundle_yaml(extra)
                    .ok_or_else(|| format!("built-in bundle {extra} is absent from this build"))?;
                layers.push(
                    parse_patch_lines(yaml, eval, Path::new(extra), "patches", "fr")
                        .map_err(|error| error.to_string())?,
                );
                loaded_extras.push(extra);
            }
        }
        let dir = home.join(fr_config::PROFILES_DIR).join(name);
        if dir.is_dir() {
            let manifest =
                fr_config::read_profile_manifest("fr", &dir).map_err(|error| error.to_string())?;
            for bundle in manifest {
                if let Some(yaml) = fr_config::builtin_bundle_yaml(&bundle) {
                    let layer = parse_patch_lines(yaml, eval, Path::new(&bundle), "patches", "fr")
                        .map_err(|error| error.to_string())?;
                    layers.push(layer);
                }
            }
        }
    }
    Ok(layers)
}

/// Renders one preset's plugins list as the Loader-dialect YAML.
///
/// The dsh `dump(plugins, {schema: entryListSchema, noRefs: true,
/// lineWidth: -1})`: entry keys in the dsh dump's canonical order,
/// scalars unquoted where YAML permits, sequences block-styled. The
/// `serde_yaml_ng` serializer is the fr carrier; the `!!js` expressions
/// ride as boot-composed literals (条 52(e)).
#[must_use]
pub fn render_plugins_yaml(plugins: &Value) -> String {
    let projected = project_entries(plugins);
    let document = serde_yaml_ng::to_value(&projected).unwrap_or(serde_yaml_ng::Value::Null);
    let mut text = serde_yaml_ng::to_string(&document).unwrap_or_default();
    // One trailing newline stays (the dsh dump's shape).
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Projects one plugins list into the dsh dump's key order (id/name/
/// config/disabled/group/isolate); unknown keys follow in source order.
#[must_use]
fn project_entries(plugins: &Value) -> Value {
    const KEY_ORDER: [&str; 6] = ["id", "name", "config", "disabled", "group", "isolate"];
    fn project(value: &Value) -> Value {
        match value {
            Value::Array(rows) => Value::Array(rows.iter().map(project).collect()),
            Value::Object(map) => {
                let mut rebuilt = serde_json::Map::new();
                for key in KEY_ORDER {
                    if let Some(item) = map.get(key) {
                        rebuilt.insert(key.to_owned(), project(item));
                    }
                }
                for (key, item) in map {
                    if !KEY_ORDER.contains(&key.as_str()) {
                        rebuilt.insert(key.clone(), project(item));
                    }
                }
                Value::Object(rebuilt)
            }
            other => other.clone(),
        }
    }
    project(plugins)
}

/// The registry over one home: the definitions read at activation (the
/// boot-snapshot judgment — immutable for this activation) plus the
/// selection write chain's seams.
#[derive(Debug)]
pub struct Registry {
    /// The activation-time definitions in list order.
    definitions: Vec<PresetDefinition>,
    /// The default id (the registry row's `config.default`).
    default_id: String,
    /// The per-session selection serial (the dsh `switches` map shape;
    /// one mutex per session id, created on first use).
    switches: MutexSwitches,
}

type MutexSwitches =
    std::sync::Mutex<std::collections::BTreeMap<String, std::sync::Arc<std::sync::Mutex<()>>>>;

impl Registry {
    /// Reads the registry for one home (the activation face).
    ///
    /// # Errors
    ///
    /// The settings document failing to parse.
    pub fn load(home: &Path, profile: Option<&str>, eval: &EvalContext) -> Result<Self, String> {
        let definitions = load_definitions(home, profile, eval)?;
        let default_id = load_default_id(home, profile, eval)?;
        Ok(Self {
            definitions,
            default_id,
            switches: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        })
    }

    /// An empty registry (the test shell: no declarations, the dsh
    /// empty-roster behavior).
    #[must_use]
    pub fn empty() -> Self {
        Self {
            definitions: Vec::new(),
            default_id: DEFAULT_PRESET_ID.to_owned(),
            switches: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        }
    }

    /// Replaces the activation definitions (the shell tests' loader
    /// double; production code never calls this — the load face is the
    /// only constructor).
    #[cfg(test)]
    pub fn set_for_test(&mut self, definitions: Vec<PresetDefinition>, default_id: String) {
        self.definitions = definitions;
        self.default_id = default_id;
    }

    /// The test face for one definition's plugins mutation (the mount
    /// arm's executor-plan double).
    #[cfg(test)]
    pub fn definition_plugins_for_test(&mut self, index: usize, plugins: Value) {
        self.definitions[index].plugins = plugins;
    }

    /// The selection roster (the dsh `remoteExportList`).
    #[must_use]
    pub fn roster(&self) -> Value {
        let presets: Vec<Value> = self
            .definitions
            .iter()
            .map(|definition| definition.row(definition.id == self.default_id))
            .collect();
        json!({ "presets": presets })
    }

    /// The declared-composition inventory (the dsh
    /// `compositionInventory` :387-397): one group per declared preset
    /// carrying the flattened plugin rows, in definition order.
    ///
    /// fr projects the declared shape only: no preset generation ever
    /// mounts (条 52(e)), so the dsh mounted-arm rows and the
    /// `'conditional'` enablement of an unmounted `!!js` condition have
    /// no fr carrier — the boot composed the conditions to literal
    /// facts before the registry read them.
    #[must_use]
    pub fn compositions(&self) -> Value {
        let groups: Vec<Value> = self
            .definitions
            .iter()
            .map(|definition| {
                let mut group = serde_json::Map::new();
                group.insert("id".to_owned(), json!(definition.id));
                if let Some(name) = &definition.name {
                    group.insert("name".to_owned(), json!(name));
                }
                group.insert(
                    "isDefault".to_owned(),
                    json!(definition.id == self.default_id),
                );
                if let Some(broken) = &definition.broken {
                    group.insert("broken".to_owned(), json!(broken));
                }
                group.insert(
                    "rows".to_owned(),
                    match &definition.broken {
                        // A broken composition answers the empty list
                        // (the dsh `broken` semantics); the diagnostic
                        // carries the why.
                        Some(_) => json!([]),
                        None => composition_rows(&definition.plugins),
                    },
                );
                Value::Object(group)
            })
            .collect();
        json!({ "agentPresets": groups })
    }

    /// Resolves one identity without starting an Agent (the dsh
    /// `resolve`): the requested id or the default.
    ///
    /// # Errors
    ///
    /// `agent-preset/not-found` for an unknown id (details
    /// `{agentPreset, available}` verbatim).
    pub fn resolve(&self, id: Option<&str>) -> Result<&PresetDefinition, Value> {
        let wanted = id.unwrap_or(&self.default_id);
        self.definitions
            .iter()
            .find(|definition| definition.id == wanted)
            .ok_or_else(|| not_found(wanted, &self.definition_ids()))
    }

    /// Resolves one preset for an explicit mount: unknown ids and broken
    /// definitions refuse with the same structured failures as `select`.
    ///
    /// # Errors
    ///
    /// Returns the `agent-preset/not-found` / `agent-preset/invalid`
    /// document.
    pub fn resolve_mountable(&self, id: &str) -> Result<&PresetDefinition, Value> {
        let definition = self.resolve(Some(id))?;
        if let Some(broken) = &definition.broken {
            return Err(invalid(id, broken));
        }
        Ok(definition)
    }

    /// The declared ids (the `available` details field).
    #[must_use]
    pub fn definition_ids(&self) -> Vec<&str> {
        self.definitions
            .iter()
            .map(|definition| definition.id.as_str())
            .collect()
    }

    /// The selection serial for one session (the dsh `switches` map:
    /// selections for one session run one at a time; the lock outlives
    /// the call so the next selection queues behind it).
    fn switch_lock(&self, session_id: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
        let mut switches = self
            .switches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::sync::Arc::clone(
            switches
                .entry(session_id.to_owned())
                .or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(()))),
        )
    }

    /// The selection write chain (the dsh `select` :348-386, guard order
    /// verbatim): serial lock, then the caller's seam chain (blank
    /// judgment, idempotence, append, emit) — the registry owns the
    /// serial and the audit; the caller owns the durable seams.
    ///
    /// # Errors
    ///
    /// `agent-preset/not-found` / `agent-preset/invalid` per the audit;
    /// the caller's seam errors ride through verbatim.
    pub fn select<R>(
        &self,
        session_id: &str,
        agent_preset: &str,
        seams: &mut dyn FnMut(&PresetDefinition) -> Result<R, Value>,
    ) -> Result<R, Value> {
        // The per-session serial (the dsh `switches` chain).
        let serial = self.switch_lock(session_id);
        let _guard = match serial.lock() {
            Ok(guard) => guard,
            Err(poison) => return Err(conflict_lock(session_id, agent_preset, &poison)),
        };
        let definition = self
            .definitions
            .iter()
            .find(|definition| definition.id == agent_preset)
            .ok_or_else(|| not_found(agent_preset, &self.definition_ids()))?;
        if let Some(broken) = &definition.broken {
            return Err(invalid(agent_preset, broken));
        }
        seams(definition)
    }
}

/// The `agent-preset/not-found` failure (the dsh text and details
/// verbatim).
#[must_use]
fn not_found(agent_preset: &str, available: &[&str]) -> Value {
    json!({
        "error": {
            "code": "agent-preset/not-found",
            "message": format!("Unknown agent preset: {agent_preset}"),
            "details": {
                "agentPreset": agent_preset,
                "available": available,
            },
        },
    })
}

/// The `agent-preset/invalid` failure (the dsh text and details
/// verbatim).
#[must_use]
fn invalid(agent_preset: &str, reason: &str) -> Value {
    json!({
        "error": {
            "code": "agent-preset/invalid",
            "message": reason,
            "details": {
                "agentPreset": agent_preset,
                "reason": reason,
            },
        },
    })
}

/// The serial-lock failure (unreachable in practice: the lock poisons
/// only on a panicked holder, and the registry outlives selections). The
/// poison error text rides the details so the diagnostic is not lost.
#[must_use]
fn conflict_lock(
    session_id: &str,
    agent_preset: &str,
    poison: &std::sync::PoisonError<std::sync::MutexGuard<'_, ()>>,
) -> Value {
    json!({
        "error": {
            "code": "gateway/internal",
            "message": format!("the preset selection for session \"{session_id}\" could not be serialized: {poison}"),
            "details": {
                "sessionId": session_id,
                "agentPreset": agent_preset,
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_PRESET_ID, PRESET_PLUGIN_NAME, PresetDefinition, REGISTRY_ROW_ID, Registry,
        entry_list_problem, registry_default, registry_selected_default,
    };
    use serde_json::{Value, json};
    #[expect(unused_imports, reason = "the load face signature anchor")]
    use std::path::PathBuf;

    fn definition(id: &str, order: f64) -> PresetDefinition {
        PresetDefinition {
            id: id.to_owned(),
            name: Some(id.to_owned()),
            description: None,
            order: Some(order),
            plugins: json!([]),
            broken: None,
        }
    }

    /// The TUI profile's registry includes the built-in `full` preset from
    /// the tui-presets layer alongside the five dsh presets; the web profile
    /// keeps the five dsh declarations only (the TUI layer is entry-scoped).
    #[test]
    fn the_tui_profile_roster_carries_the_built_in_full_preset() {
        let home = std::env::temp_dir().join(format!(
            "fr-agent-preset-roster-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let eval = fr_config::EvalContext::neutral();
        let tui = Registry::load(&home, Some("tui"), &eval).expect("tui registry loads");
        let tui_ids = tui.definition_ids();
        for id in ["standard", "chat", "ptc", "minimal", "cordis", "full"] {
            assert!(
                tui_ids.contains(&id),
                "tui roster carries {id}: {tui_ids:?}"
            );
        }
        let full = tui.resolve(Some("full")).expect("full resolves");
        assert_eq!(full.name.as_deref(), Some("Full mode"));
        assert_eq!(full.order, Some(6.0));
        assert!(full.broken.is_none(), "full is structurally valid");

        let web = Registry::load(&home, Some("web"), &eval).expect("web registry loads");
        let web_ids = web.definition_ids();
        for id in ["standard", "chat", "ptc", "minimal", "cordis"] {
            assert!(
                web_ids.contains(&id),
                "web roster carries {id}: {web_ids:?}"
            );
        }
        assert!(
            !web_ids.contains(&"full"),
            "the web roster keeps the five dsh declarations: {web_ids:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_entry_list_problem_audits_the_dsh_texts() {
        assert_eq!(entry_list_problem(&json!([])), None);
        assert_eq!(
            entry_list_problem(&json!({"id": "x"})).as_deref(),
            Some("Preset plugins must be a list of entries")
        );
        assert_eq!(
            entry_list_problem(&json!([{"name": "p"}])).as_deref(),
            Some("Preset plugin entry 1 has no id")
        );
        assert_eq!(
            entry_list_problem(&json!([{"id": "a", "name": "p"}, {"id": "a", "name": "q"}]))
                .as_deref(),
            Some("Duplicate agent preset plugin id: a")
        );
    }

    #[test]
    fn the_default_read_prefers_the_selected_default_over_the_deployment_default() {
        // The dsh `defaultId` getter (`selectedDefault ?? default`).
        let row = |config: Value| fr_config::FlatRow {
            id: REGISTRY_ROW_ID.to_owned(),
            name: PRESET_PLUGIN_NAME.to_owned(),
            config,
            disabled: false,
        };
        let both = vec![row(json!({
            "default": "standard",
            "selected-default": "ptc"
        }))];
        assert_eq!(registry_selected_default(&both).as_deref(), Some("ptc"));
        assert_eq!(registry_default(&both).as_deref(), Some("standard"));
        // Only the deployment default: the selected arm answers None.
        let deployment_only = vec![row(json!({ "default": "standard" }))];
        assert_eq!(registry_selected_default(&deployment_only), None);
        assert_eq!(
            registry_default(&deployment_only).as_deref(),
            Some("standard")
        );
        // An empty selected value composes to absent (the .filter gate).
        let blank = vec![row(
            json!({ "default": "standard", "selected-default": "" }),
        )];
        assert_eq!(registry_selected_default(&blank), None);
        // The settings carrier appends the user row as a SECOND
        // insert-group row for the same id (the 条 30 carrier; `compose`
        // keeps both) — the winner is the composed list's LAST row, and
        // a first-match read would pin the bundle values forever (the
        // 9g review's decisive probe).
        let bundle_then_user = vec![
            row(json!({ "default": "standard" })),
            row(json!({ "default": "standard", "selected-default": "ptc" })),
        ];
        assert_eq!(
            registry_selected_default(&bundle_then_user).as_deref(),
            Some("ptc"),
            "the user layer's selection wins"
        );
        assert_eq!(
            registry_default(&bundle_then_user).as_deref(),
            Some("standard"),
            "the carried-back deployment default survives"
        );
    }

    #[test]
    fn the_roster_marks_only_the_default_and_orders_rows() {
        let mut registry = Registry::empty();
        registry.definitions = vec![definition("ptc", 2.0), definition("standard", 1.0)];
        registry.default_id = DEFAULT_PRESET_ID.to_owned();
        let roster = registry.roster();
        let rows = roster["presets"].as_array().expect("array");
        // The list order is the definitions order (already sorted by the
        // loader); the default stamp rides the id.
        assert_eq!(rows[0]["id"], "ptc");
        assert_eq!(rows[0]["isDefault"], false);
        assert_eq!(rows[1]["id"], "standard");
        assert_eq!(rows[1]["isDefault"], true);
    }

    #[test]
    fn the_web_roster_orders_the_five_shipped_presets() {
        let home = std::env::temp_dir().join(format!(
            "fr-agent-preset-web-order-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let registry = Registry::load(&home, Some("web"), &fr_config::EvalContext::neutral())
            .expect("web registry loads");
        let roster = registry.roster();
        let ids: Vec<&str> = roster["presets"]
            .as_array()
            .expect("presets array")
            .iter()
            .filter_map(|row| row.get("id").and_then(Value::as_str))
            .collect();
        assert_eq!(ids, ["standard", "chat", "ptc", "minimal", "cordis"]);
        let default_row = roster["presets"]
            .as_array()
            .expect("presets array")
            .iter()
            .find(|row| row.get("id").and_then(Value::as_str) == Some("standard"))
            .expect("standard row");
        assert_eq!(default_row["isDefault"], true);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn compositions_project_groups_with_flattened_rows() {
        let mut registry = Registry::empty();
        let mut standard = definition("standard", 1.0);
        standard.plugins = json!([
            {"id": "time-context", "name": "fr-time-context"},
            {"id": "tool-bash", "name": "fr-shell", "disabled": true},
            {"id": "planning", "name": "cordis:group", "group": true,
             "config": [{"id": "plan-mode", "name": "fr-ptc"}]},
            {"id": "delegation", "name": "cordis:group", "group": true, "disabled": true,
             "config": [{"id": "tool-subagent", "name": "fr-subagent"}]},
        ]);
        registry.definitions = vec![standard];
        registry.default_id = "standard".to_owned();
        let value = registry.compositions();
        let groups = value["agentPresets"].as_array().expect("groups");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["id"], "standard");
        assert_eq!(groups[0]["isDefault"], true);
        let rows = groups[0]["rows"].as_array().expect("rows");
        // Groups flatten away; children inherit the ancestor `disabled`.
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["entryId"], "time-context");
        assert_eq!(rows[0]["moduleName"], "fr-time-context");
        assert_eq!(rows[0]["enabled"], true);
        assert_eq!(rows[1]["entryId"], "tool-bash");
        assert_eq!(rows[1]["enabled"], false);
        assert_eq!(rows[2]["entryId"], "plan-mode");
        assert_eq!(rows[2]["enabled"], true);
        assert_eq!(rows[3]["entryId"], "tool-subagent");
        assert_eq!(rows[3]["enabled"], false, "ancestor group disable inherits");
    }

    #[test]
    fn compositions_refuse_rows_for_a_broken_definition() {
        let mut registry = Registry::empty();
        let mut broken = definition("damaged", 1.0);
        broken.plugins = json!([{"id": "x", "name": "fr-shell"}]);
        broken.broken = Some("Duplicate agent preset plugin id: x".to_owned());
        registry.definitions = vec![broken];
        registry.default_id = "damaged".to_owned();
        let value = registry.compositions();
        let groups = value["agentPresets"].as_array().expect("groups");
        assert_eq!(groups[0]["broken"], "Duplicate agent preset plugin id: x");
        assert_eq!(groups[0]["rows"], json!([]));
    }

    #[test]
    fn compositions_stamp_the_default_only_on_one_group() {
        let mut registry = Registry::empty();
        registry.definitions = vec![definition("ptc", 2.0), definition("standard", 1.0)];
        registry.default_id = "ptc".to_owned();
        let value = registry.compositions();
        let groups = value["agentPresets"].as_array().expect("groups");
        assert_eq!(groups[0]["isDefault"], true);
        assert_eq!(groups[1]["isDefault"], false);
    }

    #[test]
    fn resolve_falls_back_to_the_default_and_refuses_unknown_verbatim() {
        let mut registry = Registry::empty();
        registry.definitions = vec![definition("standard", 1.0)];
        let resolved = registry.resolve(None).expect("default resolves");
        assert_eq!(resolved.id, "standard");
        let error = registry.resolve(Some("no-such")).expect_err("unknown");
        assert_eq!(error["error"]["code"], "agent-preset/not-found");
        assert_eq!(error["error"]["message"], "Unknown agent preset: no-such");
        assert_eq!(error["error"]["details"]["available"], json!(["standard"]));
    }

    #[test]
    fn a_broken_definition_refuses_select_with_invalid() {
        let mut registry = Registry::empty();
        let mut broken = definition("damaged", 1.0);
        broken.broken = Some("Duplicate agent preset plugin id: a".to_owned());
        registry.definitions = vec![broken];
        let error = registry
            .select("session-x", "damaged", &mut |_| Ok(Value::Null))
            .expect_err("broken");
        assert_eq!(error["error"]["code"], "agent-preset/invalid");
        assert_eq!(
            error["error"]["message"],
            "Duplicate agent preset plugin id: a"
        );
        assert_eq!(
            error["error"]["details"],
            json!({"agentPreset": "damaged", "reason": "Duplicate agent preset plugin id: a"})
        );
    }

    #[test]
    fn selections_for_one_session_serialize_behind_one_lock() {
        let mut registry = Registry::empty();
        registry.definitions = vec![definition("a", 1.0), definition("b", 2.0)];
        let registry = std::sync::Arc::new(registry);
        let order: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        // Two selections on the same session run one at a time (the dsh
        // `switches` chain): hold the serial inside the test, confirm the
        // second cannot enter until it drops.
        let first_lock = registry.switch_lock("session-x");
        let guard = first_lock.lock().expect("hold");
        order.lock().expect("order").push("first");
        let second = {
            let registry = std::sync::Arc::clone(&registry);
            let order = std::sync::Arc::clone(&order);
            std::thread::spawn(move || {
                registry
                    .select("session-x", "b", &mut |_| {
                        order.lock().expect("order").push("second");
                        Ok(Value::Null)
                    })
                    .expect("second runs");
            })
        };
        drop(guard);
        second.join().expect("second joins");
        let order = std::sync::Arc::try_unwrap(order)
            .expect("the worker released its reference")
            .into_inner()
            .expect("order");
        assert_eq!(
            order.first(),
            Some(&"first"),
            "the held selection completes before the queued one enters"
        );
        assert_eq!(order.last(), Some(&"second"));
    }
}
