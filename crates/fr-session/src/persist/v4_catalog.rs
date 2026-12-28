//! Native V4 catalog-fact admission.
//!
//! dsh `catalogFact` (facts.ts:67-86) validates the historical membership
//! fields; `nativeCatalogFact` (validation.ts:145-160) the version-3 named
//! rows; neither interprets extensions.

use serde_json::Value;

use super::v4_checks::{V4CheckError, count, format_error};

/// The agent-name grammar (dsh `validation.ts` inlines the same regex as
/// `names.ts`; the session library cannot depend on the subagent crate):
/// a lowercase letter, then up to 31 lowercase letters, digits, or hyphens;
/// `lead` is reserved for the root.
pub(super) fn catalog_name_is_valid(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && name.len() <= 32
        && name != "lead"
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Validates an own native V4 catalog payload (dsh `nativeCatalogFact`,
/// validation.ts:145-160): a historical version, or version 3 — which adds
/// the child's name and is written only by native V4 creation.
///
/// # Errors
///
/// Returns the dsh refusal for an unsupported catalog fact.
pub(super) fn native_catalog_fact(value: Value) -> Result<Value, V4CheckError> {
    let refuse = || {
        Err(format_error(
            "subagent/catalog requires a supported versioned catalog fact",
        ))
    };
    let version = value
        .as_object()
        .and_then(|object| object.get("version"))
        .and_then(Value::as_u64);
    if version != Some(3) {
        return catalog_fact(value, "subagent/catalog");
    }
    let Some(object) = value.as_object() else {
        return refuse();
    };
    let mode = object.get("mode").and_then(Value::as_str);
    let name = object.get("name").and_then(Value::as_str);
    let valid = object.get("childId").and_then(Value::as_str).is_some()
        && matches!(mode, Some("continuable" | "external"))
        && name.is_some_and(catalog_name_is_valid)
        && !(mode == Some("continuable") && object.get("label").and_then(Value::as_str).is_none())
        && object
            .get("label")
            .is_none_or(|label| label.as_str().is_some());
    if !valid {
        return refuse();
    }
    count(
        object.get("childCreatedAt").unwrap_or(&Value::Null),
        "catalog child creation time",
    )?;
    Ok(value)
}

/// Validates the historical fields used for catalog membership without
/// interpreting extensions (dsh `catalogFact`, facts.ts:67-86).
///
/// # Errors
///
/// Returns the dsh refusal for an unsupported catalog fact.
pub(super) fn catalog_fact(value: Value, subject: &str) -> Result<Value, V4CheckError> {
    let refuse = || {
        Err(format_error(format!(
            "{subject} requires a supported versioned catalog fact"
        )))
    };
    let Some(object) = value.as_object() else {
        return refuse();
    };
    let version = object.get("version").and_then(Value::as_u64);
    let mode = object.get("mode").and_then(Value::as_str);
    let valid = matches!(
        (version, mode),
        (Some(0), Some("continuable" | "one-shot"))
            | (Some(1), Some("continuable" | "one-shot" | "unknown"))
            | (Some(2), Some("external"))
    );
    if !valid || object.get("childId").and_then(Value::as_str).is_none() {
        return refuse();
    }
    // `mode: continuable` requires a string label, and an optional label
    // must be a string whenever present.
    if mode == Some("continuable") && object.get("label").and_then(Value::as_str).is_none() {
        return refuse();
    }
    if let Some(label) = object.get("label")
        && label.as_str().is_none()
    {
        return refuse();
    }
    count(
        object.get("childCreatedAt").unwrap_or(&Value::Null),
        "catalog child creation time",
    )?;
    Ok(value)
}

/// Admits one own-generation catalog row's membership (dsh
/// `assertReleasedV4Relationships`): the fact must be a supported versioned
/// one, the child id must be new, and a named child's sibling name must be
/// unique (names are unique by construction, so a repeat makes name lookup
/// ambiguous).
///
/// # Errors
///
/// The dsh refusal for an unsupported fact or a duplicate child or name.
pub(super) fn admit_catalog_membership(
    data: &Value,
    catalog_children: &mut std::collections::HashSet<String>,
    catalog_names: &mut std::collections::HashSet<String>,
) -> Result<(), V4CheckError> {
    let fact = native_catalog_fact(data.clone())?;
    let child_id = fact
        .get("childId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if !catalog_children.insert(child_id.clone()) {
        return Err(format_error(format!("duplicate catalog child {child_id}")));
    }
    if let Some(name) = fact.get("name").and_then(Value::as_str)
        && !catalog_names.insert(name.to_owned())
    {
        return Err(format_error(format!("duplicate catalog child name {name}")));
    }
    Ok(())
}
