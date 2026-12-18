// Rust guideline compliant 2026-12-18
//! GitHub HTTP authentication, bounded parsing, and fire-and-forget dispatch
//! (dsh `packages/experimental/webhook-github/src/{body,handler}.ts` 1:1).
//!
//! The body reaches this handler already buffered by the fr `webServer`
//! carrier (which enforces the registered per-route `maxBodyBytes` ceiling);
//! this module re-checks the ceiling, UTF-8, the required headers, the HMAC
//! before JSON parsing, and answers the exact status/text pairs.

use base64::Engine as _;
use fr_wire::services::{credentials, webhook_runtime};
use fr_wire::web::{RouteReply, RouteRequest};
use hmac::{Hmac, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

use crate::config::GitHubConfig;

/// The outbound seam the handler drives (credentials resolve + runtime
/// dispatch + constant warning lines).
pub trait Host: Send + Sync {
    /// One synchronous cross-plugin call.
    ///
    /// # Errors
    ///
    /// The target service's refusal or transport failure text.
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String>;

    /// Writes one constant warning line (never payload or secret data).
    fn warn(&self, message: &str);
}

/// One HTTP refusal status + verbatim text.
struct Refusal {
    status: u16,
    message: String,
}

impl Refusal {
    /// Builds one refusal.
    fn new(status: u16, message: &str) -> Self {
        Self {
            status,
            message: message.to_owned(),
        }
    }
}

/// Handles one `RouteRequest` per the dsh GitHub adapter contract.
#[must_use]
pub fn handle(request: &RouteRequest, config: &GitHubConfig, host: &dyn Host) -> RouteReply {
    match process(request, config, host) {
        Ok(reply) => reply,
        Err(refusal) => text_reply(refusal.status, &refusal.message),
    }
}

/// Runs the ordered HTTP contract; an unexpected infrastructure failure is
/// contained as the 503 ingress answer without leaking request data.
fn process(
    request: &RouteRequest,
    config: &GitHubConfig,
    host: &dyn Host,
) -> Result<RouteReply, Refusal> {
    if request.method != "POST" {
        let mut reply = text_reply(405, "method not allowed");
        reply
            .headers
            .insert(0, ("allow".to_owned(), "POST".to_owned()));
        return Ok(reply);
    }
    if !is_json_content_type(request.header("content-type")) {
        return Ok(text_reply(415, "content type must be application/json"));
    }
    let body = read_body(request, config.max_body_bytes)?;
    let signature = required_header(request, "x-hub-signature-256")?;
    let delivery_id = required_header(request, "x-github-delivery")?;
    let event_name = required_header(request, "x-github-event")?;
    let secret = resolve_secret(host, config)?;
    if !verify_signature(&secret, body.as_bytes(), &signature) {
        return Ok(text_reply(401, "invalid webhook signature"));
    }
    let payload = parse_payload(&body)?;
    let delivery = json!({
        "kind": "github",
        "source": config.source,
        "deliveryId": delivery_id,
        "event": { "name": event_name, "payload": payload },
        "receivedAt": now_millis(),
    });
    let dispatch = serde_json::to_vec(&json!({ "delivery": delivery })).map_err(|_error| {
        host.warn("webhook-github: request failed");
        Refusal::new(503, "webhook ingress is unavailable")
    })?;
    if host
        .require(
            webhook_runtime::SERVICE_NAME,
            webhook_runtime::METHOD_DISPATCH,
            &dispatch,
        )
        .is_err()
    {
        host.warn("webhook-github: dispatch unavailable");
        return Ok(text_reply(503, "webhook runtime is unavailable"));
    }
    Ok(RouteReply::status_only(202))
}

/// Builds one `text/plain; charset=utf-8` reply.
fn text_reply(status: u16, message: &str) -> RouteReply {
    RouteReply {
        status,
        headers: vec![(
            "content-type".to_owned(),
            "text/plain; charset=utf-8".to_owned(),
        )],
        body: base64::engine::general_purpose::STANDARD.encode(message.as_bytes()),
        body_stream: None,
    }
}

/// Whether Content-Type is `application/json` with at most one UTF-8 charset
/// parameter (the dsh `isJsonContentType`).
fn is_json_content_type(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let parts: Vec<&str> = value.split(';').map(str::trim).collect();
    let Some((media_type, rest)) = parts.split_first() else {
        return false;
    };
    if !media_type.eq_ignore_ascii_case("application/json") {
        return false;
    }
    match rest {
        [] => true,
        [parameter] => {
            parameter.eq_ignore_ascii_case("charset=utf-8")
                || parameter.eq_ignore_ascii_case("charset=\"utf-8\"")
        }
        _ => false,
    }
}

/// Reads one request body as exact, bounded UTF-8 text.
fn read_body(request: &RouteRequest, max_body_bytes: usize) -> Result<String, Refusal> {
    // The dsh handler validates the raw Content-Length before consuming the
    // stream (`^(0|[1-9]\d*)$`, safe integer, then the byte ceiling). The fr
    // carrier already framed the body, so the handler re-checks the header
    // spelling/ceiling it still sees on the request document.
    if let Some(raw) = request.header("content-length") {
        let value = raw.trim();
        let canonical = value == "0"
            || (!value.is_empty()
                && !value.starts_with('0')
                && value.bytes().all(|byte| byte.is_ascii_digit()));
        if !canonical {
            return Err(Refusal::new(400, "invalid Content-Length"));
        }
        let declared = value
            .parse::<u64>()
            .map_err(|_error| Refusal::new(413, "request body is too large"))?;
        let safe = declared <= crate::config::MAX_SAFE_INTEGER;
        let over = usize::try_from(declared).map_or(true, |length| length > max_body_bytes);
        if !safe || over {
            return Err(Refusal::new(413, "request body is too large"));
        }
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(request.body.as_bytes())
        .map_err(|_error| Refusal::new(400, "request body was aborted"))?;
    if bytes.len() > max_body_bytes {
        return Err(Refusal::new(413, "request body is too large"));
    }
    String::from_utf8(bytes).map_err(|_error| Refusal::new(400, "request body is not valid UTF-8"))
}

/// Requires exactly one non-empty request header, returning its verbatim value.
fn required_header(request: &RouteRequest, name: &str) -> Result<String, Refusal> {
    let values: Vec<&str> = request
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect();
    match values.as_slice() {
        [value] if !value.trim().is_empty() => Ok((*value).to_owned()),
        _ => Err(Refusal::new(400, &format!("missing {name} header"))),
    }
}

/// Resolves the configured credential reference for this request.
fn resolve_secret(host: &dyn Host, config: &GitHubConfig) -> Result<String, Refusal> {
    let payload = serde_json::to_vec(&json!({ "ref": config.secret_env })).map_err(|_error| {
        host.warn("webhook-github: request failed");
        Refusal::new(503, "webhook ingress is unavailable")
    })?;
    let reply = host
        .require(
            credentials::SERVICE_NAME,
            credentials::METHOD_RESOLVE,
            &payload,
        )
        .map_err(|_error| {
            host.warn("webhook-github: request failed");
            Refusal::new(503, "webhook ingress is unavailable")
        })?;
    let resolved: Value = serde_json::from_slice(&reply).map_err(|_error| {
        host.warn("webhook-github: request failed");
        Refusal::new(503, "webhook ingress is unavailable")
    })?;
    resolved
        .get("value")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Refusal::new(503, "GitHub webhook secret is unavailable"))
}

/// Verifies the exact `sha256=<lowercase hex>` signature over the raw body.
fn verify_signature(secret: &str, body: &[u8], signature: &str) -> bool {
    if secret.is_empty() || body.is_empty() || signature.is_empty() {
        return false;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    let mut expected = String::with_capacity(7 + digest.len() * 2);
    expected.push_str("sha256=");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(expected, "{byte:02x}");
    }
    let left = signature.as_bytes();
    let right = expected.as_bytes();
    left.len() == right.len() && bool::from(left.ct_eq(right))
}

/// Parses the signed JSON body, requiring one top-level object.
fn parse_payload(body: &str) -> Result<Value, Refusal> {
    let parsed: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(error) => {
            if error.to_string().contains("number out of range") {
                return Err(Refusal::new(
                    400,
                    "GitHub webhook payload is not lossless JSON",
                ));
            }
            return Err(Refusal::new(400, "request body is not valid JSON"));
        }
    };
    if !parsed.is_object() {
        return Err(Refusal::new(
            400,
            "GitHub webhook payload must be a JSON object",
        ));
    }
    if has_negative_zero(&parsed) {
        return Err(Refusal::new(
            400,
            "GitHub webhook payload is not lossless JSON",
        ));
    }
    Ok(parsed)
}

/// Whether any number in the value is a negative zero (JavaScript `-0` does
/// not survive a JSON round trip, so dsh's lossless gate rejects it).
fn has_negative_zero(value: &Value) -> bool {
    match value {
        Value::Number(number) => number
            .as_f64()
            .is_some_and(|number| number == 0.0 && number.is_sign_negative()),
        Value::Array(items) => items.iter().any(has_negative_zero),
        Value::Object(map) => map.values().any(has_negative_zero),
        Value::Null | Value::Bool(_) | Value::String(_) => false,
    }
}

/// The host receipt time in Unix epoch milliseconds.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}
