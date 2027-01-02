// Rust guideline compliant 2026-11-25
//! The settings document engine (PRD 19.2 条 48/49; dsh `SettingsForms`).
//!
//! The document is the profile patch (`<FR_HOME>/fr.patch.yml`, appendix v3
//! §8.4). The namespace model is the fr-side instantiation of the dsh rule
//! "one namespace per profile entry that owns a Config schema": an fr
//! namespace is one composed assembly row, its schema comes from the
//! fr-schema registry (PRD 6.3: every first-party row is declared), its
//! `value` is the composed config, and its `user` section is the row's
//! literal config in the settings document. Writes land as row-level edits
//! of the user layer (the `plugin_manager` 条 30 carrier precedent:
//! parse-edit-rewrite through `serde_yaml_ng`); takes effect on restart
//! (条 48), while the revision counter and the `settings/document-updated`
//! emit stay process-live so the UI state stays coherent.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use fr_config::{EvalContext, PatchLine, compose, load_optional_patches, parse_patch_lines};
use fr_wire::services::settings as wire;

/// The shared empty-object constant the path editor anchors on (a lazily
/// initialized `static` so `unwrap_or` borrows for the whole function
/// instead of dropping a temporary).
static EMPTY_OBJECT: LazyLock<Value> = LazyLock::new(|| Value::Object(Map::new()));

/// The machine-readable refusal this module maps to `settings/rejected`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    /// The dsh wire code (`settings/rejected` / `settings/conflict`).
    pub code: &'static str,
    /// The verbatim dsh message text.
    pub message: String,
    /// The details document (`{ns}` / `{ns, expected, actual}`).
    pub details: Value,
}

impl SettingsError {
    /// A `settings/rejected` refusal with the dsh `{ns}` details shape.
    fn rejected(ns: &str, message: impl Into<String>) -> Self {
        Self {
            code: wire::CODE_REJECTED,
            message: message.into(),
            details: json!({ "ns": ns }),
        }
    }

    /// The `settings/conflict` refusal (dsh `SettingsConflictError` mapping;
    /// message text verbatim from `SettingsForms`).
    fn conflict(ns: &str, expected: i64, actual: i64) -> Self {
        Self {
            code: wire::CODE_CONFLICT,
            message: format!(
                "settings namespace \"{ns}\" changed since it was read (expected revision {expected}, now {actual})"
            ),
            details: json!({ "ns": ns, "expected": expected, "actual": actual }),
        }
    }
}

/// Whether a JSON value is a plain object (the `mergeLayers` recursion gate).
/// merge recursively, every other value (arrays included) replaces the
/// lower layer wholesale.
#[must_use]
pub fn merge_layers(under: &Value, over: &Value) -> Value {
    fr_config::merge_layers(under, over)
}

/// Validates one write input in a single walk before persistence (dsh
/// `cloneJsonShaped`): only JSON data may reach a document. The wire layer
/// has already decoded the payload as JSON, so cycles and non-finite
/// numbers are structurally absent here; the walk still enforces the
/// plain-object root contract the dsh surface keeps.
fn clone_json_shaped(root: &Value) -> Result<Value, SettingsError> {
    if !root.is_object() {
        return Err(SettingsError::rejected(
            "$",
            "Config $ contains a non-plain root",
        ));
    }
    Ok(root.clone())
}

/// One path-addressed edit (dsh `SettingsPathOp`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathOp {
    /// `"set"` or `"unset"`.
    pub op: String,
    /// The path segments from the section root (the empty path addresses
    /// the root itself).
    pub path: Vec<String>,
    /// The `set` value (`null` for `unset`).
    pub value: Value,
}

/// Decodes the dsh `SettingsPathOpView` list from a wire payload.
///
/// # Errors
///
/// A non-array payload, an unknown `op`, a missing path, or a non-string
/// path segment rejects as `settings/rejected` (the `$` ns details; the
/// adapter has already refused a malformed `ns` itself).
pub fn decode_ops(value: &Value) -> Result<Vec<PathOp>, SettingsError> {
    let items = value.as_array().ok_or_else(|| {
        SettingsError::rejected(
            "$",
            "mutate ops must be an array of {op, path, value?} documents",
        )
    })?;
    items
        .iter()
        .map(|item| {
            let op = item
                .get("op")
                .and_then(Value::as_str)
                .filter(|text| *text == "set" || *text == "unset")
                .ok_or_else(|| {
                    SettingsError::rejected("$", "mutate op must be \"set\" or \"unset\"")
                })?;
            let path = item
                .get("path")
                .and_then(Value::as_array)
                .ok_or_else(|| SettingsError::rejected("$", "mutate op requires a path array"))?;
            let segments = path
                .iter()
                .map(|segment| {
                    segment.as_str().map(str::to_owned).ok_or_else(|| {
                        SettingsError::rejected("$", "mutate op path entries must be strings")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(PathOp {
                op: op.to_owned(),
                path: segments,
                value: item.get("value").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

/// Applies one path op to a detached section (dsh `applyPathOp` minus the
/// schema walk — PRD 19.2 条 48 removed the volatile gate, so the walk's
/// only remaining job is structural).
fn apply_path_op(section: &Map<String, Value>, op: &PathOp) -> Result<Value, SettingsError> {
    /// The recursive editor over containers; `edit(undefined, [], _)` is the
    /// root arm. The array arm carries the dsh index contract: a decimal
    /// head addresses an element, an out-of-range or non-decimal head
    /// refuses, and `unset` on a leaf index splices the element out.
    fn edit(input: Option<&Value>, path: &[String], op: &PathOp) -> Result<Value, SettingsError> {
        let Some(head) = path.first() else {
            return Ok(match op.op.as_str() {
                "set" => op.value.clone(),
                // `unset` at the root deletes the section wholesale.
                _ => Value::Null,
            });
        };
        let rest = &path[1..];
        let container = input.unwrap_or(&EMPTY_OBJECT);
        if let Value::Array(items) = container {
            let index = decode_array_index(head)?;
            // The dsh guard: any out-of-range head refuses (leaf or interior;
            // dsh refuses an index at the end for both set and unset).
            if index >= items.len() {
                return Err(SettingsError::rejected(
                    "$",
                    format!("Config array index \"{head}\" is out of range"),
                ));
            }
            let mut result = items.clone();
            if rest.is_empty() && op.op == "unset" {
                result.remove(index);
            } else {
                let child = edit(items.get(index), rest, op)?;
                result[index] = child;
            }
            return Ok(Value::Array(result));
        }
        let mut object = match container {
            Value::Object(map) => map.clone(),
            // Creating a path through a scalar replaces it with an object
            // (dsh: `isPlainObject(value) ? { ...value } : {}`).
            _ => Map::new(),
        };
        let child = edit(object.get(head), rest, op)?;
        if child.is_null() && op.op == "unset" {
            object.remove(head);
        } else {
            object.insert(head.clone(), child);
        }
        Ok(Value::Object(object))
    }

    /// The dsh array-index grammar: `0` or `[1-9][0-9]*` (no leading zeros).
    fn decode_array_index(head: &str) -> Result<usize, SettingsError> {
        let valid = !head.is_empty()
            && (head == "0"
                || (head.as_bytes()[0].is_ascii_digit()
                    && head.as_bytes()[0] != b'0'
                    && head.chars().all(|c: char| c.is_ascii_digit())));
        head.parse::<usize>().ok().filter(|_| valid).ok_or_else(|| {
            SettingsError::rejected(
                "$",
                format!("Config array index \"{head}\" is out of range"),
            )
        })
    }

    let section_value = Value::Object(section.clone());
    edit(Some(&section_value), &op.path, op)
}

/// One namespace view as the wire document (the dsh `SettingsNamespaceView`
/// key order: ns/autoGenerate/schema/value/base/user/applies/secrets/
/// revision).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceView {
    /// The composed assembly row id (the dsh profile entry id slot).
    pub ns: String,
    /// Whether the UI may auto-generate a schema form for this row (dsh
    /// `settings.configure({auto:false})`; false for the auxiliary-model
    /// rows whose pages are custom).
    pub auto_generate: bool,
    /// The fr-schema JSON Schema projection of the row's declaration.
    pub schema: Value,
    /// The composed config (PRD 19.2 条 48: the immediate document fact).
    pub value: Value,
    /// The non-user-layer contribution, when the row is overridden.
    pub base: Value,
    /// The settings-document literal for the row, when present.
    pub user: Value,
    /// The monotonically increasing read revision.
    pub revision: u64,
}

/// The secret-slot key names the redaction walk strips (the dsh redactor
/// keys off a schema `role('secret')` declaration; fr-schema carries no role
/// bit, so the fr redaction keys off the DECLARED FIELD NAMES every fr
/// credential surface uses — PRD 19.2 条 51). Matched case-insensitively on
/// the leaf key.
const SECRET_KEYS: &[&str] = &[
    "api-key", "apikey", "api_key", "password", "secret", "token",
];

/// Whether one leaf key names a secret slot.
fn is_secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    SECRET_KEYS.contains(&lowered.as_str())
}

/// Strips every secret-named leaf from one config value, recording each
/// removal (path + whether it held a value) — the dsh `RedactedSecret`
/// shape. Detached walk; the input is never mutated.
fn redact_secrets(value: &Value, path: &mut Vec<String>) -> (Value, Vec<Value>) {
    match value {
        Value::Object(map) => {
            let mut rebuilt = serde_json::Map::new();
            let mut secrets = Vec::new();
            for (key, child) in map {
                path.push(key.clone());
                if is_secret_key(key) {
                    secrets.push(json!({
                        "path": path.clone(),
                        "set": !child.is_null(),
                    }));
                } else {
                    let (stripped, inner) = redact_secrets(child, path);
                    secrets.extend(inner);
                    rebuilt.insert(key.clone(), stripped);
                }
                path.pop();
            }
            (Value::Object(rebuilt), secrets)
        }
        Value::Array(items) => {
            let mut rebuilt = Vec::with_capacity(items.len());
            let mut secrets = Vec::new();
            for (index, item) in items.iter().enumerate() {
                path.push(index.to_string());
                let (stripped, inner) = redact_secrets(item, path);
                secrets.extend(inner);
                rebuilt.push(stripped);
                path.pop();
            }
            (Value::Array(rebuilt), secrets)
        }
        other => (other.clone(), Vec::new()),
    }
}

impl NamespaceView {
    /// The wire document (`serde_json::json!` key order = insertion order).
    /// The `value`/`user` faces pass the secret redaction walk first: a
    /// declared literal credential never rides to the browser (the dsh
    /// `redactSecrets` obligation; PRD 19.2 条 51).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let (value, value_secrets) = redact_secrets(&self.value, &mut Vec::new());
        let (user, user_secrets) = redact_secrets(&self.user, &mut Vec::new());
        // One slot per path: the union of both faces (a slot the user layer
        // set but the bundle left empty still counts as set).
        let mut slots: Vec<Value> = Vec::new();
        for secret in value_secrets.into_iter().chain(user_secrets) {
            let path = &secret["path"];
            if let Some(existing) = slots.iter_mut().find(|slot| slot.get("path") == Some(path)) {
                if secret["set"] == json!(true) {
                    *existing = secret;
                }
            } else {
                slots.push(secret);
            }
        }
        json!({
            "ns": self.ns,
            "autoGenerate": self.auto_generate,
            "schema": self.schema,
            "value": value,
            "base": self.base,
            "user": user,
            "applies": "live",
            "secrets": slots,
            "revision": self.revision,
        })
    }
}

/// One composed assembly row as the settings engine reads it.
#[derive(Debug, Clone, PartialEq)]
struct ComposedRow {
    /// The composition key.
    id: String,
    /// The plugin name (the fr-schema registry key).
    name: String,
    /// The composed config across every layer.
    config: Value,
    /// The composed config of the layers beneath the settings document.
    base: Value,
}

/// The read-only assembly snapshot the engine projects and writes against
/// (PRD 19.2 条 48: boot-time facts — no watcher, no live recompose).
#[derive(Debug, Clone)]
pub struct AssemblySnapshot {
    /// The composed rows in first-insertion order.
    rows: Vec<ComposedRow>,
}

impl AssemblySnapshot {
    /// An empty snapshot (the degraded engine fallback: every read answers
    /// an empty namespace list, every write refuses truthfully).
    #[must_use]
    pub const fn empty() -> Self {
        Self { rows: Vec::new() }
    }

    /// Loads the snapshot for one profile home: the entry bundle layer and
    /// any profile bundle layers composed first, the settings document as
    /// the (only) user layer last.
    ///
    /// The engine does not need `--patch` overlays: those are one-shot boot
    /// diagnostics, not durable user state (the dump face excludes them the
    /// same way).
    ///
    /// # Errors
    ///
    /// A parse failure of the settings document (fail-closed, the boot path
    /// shares it).
    pub fn load(home: &Path, profile: Option<&str>, eval: &EvalContext) -> Result<Self, String> {
        let boot_layers = Self::boot_layers(home, profile, eval)?;
        // The base face (W3-b 移交项三; the dsh describe :321
        // `inheritedConfig` 对位 — 用户裁决「快照行 config 即 base」): the
        // boot layers compose first and each row's composed config is the
        // non-user-layer fact. The user layer then composes over it for
        // the value face.
        let boot_outcome = compose(&boot_layers);
        let mut base_rows = boot_outcome.rows;
        let mut base_by_id = std::collections::BTreeMap::new();
        for row in &base_rows {
            base_by_id.insert(row.id.clone(), row.config.clone());
        }
        let mut user = load_optional_patches("fr", &home.join(fr_config::PATCH_FILENAME), eval)
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        // The settings document is a sparse user section over the boot base:
        // merge each row config so the composed snapshot equals the boot value.
        fr_config::merge_user_patch_configs(&mut user, &mut base_rows);
        let mut layers = boot_layers;
        layers.push(user);
        let outcome = compose(&layers);
        let rows = outcome
            .rows
            .iter()
            .map(|row| ComposedRow {
                id: row.id.clone(),
                name: row.name.clone(),
                config: row.config.clone(),
                base: base_by_id.get(&row.id).cloned().unwrap_or(Value::Null),
            })
            .collect();
        Ok(Self { rows })
    }

    /// The composed layers beneath the settings document (the entry bundle
    /// and any boot layers), read through the shared loader.
    fn boot_layers(
        home: &Path,
        profile: Option<&str>,
        eval: &EvalContext,
    ) -> Result<Vec<Vec<PatchLine>>, String> {
        // The entry bundle follows the active profile (the boot's
        // `EntryKind::for_profile` selection); without a profile the web
        // bundle stays the baseline (the W3-a standalone shape). The entry's
        // extra bundle layers (the web presets layer, W3-b 条 52; the TUI
        // preset layer, PRD 19.2 条 146) compose directly after the entry
        // bundle, matching the boot order.
        let entry_name = profile.map_or("web", |name| {
            fr_config::EntryKind::for_profile(name).bundle_name()
        });
        let entry = fr_config::builtin_bundle_yaml(entry_name)
            .ok_or_else(|| format!("the {entry_name} bundle is absent from this build"))?;
        let mut layers = vec![
            parse_patch_lines(entry, eval, Path::new(entry_name), "patches", "fr")
                .map_err(|error| error.to_string())?,
        ];
        for extra in fr_config::builtin_bundle_extras(entry_name) {
            let yaml = fr_config::builtin_bundle_yaml(extra)
                .ok_or_else(|| format!("built-in bundle {extra} is absent from this build"))?;
            layers.push(
                parse_patch_lines(yaml, eval, Path::new(extra), "patches", "fr")
                    .map_err(|error| error.to_string())?,
            );
        }
        if let Some(name) = profile {
            let dir = home.join(fr_config::PROFILES_DIR).join(name);
            if dir.is_dir() {
                let manifest = fr_config::read_profile_manifest("fr", &dir)
                    .map_err(|error| error.to_string())?;
                for bundle in manifest {
                    if let Some(yaml) = fr_config::builtin_bundle_yaml(&bundle) {
                        let layer =
                            parse_patch_lines(yaml, eval, Path::new(&bundle), "patches", "fr")
                                .map_err(|error| error.to_string())?;
                        layers.push(layer);
                    }
                }
            }
        }
        Ok(layers)
    }

    /// One composed row by id.
    fn row(&self, ns: &str) -> Option<&ComposedRow> {
        self.rows.iter().find(|row| row.id == ns)
    }

    /// Whether the row exists in the snapshot.
    #[must_use]
    pub fn has(&self, ns: &str) -> bool {
        self.row(ns).is_some()
    }

    /// The schema registry lookup for one row (a row without a declaration
    /// is absent from `describe`, the dsh `absent` semantics).
    #[must_use]
    pub fn schema_of(&self, ns: &str) -> Option<Value> {
        let row = self.row(ns)?;
        let declaration = fr_schema::lookup(&row.name)?;
        Some(fr_schema::to_json_schema(declaration))
    }

    /// Every row id in composition order.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.rows.iter().map(|row| row.id.clone()).collect()
    }

    /// The plugin name of one composed row (the insert-group gate needs it).
    #[must_use]
    pub fn name_of(&self, ns: &str) -> Option<String> {
        self.row(ns).map(|row| row.name.clone())
    }

    /// The plugin name when `ns` is the primary (fiber-carrying) row of its
    /// plugin: the first composed row that names it, which is the row whose
    /// config the loader activation receives (`compile_to_loader_doc`).
    #[must_use]
    pub fn primary_plugin_of(&self, ns: &str) -> Option<String> {
        let row = self.row(ns)?;
        let first = self
            .rows
            .iter()
            .find(|candidate| candidate.name == row.name)?;
        (first.id == ns).then(|| row.name.clone())
    }
}

/// Reads the settings document's raw patch layer (the user layer).
///
/// # Errors
///
/// A parse failure (fail-closed; boot shares the file).
pub fn read_user_layer(home: &Path, eval: &EvalContext) -> Result<Vec<PatchLine>, String> {
    load_optional_patches("fr", &home.join(fr_config::PATCH_FILENAME), eval)
        .map_err(|error| error.to_string())
        .map(Option::unwrap_or_default)
}

/// The settings engine: the snapshot, the document path, and the live
/// revision counters under one lock (the check-and-bump atomicity).
#[derive(Debug)]
pub struct SettingsEngine {
    /// The boot assembly snapshot (immutable for this activation).
    snapshot: AssemblySnapshot,
    /// The settings document path (`<home>/fr.patch.yml`).
    document_path: PathBuf,
    /// The home root the document lives under.
    home: PathBuf,
    /// The `!!js` evaluation context (the document's own dialect).
    eval: EvalContext,
    /// Per-namespace revision counters (the dsh `revisions` map; keyed by id
    /// per PRD 19.2 条 48 so a restart re-anchors cleanly).
    revisions: Mutex<BTreeMap<String, u64>>,
    /// Whether the boot snapshot degraded (a broken settings document): the
    /// describe face flags it through `hasDocument:false` — shape-distinct
    /// from a legitimately empty assembly — instead of the silent-empty
    /// degradation the first cut shipped.
    degraded: bool,
}

impl SettingsEngine {
    /// Builds one engine over a loaded snapshot (the usable-document face).
    #[must_use]
    pub fn new(snapshot: AssemblySnapshot, home: PathBuf, eval: EvalContext) -> Self {
        Self::new_degraded(snapshot, home, eval, false)
    }

    /// Builds one engine over a possibly degraded snapshot; `degraded` flips
    /// the describe face's `hasDocument` to false so a broken settings
    /// document is shape-distinct from a legitimately empty assembly.
    #[must_use]
    pub fn new_degraded(
        snapshot: AssemblySnapshot,
        home: PathBuf,
        eval: EvalContext,
        degraded: bool,
    ) -> Self {
        Self {
            snapshot,
            document_path: home.join(fr_config::PATCH_FILENAME),
            home,
            eval,
            revisions: Mutex::new(BTreeMap::new()),
            degraded,
        }
    }

    /// Whether the activation's snapshot loaded a usable settings document.
    #[must_use]
    pub const fn document_usable(&self) -> bool {
        !self.degraded
    }

    /// The plugin name when `ns` is its primary (fiber-carrying) row; the
    /// live-apply event addresses only that row (loader semantics).
    #[must_use]
    pub fn primary_plugin_of(&self, ns: &str) -> Option<String> {
        self.snapshot.primary_plugin_of(ns)
    }

    /// The settings document path.
    #[must_use]
    pub fn document_path(&self) -> &Path {
        &self.document_path
    }

    /// The current revision of one namespace (0 until a write bumps it).
    ///
    /// # Errors
    ///
    /// The revision lock being poisoned is the only failure.
    pub fn revision_of(&self, ns: &str) -> Result<u64, SettingsError> {
        self.revisions
            .lock()
            .map_err(|error| {
                SettingsError::rejected(ns, format!("settings revision lock poisoned: {error}"))
            })
            .map(|map| map.get(ns).copied().unwrap_or(0))
    }

    /// The settings-document section of one namespace (the `user` layer
    /// face). Read the document line directly: after restart the snapshot's
    /// value already includes this user layer, so comparing composed values
    /// would falsely report no user section and reset revisions to zero.
    fn user_section_of(&self, ns: &str) -> Result<Option<Value>, SettingsError> {
        let user = read_user_layer(&self.home, &self.eval)
            .map_err(|error| SettingsError::rejected(ns, error))?;
        if user.is_empty() {
            return Ok(None);
        }
        let Some(snapshot_row) = self.snapshot.row(ns) else {
            return Ok(None);
        };
        let mut config = None;
        for line in &user {
            if let Some(inserted) = &line.insert {
                for inner in inserted.iter().filter(|inner| {
                    inner.id.as_deref() == Some(ns)
                        && inner
                            .name
                            .as_deref()
                            .is_none_or(|name| name == snapshot_row.name)
                }) {
                    if inner.config.as_ref().is_some_and(|value| !value.is_null()) {
                        config.clone_from(&inner.config);
                    }
                }
            } else if line.id.as_deref() == Some(ns)
                && line
                    .name
                    .as_deref()
                    .is_none_or(|name| name == snapshot_row.name)
                && line.config.as_ref().is_some_and(|value| !value.is_null())
            {
                config.clone_from(&line.config);
            }
        }
        Ok(config)
    }

    /// The redacted layer view of one namespace, or `None` when the row is
    /// absent from the snapshot or has no schema declaration.
    ///
    /// # Errors
    ///
    /// The revision lock being poisoned.
    pub fn view_of(&self, ns: &str) -> Result<Option<NamespaceView>, SettingsError> {
        if self.snapshot.row(ns).is_none() {
            return Ok(None);
        }
        self.build_view(ns)
    }

    /// The layer view one write answers with (the dsh `namespaceView` reply
    /// shape): the full redacted view carrying the bumped revision, so the
    /// client can fold it into its describe mirror without a second read.
    ///
    /// Unlike [`Self::view_of`], a row without a fr-schema declaration still
    /// answers (with `schema: null`): the write arm accepts every declared
    /// row (REQ-FR-WEB-SETTINGS-2), so the reply must be truthful about the
    /// row it just wrote rather than degrade to an error.
    ///
    /// # Errors
    ///
    /// The revision lock or a document re-read failing.
    pub fn view_after_write(&self, ns: &str) -> Result<NamespaceView, SettingsError> {
        self.build_view(ns)?.ok_or_else(|| {
            SettingsError::rejected(ns, format!("settings row \"{ns}\" left the assembly"))
        })
    }

    /// Builds the redacted layer view of one snapshot row; `None` when the
    /// row is absent. A row without a declaration reports `schema: null`.
    ///
    /// # Errors
    ///
    /// The revision lock or a document re-read failing.
    fn build_view(&self, ns: &str) -> Result<Option<NamespaceView>, SettingsError> {
        let Some(row) = self.snapshot.row(ns) else {
            return Ok(None);
        };
        let revision = self.revision_of(ns)?;
        let user_config = self.user_section_of(ns)?;
        // The value is the document-immediate composed fact (REQ-FR-WEB-SETTINGS-1
        // 条 48) in the BOOT composition semantics: the sparse user section
        // merges over the row's base config (the same merge the settings write
        // schema check validates).
        let value = user_config.as_ref().map_or_else(
            || row.config.clone(),
            |section| merge_layers(&row.base, section),
        );
        Ok(Some(NamespaceView {
            ns: ns.to_owned(),
            auto_generate: self
                .snapshot
                .name_of(ns)
                .is_none_or(|name| fr_schema::auto_generate(&name)),
            schema: self.snapshot.schema_of(ns).unwrap_or(Value::Null),
            value,
            // The base face (W3-b 移交项三; 用户裁决「快照行 config 即
            // base」): the boot-layer composition fact — the row's config
            // before the user layer overrode it (the dsh
            // `inheritedConfig`; equal to value when no user layer).
            base: row.base.clone(),
            user: user_config.unwrap_or(Value::Null),
            revision,
        }))
    }

    /// Every namespace view in composition order (the `describe` body).
    ///
    /// # Errors
    ///
    /// The revision lock or a document re-read failing.
    pub fn describe(&self) -> Result<Vec<NamespaceView>, SettingsError> {
        let mut views = Vec::new();
        for id in self.snapshot.ids() {
            // Rows without a declaration stay out of `describe` (the dsh
            // `absent` semantics) even though a write can address them.
            if self.snapshot.schema_of(&id).is_none() {
                continue;
            }
            if let Some(view) = self.view_of(&id)? {
                views.push(view);
            }
        }
        Ok(views)
    }

    /// One write (the dsh `write` face): conflict check, user-layer edit,
    /// durable rewrite, revision bump, event payload.
    ///
    /// # Errors
    ///
    /// Every refusal maps to `settings/rejected` or `settings/conflict`
    /// with the dsh verbatim texts.
    pub fn write(
        &self,
        ns: &str,
        change: &Change,
        expected: Option<i64>,
    ) -> Result<(Value, String, u64), SettingsError> {
        // The row must exist in the boot snapshot: a write into a namespace
        // the assembly never had refuses truthfully (the dsh `write` entry).
        if !self.snapshot.has(ns) {
            return Err(SettingsError::rejected(
                ns,
                format!("no configurable plugin entry \"{ns}\""),
            ));
        }
        // The check-and-edit runs under the revision lock so two racing
        // writers cannot both pass the same expected revision.
        let mut revisions = self.revisions.lock().map_err(|error| {
            SettingsError::rejected(ns, format!("settings revision lock poisoned: {error}"))
        })?;
        let current = revisions.get(ns).copied().unwrap_or(0);
        if let Some(expected) = expected {
            let current_i64 = i64::try_from(current).unwrap_or(i64::MAX);
            if current_i64 != expected {
                return Err(SettingsError::conflict(ns, expected, current_i64));
            }
        }
        // Read the user layer, apply the change to this namespace's section
        // (the change function sees the stored user section, not the
        // composed value — the dsh `write` passes the projected raw user
        // layer to the change).
        let current_section = self
            .user_section_of(ns)?
            .unwrap_or_else(|| Value::Object(Map::new()));
        let next_section = change(&current_section)?;
        // The !!js carrier guard runs before schema validation so a document
        // carrying handwritten expressions keeps its own refusal text.
        ensure_writable_document(&self.home).map_err(|error| SettingsError::rejected(ns, error))?;
        // The write-side row schema check (PRD 19.2 条 50): validate the
        // effective form value a boot would load (the base row merged with
        // the persisted user section) so an invalid write fails now instead
        // of surfacing fail-closed at the next boot. Declared rows only;
        // rows absent from the registry keep the dsh absent semantics.
        if let Some(row) = self.snapshot.row(ns)
            && fr_schema::lookup(&row.name).is_some()
        {
            let effective = merge_layers(&row.base, &next_section);
            fr_schema::validate_plugin_config(&row.name, &effective)
                .map_err(|error| SettingsError::rejected(ns, error))?;
        }
        // Rewrites go through the shared document carrier: the user layer is
        // re-emitted as patch rows with only this row's config replaced (the
        // 条 30 carrier semantics; other rows keep their bytes).
        let rewritten =
            rewrite_user_layer(&self.home, &self.eval, ns, &next_section, &self.snapshot)
                .map_err(|error| SettingsError::rejected(ns, error))?;
        if !rewritten {
            return Err(SettingsError::rejected(
                ns,
                "the settings document could not be rewritten",
            ));
        }
        let bumped = current + 1;
        revisions.insert(ns.to_owned(), bumped);
        drop(revisions);
        // The composed value answers immediately (条 48: document-immediate
        // facts); the runner picks the row up on the next boot.
        let merged = self.composed_after_write(ns)?;
        Ok((merged, ns.to_owned(), bumped))
    }

    /// The composed value of one namespace after the write (`{value}`) in
    /// the BOOT composition semantics: the sparse user section merges over
    /// the base row config (the same fact a restart loads).
    ///
    /// # Errors
    ///
    /// A re-read of the document failing.
    pub fn composed_after_write(&self, ns: &str) -> Result<Value, SettingsError> {
        let Some(row) = self.snapshot.row(ns) else {
            return Ok(Value::Null);
        };
        let user = self.user_section_of(ns)?;
        Ok(user.map_or_else(
            || row.config.clone(),
            |section| merge_layers(&row.base, &section),
        ))
    }
}

/// Rewrites the settings document with one row's config replaced (the 条 30
/// carrier: parse-edit-rewrite; other rows keep their bytes as parsed).
/// Appends the row when absent — as a root-level `insert` group, the dsh
/// `applyEntryPatches` new-row semantics (`compose` only mints rows from
/// insert lines; a bare override line with no prior row warn-skips).
///
/// # Errors
///
/// A parse failure of the existing document or an encode failure of the
/// rewritten one (the write fails before anything lands).
/// Whether YAML content contains a tag token at a value position. Comments
/// and quoted strings mentioning `!!js` are prose, not expressions.
fn has_js_tag(raw: &str) -> bool {
    for raw_line in raw.lines() {
        let mut quote: Option<char> = None;
        let bytes = raw_line.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            let ch = raw_line[index..].chars().next().unwrap_or(' ');
            if let Some(current) = quote {
                if ch == '\\' {
                    index += 2;
                    continue;
                }
                if ch == current {
                    quote = None;
                }
            } else if ch == '\'' || ch == '"' {
                quote = Some(ch);
            } else if ch == '#' {
                break;
            } else if raw_line[index..].starts_with("!!js")
                || (raw_line[index..].starts_with("!js")
                    && (index == 0 || raw_line.as_bytes()[index - 1] != b'!'))
            {
                let after = raw_line[index..].chars().skip(1).collect::<String>();
                let rest = if after.starts_with("!js") {
                    &raw_line[index + 4..]
                } else {
                    &raw_line[index + 3..]
                };
                if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                    return true;
                }
            }
            index += ch.len_utf8();
        }
    }
    false
}

/// Refuses a document carrying `!!js` rows before any write can re-encode it.
fn ensure_writable_document(home: &Path) -> Result<(), String> {
    let path = home.join(fr_config::PATCH_FILENAME);
    let raw =
        fr_fs_util::read_to_string_bounded(&path, fr_fs_util::SETTINGS_LIMIT, "settings read")
            .unwrap_or_default();
    // Only YAML content is an expression; the stock template's comment also
    // mentions `!!js` and must not make a new profile permanently unwritable.
    if has_js_tag(&raw) {
        return Err(
            "the settings document carries unevaluated !!js rows; a settings write would \
             replace them with evaluated literals — edit fr.patch.yml by hand instead"
                .to_owned(),
        );
    }
    Ok(())
}

fn rewrite_user_layer(
    home: &Path,
    eval: &EvalContext,
    ns: &str,
    section: &Value,
    snapshot: &AssemblySnapshot,
) -> Result<bool, String> {
    let path = home.join(fr_config::PATCH_FILENAME);
    // The carrier re-encodes every row from its parsed form, which would
    // silently literalize a hand-written `!!js` expression (the parse
    // evaluates tags against THIS process's environment — not even the
    // value the boot saw). Such a document refuses instead of destroying
    // the user's conditional rows (PRD 19.2 条 50).
    ensure_writable_document(home)?;
    let existing = load_optional_patches("fr", &path, eval)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let mut rows: Vec<PatchLine> = existing;
    // The last matching user line is the effective one (same last-wins
    // ordering as compose); updating an earlier stale repeat would make the
    // write reply disagree with both describe and boot.
    let mut updated = false;
    for line in rows.iter_mut().rev() {
        if let Some(group) = line.insert.as_mut() {
            if let Some(inner) = group
                .iter_mut()
                .rev()
                .find(|inner| inner.id.as_deref() == Some(ns))
            {
                inner.config = Some(section.clone());
                updated = true;
                break;
            }
        } else if line.id.as_deref() == Some(ns) {
            line.config = Some(section.clone());
            updated = true;
            break;
        }
    }
    if !updated {
        if snapshot.row(ns).is_some() {
            rows.push(PatchLine {
                id: Some(ns.to_owned()),
                name: None,
                config: Some(section.clone()),
                disabled: None,
                insert: None,
            });
        } else {
            rows.push(PatchLine {
                id: None,
                name: None,
                config: None,
                disabled: None,
                insert: Some(vec![PatchLine {
                    id: Some(ns.to_owned()),
                    name: Some(snapshot.name_of(ns).unwrap_or_default()),
                    config: Some(section.clone()),
                    disabled: None,
                    insert: None,
                }]),
            });
        }
    }
    let document = to_yaml(&rows)?;
    let rendered = serde_yaml_ng::to_string(&document)
        .map_err(|error| format!("settings document encode failed: {error}"))?;
    std::fs::create_dir_all(home)
        .map_err(|error| format!("settings home create failed: {error}"))?;
    // Atomic publish (the fr-storage atomicity rule): a torn fr.patch.yml is
    // boot-fatal, so the truncate-in-place write is never used — the next
    // document lands whole via same-directory temp + rename.
    let temp = path.with_extension("yml.tmp");
    std::fs::write(&temp, &rendered)
        .map_err(|error| format!("settings document write failed: {error}"))?;
    std::fs::rename(&temp, &path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("settings document publish failed: {error}")
    })?;
    Ok(true)
}

/// Converts patch rows back to the YAML sequence the carrier parses.
fn to_yaml(rows: &[PatchLine]) -> Result<serde_yaml_ng::Value, String> {
    let mut items = Vec::new();
    for row in rows {
        let mut item = serde_yaml_ng::Mapping::new();
        if let Some(id) = &row.id {
            item.insert(
                serde_yaml_ng::Value::from("id"),
                serde_yaml_ng::Value::from(id.as_str()),
            );
        }
        if let Some(name) = &row.name {
            item.insert(
                serde_yaml_ng::Value::from("name"),
                serde_yaml_ng::Value::from(name.as_str()),
            );
        }
        if let Some(config) = &row.config
            && !config.is_null()
            && let Ok(config) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(
                &serde_json::to_string(config)
                    .map_err(|error| format!("config encode failed: {error}"))?,
            )
        {
            item.insert(serde_yaml_ng::Value::from("config"), config);
        }
        if let Some(disabled) = row.disabled {
            item.insert(
                serde_yaml_ng::Value::from("disabled"),
                serde_yaml_ng::Value::from(disabled),
            );
        }
        if let Some(inserted) = &row.insert {
            let mut inner = Vec::new();
            for row in inserted {
                let mut item = serde_yaml_ng::Mapping::new();
                if let Some(id) = &row.id {
                    item.insert(
                        serde_yaml_ng::Value::from("id"),
                        serde_yaml_ng::Value::from(id.as_str()),
                    );
                }
                if let Some(name) = &row.name {
                    item.insert(
                        serde_yaml_ng::Value::from("name"),
                        serde_yaml_ng::Value::from(name.as_str()),
                    );
                }
                if let Some(config) = &row.config
                    && !config.is_null()
                {
                    let text = serde_json::to_string(config)
                        .map_err(|error| format!("config encode failed: {error}"))?;
                    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text)
                        .map_err(|error| format!("config encode failed: {error}"))?;
                    item.insert(serde_yaml_ng::Value::from("config"), value);
                }
                if let Some(disabled) = row.disabled {
                    item.insert(
                        serde_yaml_ng::Value::from("disabled"),
                        serde_yaml_ng::Value::from(disabled),
                    );
                }
                inner.push(serde_yaml_ng::Value::Mapping(item));
            }
            item.insert(
                serde_yaml_ng::Value::from("insert"),
                serde_yaml_ng::Value::Sequence(inner),
            );
        }
        items.push(serde_yaml_ng::Value::Mapping(item));
    }
    Ok(serde_yaml_ng::Value::Sequence(items))
}

/// The boxed change closure the engine `write` face consumes.
pub struct Change(
    /// The owned payload wrapped in its edit function.
    pub(crate) ChangeFn,
);

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Change(closed)")
    }
}

/// The change function signature (`section` → next `section`).
type ChangeFn = Box<dyn for<'section> Fn(&'section Value) -> Result<Value, SettingsError> + Send>;

/// The `update` change: merge the patch into the stored section. The
/// closure owns its payload, so it flows through a boxed wire arm without
/// lifetime plumbing.
#[must_use]
pub fn update_change(patch: Value) -> Change {
    Change(Box::new(move |current: &Value| {
        // The dsh `update` face merges the patch into the stored user
        // section (mergeLayers(current, patch)); ignoring the section would
        // make a second update erase every previously persisted field.
        let merged = merge_layers(current, &patch);
        clone_json_shaped(&merged)
    }))
}

/// The `replace` change: rebuild the section from `section` alone (the dsh
/// `mergeLayers(base, input)` where `base` is the user layer, not the
/// bundle base — REQ-FR-WEB-SETTINGS-2). The closure owns its payload.
#[must_use]
pub fn replace_change(section: Value) -> Change {
    Change(Box::new(move |_current: &Value| {
        clone_json_shaped(&section)
    }))
}

impl std::ops::Deref for Change {
    type Target = dyn Fn(&Value) -> Result<Value, SettingsError> + Send;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// The `mutate` change: apply the ops in order (set/unset; the dsh
/// unset-reads-base arm has no fr carrier per REQ-FR-WEB-SETTINGS-5). The
/// closure owns its ops.
#[must_use]
pub fn mutate_change(ops: Vec<PathOp>) -> Change {
    Change(Box::new(move |current| {
        let mut section = current.clone();
        for op in &ops {
            let Value::Object(map) = &section else {
                return Err(SettingsError::rejected(
                    "$",
                    "mutate operates on a plain-object section",
                ));
            };
            section = apply_path_op(map, op)?;
        }
        clone_json_shaped(&section)
    }))
}
