//! `fr.patch.yml` patch rows, layer composition, and compilation to dougong
//! loader documents.
//!
//! Composition semantics mirror dsh's `applyEntryPatches`
//! (vendor/include/src/index.ts:57-127; 2026-10-22 Q1/Q2 rulings): `id` and
//! `name` are matchers, remaining keys override per key (`config` is replaced
//! wholesale), unmatched ids and mismatched names warn and skip, row order is
//! first-insertion order, and `insert` rows append new root-level rows that
//! later layers can override.

use crate::cond::EvalContext;
use crate::error::{Error, Result};
use crate::source::PathResolver;
use crate::stack::json_quote;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

/// One row of a `fr.patch.yml` document: an entry definition/override, or an
/// `insert` group appending new root-level rows.
#[derive(Debug, Clone, PartialEq)]
pub struct PatchLine {
    /// Row identity (the composition key); a pure override row may omit it
    /// only together with `insert` — an entry row requires an id.
    pub id: Option<String>,
    /// Plugin name; on overrides this is a matcher only.
    pub name: Option<String>,
    /// Plugin configuration; overridden wholesale when present.
    pub config: Option<Value>,
    /// Enablement; overridden when present.
    pub disabled: Option<bool>,
    /// Insert group: append these rows to the assembly root.
    pub insert: Option<Vec<Self>>,
}

const fn row_no_of(index: usize) -> usize {
    index + 1
}

/// Converts one YAML value to JSON, evaluating `!!js` tagged values and
/// `!!js ` prefixed strings through the restricted subset. The error is the
/// bare message; the row number is attached by the caller that knows it
/// ([`row_from_value`]), so a sentinel row index can never leak into
/// diagnostics.
fn convert_config(
    value: &serde_yaml_ng::Value,
    ctx: &EvalContext,
    whereami: &str,
) -> std::result::Result<Value, String> {
    match value {
        serde_yaml_ng::Value::Tagged(tagged) => {
            // The flip parse yields exactly `!js`; the source dialect spells
            // `!!js`. Any other tag is unsupported and must fail closed, so
            // the comparison is exact rather than suffix-based.
            let tag = tagged.tag.to_string();
            if tag == "!!js" || tag == "!js" {
                let text = tagged
                    .value
                    .as_str()
                    .ok_or_else(|| format!("{whereami}: !!js tag must wrap a string expression"))?
                    .to_owned();
                crate::cond::eval(&text, ctx).map_err(|reason| format!("{whereami}: {reason}"))
            } else {
                Err(format!("{whereami}: unsupported YAML tag {}", tagged.tag))
            }
        }
        serde_yaml_ng::Value::String(text) => text.strip_prefix("!!js ").map_or_else(
            || Ok(Value::String(text.clone())),
            |expr| crate::cond::eval(expr, ctx).map_err(|reason| format!("{whereami}: {reason}")),
        ),
        serde_yaml_ng::Value::Null => Ok(Value::Null),
        serde_yaml_ng::Value::Bool(flag) => Ok(Value::Bool(*flag)),
        serde_yaml_ng::Value::Number(number) => {
            // YAML's `.inf`/`.nan`/`-.inf` decode to non-finite f64, and
            // `serde_json::to_value` maps those to `Value::Null` (its
            // `From<f64>` has no JSON representation for them). Silently
            // producing a legal `null` would start the plugin on
            // "unset" for a malformed number — the opposite of
            // fail-closed — so non-finite numbers refuse with the key
            // context (config.md item 14).
            let value = serde_json::to_value(number)
                .map_err(|e| format!("{whereami}: unsupported number: {e}"))?;
            if value.is_null() {
                let rendered = number.to_string();
                return Err(format!(
                    "{whereami}: non-finite number {rendered} has no JSON form; \
                     use a finite value"
                ));
            }
            Ok(value)
        }
        serde_yaml_ng::Value::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(convert_config(item, ctx, whereami)?);
            }
            Ok(Value::Array(out))
        }
        serde_yaml_ng::Value::Mapping(map) => {
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                let key_text = match key {
                    serde_yaml_ng::Value::String(text) => text.clone(),
                    other => {
                        return Err(format!("{whereami}: non-string mapping key {other:?}"));
                    }
                };
                out.insert(key_text, convert_config(item, ctx, whereami)?);
            }
            Ok(Value::Object(out))
        }
    }
}

/// Extracts one patch row from a YAML mapping (tags preserved because the
/// whole document is deserialized into `serde_yaml_ng::Value`).
fn row_from_mapping(
    mapping: &serde_yaml_ng::Mapping,
    ctx: &EvalContext,
    row_no: usize,
) -> std::result::Result<PatchLine, (usize, String)> {
    let fail = |message: String| (row_no, message);
    let mut id = None;
    let mut name = None;
    let mut config = None;
    let mut disabled = None;
    let mut insert = None;
    for (key, item) in mapping {
        let key_text = key
            .as_str()
            .ok_or_else(|| fail(format!("non-string row key {key:?}")))?
            .to_owned();
        match key_text.as_str() {
            "id" => {
                let text = item
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .ok_or_else(|| fail("id must be a non-empty string".to_owned()))?;
                id = Some(text.to_owned());
            }
            "name" => {
                let text = item
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .ok_or_else(|| {
                        fail("name must be a non-empty string when present".to_owned())
                    })?;
                name = Some(text.to_owned());
            }
            "disabled" => {
                // dsh runs `!!js` expressions wherever a value appears, and
                // the config contract's `profile_context_boolean_with_negation`
                // scenario spells the flag as `!!js "!profile-context"`. The
                // tag therefore converts through the same subset evaluator as
                // `config` before the boolean check; a plain literal keeps its
                // existing path.
                let converted = convert_config(item, ctx, &format!("row {row_no} disabled"))
                    .map_err(|message| (row_no, message))?;
                let flag = converted
                    .as_bool()
                    .ok_or_else(|| fail("disabled must be a boolean".to_owned()))?;
                disabled = Some(flag);
            }
            "config" => {
                let converted = convert_config(item, ctx, &format!("row {row_no} config"))
                    .map_err(|message| (row_no, message))?;
                if !converted.is_null() && !converted.is_object() {
                    return Err(fail("config must be an object or null".to_owned()));
                }
                config = Some(converted);
            }
            "insert" => {
                let seq = item
                    .as_sequence()
                    .ok_or_else(|| fail("insert must be a sequence of rows".to_owned()))?;
                let mut inserted = Vec::with_capacity(seq.len());
                for (idx, inner) in seq.iter().enumerate() {
                    let Some(inner) = inner.as_mapping() else {
                        return Err(fail(format!("insert[{idx}] must be a mapping")));
                    };
                    let row = row_from_mapping(inner, ctx, row_no)
                        .map_err(|(_, message)| (row_no, format!("insert[{idx}]: {message}")))?;
                    if row.insert.is_some() {
                        return Err(fail(format!(
                            "insert[{idx}]: nested insert groups are not supported"
                        )));
                    }
                    if row.id.is_none() || row.name.is_none() {
                        return Err(fail(format!(
                            "insert[{idx}]: inserted rows require both id and name"
                        )));
                    }
                    inserted.push(row);
                }
                insert = Some(inserted);
            }
            other => return Err(fail(format!("unknown row key `{other}`"))),
        }
    }
    if insert.is_some() {
        if id.is_some() || name.is_some() || config.is_some() || disabled.is_some() {
            return Err(fail(
                "insert group must not carry id, name, config, or disabled".to_owned(),
            ));
        }
        return Ok(PatchLine {
            id: None,
            name: None,
            config: None,
            disabled: None,
            insert,
        });
    }
    let id = id.ok_or_else(|| fail("id must be a non-empty string".to_owned()))?;
    Ok(PatchLine {
        id: Some(id),
        name,
        config,
        disabled,
        insert: None,
    })
}

/// Parses a `fr.patch.yml` document (a YAML sequence of rows), evaluating
/// restricted-subset expressions with `ctx`.
///
/// # Errors
///
/// Parse and shape failures carry dsh's `parsePatchList` diagnostics
/// verbatim (app-boot index.ts:582-589: `{bin}: failed to parse {label}
/// {path}`, `{bin}: {label} {path} must be a top-level YAML array of loader
/// patch entries`, `{bin}: {label} entry {N} in {path} must be a mapping (a
/// loader patch entry)`, 1-based N). [`Error::PatchLine`] covers the fr-side
/// row schema (unknown key, missing id on an inserted row, expression outside
/// the restricted subset); the whole document is rejected either way —
/// fail-closed, matching dsh's throw on user patch errors.
///
/// # Panics
///
/// Never at runtime: the internal regex pattern is constant and compiled
/// through `expect` with a statically valid pattern.
pub fn parse_patch_lines(
    yaml: &str,
    ctx: &EvalContext,
    path: &Path,
    label: &str,
    bin: &str,
) -> Result<Vec<PatchLine>> {
    let doc = parse_js_dialect(yaml).map_err(|e| {
        Error::PatchParse(format!(
            "{bin}: failed to parse {label} {}: {e}",
            path.display()
        ))
    })?;
    let Some(seq) = doc.as_sequence() else {
        return Err(Error::PatchParse(format!(
            "{bin}: {label} {} must be a top-level YAML array of loader patch entries",
            path.display()
        )));
    };
    let mut lines = Vec::with_capacity(seq.len());
    for (idx, item) in seq.iter().enumerate() {
        let Some(mapping) = item.as_mapping() else {
            return Err(Error::PatchParse(format!(
                "{bin}: {label} entry {} in {} must be a mapping (a loader patch entry)",
                idx + 1,
                path.display()
            )));
        };
        lines.push(
            row_from_mapping(mapping, ctx, row_no_of(idx))
                .map_err(|(row_no, message)| Error::PatchLine { row_no, message })?,
        );
    }
    Ok(lines)
}

/// Single-bang local tag substituted for every `!!js` occurrence the flip
/// does not recognize: a node carrying it in the guarded parse marks a
/// `!!js` at an unrecognized structural value position (flow style, exotic
/// keys) — fail-closed instead of the silent tag drop `serde_yaml_ng` would
/// otherwise perform. Occurrences inside string content are inert
/// characters restored verbatim from the raw parse, so they never raise the
/// guard.
const JS_POSITION_GUARD_TAG: &str = "!fr-js-position-guard";

/// Matches `!!js` at YAML value positions (after `key:` or after a list
/// dash); compiled once, shared by every parse.
static NORMALIZE_JS_TAG: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();

/// Rewrites `!!js` tag occurrences at YAML value positions (after `key:` or
/// after a list dash) to the single-bang form; quoted content never matches.
#[must_use]
fn normalize_js_tags(yaml: &str) -> String {
    let value_position = NORMALIZE_JS_TAG.get_or_init(|| {
        Regex::new(r"(?m)^([ \t]*(?:-[ \t]+)?[A-Za-z_][A-Za-z0-9_-]*:[ \t]+|^[ \t]*-[ \t]+)!!js")
            .expect("valid regex")
    });
    value_position.replace_all(yaml, "${1}!js").into_owned()
}

/// Parses one YAML document in the fr `!!js` dialect, structure-aware
/// (2026-10-22 Q25B): `!!js` at a recognized value position (after `key: `
/// or `- `) becomes a [`serde_yaml_ng::Value::Tagged`] expression node,
/// string content that merely looks like a tag mounts verbatim, and a
/// `!!js` at any other structural value position fails closed with the
/// pinned diagnostic. `serde_yaml_ng` silently drops every `!!`-handle tag
/// (quoted, plain, flow), so the raw text parses to the verbatim
/// string-content truth while the flip-normalized text parses to the
/// tag-placement truth; the substitution never changes the tree structure,
/// and string differences are restored from the raw parse. Shared by the
/// boot-grade and the dump raw parses.
///
/// # Errors
///
/// [`Error::PatchParse`] with the underlying YAML diagnostic for malformed
/// documents, the pinned `outside a recognized value position` diagnostic
/// when a guard-tagged node survives, or a mapping-key diagnostic when a
/// plain key's text contains the tag marker (key text cannot be restored in
/// place).
pub(crate) fn parse_js_dialect(yaml: &str) -> Result<serde_yaml_ng::Value> {
    // Content truth: the raw parse keeps every string verbatim (its dropped
    // `!!js` tags are re-attached from the flip parse below).
    let raw: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| Error::PatchParse(e.to_string()))?;
    // Tag-placement truth: recognized value positions flip to the surviving
    // single-bang form; every remaining `!!js` (unrecognized structural
    // positions and string content alike) becomes the guard tag.
    let guarded_text = normalize_js_tags(yaml).replace("!!js", JS_POSITION_GUARD_TAG);
    let mut doc: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&guarded_text).map_err(|e| Error::PatchParse(e.to_string()))?;
    if js_position_guard_path(&doc) {
        return Err(Error::PatchParse(
            "`!!js` tag outside a recognized value position (flow style is not supported); \
             write `key: !!js \"expr\"` on its own line"
                .to_owned(),
        ));
    }
    if restore_verbatim_strings(&mut doc, &raw) {
        Ok(doc)
    } else {
        Err(Error::PatchParse(
            "`!!js` inside a mapping key cannot be preserved verbatim; \
             move the key text out of the tag position"
                .to_owned(),
        ))
    }
}

/// Whether any node (mapping keys included) carries the
/// [`JS_POSITION_GUARD_TAG`] marker.
fn js_position_guard_path(value: &serde_yaml_ng::Value) -> bool {
    match value {
        serde_yaml_ng::Value::Tagged(tagged) => {
            // Parsed `Tag` displays with its `!` sigil (unlike `Tag::new`).
            tagged.tag.to_string().trim_start_matches('!')
                == JS_POSITION_GUARD_TAG.trim_start_matches('!')
                || js_position_guard_path(&tagged.value)
        }
        serde_yaml_ng::Value::Sequence(items) => items.iter().any(js_position_guard_path),
        serde_yaml_ng::Value::Mapping(map) => map
            .iter()
            .any(|(key, item)| js_position_guard_path(key) || js_position_guard_path(item)),
        _ => false,
    }
}

/// Restores string content the flip and guard substitution may have altered:
/// `target` holds the tag-placement parse, `truth` the raw parse whose
/// strings are verbatim. The two parses share one tree structure — a
/// tag-token substitution never changes the parse shape — so every
/// difference is textual content. Returns `false` when a mapping key text
/// differs (keys are immutable in [`serde_yaml_ng::Mapping`], and the
/// guarded parse already rejected the tagged-key form, so a differing plain
/// key carries the tag marker and cannot be preserved).
fn restore_verbatim_strings(
    target: &mut serde_yaml_ng::Value,
    truth: &serde_yaml_ng::Value,
) -> bool {
    match (target, truth) {
        (serde_yaml_ng::Value::String(target_text), serde_yaml_ng::Value::String(truth_text)) => {
            if target_text != truth_text {
                target_text.clone_from(truth_text);
            }
            true
        }
        (serde_yaml_ng::Value::Tagged(tagged), serde_yaml_ng::Value::Tagged(truth_tagged)) => {
            restore_verbatim_strings(&mut tagged.value, &truth_tagged.value)
        }
        // The flip parse keeps the tag the raw parse dropped (`!!js` ->
        // single-bang survival); compare the tagged inner against the raw
        // scalar.
        (serde_yaml_ng::Value::Tagged(tagged), truth) => {
            restore_verbatim_strings(&mut tagged.value, truth)
        }
        (
            serde_yaml_ng::Value::Sequence(target_items),
            serde_yaml_ng::Value::Sequence(truth_items),
        ) => {
            for (target_item, truth_item) in target_items.iter_mut().zip(truth_items) {
                if !restore_verbatim_strings(target_item, truth_item) {
                    return false;
                }
            }
            true
        }
        (serde_yaml_ng::Value::Mapping(target_map), serde_yaml_ng::Value::Mapping(truth_map)) => {
            if target_map.keys().ne(truth_map.keys()) {
                return false;
            }
            for (target_value, truth_value) in target_map.values_mut().zip(truth_map.values()) {
                if !restore_verbatim_strings(target_value, truth_value) {
                    return false;
                }
            }
            true
        }
        // Identical scalar leaves: the substitution only alters `!!js`
        // marker text, so non-string scalars always match verbatim.
        (
            serde_yaml_ng::Value::Bool(_)
            | serde_yaml_ng::Value::Number(_)
            | serde_yaml_ng::Value::Null,
            serde_yaml_ng::Value::Bool(_)
            | serde_yaml_ng::Value::Number(_)
            | serde_yaml_ng::Value::Null,
        ) => true,
        // A tag token never changes the parse shape; any variant mismatch is
        // unreachable for documents that parse, and fail-closed beats
        // guessing.
        _ => false,
    }
}

/// A fully resolved assembly row after composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatRow {
    /// Composition key.
    pub id: String,
    /// Plugin name (resolved to an artifact at compile time).
    pub name: String,
    /// Plugin configuration (object or null).
    pub config: Value,
    /// Enablement.
    pub disabled: bool,
}

/// Result of composing patch layers: effective rows plus warn-skip records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeOutcome {
    /// Effective rows in first-insertion order.
    pub rows: Vec<FlatRow>,
    /// Rows skipped with a warning (unmatched id, name mismatch, missing id).
    pub warnings: Vec<String>,
}

/// Composes patch layers in application order (bottom layer first).
///
/// Overrides address rows by `id` (and optionally `name`); unmatched or
/// mismatched overrides warn and skip without failing. `insert` groups append
/// rows to the root; later layers can override inserted rows.
#[must_use]
pub fn compose(layers: &[Vec<PatchLine>]) -> ComposeOutcome {
    let mut rows: Vec<FlatRow> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut warnings: Vec<String> = Vec::new();

    let build_map =
        |rows: &[FlatRow], index: &mut std::collections::HashMap<String, usize>, from: usize| {
            for (offset, row) in rows.iter().enumerate().skip(from) {
                index.insert(row.id.clone(), offset);
            }
        };

    for layer in layers {
        for line in layer {
            if let Some(inserted) = &line.insert {
                let from = rows.len();
                for inner in inserted {
                    // Parse guarantees id and name on inserted rows.
                    let id = inner.id.clone().unwrap_or_default();
                    rows.push(FlatRow {
                        id,
                        name: inner.name.clone().unwrap_or_default(),
                        config: inner.config.clone().unwrap_or(Value::Null),
                        disabled: inner.disabled.unwrap_or(false),
                    });
                }
                build_map(&rows, &mut index, from);
                continue;
            }
            let Some(id) = &line.id else {
                warnings.push("patch: id is required for non-insert patches".to_owned());
                continue;
            };
            let Some(&position) = index.get(id) else {
                warnings.push(format!("patch: entry {} not found", json_quote(id)));
                continue;
            };
            if let Some(name) = &line.name
                && rows[position].name != *name
            {
                warnings.push(format!(
                    "patch: name mismatch for {} (expected {}, got {}), skipping",
                    json_quote(id),
                    json_quote(&rows[position].name),
                    json_quote(name)
                ));
                continue;
            }
            if line.config.is_some() {
                rows[position].config = line.config.clone().unwrap_or(Value::Null);
            }
            if line.disabled.is_some() {
                rows[position].disabled = line.disabled.unwrap_or(false);
            }
        }
    }
    ComposeOutcome { rows, warnings }
}

/// Merges two configuration values recursively (objects merge by key,
/// scalars and arrays replace).
///
/// Used by the settings user layer: its sparse `fr.patch.yml` row sections
/// compose over the bundle/base row config (the effective value the settings
/// write schema check validates), unlike the wholesale config replacement of
/// ordinary patch layers.
#[must_use]
pub fn merge_layers(under: &Value, over: &Value) -> Value {
    match (under, over) {
        (Value::Object(under_map), Value::Object(over_map)) => {
            let mut merged = under_map.clone();
            for (key, value) in over_map {
                let next = merged
                    .get(key)
                    .map_or_else(|| value.clone(), |existing| merge_layers(existing, value));
                merged.insert(key.clone(), next);
            }
            Value::Object(merged)
        }
        (_, over) => over.clone(),
    }
}

/// Merges one settings/user patch layer's object configs over the composed
/// base rows it overrides.
///
/// The layer rows' `config` values become the effective merged values so a
/// subsequent `compose` produces what boot sees.
pub fn merge_user_patch_configs(patches: &mut [PatchLine], base_rows: &mut [FlatRow]) {
    for line in patches {
        if line.insert.is_some() {
            continue;
        }
        let Some(id) = &line.id else {
            continue;
        };
        let Some(position) = base_rows.iter().position(|row| &row.id == id) else {
            continue;
        };
        if let Some(name) = &line.name
            && base_rows[position].name != *name
        {
            continue;
        }
        if let Some(config) = line.config.as_mut() {
            let merged = merge_layers(&base_rows[position].config, config);
            *config = merged.clone();
            base_rows[position].config = merged;
        }
        if let Some(disabled) = line.disabled {
            base_rows[position].disabled = disabled;
        }
    }
}

/// One row that failed artifact resolution or trust-boundary validation.
///
/// Failed rows are excluded from the compiled document (fail-closed) without
/// blocking the remaining slots, mirroring the loader `Report::failures`
/// semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileFailure {
    /// Id of the failing patch row.
    pub id: String,
    /// Plugin name of the failing row.
    pub name: String,
    /// Human-readable failure reason.
    pub reason: String,
}

/// Result of compiling rows: the loader document plus per-row failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileOutcome {
    /// Loader JSON document containing only successfully resolved rows.
    pub doc: String,
    /// Rows excluded from the document, with reasons.
    pub failures: Vec<CompileFailure>,
}

/// Compiles composed rows into a dougong loader JSON document.
///
/// Disabled rows are excluded. Each row's plugin name is resolved to a
/// dylib/wasm artifact via `resolver` (PRD 6.2 rule; the `builtin` source
/// kind is never emitted) and validated against the trust boundary via
/// `is_first_party`. When `schema_of` declares a config schema for the row's
/// plugin (PRD 6.3), the row's config is validated against it; rows whose
/// plugin has no declaration are skipped (the dsh `absent` semantics,
/// config-schema/types.ts:42). Failed rows land in
/// [`CompileOutcome::failures`].
///
/// # Errors
///
/// Returns [`Error::PatchParse`] if serialization fails, which cannot happen
/// for values built from validated rows but is kept for totality.
pub fn compile_to_loader_doc<'s>(
    lines: &[FlatRow],
    resolver: &PathResolver,
    is_first_party: &dyn Fn(&str) -> bool,
    schema_of: &dyn Fn(&str) -> Option<&'s fr_schema::Schema>,
) -> Result<CompileOutcome> {
    let mut plugins = Vec::new();
    let mut failures = Vec::new();
    // The one-instance-per-plugin convergence (the 2026-11-25 W3-c ruling
    // fixing the fr-agent-preset five-fiber duplicate_provide race): the
    // loader keys live fibers by plugin name and dougong's provide slot
    // admits one `(service, label)` owner, so a plugin named on several
    // composed rows must spawn exactly once. The first composed occurrence
    // (document order, the same order the dump reads) carries the fiber:
    // its id names the loader spec and its config seeds the activation.
    // Every later row of the same plugin converges into that fiber and
    // emits no loader entry — the declaration rows (fr-agent-preset's
    // preset declarations, the same plugin restated per profile layer)
    // are row FACTS the direct-link readers enumerate (fr-agent-preset's
    // registry reads the composed rows, never the loader doc), never
    // additional fibers. A multi-instance split is not expressible in
    // fr.patch.yml today (the loader keys live fibers by spec name; the
    // row parse face rejects unknown row keys, so every composed row of a
    // plugin shares the first row's fiber).
    let mut fibered: HashMap<String, String> = HashMap::new();
    for line in lines.iter().filter(|line| !line.disabled) {
        let spec = match resolver.resolve(&line.name) {
            Ok(spec) => spec,
            Err(reason) => {
                failures.push(CompileFailure {
                    id: line.id.clone(),
                    name: line.name.clone(),
                    reason,
                });
                continue;
            }
        };
        if let Some(reason) = crate::source::check_trust_boundary(&line.name, &spec, is_first_party)
        {
            failures.push(CompileFailure {
                id: line.id.clone(),
                name: line.name.clone(),
                reason,
            });
            continue;
        }
        if let Some(schema) = schema_of(&line.name) {
            let violations = fr_schema::validate(schema, &line.config);
            if !violations.is_empty() {
                failures.push(CompileFailure {
                    id: line.id.clone(),
                    name: line.name.clone(),
                    reason: format_config_violations(&violations),
                });
                continue;
            }
        }
        if fibered.contains_key(&line.name) {
            // A later row of an already-fibered plugin stays a pure row
            // fact: no loader entry (the loader rejects duplicate plugin
            // names outright).
            continue;
        }
        fibered.insert(line.name.clone(), line.id.clone());
        plugins.push(serde_json::json!({
            "name": line.id,
            "source": { "kind": spec.kind.as_str(), "path": spec.path.display().to_string() },
            "config": line.config,
            "isolate": Value::Null,
        }));
    }
    let doc = serde_json::json!({ "plugins": plugins });
    let doc = serde_json::to_string(&doc).map_err(|e| Error::PatchParse(e.to_string()))?;
    Ok(CompileOutcome { doc, failures })
}

/// Renders schema violations as the compile failure reason (PRD 6.3): each
/// violation becomes `path (message)` with the root shown as `<root>`.
fn format_config_violations(violations: &[fr_schema::Violation]) -> String {
    let mut reason = String::from("config schema violations:");
    for violation in violations {
        let path = if violation.path.is_empty() {
            "<root>"
        } else {
            &violation.path
        };
        // `String`'s `fmt::Write` impl is infallible; the Result is always Ok.
        let _ = write!(reason, " {path} ({});", violation.message);
    }
    reason
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SourceKind;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    const SAMPLE: &str = "\
- insert:
    - id: llm-primary
      name: fr-llm-deepseek
      config:
        model: deepseek-flash
    - id: session-store
      name: fr-session-persistence
    - id: disabled-by-default
      name: fr-legacy
      disabled: true
";

    /// Creates a unique temp directory pre-populated with empty artifact
    /// files; removes the directory on drop.
    struct TempArtifacts {
        dir: PathBuf,
    }

    impl TempArtifacts {
        fn new(label: &str, files: &[&str]) -> Self {
            let dir =
                std::env::temp_dir().join(format!("fr-config-test-{}-{label}", std::process::id()));
            fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
            for file in files {
                fs::write(dir.join(file), b"")
                    .unwrap_or_else(|e| panic!("write {file} failed: {e}"));
            }
            Self { dir }
        }

        fn resolver(&self) -> PathResolver {
            PathResolver::new(vec![self.dir.clone()])
        }
    }

    impl Drop for TempArtifacts {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn first_party_is_fr_prefix(name: &str) -> bool {
        name.starts_with("fr-")
    }

    fn neutral_ctx() -> EvalContext {
        EvalContext::neutral()
    }

    /// Parses with the pinned boot diagnostic context (the user patch layer
    /// label and file position).
    fn parse_lines(yaml: &str) -> Result<Vec<PatchLine>> {
        parse_patch_lines(
            yaml,
            &neutral_ctx(),
            Path::new("patches.yml"),
            "patches",
            "fr",
        )
    }

    #[test]
    fn parses_wellformed_document() {
        let lines = parse_lines(SAMPLE).unwrap_or_else(|e| panic!("parse failed: {e}"));
        assert_eq!(lines.len(), 1, "one insert group");
        let inserted = lines[0].insert.as_ref().expect("insert group");
        assert_eq!(inserted.len(), 3);
        assert_eq!(inserted[0].id.as_deref(), Some("llm-primary"));
        assert_eq!(inserted[0].name.as_deref(), Some("fr-llm-deepseek"));
        assert_eq!(inserted[0].config, Some(json!({"model": "deepseek-flash"})));
        assert_eq!(inserted[0].disabled, None);
        assert_eq!(inserted[1].config, None);
        assert_eq!(inserted[2].disabled, Some(true));
    }

    #[test]
    fn toggle_only_override_keeps_other_keys() {
        let base = parse_lines(SAMPLE).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let overlay = parse_lines("- id: llm-primary\n  disabled: true\n")
            .unwrap_or_else(|e| panic!("parse failed: {e}"));
        let outcome = compose(&[base, overlay]);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let row = outcome
            .rows
            .iter()
            .find(|row| row.id == "llm-primary")
            .unwrap_or_else(|| panic!("row missing"));
        assert!(row.disabled);
        // Config and name survive a disabled-only override.
        assert_eq!(row.config, json!({"model": "deepseek-flash"}));
        assert_eq!(row.name, "fr-llm-deepseek");
    }

    #[test]
    fn config_override_replaces_wholesale() {
        let base = parse_lines(SAMPLE).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let overlay = parse_lines("- id: llm-primary\n  config:\n    model: deepseek-reasoner\n")
            .unwrap_or_else(|e| panic!("parse failed: {e}"));
        let outcome = compose(&[base, overlay]);
        let row = outcome
            .rows
            .iter()
            .find(|row| row.id == "llm-primary")
            .unwrap_or_else(|| panic!("row missing"));
        assert_eq!(row.config, json!({"model": "deepseek-reasoner"}));
    }

    /// The `disabled` key accepts `!!js` like `config` does: the config
    /// contract's `profile_context_boolean_with_negation` scenario spells the
    /// flag as a profile-context negation, and dsh evaluates the tag wherever
    /// a value appears.
    #[test]
    fn disabled_accepts_a_js_expression() {
        let with_context = parse_patch_lines(
            "- id: llm-primary\n  disabled: !!js \"!profile-context\"\n",
            &EvalContext {
                env: Box::new(|_name| None),
                has_profile_context: true,
                platform: "linux",
                headless_startup: crate::startup::HeadlessStartupFacts::default(),
            },
            Path::new("patches.yml"),
            "patches",
            "fr",
        )
        .unwrap_or_else(|e| panic!("parse failed: {e}"));
        assert_eq!(with_context[0].disabled, Some(false), "context present");

        let without_context = parse_patch_lines(
            "- id: llm-primary\n  disabled: !!js \"!profile-context\"\n",
            &EvalContext {
                env: Box::new(|_name| None),
                has_profile_context: false,
                platform: "linux",
                headless_startup: crate::startup::HeadlessStartupFacts::default(),
            },
            Path::new("patches.yml"),
            "patches",
            "fr",
        )
        .unwrap_or_else(|e| panic!("parse failed: {e}"));
        assert_eq!(without_context[0].disabled, Some(true), "context absent");

        // A non-boolean result is still refused.
        let error = parse_lines("- id: llm-primary\n  disabled: !!js \"'yes'\"\n")
            .expect_err("a non-boolean disabled is refused");
        assert!(
            error.to_string().contains("disabled must be a boolean"),
            "{error}"
        );
        // The literal form keeps working.
        let literal = parse_lines("- id: llm-primary\n  disabled: true\n")
            .unwrap_or_else(|e| panic!("parse failed: {e}"));
        assert_eq!(literal[0].disabled, Some(true));
    }

    #[test]
    fn unmatched_and_mismatched_overrides_warn_and_skip() {
        let base = parse_lines(SAMPLE).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let overlay = parse_lines(
            "- id: nonexistent\n  disabled: true\n- id: llm-primary\n  name: fr-other\n  disabled: true\n",
        )
        .unwrap_or_else(|e| panic!("parse failed: {e}"));
        let outcome = compose(&[base, overlay]);
        assert_eq!(outcome.warnings.len(), 2, "{:?}", outcome.warnings);
        let row = outcome
            .rows
            .iter()
            .find(|row| row.id == "llm-primary")
            .unwrap_or_else(|| panic!("row missing"));
        assert!(!row.disabled, "mismatched override must not apply");
    }

    #[test]
    fn insert_appends_and_later_layers_can_override() {
        let base = parse_lines(
            "- insert:\n    - id: headless-startup\n      name: fr-headless\n    - id: second\n      name: fr-second\n",
        )
        .unwrap_or_else(|e| panic!("parse failed: {e}"));
        let overlay = parse_lines("- id: headless-startup\n  disabled: true\n")
            .unwrap_or_else(|e| panic!("parse failed: {e}"));
        let outcome = compose(&[base, overlay]);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_eq!(outcome.rows.len(), 2);
        // First-insertion order preserved.
        assert_eq!(outcome.rows[0].id, "headless-startup");
        assert_eq!(outcome.rows[1].id, "second");
        assert!(
            outcome.rows[0].disabled,
            "inserted row overridable by later layer"
        );
    }

    #[test]
    fn compiles_resolved_rows_and_excludes_disabled() {
        let temp = TempArtifacts::new(
            "compile",
            &["libfr_llm_deepseek.so", "libfr_session_persistence.so"],
        );
        let lines = parse_lines(SAMPLE).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let composed = compose(&[lines]);
        let outcome = compile_to_loader_doc(
            &composed.rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &no_schemas,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert!(
            outcome.failures.is_empty(),
            "unexpected failures: {:?}",
            outcome.failures
        );
        let value: Value =
            serde_json::from_str(&outcome.doc).unwrap_or_else(|e| panic!("bad json: {e}"));
        let plugins = value["plugins"].as_array().expect("plugins array");
        assert_eq!(plugins.len(), 2, "disabled row excluded: {value}");
        assert_eq!(plugins[0]["name"], "llm-primary");
        assert_eq!(plugins[0]["source"]["kind"], "dylib");
        assert!(
            plugins[0]["source"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("libfr_llm_deepseek.so")),
            "resolved dylib path: {value}"
        );
        assert_eq!(plugins[0]["config"], json!({"model": "deepseek-flash"}));
    }

    #[test]
    fn compiled_document_is_valid_loader_config() {
        let temp = TempArtifacts::new(
            "loader-contract",
            &["libfr_llm_deepseek.so", "libfr_session_persistence.so"],
        );
        let lines = parse_lines(SAMPLE).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let composed = compose(&[lines]);
        let outcome = compile_to_loader_doc(
            &composed.rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &no_schemas,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        // Contract test against the real kernel loader: the compiled document
        // must be accepted by dougong-loader's parser.
        dougong_loader::Config::parse(&outcome.doc)
            .unwrap_or_else(|e| panic!("loader rejected compiled doc: {e}"));
    }

    #[test]
    fn missing_first_party_artifact_enters_failures() {
        let temp = TempArtifacts::new("missing-artifact", &[]);
        let yaml = "- insert:\n    - id: demo\n      name: fr-demo\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let composed = compose(&[lines]);
        let outcome = compile_to_loader_doc(
            &composed.rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &no_schemas,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert_eq!(outcome.failures.len(), 1);
        assert_eq!(outcome.failures[0].id, "demo");
        assert!(
            outcome.failures[0].reason.contains("fr-demo"),
            "{:?}",
            outcome.failures
        );
        assert!(
            !outcome.doc.contains("fr-demo"),
            "the unresolved row is excluded from the document"
        );
    }

    #[test]
    fn first_party_wasm_resolution_is_rejected() {
        let temp = TempArtifacts::new("trust", &["fr_demo.wasm"]);
        let yaml = "- insert:\n    - id: demo\n      name: fr-demo\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let outcome = compile_to_loader_doc(
            &compose(&[lines]).rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &no_schemas,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert_eq!(outcome.failures.len(), 1, "{:?}", outcome.failures);
        assert_eq!(outcome.failures[0].id, "demo");
        assert!(
            outcome.failures[0]
                .reason
                .contains("trust boundary violation"),
            "{}",
            outcome.failures[0].reason
        );
    }

    #[test]
    fn literal_paths_skip_resolution() {
        let temp = TempArtifacts::new("literal", &[]);
        let yaml = "- insert:\n    - id: a\n      name: /opt/fr/lib/libfoo.so\n    - id: b\n      name: /opt/fr/lib/bar.wasm\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let outcome = compile_to_loader_doc(
            &compose(&[lines]).rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &no_schemas,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
        let value: Value =
            serde_json::from_str(&outcome.doc).unwrap_or_else(|e| panic!("bad json: {e}"));
        let plugins = value["plugins"].as_array().expect("plugins");
        assert_eq!(plugins[0]["source"]["kind"], "dylib");
        assert_eq!(plugins[1]["source"]["kind"], SourceKind::Wasm.as_str());
    }

    #[test]
    fn js_tagged_values_evaluate_through_subset() {
        let yaml = "- id: approval\n  name: fr-approval\n  config:\n    policy: !!js \"(env.FR_PERMISSION_MODE ?? 'workspace-write') === 'danger-full-access' ? 'never' : 'ask'\"\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        assert_eq!(
            lines[0].config,
            Some(json!({"policy": "ask"})),
            "neutral ctx (no env, linux): default branch"
        );
    }

    #[test]
    fn flow_style_js_tag_is_rejected_fail_closed() {
        // Flow style is outside the recognized value positions; a dropped tag
        // would silently evaluate to the raw expression string.
        let yaml = "- id: bad\n  name: fr-bad\n  config: {p: !!js \"process.env.X\"}\n";
        let err = parse_lines(yaml).expect_err("flow-style !!js must be rejected");
        assert!(
            err.to_string()
                .contains("outside a recognized value position"),
            "{err}"
        );
    }

    #[test]
    fn block_scalar_tag_shaped_text_mounts_verbatim() {
        // Q25B: tag-shaped text inside a block scalar is string content —
        // the flip must not rewrite it into an expression.
        let yaml = "- id: a\n  name: n\n  config:\n    note: |\n      k: !!js v\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        assert_eq!(
            lines[0].config,
            Some(json!({"note": "k: !!js v\n"})),
            "block scalar content mounts verbatim"
        );
    }

    #[test]
    fn quoted_multiline_tag_shaped_text_mounts_verbatim() {
        // Q25B: tag-shaped text inside a quoted multi-line scalar is string
        // content, not a value position.
        let yaml = "- id: a\n  name: n\n  config:\n    note: \"line1\\n  k: !!js v\"\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        assert_eq!(
            lines[0].config,
            Some(json!({"note": "line1\n  k: !!js v"})),
            "quoted multi-line content mounts verbatim"
        );
    }

    #[test]
    fn exotic_structural_key_js_tag_fails_closed() {
        // A real `!!js` tag at a structural position the flip does not
        // recognize (dotted key) must fail closed with the pinned diagnostic
        // instead of silently losing the tag (19.2 条 12).
        let yaml = "- id: a\n  name: n\n  config:\n    p.q: !!js \"env.FR_X\"\n";
        let err = parse_lines(yaml).expect_err("unrecognized structural tag must fail");
        assert!(
            err.to_string()
                .contains("outside a recognized value position"),
            "{err}"
        );
    }

    #[test]
    fn expression_outside_subset_rejects_document() {
        let yaml = "- id: bad\n  name: fr-bad\n  config:\n    p: !!js \"process.getBuiltinModule('node:path')\"\n";
        let err = parse_lines(yaml).expect_err("subset escape must fail");
        assert!(matches!(err, Error::PatchLine { .. }), "{err}");
    }

    #[test]
    fn rejects_insert_group_carrying_entry_keys() {
        let yaml = "- id: a\n  insert:\n    - id: b\n      name: n\n";
        let err = parse_lines(yaml).expect_err("insert with id must fail");
        assert!(matches!(err, Error::PatchLine { .. }), "{err}");
    }

    #[test]
    fn rejects_inserted_row_missing_name() {
        let yaml = "- insert:\n    - id: b\n";
        let err = parse_lines(yaml).expect_err("inserted row needs id+name");
        assert!(matches!(err, Error::PatchLine { .. }), "{err}");
    }

    #[test]
    fn rejects_unknown_row_key() {
        let yaml = "- id: a\n  name: n\n  bogus: 1\n";
        let err = parse_lines(yaml).expect_err("unknown key must be rejected");
        assert!(matches!(err, Error::PatchLine { row_no: 1, .. }), "{err}");
    }

    #[test]
    fn rejects_non_object_config() {
        let yaml = "- id: a\n  name: n\n  config: [1, 2]\n";
        let err = parse_lines(yaml).expect_err("array config must be rejected");
        assert!(matches!(err, Error::PatchLine { row_no: 1, .. }), "{err}");
    }

    #[test]
    fn rejects_non_sequence_document() {
        let err = parse_lines("id: a\n").expect_err("mapping doc must be rejected");
        assert!(matches!(err, Error::PatchParse(_)));
    }

    #[test]
    fn patch_document_shape_errors_pin_dsh_texts() {
        // dsh parsePatchList (app-boot index.ts:582-589) throws full
        // `{bin}: ...` lines for parse failures, non-sequence documents, and
        // non-mapping rows (1-based); fr mirrors them verbatim, with the
        // layer label (`patches` for the user/home layers, `overlay` for
        // `--patch`) standing in for dsh's caller context.
        let path = Path::new("user.yml");
        let err = parse_patch_lines("id: a\n", &neutral_ctx(), path, "patches", "fr")
            .expect_err("mapping doc must be rejected");
        assert_eq!(
            err.to_string(),
            "fr: patches user.yml must be a top-level YAML array of loader patch entries"
        );
        let err = parse_patch_lines("- id: a\n- 5\n", &neutral_ctx(), path, "overlay", "fr")
            .expect_err("non-mapping row must be rejected");
        assert_eq!(
            err.to_string(),
            "fr: overlay entry 2 in user.yml must be a mapping (a loader patch entry)"
        );
        let err = parse_patch_lines("- id: [a\n", &neutral_ctx(), path, "patches", "fr")
            .expect_err("syntax error must be rejected");
        assert!(
            err.to_string()
                .starts_with("fr: failed to parse patches user.yml: "),
            "{err}"
        );
    }

    fn no_schemas(_: &str) -> Option<&'static fr_schema::Schema> {
        None
    }

    fn plugin_schema_fixture() -> fr_schema::Schema {
        fr_schema::Schema::Object {
            properties: vec![fr_schema::Property {
                name: "model".to_string(),
                required: true,
                schema: fr_schema::Schema::String {
                    candidates: vec!["deepseek-flash".to_string()],
                    default: None,
                    description: None,
                },
            }]
            .try_into()
            .expect("fixture declares unique keys"),
            additional_properties: false,
            description: None,
        }
    }

    #[test]
    fn schema_violation_fails_row_without_blocking() {
        let temp = TempArtifacts::new(
            "schema-fail",
            &["libfr_llm_deepseek.so", "libfr_session_persistence.so"],
        );
        let yaml = "- insert:\n    - id: llm\n      name: fr-llm-deepseek\n      config:\n        model: other\n    - id: session\n      name: fr-session-persistence\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let composed = compose(&[lines]);
        let schema = plugin_schema_fixture();
        let schema_by_name = |name: &str| match name {
            "fr-llm-deepseek" => Some(&schema),
            _ => None,
        };
        let outcome = compile_to_loader_doc(
            &composed.rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &schema_by_name,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert_eq!(outcome.failures.len(), 1, "{:?}", outcome.failures);
        assert_eq!(outcome.failures[0].id, "llm");
        assert!(
            outcome.failures[0]
                .reason
                .contains("config schema violations"),
            "{}",
            outcome.failures[0].reason
        );
        assert!(
            outcome.failures[0].reason.contains("model"),
            "{}",
            outcome.failures[0].reason
        );
        // The failing row is excluded fail-closed; the schema-less row loads
        // normally (absent semantics, PRD 6.3).
        let value: Value =
            serde_json::from_str(&outcome.doc).unwrap_or_else(|e| panic!("bad json: {e}"));
        let plugins = value["plugins"].as_array().expect("plugins array");
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0]["name"], "session");
    }

    #[test]
    fn absent_schema_skips_validation() {
        let temp = TempArtifacts::new("schema-absent", &["libfr_llm_deepseek.so"]);
        let yaml = "- insert:\n    - id: llm\n      name: fr-llm-deepseek\n      config:\n        model: anything-goes\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let composed = compose(&[lines]);
        let outcome = compile_to_loader_doc(
            &composed.rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &no_schemas,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert_eq!(outcome.failures.len(), 0, "{:?}", outcome.failures);
        assert!(outcome.doc.contains("anything-goes"), "{}", outcome.doc);
    }

    #[test]
    fn null_config_falls_back_at_schema_slot() {
        // Q45A: an omitted config seeds Value::Null (patch.rs:459/484) and
        // the slot reads it as the declared fallback, not a violation.
        let temp = TempArtifacts::new("schema-fallback", &["libfr_llm_deepseek.so"]);
        let yaml = "- insert:\n    - id: llm\n      name: fr-llm-deepseek\n";
        let lines = parse_lines(yaml).unwrap_or_else(|e| panic!("parse failed: {e}"));
        let composed = compose(&[lines]);
        let schema = plugin_schema_fixture();
        let schema_by_name = |name: &str| match name {
            "fr-llm-deepseek" => Some(&schema),
            _ => None,
        };
        let outcome = compile_to_loader_doc(
            &composed.rows,
            &temp.resolver(),
            &first_party_is_fr_prefix,
            &schema_by_name,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert_eq!(outcome.failures.len(), 0, "{:?}", outcome.failures);
        let value: Value =
            serde_json::from_str(&outcome.doc).unwrap_or_else(|e| panic!("bad json: {e}"));
        let plugins = value["plugins"].as_array().expect("plugins array");
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0]["name"], "llm");
        assert_eq!(plugins[0]["config"], Value::Null);
    }
    /// YAML `.inf`/`.nan` decode to non-finite f64, which `serde_json`
    /// maps to a legal `null` — a malformed number silently becoming
    /// "unset" is the opposite of fail-closed. The conversion refuses
    /// instead (config.md item 14).
    #[test]
    fn non_finite_config_numbers_refuse_instead_of_becoming_null() {
        let ctx = EvalContext::neutral();
        for spelling in [".inf", "-.inf", ".nan"] {
            let value: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(spelling).unwrap_or_else(|e| panic!("{spelling}: {e}"));
            let error =
                convert_config(&value, &ctx, "row 1 config").expect_err("{spelling} refuses");
            assert!(
                error.contains("non-finite number"),
                "{spelling}: refusal expected, got: {error}"
            );
            assert!(
                error.contains("row 1 config"),
                "{spelling}: the key context rides in the message, got: {error}"
            );
        }
        // A finite number still converts.
        let finite: serde_yaml_ng::Value = serde_yaml_ng::from_str("42").expect("finite parses");
        let converted =
            convert_config(&finite, &ctx, "row 1 config").unwrap_or_else(|e| panic!("finite: {e}"));
        assert_eq!(converted, serde_json::json!(42));
    }
}
