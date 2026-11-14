// Rust guideline compliant 2026-11-14
//! Pure protocol translation (dsh `lsp-stdio/translate.ts` 1:1): what the
//! server's capabilities allow and how `Location`/`LocationLink`/`Hover`
//! payloads normalize into the seam's closed result unions.

use serde_json::{Value, json};

/// The protocol request method for each operation.
#[must_use]
pub fn request_method(operation: &str) -> &'static str {
    match operation {
        "goToDefinition" => "textDocument/definition",
        "findReferences" => "textDocument/references",
        "goToImplementation" => "textDocument/implementation",
        _ => "textDocument/hover",
    }
}

/// The `ServerCapabilities` field backing each operation.
fn capability_value<'a>(capabilities: &'a Value, operation: &str) -> Option<&'a Value> {
    let key = match operation {
        "goToDefinition" => "definitionProvider",
        "findReferences" => "referencesProvider",
        "goToImplementation" => "implementationProvider",
        _ => "hoverProvider",
    };
    capabilities.get(key)
}

/// A provider capability is present when the server sent `true` or an
/// options object (not `false`/absent).
#[expect(
    clippy::missing_const_for_fn,
    reason = "serde_json::Value matching is not const-stable"
)]
fn supports_capability(value: Option<&Value>) -> bool {
    match value {
        None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => true,
    }
}

/// Whether the server advertises the requested operation.
#[must_use]
pub fn supports_operation(capabilities: &Value, operation: &str) -> bool {
    supports_capability(capability_value(capabilities, operation))
}

/// Whether a `textDocumentSync` value permits the transient open/close this
/// host relies on (the legacy enum form implies it for `Full`/`Incremental`;
/// the options form requires an explicit `openClose: true`).
#[must_use]
pub fn supports_transient_open(sync: Option<&Value>) -> bool {
    match sync {
        None => false,
        Some(Value::Number(kind)) => matches!(kind.as_u64(), Some(1 | 2)),
        Some(value) => value.get("openClose").and_then(Value::as_bool) == Some(true),
    }
}

/// The negotiated position encoding: an omitted encoding defaults to
/// utf-16; any other value is refused.
///
/// # Errors
///
/// A non-`utf-16` encoding.
pub fn negotiate_position_encoding(encoding: Option<&str>) -> Result<(), String> {
    match encoding {
        None | Some("utf-16") => Ok(()),
        Some(other) => Err(format!(
            "server negotiated unsupported position encoding \"{other}\"; this host requires utf-16"
        )),
    }
}

fn is_range(value: &Value) -> bool {
    value.get("start").is_some_and(is_position) && value.get("end").is_some_and(is_position)
}

fn is_position(value: &Value) -> bool {
    is_coordinate(value.get("line")) && is_coordinate(value.get("character"))
}

fn is_coordinate(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_i64)
        .is_some_and(|coordinate| coordinate >= 0)
}

fn to_range(range: &Value) -> Value {
    json!({
        "start": {
            "line": range["start"]["line"],
            "character": range["start"]["character"],
        },
        "end": {
            "line": range["end"]["line"],
            "character": range["end"]["character"],
        },
    })
}

/// Normalizes a navigation result (`Location`, `Location[]`,
/// `LocationLink[]`, or `null`) to the seam's locations (dsh
/// `normalizeLocations`).
///
/// # Errors
///
/// A payload shape that is neither `Location` nor `LocationLink`.
pub fn normalize_locations(payload: &Value) -> Result<Vec<Value>, String> {
    if payload.is_null() {
        return Ok(Vec::new());
    }
    if payload.is_null() {
        return Ok(Vec::new());
    }
    let elements: Vec<&Value> = match payload {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut locations = Vec::new();
    for element in elements {
        let Some(record) = element.as_object() else {
            return Err(malformed(
                "LSP navigation result contained a non-object entry",
            ));
        };
        // LocationLink: targetUri + targetSelectionRange.
        let target_uri = record.get("targetUri").and_then(Value::as_str);
        let target_range = record.get("targetSelectionRange");
        if let (Some(uri), Some(range)) = (target_uri, target_range) {
            if !is_range(range) {
                return Err(malformed(
                    "LSP navigation result contained a malformed targetSelectionRange",
                ));
            }
            locations.push(json!({ "uri": uri, "range": to_range(range) }));
            continue;
        }
        // Location: uri + range.
        let uri = record.get("uri").and_then(Value::as_str);
        let range = record.get("range");
        if let (Some(uri), Some(range)) = (uri, range) {
            if !is_range(range) {
                return Err(malformed(
                    "LSP navigation result contained a malformed range",
                ));
            }
            locations.push(json!({ "uri": uri, "range": to_range(range) }));
            continue;
        }
        return Err(malformed(
            "LSP navigation result contained neither a Location nor a LocationLink",
        ));
    }
    Ok(locations)
}

/// Normalizes a `Hover` (or `null`) to the seam's hover (dsh
/// `normalizeHover`); `MarkedString` object forms render as fenced blocks,
/// an array joins its parts with one blank line.
///
/// # Errors
///
/// A structurally invalid hover payload.
pub fn normalize_hover(payload: &Value) -> Result<Option<Value>, String> {
    if payload.is_null() {
        return Ok(None);
    }
    if !payload.is_object() {
        return Err(malformed("LSP hover result was not an object"));
    }
    let contents = render_hover_contents(payload.get("contents"))?;
    if contents.is_empty() {
        return Ok(None);
    }
    match payload.get("range") {
        None => Ok(Some(json!({ "contents": contents }))),
        Some(range) if is_range(range) => Ok(Some(json!({
            "contents": contents,
            "range": to_range(range),
        }))),
        Some(_) => Err(malformed("LSP hover result contained a malformed range")),
    }
}

fn render_hover_contents(contents: Option<&Value>) -> Result<String, String> {
    let Some(contents) = contents else {
        return Err(malformed("LSP hover result had no contents"));
    };
    if let Some(text) = contents.as_str() {
        return Ok(text.to_owned());
    }
    if let Some(items) = contents.as_array() {
        let mut parts = Vec::new();
        for item in items {
            let Some(rendered) = render_marked_string(item) else {
                return Err(malformed(
                    "LSP hover contents contained a malformed MarkedString",
                ));
            };
            parts.push(rendered);
        }
        return Ok(parts.join("\n\n"));
    }
    let Some(record) = contents.as_object() else {
        return Err(malformed(
            "LSP hover contents were not MarkupContent, MarkedString, or an array",
        ));
    };
    if matches!(
        record.get("kind").and_then(Value::as_str),
        Some("markdown" | "plaintext")
    ) {
        let Some(value) = record.get("value").and_then(Value::as_str) else {
            return Err(malformed("LSP hover MarkupContent value was not a string"));
        };
        return Ok(value.to_owned());
    }
    render_marked_string(contents).ok_or_else(|| {
        malformed("LSP hover contents were not MarkupContent, MarkedString, or an array")
    })
}

fn render_marked_string(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    let record = value.as_object()?;
    let language = record.get("language").and_then(Value::as_str)?;
    let body = record.get("value").and_then(Value::as_str)?;
    Some(format!("```{language}\n{body}\n```"))
}

fn malformed(message: &str) -> String {
    format!("LSP_MALFORMED_RESPONSE: {message}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The capability gates: booleans, option objects, the sync forms, and
    /// the encoding negotiation.
    #[test]
    fn lsp_stdio_capability_gates() {
        let capabilities = json!({
            "definitionProvider": true,
            "referencesProvider": {"workDoneProgress": true},
            "implementationProvider": false,
            "textDocumentSync": 2,
        });
        assert!(supports_operation(&capabilities, "goToDefinition"));
        assert!(supports_operation(&capabilities, "findReferences"));
        assert!(!supports_operation(&capabilities, "goToImplementation"));
        assert!(!supports_operation(&capabilities, "hover"));
        assert!(supports_transient_open(
            capabilities.get("textDocumentSync")
        ));
        assert!(!supports_transient_open(Some(&json!(0))));
        assert!(supports_transient_open(Some(&json!({"openClose": true}))));
        assert!(!supports_transient_open(Some(&json!({"openClose": false}))));
        assert!(!supports_transient_open(Some(&json!({}))));
        negotiate_position_encoding(None).expect("absent encoding");
        negotiate_position_encoding(Some("utf-16")).expect("utf-16 encoding");
        negotiate_position_encoding(Some("utf-8")).expect_err("a non-utf-16 encoding is refused");
    }

    /// The normalization arms: `Location`, `LocationLink`, hover encodings, and
    /// the malformed refusals.
    #[test]
    fn lsp_stdio_normalization_arms() {
        let location = json!({"uri": "file:///a", "range": {"start": {"line": 0, "character": 0}, "end": {"line": 1, "character": 2}}});
        let link = json!({"targetUri": "file:///b", "targetSelectionRange": {"start": {"line": 3, "character": 4}, "end": {"line": 5, "character": 6}}});
        let locations = normalize_locations(&json!([location, link])).expect("locations");
        assert_eq!(locations.len(), 2);
        assert_eq!(locations[1]["uri"], json!("file:///b"));
        assert_eq!(locations[1]["range"]["start"]["line"], json!(3));
        assert!(
            normalize_locations(&json!(null)).expect("null").is_empty(),
            "null normalizes to no locations"
        );
        normalize_locations(&json!([{"bogus": 1}])).expect_err("a foreign entry is refused");
        let hover = normalize_hover(&json!({"contents": {"kind": "markdown", "value": "doc"}}))
            .expect("hover");
        assert_eq!(hover.expect("some")["contents"], json!("doc"));
        let array = normalize_hover(&json!({
            "contents": ["plain", {"language": "rs", "value": "fn f()"}],
        }))
        .expect("array hover");
        assert_eq!(
            array.expect("some")["contents"],
            json!("plain\n\n```rs\nfn f()\n```")
        );
        assert!(
            normalize_hover(&json!(null)).expect("null hover").is_none(),
            "a null hover is no hover"
        );
        normalize_hover(&json!({"contents": {"kind": "weird"}}))
            .expect_err("an unknown markup kind is refused");
    }
}
