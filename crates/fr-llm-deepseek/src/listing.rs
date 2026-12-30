//! `DeepSeek` `GET /models` listing: one authenticated request and per-entry
//! decoding (dsh `listing.ts`).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use fr_llm::adapter::{LlmModelBadge, LlmModelBadgeTone, LocalizedText, ModelModality};
use fr_llm::attribution::APP_IDENTITY;
use fr_llm::error::LlmError;
use regex::Regex;
use serde_json::Value;

/// Code of a listing deadline's timeout reason (dsh `LISTING_TIMEOUT`).
pub const LISTING_TIMEOUT: &str = "MODEL_LISTING_TIMEOUT";

/// Messages system prompt update mode a listing entry declares (dsh
/// `ListedFacts.systemPromptUpdate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListedPromptUpdate {
    /// The model reads the latest system message at any position.
    InHistory,
    /// The model reads only the leading system message.
    LeadingOnly,
}

/// Messages tool update mode a listing entry declares (dsh
/// `ListedFacts.toolUpdate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListedToolUpdate {
    /// Reads additions and removals in developer messages.
    InHistory,
    /// Reads additions only.
    AdditionOnly,
    /// Reads only the leading tool declarations.
    LeadingOnly,
}

/// Capabilities a usable listing entry declares, in catalog vocabulary
/// (dsh `ListedFacts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedFacts {
    /// Accepted request modalities this build sends.
    pub input_modalities: Vec<ModelModality>,
    /// Combined request and response context, when declared.
    pub context_window: Option<u64>,
    /// Output capability, when declared.
    pub max_output_tokens: Option<u64>,
    /// Messages system prompt mode, when declared.
    pub system_prompt_update: Option<ListedPromptUpdate>,
    /// Messages tool update mode, when declared.
    pub tool_update: Option<ListedToolUpdate>,
}

/// Longest badge text this build displays, in user-perceived characters,
/// for every translation (dsh `MAX_BADGE_TEXT_LENGTH`).
pub const MAX_BADGE_TEXT_LENGTH: usize = 12;

/// A badge one listing entry declares, or why this build cannot display it
/// (dsh `ListedBadge`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListedBadge {
    /// A valid badge.
    Badge(LlmModelBadge),
    /// The declaration cannot be displayed; the entry stays listed.
    Invalid(String),
}

/// One decoded listing entry (dsh `ListingEntry`; the client requirement
/// declaration is recorded for Phase 12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingEntry {
    /// Wire model id.
    pub id: String,
    /// Display name, when the entry declares a non-empty one.
    pub name: Option<String>,
    /// Declared capabilities, or `None` when the Messages transport cannot
    /// drive the model.
    pub facts: Option<ListedFacts>,
    /// Selector badge declared under `client_metadata[product].badge`; absent
    /// when the entry declares none, and never a reason to hide the entry.
    pub badge: Option<ListedBadge>,
}

/// A decoded listing with at least one entry (dsh `ModelListing`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelListing {
    /// Entries in listing order.
    pub entries: Vec<ListingEntry>,
    /// Rows without a usable id, and repeated ids.
    pub skipped: usize,
}

fn fields_of(value: &Value) -> Option<&serde_json::Map<String, Value>> {
    value.as_object()
}

fn known_modalities(value: &Value) -> Option<Vec<ModelModality>> {
    let listed = value.as_array()?;
    let mut modalities = Vec::new();
    for (wanted, modality) in [
        ("text", ModelModality::Text),
        ("image", ModelModality::Image),
    ] {
        if listed.iter().any(|entry| entry.as_str() == Some(wanted)) {
            modalities.push(modality);
        }
    }
    Some(modalities)
}

/// A declared capacity: `Ok(None)` when absent, `Err(())` when present but
/// not a positive safe integer.
fn capacity(value: Option<&Value>) -> Result<Option<u64>, ()> {
    value.map_or(Ok(None), |value| {
        value
            .as_u64()
            .filter(|value| *value > 0 && *value <= fr_wire::ids::SAFE_INTEGER_MAX)
            .map(Some)
            .ok_or(())
    })
}

/// The pattern for a visible badge character: anything outside whitespace and
/// default ignorable code points (dsh `VISIBLE_BADGE_CHARACTER`). A failed
/// static compilation falls back to the plain non-whitespace check.
static VISIBLE_BADGE_CHARACTER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[^\p{White_Space}\p{Default_Ignorable_Code_Point}]").ok());

/// Whether a string holds a visible badge character.
fn visible_badge_character(text: &str) -> bool {
    (*VISIBLE_BADGE_CHARACTER).as_ref().map_or_else(
        || text.chars().any(|character| !character.is_whitespace()),
        |pattern| pattern.is_match(text),
    )
}

/// Whether a language id is lowercase segments joined by hyphens (dsh
/// `LANGUAGE_ID`: `^[a-z]{2,8}(?:-[a-z0-9]{1,8})*$`).
fn language_id_ok(language: &str) -> bool {
    let mut segments = language.split('-');
    let Some(first) = segments.next() else {
        return false;
    };
    if !(2..=8).contains(&first.len()) || !first.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return false;
    }
    segments.all(|segment| {
        (1..=8).contains(&segment.len())
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

/// Whether one code point is unreadable in a single-line badge: a control
/// character, a line/paragraph separator, or a bidirectional control (dsh
/// `UNREADABLE_BADGE_CHARACTER`).
const fn unreadable_badge_character(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{2028}'
                | '\u{2029}'
                | '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// One trimmed, visible badge text on one line, without control characters
/// and at most [`MAX_BADGE_TEXT_LENGTH`] graphemes (dsh `badgeText`).
fn badge_text(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    let text = raw.trim();
    let length = unicode_segmentation::UnicodeSegmentation::graphemes(text, true).count();
    if length == 0
        || length > MAX_BADGE_TEXT_LENGTH
        || !visible_badge_character(text)
        || raw.chars().any(unreadable_badge_character)
    {
        return None;
    }
    Some(text.to_owned())
}

/// A literal badge text, or translations keyed by lowercase language id that
/// include English (dsh `localizedBadgeText`).
fn localized_badge_text(value: &Value) -> Option<LocalizedText> {
    if value.is_string() {
        return badge_text(value).map(LocalizedText::Plain);
    }
    let variants = fields_of(value)?;
    let mut translations = BTreeMap::new();
    for (language, variant) in variants {
        let text = badge_text(variant)?;
        if !language_id_ok(language) {
            return None;
        }
        translations.insert(language.clone(), text);
    }
    if !translations.contains_key("en") {
        return None;
    }
    Some(LocalizedText::Translations(translations))
}

/// One optional object field: absent/null, not an object, or the object
/// itself (dsh `optionalFields`'s three outcomes).
enum OptionalField<'a> {
    /// The field is absent or null.
    Absent,
    /// The field is present but not an object.
    Invalid,
    /// The field is an object.
    Object(&'a serde_json::Map<String, Value>),
}

fn optional_fields(value: Option<&Value>) -> OptionalField<'_> {
    match value {
        None | Some(Value::Null) => OptionalField::Absent,
        Some(value) => fields_of(value).map_or(OptionalField::Invalid, OptionalField::Object),
    }
}

/// The badge declaration under `client_metadata[product].badge` (dsh
/// `badgeOf`).
fn badge_of(entry: &serde_json::Map<String, Value>) -> Option<ListedBadge> {
    let own_name = format!("client_metadata[\"{}\"]", APP_IDENTITY.product);
    let metadata = match optional_fields(entry.get("client_metadata")) {
        OptionalField::Object(metadata) => metadata,
        OptionalField::Absent => return None,
        OptionalField::Invalid => {
            return Some(ListedBadge::Invalid(
                "client_metadata is not an object".to_owned(),
            ));
        }
    };
    let own = match optional_fields(metadata.get(APP_IDENTITY.product)) {
        OptionalField::Object(own) => own,
        OptionalField::Absent => return None,
        OptionalField::Invalid => {
            return Some(ListedBadge::Invalid(format!("{own_name} is not an object")));
        }
    };
    let declared = match optional_fields(own.get("badge")) {
        OptionalField::Object(declared) => declared,
        OptionalField::Absent => return None,
        OptionalField::Invalid => {
            return Some(ListedBadge::Invalid(format!(
                "{own_name}.badge is not an object"
            )));
        }
    };
    let Some(text) = declared.get("text").and_then(localized_badge_text) else {
        return Some(ListedBadge::Invalid(format!(
            "{own_name}.badge.text is not a string or an object of lowercase language ids including \"en\", \
             each text 1 to {MAX_BADGE_TEXT_LENGTH} characters on one line"
        )));
    };
    let tone = match declared.get("tone").and_then(Value::as_str) {
        Some("info") => LlmModelBadgeTone::Info,
        Some("success") => LlmModelBadgeTone::Success,
        Some("warning") => LlmModelBadgeTone::Warning,
        _ => LlmModelBadgeTone::Neutral,
    };
    Some(ListedBadge::Badge(LlmModelBadge { text, tone }))
}

fn capabilities_of(entry: &serde_json::Map<String, Value>) -> Option<ListedFacts> {
    let messages = entry
        .get("api_capabilities")
        .and_then(fields_of)
        .and_then(|capabilities| capabilities.get("anthropic_messages"))
        .and_then(fields_of)?;
    let outputs = entry
        .get("output_modalities")
        .map_or_else(|| Some(vec![ModelModality::Text]), known_modalities);
    if !outputs.is_some_and(|outputs| outputs.contains(&ModelModality::Text)) {
        return None;
    }
    let inputs = entry
        .get("input_modalities")
        .map_or_else(|| Some(vec![ModelModality::Text]), known_modalities);
    let inputs = inputs.filter(|inputs| !inputs.is_empty())?;
    let context_window = capacity(entry.get("context_window")).ok()?;
    let max_output_tokens = capacity(entry.get("max_output_tokens")).ok()?;
    let system_prompt_update = messages
        .get("system_prompt_update")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(|value| {
            if value == "in-history" {
                ListedPromptUpdate::InHistory
            } else {
                ListedPromptUpdate::LeadingOnly
            }
        });
    let tool_update = messages
        .get("tool_update")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(|value| match value {
            "in-history" => ListedToolUpdate::InHistory,
            "addition-only" => ListedToolUpdate::AdditionOnly,
            _ => ListedToolUpdate::LeadingOnly,
        });
    Some(ListedFacts {
        input_modalities: inputs,
        context_window,
        max_output_tokens,
        system_prompt_update,
        tool_update,
    })
}

/// Decode one `/models` body entry by entry (dsh `parseModelListing`).
///
/// # Errors
///
/// `INVALID_RESPONSE` when the body has no `data` array or no usable entry.
pub fn parse_model_listing(body: &Value) -> Result<ModelListing, LlmError> {
    let Some(rows) = fields_of(body)
        .and_then(|body| body.get("data"))
        .and_then(Value::as_array)
    else {
        return Err(invalid_response(
            "DeepSeek model listing has no \"data\" array",
        ));
    };
    let mut entries: Vec<ListingEntry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        let Some(entry) = fields_of(row) else {
            continue;
        };
        let Some(id) = entry
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        entries.push(ListingEntry {
            id: id.to_owned(),
            name: entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            facts: capabilities_of(entry),
            badge: badge_of(entry),
        });
    }
    if entries.is_empty() {
        return Err(invalid_response(
            "DeepSeek model listing contains no model entry",
        ));
    }
    Ok(ModelListing {
        skipped: rows.len().saturating_sub(entries.len()),
        entries,
    })
}

fn invalid_response(message: &str) -> LlmError {
    LlmError::from_static(message, "INVALID_RESPONSE")
}

fn static_error(message: &str, code: &str) -> LlmError {
    LlmError::from_static(message, code)
}

/// The listing endpoint of a Messages root: `/models` at its origin
/// (dsh `modelListingURL`).
#[must_use]
pub fn model_listing_url(base_url: &str) -> Option<String> {
    let scheme_end = base_url.find("://")?;
    let authority_start = scheme_end + 3;
    let rest = &base_url[authority_start..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    Some(format!(
        "{}/models",
        &base_url[..authority_start + authority_end]
    ))
}

/// Request and decode one model listing (dsh `requestModelListing`).
///
/// # Errors
///
/// `TIMEOUT` when the deadline elapses before a complete body, `TRANSPORT`
/// for a network failure, `HTTP_<status>` for a non-2xx answer, and
/// `INVALID_RESPONSE` for a body that is not a JSON listing.
pub fn request_model_listing(
    url: &str,
    headers: &[(String, String)],
    timeout_ms: u64,
    fetch: std::sync::Arc<dyn fr_net::http::Fetch>,
) -> Result<ModelListing, LlmError> {
    let mut request_headers = vec![("accept".to_owned(), "application/json".to_owned())];
    request_headers.extend(headers.iter().cloned());
    let request = fr_net::http::HttpRequest {
        method: fr_net::http::HttpMethod::Get,
        url: url.to_owned(),
        headers: request_headers,
        body: None,
    };
    let url_owned = url.to_owned();
    let (sender, receiver) = std::sync::mpsc::channel();
    let timeout = std::time::Duration::from_millis(timeout_ms);
    std::thread::spawn(move || {
        let result = fetch_and_read(fetch.as_ref(), request, &url_owned);
        let _ = sender.send(result);
    });
    receiver.recv_timeout(timeout).map_err(|error| {
        static_error(
            &format!(
                "DeepSeek model listing request to {url} timed out after {timeout_ms} ms: {error}"
            ),
            fr_llm::error::TIMEOUT_CODE,
        )
    })?
}

fn fetch_and_read(
    fetch: &dyn fr_net::http::Fetch,
    request: fr_net::http::HttpRequest,
    url: &str,
) -> Result<ModelListing, LlmError> {
    let response = fetch.fetch(request).map_err(|_error| {
        static_error(
            &format!("could not reach {url}"),
            fr_llm::error::TRANSPORT_CODE,
        )
    })?;
    if !(200..300).contains(&response.status) {
        return Err(LlmError::from_failure(&fr_wire::Failure {
            message: format!("{url} answered HTTP {}", response.status),
            code: format!("HTTP_{}", response.status),
            status: Some(response.status),
            provider_retry_after_ms: None,
            request_id: None,
            trace_id: None,
            offload_images: None,
        })
        .unwrap_or_else(|_| {
            LlmError::from_static(
                &format!("{url} answered HTTP {}", response.status),
                "TRANSPORT",
            )
        }));
    }
    let mut body = response.body;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut body, &mut bytes).map_err(|_error| {
        static_error(
            &format!("could not reach {url}"),
            fr_llm::error::TRANSPORT_CODE,
        )
    })?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_error| invalid_response(&format!("{url} did not answer with JSON")))?;
    parse_model_listing(&value)
}
