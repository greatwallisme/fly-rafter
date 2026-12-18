// Rust guideline compliant 2026-12-18
//! The workflow capability seam vocabulary.
//!
//! Behavior parity target: dsh `packages/workflow/workflow` plus the
//! host-side validation the PTC engine performs before a run is published
//! (`validateMeta`, the meta-statement check, provider/cap resolution, and
//! the guest result shape check). The types and error vocabulary cross the
//! dynamic channel as camelCase JSON wire values, so field names are pinned
//! to the dsh source verbatim.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The fatal workflow failure codes (dsh `WorkflowErrorCode`).
pub const CODES: [&str; 11] = [
    "SCRIPT_PARSE",
    "META_INVALID",
    "INVALID_ARGUMENT",
    "UNSUPPORTED_OPTION",
    "UNSUPPORTED_SCHEMA",
    "AGENT_CAP",
    "ITEM_CAP",
    "AGENT_START",
    "AGENT_RESULT",
    "RESULT_UNSERIALIZABLE",
    "CANCELLED",
];

/// A typed workflow-seam failure (dsh `WorkflowError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowError {
    /// The machine-routable code (one of [`CODES`]).
    pub code: &'static str,
    /// The human-readable message.
    pub message: String,
    /// Whether combinators must re-throw this error instead of nulling.
    pub fatal: bool,
}

impl WorkflowError {
    /// Builds one fatal error (every dsh code defaults to fatal).
    #[must_use]
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            fatal: true,
        }
    }

    /// Builds one error with an explicit fatal flag (the guest realm's
    /// `WorkflowError.fatal` override).
    #[must_use]
    pub fn with_fatal(code: &'static str, message: impl Into<String>, fatal: bool) -> Self {
        Self {
            code,
            message: message.into(),
            fatal,
        }
    }

    /// The machine-readable error body (the fr carrier for the thrown
    /// dsh Error's `name`/`code`/`fatal` fields).
    #[must_use]
    pub fn body(&self) -> Value {
        json!({
            "name": "WorkflowError",
            "code": self.code,
            "message": self.message,
            "fatal": self.fatal,
        })
    }
}

impl std::fmt::Display for WorkflowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WorkflowError {}

/// One phase declared in a script's `meta.phases` (dsh `WorkflowPhase`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowPhase {
    /// The phase title `phase()` calls match by exact string.
    pub title: String,
    /// Optional one-line description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Optional provider override (informational).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Optional model override (informational).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The script's identity block (dsh `WorkflowMeta`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowMeta {
    /// Short kebab-case workflow name.
    pub name: String,
    /// One-line description.
    pub description: String,
    /// Optional usage guidance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when_to_use: Option<String>,
    /// Optional phase declarations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phases: Option<Vec<WorkflowPhase>>,
}

impl WorkflowMeta {
    /// The `WorkflowRunInfo` event snapshot (`{id, meta}`).
    #[must_use]
    pub fn run_info(&self, id: &str) -> Value {
        json!({ "id": id, "meta": self })
    }
}

/// Why a run settled (dsh `WorkflowStopReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkflowStopReason {
    /// The script ran to its final return.
    Completed,
    /// The run was cancelled.
    Cancelled,
    /// The script threw or failed materialization.
    Error,
}

impl WorkflowStopReason {
    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Error => "error",
        }
    }

    /// Parses one wire spelling.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// The outcome resolved by a live workflow run (dsh `WorkflowResult`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "WorkflowResult carries a serde_json::Value whose f64 numbers are not Eq"
)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowResult {
    /// The script's return value (`null` for a valueless script).
    pub value: Value,
    /// Why the run settled.
    pub stop_reason: WorkflowStopReason,
    /// The failure message, present iff `stop_reason` is not completed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// How many `agent()` calls the run accepted.
    pub agents_started: u64,
}

impl WorkflowResult {
    /// The event-only result projection (`WorkflowResultInfo`, without value).
    #[must_use]
    pub fn info(&self) -> Value {
        let mut object = Map::new();
        object.insert(
            "stopReason".to_owned(),
            Value::String(self.stop_reason.as_str().to_owned()),
        );
        if let Some(error) = &self.error {
            object.insert("error".to_owned(), Value::String(error.clone()));
        }
        object.insert("agentsStarted".to_owned(), Value::from(self.agents_started));
        Value::Object(object)
    }
}

/// One agent call's identity in a run (dsh `WorkflowAgentInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowAgentInfo {
    /// 1-based sequence number.
    pub seq: u64,
    /// Display label.
    pub label: String,
    /// Phase membership, when one is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// The child agent's session id.
    pub child_id: String,
}

/// One agent call's settlement (dsh `WorkflowAgentEndInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowAgentEndInfo {
    /// 1-based sequence number.
    pub seq: u64,
    /// Display label.
    pub label: String,
    /// Phase membership, when one is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// The child agent's session id.
    pub child_id: String,
    /// How the call settled.
    pub outcome: String,
}

/// The guest helper limits (dsh `WorkerLimits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerLimits {
    /// Concurrent `agent()` ceiling.
    pub max_concurrent_agents: u64,
    /// Total `agent()` calls per run.
    pub max_total_agents: u64,
    /// Items accepted by one `parallel()`/`pipeline()` call.
    pub max_items_per_call: u64,
    /// VM timeout for the initial synchronous slice.
    pub sync_timeout_ms: u64,
}

/// Validates and normalizes caller-provided meta data (dsh `validateMeta`).
///
/// # Errors
///
/// Returns `META_INVALID` naming every shape violation in one message.
pub fn validate_meta(value: &Value) -> Result<WorkflowMeta, WorkflowError> {
    let mut violations = Vec::new();
    let Some(record) = value.as_object() else {
        return Err(WorkflowError::new(
            "META_INVALID",
            "invalid meta: meta must be an object",
        ));
    };
    for key in record.keys() {
        if !matches!(
            key.as_str(),
            "name" | "description" | "whenToUse" | "phases"
        ) {
            violations.push(format!(
                "meta.{key} is not a recognized field (name/description/whenToUse/phases)"
            ));
        }
    }
    let name = record.get("name").and_then(Value::as_str);
    if name.is_none_or(str::is_empty) {
        violations.push("meta.name must be a non-empty string".to_owned());
    }
    let description = record.get("description").and_then(Value::as_str);
    if description.is_none_or(str::is_empty) {
        violations.push("meta.description must be a non-empty string".to_owned());
    }
    let when_to_use = match record.get("whenToUse") {
        None => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            violations.push("meta.whenToUse must be a string".to_owned());
            None
        }
    };
    let mut phases = Vec::new();
    if let Some(raw_phases) = record.get("phases") {
        match raw_phases.as_array() {
            None => violations.push("meta.phases must be an array".to_owned()),
            Some(items) => {
                for (index, phase) in items.iter().enumerate() {
                    let Some(entry) = phase.as_object() else {
                        violations.push(format!("meta.phases[{index}] must be an object"));
                        continue;
                    };
                    for key in entry.keys() {
                        if !matches!(key.as_str(), "title" | "detail" | "provider" | "model") {
                            violations.push(format!(
                                "meta.phases[{index}].{key} is not a recognized field"
                            ));
                        }
                    }
                    let title = entry.get("title").and_then(Value::as_str);
                    if title.is_none_or(str::is_empty) {
                        violations.push(format!(
                            "meta.phases[{index}].title must be a non-empty string"
                        ));
                    }
                    let detail = optional_string(
                        entry,
                        "detail",
                        &mut violations,
                        &format!("meta.phases[{index}].detail must be a string"),
                    );
                    let provider = optional_string(
                        entry,
                        "provider",
                        &mut violations,
                        &format!("meta.phases[{index}].provider must be a string"),
                    );
                    let model = optional_string(
                        entry,
                        "model",
                        &mut violations,
                        &format!("meta.phases[{index}].model must be a string"),
                    );
                    if let Some(title) = title.filter(|title| !title.is_empty()) {
                        phases.push(WorkflowPhase {
                            title: title.to_owned(),
                            detail,
                            provider,
                            model,
                        });
                    }
                }
            }
        }
    }
    if !violations.is_empty() {
        return Err(WorkflowError::new(
            "META_INVALID",
            format!("invalid meta: {}", violations.join("; ")),
        ));
    }
    Ok(WorkflowMeta {
        name: name.unwrap_or_default().to_owned(),
        description: description.unwrap_or_default().to_owned(),
        when_to_use,
        phases: record.get("phases").map(|_| phases),
    })
}

fn optional_string(
    entry: &Map<String, Value>,
    key: &str,
    violations: &mut Vec<String>,
    message: &str,
) -> Option<String> {
    match entry.get(key) {
        None => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            violations.push(message.to_owned());
            None
        }
    }
}

/// JavaScript `\s` (ECMAScript `WhiteSpace` + `LineTerminator`): Rust's
/// `char::is_whitespace` differs at U+FEFF (JS whitespace, not Unicode
/// `White_Space`) and U+0085 (Rust whitespace, not JS `\s`).
const fn js_whitespace(ch: char) -> bool {
    ch == '\u{feff}' || (ch != '\u{85}' && ch.is_whitespace())
}

/// Whether a script body still carries a Claude Code-style meta header
/// (dsh `META_STATEMENT = /^\s*export\s+const\s+meta\b/`).
#[must_use]
pub fn has_meta_statement(body: &str) -> bool {
    fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
        let rest = text.strip_prefix(word)?;
        let trimmed = rest.trim_start_matches(js_whitespace);
        (trimmed.len() < rest.len()).then_some(trimmed)
    }
    let rest = body.trim_start_matches(js_whitespace);
    let Some(rest) = keyword(rest, "export") else {
        return false;
    };
    let Some(rest) = keyword(rest, "const") else {
        return false;
    };
    let Some(after) = rest.strip_prefix("meta") else {
        return false;
    };
    after
        .chars()
        .next()
        .is_none_or(|ch| !(ch.is_ascii_alphanumeric() || ch == '_'))
}

/// Validates a start request's provider selection (dsh
/// `resolveSubagentProvider`).
///
/// # Errors
///
/// `INVALID_ARGUMENT` for an empty/untrimmed provider name; `AGENT_START`
/// when `exists` reports the name is not registered.
pub fn resolve_provider(
    configured: &str,
    override_name: Option<&str>,
    exists: bool,
) -> Result<String, WorkflowError> {
    let provider = override_name.unwrap_or(configured);
    if provider.is_empty() || provider != provider.trim() {
        return Err(WorkflowError::new(
            "INVALID_ARGUMENT",
            "workflow subagentProvider must be a non-empty normalized string",
        ));
    }
    if !exists {
        return Err(WorkflowError::new(
            "AGENT_START",
            format!("no subagent provider registered for \"{provider}\""),
        ));
    }
    Ok(provider.to_owned())
}

/// Resolves one run's total-child cap against the engine ceiling (dsh
/// `resolveMaxTotalAgents`).
///
/// # Errors
///
/// `INVALID_ARGUMENT` for a non-positive-safe-integer or over-ceiling value.
pub fn resolve_max_total_agents(
    requested: Option<&Value>,
    ceiling: u64,
) -> Result<u64, WorkflowError> {
    let Some(requested) = requested else {
        return Ok(ceiling);
    };
    let Some(number) = requested.as_f64() else {
        return Err(WorkflowError::new(
            "INVALID_ARGUMENT",
            "workflow maxTotalAgents must be a positive safe integer",
        ));
    };
    if !number.is_finite()
        || number.fract() != 0.0
        || number < 1.0
        || number > 9_007_199_254_740_991.0
    {
        return Err(WorkflowError::new(
            "INVALID_ARGUMENT",
            "workflow maxTotalAgents must be a positive safe integer",
        ));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the gate above bounds the value to a positive safe integer"
    )]
    let value = number as u64;
    if value > ceiling {
        return Err(WorkflowError::new(
            "INVALID_ARGUMENT",
            format!("workflow maxTotalAgents {value} exceeds the engine ceiling {ceiling}"),
        ));
    }
    Ok(value)
}

/// Validates the guest program's returned result object (dsh
/// `workflowResult` in `host.ts`).
///
/// # Errors
///
/// Returns the dsh plain error text for a malformed result shape. The
/// engine maps this into a workflow `stopReason: error` result.
pub fn parse_guest_result(value: &Value) -> Result<WorkflowResult, String> {
    let Some(result) = value.as_object() else {
        return Err("workflow binding requires an object".to_owned());
    };
    let Some(stop_reason) = result
        .get("stopReason")
        .and_then(Value::as_str)
        .and_then(WorkflowStopReason::parse)
    else {
        return Err("invalid workflow stop reason".to_owned());
    };
    let Some(agents_started) =
        result
            .get("agentsStarted")
            .and_then(Value::as_f64)
            .filter(|count| {
                count.is_finite()
                    && count.fract() == 0.0
                    && *count >= 0.0
                    && *count <= 9_007_199_254_740_991.0
            })
    else {
        return Err("invalid workflow agent count".to_owned());
    };
    let Some(returned) = result.get("value") else {
        return Err("workflow result is missing its value".to_owned());
    };
    let error = match result.get("error") {
        None => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => return Err("workflow error must be a string".to_owned()),
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the gate above bounds the count to a non-negative integral JSON number"
    )]
    let agents_started = agents_started as u64;
    Ok(WorkflowResult {
        value: returned.clone(),
        stop_reason,
        error,
        agents_started,
    })
}

/// Renders a completed workflow result for the model (dsh `renderResult`
/// in `tool-workflow/src/index.ts`): the name, child count, pretty JSON
/// value, and the JS UTF-16-length truncation notice.
#[must_use]
pub fn render_result(name: &str, agents_started: u64, value: &Value, max_chars: usize) -> String {
    let rendered = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned());
    let total_units = rendered.encode_utf16().count();
    let clipped = if total_units > max_chars {
        let prefix = utf16_prefix(&rendered, max_chars);
        let kept_units = prefix.encode_utf16().count();
        format!(
            "{prefix}\n… [truncated: {} more characters]",
            total_units.saturating_sub(kept_units)
        )
    } else {
        rendered
    };
    let agents = if agents_started == 1 {
        "agent"
    } else {
        "agents"
    };
    format!("workflow \"{name}\" completed ({agents_started} {agents}).\nReturn value:\n{clipped}")
}

/// The longest prefix of `text` with at most `max_units` UTF-16 code units.
fn utf16_prefix(text: &str, max_units: usize) -> String {
    let mut used = 0_usize;
    let mut end = 0_usize;
    for (index, ch) in text.char_indices() {
        let units = ch.len_utf16();
        if used + units > max_units {
            break;
        }
        used += units;
        end = index + ch.len_utf8();
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_validation_accepts_and_normalizes() {
        let meta = validate_meta(&json!({
            "name": "audit",
            "description": "audit the repo",
            "phases": [{"title": "Scan", "detail": "read files"}],
        }))
        .expect("valid meta");
        assert_eq!(meta.name, "audit");
        assert_eq!(meta.when_to_use, None);
        assert_eq!(meta.phases.expect("phases").len(), 1);
    }

    #[test]
    fn meta_validation_names_every_violation() {
        let error = validate_meta(&json!({
            "description": 7,
            "extra": true,
            "phases": [{"title": "Scan"}, "bad"],
        }))
        .expect_err("invalid");
        assert_eq!(error.code, "META_INVALID");
        for fragment in [
            "meta.extra is not a recognized field",
            "meta.name must be a non-empty string",
            "meta.description must be a non-empty string",
            "meta.phases[1] must be an object",
        ] {
            assert!(error.message.contains(fragment), "{}", error.message);
        }
        let non_object = validate_meta(&json!([])).expect_err("non-object meta");
        assert_eq!(non_object.code, "META_INVALID");
        assert!(non_object.message.contains("meta must be an object"));
    }

    #[test]
    fn meta_statement_detection_matches_the_dsh_regex() {
        assert!(has_meta_statement("export const meta = {}"));
        assert!(has_meta_statement("  \n\texport   const\tmeta = {}"));
        assert!(!has_meta_statement("export const metadata = {}"));
        assert!(!has_meta_statement("exportconst meta = {}"));
        assert!(!has_meta_statement("export constmeta = {}"));
        assert!(!has_meta_statement("return 1"));
        // JavaScript `\s` includes U+FEFF (BOM) but not U+0085 (NEL).
        assert!(has_meta_statement("\u{feff}export const meta = {}"));
        assert!(has_meta_statement("export\u{feff}const\u{feff}meta = {}"));
        assert!(!has_meta_statement("\u{85}export const meta = {}"));
        assert!(!has_meta_statement("export\u{85}const meta = {}"));
    }

    #[test]
    fn provider_and_cap_resolution_follow_dsh() {
        assert_eq!(resolve_provider("spawn", None, true).unwrap(), "spawn");
        assert_eq!(
            resolve_provider("spawn", Some("fork"), true).unwrap(),
            "fork"
        );
        assert_eq!(
            resolve_provider(" ", None, true).unwrap_err().code,
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            resolve_provider("missing", None, false).unwrap_err().code,
            "AGENT_START"
        );
        assert_eq!(resolve_max_total_agents(None, 1000).unwrap(), 1000);
        assert_eq!(
            resolve_max_total_agents(Some(&json!(1.5)), 1000)
                .unwrap_err()
                .message,
            "workflow maxTotalAgents must be a positive safe integer"
        );
        assert_eq!(
            resolve_max_total_agents(Some(&json!(3)), 2)
                .unwrap_err()
                .message,
            "workflow maxTotalAgents 3 exceeds the engine ceiling 2"
        );
    }

    #[test]
    fn result_rendering_matches_the_dsh_envelope_and_cap() {
        let rendered = render_result("audit", 7, &json!({"findings": [1, 2]}), 50_000);
        assert!(rendered.starts_with("workflow \"audit\" completed (7 agents).\nReturn value:\n"));
        let capped = render_result("one", 1, &json!("abcdef"), 4);
        assert!(capped.contains("workflow \"one\" completed (1 agent)."));
        assert!(capped.contains("\n… [truncated: 4 more characters]"));
    }

    #[test]
    fn guest_result_parsing_rejects_malformed_shapes() {
        let result = parse_guest_result(&json!({
            "value": {"ok": true},
            "stopReason": "completed",
            "agentsStarted": 2,
        }))
        .expect("result");
        assert_eq!(result.stop_reason, WorkflowStopReason::Completed);
        assert_eq!(result.agents_started, 2);
        let _ = parse_guest_result(&json!([])).unwrap_err();
        assert_eq!(
            parse_guest_result(&json!({"agentsStarted": 0, "value": null})).unwrap_err(),
            "invalid workflow stop reason"
        );
        assert_eq!(
            parse_guest_result(&json!({"stopReason": "completed", "agentsStarted": 0}))
                .unwrap_err(),
            "workflow result is missing its value"
        );
        assert_eq!(
            parse_guest_result(&json!({
                "stopReason": "completed",
                "agentsStarted": 9_007_199_254_740_992_u64,
                "value": null
            }))
            .unwrap_err(),
            "invalid workflow agent count"
        );
    }
}
