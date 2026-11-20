// Rust guideline compliant 2026-11-14
//! Pure formatting and coordinate conversion for the `lsp` tool (dsh
//! `tool-lsp/render.ts` 1:1).
//!
//! One-based to zero-based conversion, the workspace-grouped location
//! rendering with `file:`-URI resolution, the complete-result caps, and the
//! pending-call card.

use serde_json::{Value, json};

/// The four operation labels, derived from the wire vocabulary (the single
/// source: `fr_wire::services::lsp::LspOperation`).
///
/// The earlier hand-written list could drift from the wire enum
/// (session.md item 50).
#[must_use]
pub fn lsp_operations() -> [&'static str; 4] {
    let mut labels = [""; 4];
    for (slot, operation) in labels
        .iter_mut()
        .zip(fr_wire::services::lsp::LspOperation::ALL)
    {
        *slot = operation.label();
    }
    labels
}

/// The `LspError` carrier name (the dsh `HarnessError` family).
pub const LSP_ERROR_NAME: &str = "LspError";

/// One refused call (the coded error the tool body answers with).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// The stable routing code.
    pub code: &'static str,
    /// The dsh message text.
    pub message: String,
}

impl ParseError {
    const fn bad_request(message: String) -> Self {
        Self {
            code: "LSP_BAD_REQUEST",
            message,
        }
    }
}

/// Validated `lsp` arguments after the coordinate checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspInput {
    /// One of [`lsp_operations`].
    pub operation: String,
    /// The source file to query.
    pub file_path: String,
    /// The zero-based UTF-16 line converted from the one-based model line.
    pub line: i64,
    /// The zero-based UTF-16 character converted from the model column.
    pub character: i64,
}

/// Validates and converts the model arguments (dsh `parseLspArgs`): four
/// refusals (operation, blank path, the two one-based coordinates).
///
/// # Errors
///
/// [`ParseError`] `LSP_BAD_REQUEST`.
pub fn parse_args(arguments: &Value) -> Result<LspInput, ParseError> {
    let operation = arguments
        .get("operation")
        .and_then(Value::as_str)
        .ok_or_else(|| ParseError::bad_request("operation must be a string".to_owned()))?;
    if !lsp_operations().contains(&operation) {
        return Err(ParseError::bad_request(format!(
            "operation must be one of {}",
            lsp_operations().join(", ")
        )));
    }
    let file_path = arguments
        .get("file_path")
        .and_then(Value::as_str)
        .ok_or_else(|| ParseError::bad_request("file_path must be a string".to_owned()))?;
    if file_path.trim().is_empty() {
        return Err(ParseError::bad_request(
            "file_path must be a non-empty string".to_owned(),
        ));
    }
    let line = one_based(arguments.get("line"), "line")?;
    let character = one_based(arguments.get("character"), "character")?;
    Ok(LspInput {
        operation: operation.to_owned(),
        file_path: file_path.to_owned(),
        line: line - 1,
        character: character - 1,
    })
}

/// Validates a one-based coordinate (dsh `oneBased`).
fn one_based(value: Option<&Value>, name: &str) -> Result<i64, ParseError> {
    let Some(value) = value.and_then(Value::as_i64) else {
        return Err(ParseError::bad_request(format!(
            "{name} must be a positive integer (one-based)"
        )));
    };
    if value < 1 {
        return Err(ParseError::bad_request(format!(
            "{name} must be a positive integer (one-based)"
        )));
    }
    Ok(value)
}

/// Renders a locations result (dsh `formatLocations`): file-grouped
/// `path:line:character` entries, the omission marker, then the complete
/// result bound.
#[must_use]
pub fn format_locations(
    locations: Value,
    workspace_uri: &str,
    max_locations: u64,
    max_result_chars: u64,
) -> String {
    let Value::Array(items) = locations else {
        return bound_result("No results.", max_result_chars, "locations");
    };
    if items.is_empty() {
        return bound_result("No results.", max_result_chars, "locations");
    }
    let shown: Vec<Value> = items
        .iter()
        .take(usize::try_from(max_locations).unwrap_or(usize::MAX))
        .cloned()
        .collect();
    let omitted = items.len() - shown.len();
    let mut lines: Vec<String> = Vec::new();
    // Insertion-ordered groups: the reference renders paths in their first
    // occurrence order, and a `BTreeMap` re-sorted them lexicographically
    // (session.md item 48). The list is capped by `max_locations`, so the
    // linear lookup per entry is bounded.
    let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
    for location in &shown {
        let uri = location
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let range = location
            .pointer("/range/start")
            .cloned()
            .unwrap_or(Value::Null);
        let line = range.get("line").and_then(Value::as_i64).unwrap_or(0) + 1;
        let character = range.get("character").and_then(Value::as_i64).unwrap_or(0) + 1;
        let path = render_uri(uri, workspace_uri);
        let entry = format!("{path}:{line}:{character}");
        match grouped.iter_mut().find(|(key, _)| *key == path) {
            Some((_, entries)) => entries.push(entry),
            None => grouped.push((path, vec![entry])),
        }
    }
    for (_, entries) in &grouped {
        lines.extend(entries.iter().cloned());
    }
    if omitted > 0 {
        lines.push(format!(
            "… {omitted} more location{} omitted (limit {max_locations}).",
            if omitted == 1 { "" } else { "s" }
        ));
    }
    bound_result(&lines.join("\n"), max_result_chars, "locations")
}

/// Renders a hover result (dsh `formatHover`).
#[must_use]
pub fn format_hover(hover: Option<&Value>, max_result_chars: u64) -> String {
    let text = hover
        .and_then(|hover| hover.get("contents"))
        .and_then(Value::as_str)
        .unwrap_or("No hover information.")
        .to_owned();
    bound_result(&text, max_result_chars, "hover")
}

/// The UTF-16 code-unit length (JS `string.length`).
fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The longest prefix of `text` no longer than `units` UTF-16 code units
/// (never splitting a surrogate pair, so the result stays valid text).
fn take_utf16(text: &str, units: usize) -> String {
    let mut used = 0;
    let mut end = 0;
    for (index, character) in text.char_indices() {
        let width = character.len_utf16();
        if used + width > units {
            break;
        }
        used += width;
        end = index + character.len_utf8();
    }
    text[..end].to_owned()
}

/// Bounds a complete rendered result, keeping the notice inside the cap
/// (dsh `boundResult`).
#[must_use]
pub fn bound_result(text: &str, max_chars: u64, label: &str) -> String {
    let max = usize::try_from(max_chars).unwrap_or(usize::MAX);
    // The dsh cap counts UTF-16 code units (JS `string.length`), so a
    // non-BMP character costs two; char counting let a result exceed the
    // configured bound by up to 2x on astral text (session.md item 49).
    if utf16_len(text) <= max {
        return text.to_owned();
    }
    let notice = format!("\n… {label} truncated (limit {max_chars} characters).");
    if utf16_len(&notice) >= max {
        return take_utf16(&notice, max);
    }
    let keep = max - utf16_len(&notice);
    format!("{}{notice}", take_utf16(text, keep))
}

/// Resolves a location URI for display (dsh `renderUri`): a `file:` URI
/// under the workspace renders workspace-relative, outside paths render
/// absolute, malformed and non-`file:` URIs stay verbatim.
#[must_use]
pub fn render_uri(uri: &str, workspace_uri: &str) -> String {
    if !uri.starts_with("file:") {
        return uri.to_owned();
    }
    let target = url::Url::parse(uri);
    let workspace = url::Url::parse(workspace_uri);
    let (Ok(target), Ok(workspace)) = (target, workspace) else {
        return uri.to_owned();
    };
    if workspace.scheme() != "file" {
        return uri.to_owned();
    }
    let workspace_path = url_to_path(&workspace);
    let target_path = url_to_path(&target);
    let (Some(workspace_path), Some(target_path)) = (workspace_path, target_path) else {
        return uri.to_owned();
    };
    let Ok(relative) = std::path::Path::new(&target_path)
        .strip_prefix(std::path::Path::new(&workspace_path))
        .map(|rest| rest.to_string_lossy().into_owned())
    else {
        return target_path;
    };
    if relative.is_empty() {
        return ".".to_owned();
    }
    relative
}

/// Decodes a `file:` URL into its host path (malformed inputs fail
/// contained, the dsh `fileURLToPath` containment).
fn url_to_path(url: &url::Url) -> Option<String> {
    if url.scheme() != "file" {
        return None;
    }
    let path = percent_encoding::percent_decode_str(url.path())
        .decode_utf8()
        .ok()?
        .into_owned();
    if path.contains('\0') {
        return None;
    }
    Some(path)
}

/// The pending-call presentation (dsh `presentLspCall`): the generic search
/// card over the operation and the one-based cursor.
#[must_use]
pub fn present_call(arguments: &Value) -> Value {
    let operation = arguments
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let file_path = arguments
        .get("file_path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let line = arguments.get("line").and_then(Value::as_i64);
    let character = arguments.get("character").and_then(Value::as_i64);
    // A missing coordinate renders no `:null` segment: the card title named
    // a position the call does not have (session.md Nit-55).
    let position = match (line, character) {
        (Some(line), Some(character)) => format!(":{line}:{character}"),
        _ => String::new(),
    };
    json!({
        "card": "generic",
        "kind": "search",
        "title": format!("LSP {operation} {file_path}{position}"),
        "locations": [{ "path": file_path, "line": line }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parse legs pin the four refusals and the coordinate conversion.
    #[test]
    fn lsp_parse_args_pins_the_refusals() {
        for broken in [
            json!({ "operation": "jump", "file_path": "a.rs", "line": 1, "character": 1 }),
            json!({ "operation": "hover", "file_path": "  ", "line": 1, "character": 1 }),
            json!({ "operation": "hover", "file_path": "a.rs", "line": 0, "character": 1 }),
            json!({ "operation": "hover", "file_path": "a.rs", "line": 1, "character": 0 }),
            json!({ "operation": "hover", "file_path": "a.rs", "line": 1 }),
        ] {
            assert!(parse_args(&broken).is_err(), "refused: {broken}");
        }
        assert_eq!(
            parse_args(
                &json!({ "operation": "jump", "file_path": "a.rs", "line": 1, "character": 1 })
            )
            .expect_err("unknown operation")
            .message,
            "operation must be one of goToDefinition, findReferences, goToImplementation, hover"
        );
        let input = parse_args(&json!({
            "operation": "hover",
            "file_path": "a.rs",
            "line": 3,
            "character": 7,
        }))
        .expect("valid input");
        assert_eq!((input.line, input.character), (2, 6));
    }

    /// Grouping keeps first-occurrence order, the cap counts UTF-16 code
    /// units, and a missing coordinate leaves no `:null` in the card title
    /// (session.md items 48, 49, 55).
    #[test]
    fn render_orders_groups_and_bounds_by_utf16() {
        let locations = json!([
            { "uri": "file:///w/z.rs", "range": { "start": { "line": 0, "character": 0 } } },
            { "uri": "file:///w/a.rs", "range": { "start": { "line": 0, "character": 0 } } },
        ]);
        let rendered = format_locations(locations, "file:///w", 100, 16_000);
        let z = rendered.find("z.rs").expect("z.rs row");
        let a = rendered.find("a.rs").expect("a.rs row");
        assert!(
            z < a,
            "first-occurrence order, not lexicographic: {rendered}"
        );

        // Three astral characters are six UTF-16 units: a cap of 5 must
        // truncate, while a char-count cap would have kept all three.
        let text = "\u{1F600}\u{1F600}\u{1F600}";
        let bounded = bound_result(text, 5, "hover");
        assert_ne!(bounded, text, "the UTF-16 cap truncates: {bounded}");
        assert!(bounded.encode_utf16().count() <= 5 || bounded.starts_with('\n'));

        let card = present_call(&json!({ "operation": "hover", "file_path": "a.rs" }));
        assert_eq!(card["title"], json!("LSP hover a.rs"));
        assert!(!card["title"].as_str().unwrap_or_default().contains("null"));
    }

    /// The render family pins the grouping, the omission marker, the hover
    /// arms, and the bound notice (the dsh texts verbatim).
    #[test]
    fn render_family_pins_the_texts() {
        assert_eq!(
            format_locations(json!([]), "file:///w", 100, 16000),
            "No results."
        );
        let locations = json!([
            { "uri": "file:///w/src/a.rs", "range": { "start": { "line": 2, "character": 4 } } },
            { "uri": "file:///w/src/a.rs", "range": { "start": { "line": 5, "character": 0 } } },
            { "uri": "file:///other/b.rs", "range": { "start": { "line": 0, "character": 0 } } },
        ]);
        let rendered = format_locations(locations, "file:///w", 100, 16000);
        assert!(rendered.contains("src/a.rs:3:5"));
        assert!(rendered.contains("src/a.rs:6:1"));
        assert!(rendered.contains("/other/b.rs:1:1"));
        assert_eq!(format_hover(None, 16000), "No hover information.");
        assert_eq!(
            format_hover(Some(&json!({ "contents": "text here" })), 16000),
            "text here"
        );
        let bound = bound_result(&"x".repeat(80), 60, "hover");
        assert!(bound.contains("hover truncated (limit 60 characters)."));
        assert!(bound.chars().count() <= 60);
        let overflow = bound_result(&"x".repeat(50), 10, "hover");
        assert_eq!(overflow.chars().count(), 10);
        assert!(overflow.starts_with('\n'));
    }

    /// The pending-call card carries the operation, the cursor, and the
    /// focused line.
    #[test]
    fn present_call_pins_the_card() {
        let card = present_call(&json!({
            "operation": "findReferences",
            "file_path": "src/lib.rs",
            "line": 4,
            "character": 9,
        }));
        assert_eq!(card["kind"], json!("search"));
        assert_eq!(card["title"], json!("LSP findReferences src/lib.rs:4:9"));
        assert_eq!(card["locations"][0]["line"], json!(4));
    }
}
