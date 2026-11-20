// Rust guideline compliant 2026-11-14
//! The catalog's authoring dialect versus the tools registry's standard
//! JSON Schema form (the 2026-11-04 first-co-load ruling).
//!
//! The frozen tables carry `required: true` inside property definitions,
//! while the registry validates the object-level `required` array the dsh
//! catalog emits. Every registration payload crosses the wire through
//! [`standardize_required`], the single meeting point of the two dialects.

/// Converts the authoring dialect (`required: true` inside a property
/// definition) into the standard form (an object-level `required` array),
/// recursively over every object node.
pub fn standardize_required(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            let mut required: Vec<serde_json::Value> = Vec::new();
            for (key, member) in object.iter_mut() {
                if key == "properties" {
                    // Schema nodes keyed by property name: read each
                    // authoring boolean, strip it, recurse, and fold the
                    // name into this object's standard array. The boolean
                    // is read and stripped BEFORE the recursion, which
                    // replaces an object-level boolean with the computed
                    // array.
                    if let Some(properties) = member.as_object_mut() {
                        for (name, property) in properties.iter_mut() {
                            let is_required = property
                                .get("required")
                                .and_then(serde_json::Value::as_bool)
                                == Some(true);
                            if is_required && let Some(inner) = property.as_object_mut() {
                                inner.remove("required");
                            }
                            standardize_required(property);
                            if is_required {
                                required.push(serde_json::Value::String(name.clone()));
                            }
                        }
                    }
                } else {
                    standardize_required(member);
                }
            }
            // The authoring dialect also marks whole objects with a
            // boolean `required: true`; the standard form only knows the
            // array.
            if object.get("required").and_then(serde_json::Value::as_bool) == Some(true) {
                object.remove("required");
            }
            // Merge with an array the schema already carried: `or_insert`
            // kept only the original, so a property-level `required: true`
            // beside a mixed `required: [...]` was silently dropped
            // (session.md item 52).
            if !required.is_empty() {
                let merged = object
                    .entry("required")
                    .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                if let serde_json::Value::Array(existing) = merged {
                    for name in required {
                        if !existing.contains(&name) {
                            existing.push(name);
                        }
                    }
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                standardize_required(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// A schema carrying both an existing `required` array and a
    /// property-level boolean merges them; `or_insert` used to keep only the
    /// array and drop the property (session.md item 52).
    #[test]
    fn standardize_required_merges_into_an_existing_array() {
        let mut mixed = json!({
            "type": "object",
            "required": ["a"],
            "properties": {
                "a": { "type": "string" },
                "b": { "type": "string", "required": true },
            },
        });
        super::standardize_required(&mut mixed);
        let required: Vec<String> = mixed["required"]
            .as_array()
            .expect("required array")
            .iter()
            .map(|value| value.as_str().unwrap_or_default().to_owned())
            .collect();
        assert!(required.contains(&"a".to_owned()), "{required:?}");
        assert!(required.contains(&"b".to_owned()), "{required:?}");
        assert_eq!(required.len(), 2, "no duplicates: {required:?}");
    }

    /// The conversion folds property-level booleans into the object-level
    /// array and leaves already-standard schemas untouched.
    #[test]
    fn standardize_required_folds_the_authoring_dialect() {
        let mut authoring = json!({
            "type": "object",
            "properties": {
                "kind": { "type": "string", "required": true },
                "hover": {
                    "required": true,
                    "oneOf": [
                        { "type": "null" },
                        {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": { "contents": { "type": "string", "required": true } },
                        }
                    ],
                },
            },
        });
        super::standardize_required(&mut authoring);
        assert_eq!(authoring["required"], json!(["kind", "hover"]));
        assert!(authoring["properties"]["kind"].get("required").is_none());
        assert_eq!(
            authoring["properties"]["hover"]["oneOf"][1]["required"],
            json!(["contents"])
        );
        let mut standard =
            json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "string"}}});
        super::standardize_required(&mut standard);
        assert_eq!(standard["required"], json!(["a"]));
    }
}
