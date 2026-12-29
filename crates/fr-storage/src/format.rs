//! On-disk JSON unit format: the file is always the current net state,
//! kept human-readable (pretty-printed, stable insertion key order) —
//! that legibility is this backend's reason to exist.
//!
//! One `single`-layout unit is one document with a unit header (the dsh
//! `storage-json` `format.ts`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::error::{FrStorageError, FrStorageErrorCode};

/// The descriptor's unit name pattern (`^[a-z][a-z0-9_]*$`): safe as a file
/// name and as an identifier segment without escaping.
#[must_use]
pub fn unit_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// In-memory authoritative state of one unit; the file is its projection.
/// `global` is `None` until first written (the dsh `null` "never written"
/// sentinel).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitState {
    /// Unit format version stamped in the header.
    pub version: u32,
    /// Global singleton value; `None` until the first `set`.
    pub global: Option<Value>,
    /// Declared tables in declaration order, records in insertion order.
    pub tables: BTreeMap<String, Map<String, Value>>,
}

/// Serializes a unit state to file content: pretty-printed JSON with a
/// trailing newline.
#[must_use]
pub fn serialize(name: &str, state: &UnitState) -> String {
    let mut document = Map::new();
    let mut header = Map::new();
    header.insert("name".to_owned(), Value::from(name));
    header.insert("version".to_owned(), Value::from(state.version));
    document.insert("unit".to_owned(), Value::Object(header));
    document.insert(
        "global".to_owned(),
        state.global.clone().unwrap_or(Value::Null),
    );
    let mut tables = Map::new();
    for (table, records) in &state.tables {
        tables.insert(table.clone(), Value::Object(records.clone()));
    }
    document.insert("tables".to_owned(), Value::Object(tables));
    let mut body =
        serde_json::to_string_pretty(&Value::Object(document)).unwrap_or_else(|_| "{}".to_owned());
    body.push('\n');
    body
}

/// Parses file content into unit state, validating shape and version.
///
/// # Errors
///
/// Rejects non-JSON content, a non-object document, a missing or foreign
/// unit header, a version mismatch, a non-object tables member, and a
/// non-object record map for a declared table.
pub fn parse(
    text: &str,
    unit_name: &str,
    expected_version: u32,
    tables: &[String],
) -> Result<UnitState, FrStorageError> {
    parse_compatible(text, unit_name, expected_version, &[], tables)
}

/// Parses file content into unit state, accepting the current version or
/// any listed compatible predecessor (the dsh `compatibleVersions`
/// contract).
///
/// The returned state always stamps the current version so the next
/// write persists the current row shape; reads leave the medium
/// unchanged.
///
/// # Errors
///
/// Rejects non-JSON content, a non-object document, a missing or foreign
/// unit header, a version mismatch, a non-object tables member, and a
/// non-object record map for a declared table.
pub fn parse_compatible(
    text: &str,
    unit_name: &str,
    expected_version: u32,
    compatible_versions: &[u32],
    tables: &[String],
) -> Result<UnitState, FrStorageError> {
    let foreign = |message: String| {
        FrStorageError::malformed_medium(format!("unit '{unit_name}': {message}"))
    };
    let document: Value = serde_json::from_str(text)
        .map_err(|error| foreign(format!("file is not valid JSON: {error}")))?;
    let Some(document) = document.as_object() else {
        return Err(foreign("file is not a JSON object".to_owned()));
    };
    let Some(header) = document.get("unit").and_then(Value::as_object) else {
        return Err(foreign("missing or foreign unit header".to_owned()));
    };
    let header_ok = header.get("name").and_then(Value::as_str) == Some(unit_name)
        && header.get("version").is_some_and(Value::is_number);
    if !header_ok {
        return Err(foreign("missing or foreign unit header".to_owned()));
    }
    let version = header
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| foreign("missing or foreign unit header".to_owned()))?;
    let accepted = version == u64::from(expected_version)
        || compatible_versions
            .iter()
            .any(|compatible| u64::from(*compatible) == version);
    if !accepted {
        return Err(FrStorageError::new(
            FrStorageErrorCode::VersionMismatch,
            format!("unit '{unit_name}': stored version {version} != expected {expected_version}"),
        ));
    }
    let Some(tables_member) = document.get("tables").and_then(Value::as_object) else {
        return Err(foreign("tables is not an object".to_owned()));
    };
    let mut state = UnitState {
        version: expected_version,
        global: document
            .get("global")
            .filter(|value| !value.is_null())
            .cloned(),
        tables: BTreeMap::new(),
    };
    for table in tables {
        match tables_member.get(table) {
            None => {
                state.tables.insert(table.clone(), Map::new());
            }
            Some(records) => {
                let Some(records) = records.as_object() else {
                    return Err(foreign(format!("table '{table}' is not an object")));
                };
                state.tables.insert(table.clone(), records.clone());
            }
        }
    }
    Ok(state)
}

/// The per-record key pattern: a record key becomes one path segment, so
/// it must be path-safe on every platform (the dsh `SAFE_KEY_RE`).
#[must_use]
pub fn key_is_safe(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Serializes one per-record document: the unit version stamp plus the
/// record value, pretty-printed with a trailing newline.
#[must_use]
pub fn serialize_record(version: u32, value: Value) -> String {
    let mut document = Map::new();
    document.insert("version".to_owned(), Value::from(version));
    document.insert("record".to_owned(), value);
    let mut body =
        serde_json::to_string_pretty(&Value::Object(document)).unwrap_or_else(|_| "{}".to_owned());
    body.push('\n');
    body
}

/// Parses one per-record document, validating its version stamp.
///
/// A malformed document or one stamped outside the accepted set reads as
/// absent (the dsh per-record discipline: one bad record never bricks the
/// unit, and an unaccepted stamp is discarded rather than migrated).
#[must_use]
pub fn parse_record(text: &str, versions: &[u32]) -> Option<Value> {
    let document: Value = serde_json::from_str(text).ok()?;
    let object = document.as_object()?;
    let version = object.get("version")?.as_u64()?;
    let version = u32::try_from(version).ok()?;
    if !versions.contains(&version) {
        return None;
    }
    object.get("record").cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_state() -> UnitState {
        let mut records = Map::new();
        records.insert("k1".to_owned(), json!({"prompt": "hello"}));
        let mut tables = BTreeMap::new();
        tables.insert("tasks".to_owned(), records);
        UnitState {
            version: 1,
            global: None,
            tables,
        }
    }

    #[test]
    fn serialize_then_parse_round_trips() {
        let state = sample_state();
        let text = serialize("schedule", &state);
        assert!(text.ends_with('\n'));
        let parsed =
            parse(&text, "schedule", 1, &["tasks".to_owned()]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(parsed, state);
    }

    #[test]
    fn parse_rejects_foreign_headers_and_mismatched_versions() {
        let text = serialize("schedule", &sample_state());
        assert_eq!(
            parse(&text, "other", 1, &["tasks".to_owned()])
                .unwrap_err()
                .code,
            FrStorageErrorCode::MalformedMedium
        );
        assert_eq!(
            parse(&text, "schedule", 2, &["tasks".to_owned()])
                .unwrap_err()
                .code,
            FrStorageErrorCode::VersionMismatch
        );
        assert_eq!(
            parse("not json", "schedule", 1, &["tasks".to_owned()])
                .unwrap_err()
                .code,
            FrStorageErrorCode::MalformedMedium
        );
        assert_eq!(
            parse("[]", "schedule", 1, &["tasks".to_owned()])
                .unwrap_err()
                .code,
            FrStorageErrorCode::MalformedMedium
        );
        let headerless = json!({"global": null, "tables": {}});
        assert_eq!(
            parse(
                &headerless.to_string(),
                "schedule",
                1,
                &["tasks".to_owned()]
            )
            .unwrap_err()
            .code,
            FrStorageErrorCode::MalformedMedium
        );
        let array_tables =
            json!({"unit": {"name": "schedule", "version": 1}, "global": null, "tables": []});
        assert_eq!(
            parse(
                &array_tables.to_string(),
                "schedule",
                1,
                &["tasks".to_owned()]
            )
            .unwrap_err()
            .code,
            FrStorageErrorCode::MalformedMedium
        );
    }

    #[test]
    fn compatible_versions_read_old_rows_and_stamp_the_current_version() {
        let mut old = sample_state();
        old.version = 2;
        let text = serialize("schedule", &old);
        let parsed = parse_compatible(&text, "schedule", 3, &[1, 2], &["tasks".to_owned()])
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            parsed.version, 3,
            "the next write stamps the current version"
        );
        assert_eq!(parsed.tables, old.tables);
        assert_eq!(
            parse_compatible(&text, "schedule", 3, &[1], &["tasks".to_owned()])
                .unwrap_err()
                .code,
            FrStorageErrorCode::VersionMismatch
        );
        assert_eq!(
            parse_compatible(&text, "schedule", 3, &[1, 3], &["tasks".to_owned()])
                .unwrap_err()
                .code,
            FrStorageErrorCode::VersionMismatch
        );
    }

    #[test]
    fn missing_declared_tables_read_as_empty() {
        let text = serialize("schedule", &UnitState::default());
        let parsed =
            parse(&text, "schedule", 0, &["tasks".to_owned()]).unwrap_or_else(|e| panic!("{e}"));
        assert!(parsed.tables["tasks"].is_empty());
    }

    #[test]
    fn unit_names_follow_the_identifier_pattern() {
        assert!(unit_name_ok("schedule"));
        assert!(unit_name_ok("task_cache_2"));
        assert!(!unit_name_ok("Schedule"));
        assert!(!unit_name_ok("2fast"));
        assert!(!unit_name_ok("with-dash"));
        assert!(!unit_name_ok(""));
    }

    #[test]
    fn record_documents_round_trip_and_reject_foreign_stamps() {
        let text = serialize_record(7, json!({"identity": {"createdAt": 1}, "rows": {}}));
        assert!(text.ends_with('\n'));
        assert_eq!(
            parse_record(&text, &[7]),
            Some(json!({"identity": {"createdAt": 1}, "rows": {}}))
        );
        // A current-format predecessor is accepted only when declared.
        assert_eq!(parse_record(&text, &[3, 4, 5, 6]), None);
        assert_eq!(
            parse_record(&text, &[6, 7]),
            Some(json!({"identity": {"createdAt": 1}, "rows": {}}))
        );
        // Malformed and non-object documents read as absent.
        assert_eq!(parse_record("not json", &[7]), None);
        assert_eq!(parse_record("[]", &[7]), None);
        assert_eq!(parse_record(r#"{"version": 7}"#, &[7]), None);
        assert_eq!(parse_record(r#"{"version": -1, "record": 1}"#, &[7]), None);
    }

    #[test]
    fn record_keys_are_path_safe() {
        for valid in ["a", "A-Z_a-z0-9", "session-1", "x".repeat(64).as_str()] {
            assert!(key_is_safe(valid), "{valid}");
        }
        for invalid in ["", "a/b", "a\\b", "a.b", "a b", "ümlaut", "../x"] {
            assert!(!key_is_safe(invalid), "{invalid}");
        }
    }
}
