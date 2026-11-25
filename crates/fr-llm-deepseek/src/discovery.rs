//! Answering "which models can this provider serve?" for the settings
//! surface's fetch action (W3-b; the dsh `llm-pi-ai/discovery.ts`
//! interrogation semantics, PRD 19.2 条 53).
//!
//! A route the adapter's own catalog ships is answered **from that
//! catalog**, with no network call at all (dsh discovery.ts:273-289: the
//! installed entries carry the capacities a listing endpoint would not
//! disclose). Only a draft with a `baseURL` is interrogated over the
//! wire through the OpenAI-family listing endpoint — the `DeepSeek`
//! endpoint is an OpenAI-compatible family member, and the
//! `anthropic-messages` listing arm travels the same code path dsh
//! documents (listingUrl :117-122).
//!
//! Nothing here is stored: the request carries a draft the user is still
//! editing, and the reply is candidate metadata (dsh discovery.ts
//! module doc). The HTTP transport is the production [`fr_net::http`]
//! ureq backend; cancellation is out of scope by PRD 19.2 条 53 (the
//! wire carries no signal; the read window bounds the request).

use fr_llm::api_key::{ApiKeyRejection, normalize_api_key};
use fr_llm::error::LlmError;
use fr_net::http::{Fetch, HttpRequest};
use serde_json::{Value, json};

use crate::models::{CatalogModel, default_models};

/// The provider route key whose catalog answers in-process (the dsh
/// directory entry's `provider`; the route key the runtime registered).
const CATALOG_PROVIDER: &str = "deepseek-official";

/// Stable API version required by Anthropic's model-listing endpoint
/// (dsh `ANTHROPIC_VERSION`).
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Largest model-list page accepted by Anthropic's public endpoint; one
/// page, no `has_more` follow (dsh `ANTHROPIC_MODEL_LIMIT`).
const ANTHROPIC_MODEL_LIMIT: u64 = 1000;

/// Endpoint replies larger than this are refused; the ceiling holds on
/// the bytes actually read (dsh `MAX_RESPONSE_BYTES`).
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Why one draft cannot be interrogated (the dsh `LlmError` code family of
/// `discovery.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryRefusal {
    /// The draft's protocol has no readable listing (dsh
    /// `DISCOVERY_UNSUPPORTED`).
    UnsupportedProtocol,
    /// No catalog covers the provider and no baseURL names an endpoint
    /// (dsh `DISCOVERY_FAILED`).
    Failed,
}

/// Interrogates one draft provider for the models it advertises (the dsh
/// `discoverModels`; the fr callback registered into `fr-llm`).
///
/// # Errors
///
/// [`LlmError`] with the dsh texts: the catalog arm never fails; a
/// network arm fails with `could not reach <url>` / `<url> answered
/// <status>[; check the API key]` / `<url> did not answer with JSON` /
/// `answered with more than 4194304 bytes` / the unsupported-protocol
/// and no-catalog texts of [`DiscoveryRefusal`].
pub fn discover_models(request: &Value, fetch: &dyn Fetch) -> Result<Vec<Value>, LlmError> {
    let provider = request.get("provider").and_then(Value::as_str);
    // A catalog route already has its answer, and a better one (dsh
    // discovery.ts:277-289).
    if provider == Some(CATALOG_PROVIDER) {
        return Ok(catalog_entries());
    }
    let base_url = request
        .get("baseURL")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if base_url.is_empty() {
        return Err(plain_error(
            &format!(
                "the fr build ships a catalog only for provider \"{CATALOG_PROVIDER}\", so this \
                 provider's models can only come from its endpoint; set a baseURL, or enter this \
                 provider's models by hand"
            ),
            DiscoveryRefusal::Failed,
        ));
    }
    // A draft that has not chosen a protocol yet is asked as OpenAI Chat
    // Completions (dsh discovery.ts:296-305).
    let api = request
        .get("api")
        .and_then(Value::as_str)
        .unwrap_or("openai-completions");
    if !matches!(
        api,
        "anthropic-messages" | "openai-completions" | "openai-responses"
    ) {
        return Err(plain_error(
            &format!(
                "the protocol \"{api}\" has no model listing this build can read; enter this provider's models by hand"
            ),
            DiscoveryRefusal::UnsupportedProtocol,
        ));
    }
    let url = listing_url(base_url, api);
    // A key typed into the form wins; a key that cannot ride a header is
    // refused before the request (dsh usableProbeKey :240-252).
    let api_key = match request.get("apiKey").and_then(Value::as_str) {
        Some(raw) => Some(usable_probe_key(raw)?),
        None => None,
    };
    interrogate_listing(&url, api, api_key.as_deref(), fetch)
}

/// Interrogates one listing endpoint (the dsh fetch arm: header building,
/// the bounded read, and the JSON parse; PRD 19.2 条 53).
fn interrogate_listing(
    url: &str,
    api: &str,
    api_key: Option<&str>,
    fetch: &dyn Fetch,
) -> Result<Vec<Value>, LlmError> {
    let mut headers: Vec<(String, String)> =
        vec![("accept".to_owned(), "application/json".to_owned())];
    if api == "anthropic-messages" {
        headers.push(("anthropic-version".to_owned(), ANTHROPIC_VERSION.to_owned()));
        if let Some(key) = api_key {
            headers.push(("x-api-key".to_owned(), key.to_owned()));
        }
    } else if let Some(key) = api_key {
        headers.push(("authorization".to_owned(), format!("Bearer {key}")));
    }
    let response = fetch
        .fetch(HttpRequest {
            method: fr_net::http::HttpMethod::Get,
            url: url.to_owned(),
            headers,
            body: None,
        })
        .map_err(|error| {
            plain_error(
                &format!("could not reach {url}: {error}"),
                DiscoveryRefusal::Failed,
            )
        })?;
    let status = response.status;
    if !(200..300).contains(&status) {
        let hint = if status == 401 || status == 403 {
            "; check the API key"
        } else {
            ""
        };
        return Err(plain_error(
            &format!("{url} answered {status}{hint}"),
            DiscoveryRefusal::Failed,
        ));
    }
    let declared = response
        .header("content-length")
        .and_then(|value| value.trim().parse::<usize>().ok());
    if let Some(declared) = declared.filter(|length| *length > MAX_RESPONSE_BYTES) {
        let _ = declared;
        return Err(plain_error(
            &format!("{url} answered with more than {MAX_RESPONSE_BYTES} bytes"),
            DiscoveryRefusal::Failed,
        ));
    }
    let mut text = String::new();
    let mut total = 0_usize;
    let mut chunk = [0_u8; 16 * 1024];
    let mut reader = response.body;
    loop {
        let read = std::io::Read::read(&mut reader, &mut chunk).map_err(|error| {
            plain_error(
                &format!("could not reach {url}: {error}"),
                DiscoveryRefusal::Failed,
            )
        })?;
        if read == 0 {
            break;
        }
        total += read;
        if total > MAX_RESPONSE_BYTES {
            return Err(plain_error(
                &format!("{url} answered with more than {MAX_RESPONSE_BYTES} bytes"),
                DiscoveryRefusal::Failed,
            ));
        }
        text.push_str(&String::from_utf8_lossy(&chunk[..read]));
    }
    let body: Value = serde_json::from_str(text.trim()).map_err(|error| {
        plain_error(
            &format!("{url} did not answer with JSON ({error})"),
            DiscoveryRefusal::Failed,
        )
    })?;
    read_listing(&body)
}

/// The in-process catalog answer (the dsh catalog arm; the fr
/// `DEFAULT_MODELS` entries projected to the discovered-model shape).
#[must_use]
pub fn catalog_entries() -> Vec<Value> {
    default_models().iter().map(catalog_entry).collect()
}

/// One [`CatalogModel`] as the discovered-model wire document (the dsh
/// `catalogModelInfo` fields the discovery reply carries: id/name/
/// contextWindow/maxTokens/inputModalities).
#[must_use]
fn catalog_entry(model: &CatalogModel) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("id".to_owned(), json!(model.id));
    if let Some(name) = &model.name {
        map.insert("name".to_owned(), json!(name));
    }
    if let Some(window) = model.context_window {
        map.insert("contextWindow".to_owned(), json!(window));
    }
    if let Some(max_tokens) = model.max_tokens {
        map.insert("maxTokens".to_owned(), json!(max_tokens));
    }
    if let Some(modalities) = &model.input_modalities {
        let names: Vec<&str> = modalities
            .iter()
            .filter_map(|modality| match modality {
                fr_llm::adapter::ModelModality::Text => Some("text"),
                fr_llm::adapter::ModelModality::Image => Some("image"),
                // A future modality stays absent from the discovery
                // projection (the dsh reply shape carries no
                // unknown-modality extension; the catalog remains the
                // authority for request admission).
                fr_llm::adapter::ModelModality::Other(_) => None,
            })
            .collect();
        map.insert("inputModalities".to_owned(), json!(names));
    }
    Value::Object(map)
}

/// Joins the endpoint base with the protocol's listing path (dsh
/// `listingUrl` :117-122, verbatim semantics).
#[must_use]
fn listing_url(base_url: &str, api: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if api != "anthropic-messages" {
        return format!("{base}/models");
    }
    let root = base.strip_suffix("/v1").unwrap_or(base);
    format!("{root}/v1/models?limit={ANTHROPIC_MODEL_LIMIT}")
}

/// Accepts one probe key, or refuses it before the header is built (dsh
/// `usableProbeKey` :240-252; the blank/illegal texts verbatim).
///
/// # Errors
///
/// [`LlmError`] `INVALID_CREDENTIAL` for a blank or header-unsafe key.
fn usable_probe_key(raw: &str) -> Result<String, LlmError> {
    match normalize_api_key(raw) {
        Ok(key) => Ok(key),
        Err(ApiKeyRejection::Empty) => Err(plain_error(
            "this provider's API key is blank; enter it on the Models page, or clear it to probe unauthenticated",
            DiscoveryRefusal::Failed,
        )),
        Err(ApiKeyRejection::IllegalCharacters) => Err(plain_error(
            "this provider's API key contains characters no HTTP header can carry; paste the raw key only",
            DiscoveryRefusal::Failed,
        )),
    }
}

/// Reads one listing body (dsh `readListing` :181-230): the standard
/// `data` array or the enriched `models` map some compatible gateways
/// expose; the capacity/label candidate chains verbatim.
fn read_listing(body: &Value) -> Result<Vec<Value>, LlmError> {
    enum Listed {
        Rows(Vec<Value>),
        Map(Vec<(String, Value)>),
    }
    let listed = if let Some(data) = body.get("data")
        && data.is_array()
    {
        Listed::Rows(data.as_array().expect("array checked").clone())
    } else {
        let models = body.get("models");
        let Some(models) = models.filter(|models| models.is_object()) else {
            return Err(plain_error(
                "the endpoint's model listing has neither a \"data\" array nor a \"models\" object; enter this provider's models by hand",
                DiscoveryRefusal::Failed,
            ));
        };
        let mut rows = Vec::new();
        for (key, raw) in models.as_object().expect("object checked") {
            if raw.is_object() {
                rows.push((key.clone(), raw.clone()));
            }
        }
        Listed::Map(rows)
    };
    let mut models = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    match listed {
        Listed::Rows(rows) => {
            for raw in rows {
                if let Some(model) = entry_model(None, &raw)
                    && seen.insert(model_id(&model).to_owned())
                {
                    models.push(model);
                }
            }
        }
        Listed::Map(rows) => {
            for (key, raw) in rows {
                if let Some(model) = entry_model(Some(&key), &raw)
                    && seen.insert(model_id(&model).to_owned())
                {
                    models.push(model);
                }
            }
        }
    }
    Ok(models)
}

/// The id of one projected entry (the dedupe key).
fn model_id(model: &Value) -> &str {
    model.get("id").and_then(Value::as_str).unwrap_or_default()
}

/// Projects one listing entry (dsh discovery.ts:202-227): the id comes
/// from the map key or the entry, the name falls back to the id, and the
/// two capacity chains walk the dsh candidate lists in order.
#[must_use]
fn entry_model(map_key: Option<&str>, raw: &Value) -> Option<Value> {
    let entry = raw.as_object()?;
    let id = label(map_key).or_else(|| label(entry.get("id").and_then(Value::as_str)));
    let id = id?;
    let name = label(entry.get("name").and_then(Value::as_str))
        .or_else(|| label(entry.get("display_name").and_then(Value::as_str)))
        .or_else(|| label(entry.get("displayName").and_then(Value::as_str)))
        .unwrap_or_else(|| id.clone());
    let context_window = capacity(&[
        entry.get("contextWindow"),
        entry.get("context_window"),
        entry.get("context_length"),
        entry.get("max_input_tokens"),
        entry.get("limit").and_then(|limit| limit.get("context")),
    ]);
    let max_tokens = capacity(&[
        entry.get("maxOutputTokens"),
        entry.get("max_output_tokens"),
        entry.get("maxTokens"),
        entry.get("max_tokens"),
        entry.get("limit").and_then(|limit| limit.get("output")),
        entry
            .get("top_provider")
            .and_then(|provider| provider.get("max_completion_tokens")),
    ]);
    let mut map = serde_json::Map::new();
    map.insert("id".to_owned(), json!(id));
    map.insert("name".to_owned(), json!(name));
    if let Some(window) = context_window {
        map.insert("contextWindow".to_owned(), json!(window));
    }
    if let Some(tokens) = max_tokens {
        map.insert("maxTokens".to_owned(), json!(tokens));
    }
    Some(Value::Object(map))
}

/// A positive integer field, or `None` when every candidate is absent or
/// unusable (dsh `capacity` :66-71).
#[must_use]
fn capacity(candidates: &[Option<&Value>]) -> Option<u64> {
    for candidate in candidates.iter().copied().flatten() {
        if let Some(value) = candidate.as_u64()
            && value > 0
            && serde_json::to_value(candidate.as_i64().unwrap_or_default()).is_ok()
        {
            return Some(value);
        }
    }
    None
}

/// A non-empty string field, or `None` (dsh `label` :74-79).
#[must_use]
fn label(value: Option<&str>) -> Option<String> {
    value.filter(|text| !text.is_empty()).map(str::to_owned)
}

/// Builds one validated static-text [`LlmError`] with the dsh discovery
/// code.
fn plain_error(message: &str, refusal: DiscoveryRefusal) -> LlmError {
    let code = match refusal {
        DiscoveryRefusal::UnsupportedProtocol => "DISCOVERY_UNSUPPORTED",
        DiscoveryRefusal::Failed => "DISCOVERY_FAILED",
    };
    LlmError::try_new(message, code, None, None, None, None)
        .expect("static message and code satisfy the LlmError invariants")
}

#[cfg(test)]
mod tests {
    use super::{catalog_entries, discover_models, entry_model, listing_url};
    use serde_json::json;
    use std::io::Read;
    use std::sync::Mutex;

    /// Reads a response body to end (the bounded-read helper the tests
    /// share).
    fn body_text(response: fr_net::http::HttpResponse) -> String {
        let mut text = String::new();
        let mut reader = response.body;
        reader.read_to_string(&mut text).expect("body reads");
        text
    }

    /// One local HTTP mock serving a canned reply per path.
    struct Mock {
        addr: std::net::SocketAddr,
    }

    impl Mock {
        /// Starts a loopback server answering `200 {data:[...]}` (or the
        /// given status) for every GET.
        fn start(log: &'static Mutex<Vec<String>>, status: u16, body: &'static str) -> Self {
            use std::net::TcpListener;
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            let addr = listener.local_addr().expect("addr");
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else {
                        continue;
                    };
                    let mut buffer = [0_u8; 4096];
                    let read = std::io::Read::read(&mut stream, &mut buffer).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                    log.lock().expect("log").push(request.clone());
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len(),
                    );
                    let _written = std::io::Write::write_all(&mut stream, response.as_bytes());
                }
            });
            Self { addr }
        }

        /// The mock's base URL.
        fn url(&self) -> String {
            format!("http://{}", self.addr)
        }
    }

    #[test]
    fn the_catalog_provider_answers_without_any_network() {
        let models = discover_models(
            &json!({"provider": "deepseek-official"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect("catalog answer");
        let defaults = catalog_entries();
        assert_eq!(models, defaults);
        assert_eq!(models[0]["id"], "deepseek-flash");
        assert_eq!(models[0]["contextWindow"], json!(1_000_000));
        assert_eq!(models[0]["name"], "DeepSeek-V4.1-Flash");
    }

    #[test]
    fn a_draft_without_base_url_and_unknown_provider_refuses() {
        let error = discover_models(
            &json!({"provider": "other"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("no endpoint");
        assert_eq!(error.code(), "DISCOVERY_FAILED");
        assert!(
            error
                .message()
                .contains("models can only come from its endpoint")
        );
    }

    #[test]
    fn an_unreadable_protocol_refuses_verbatim() {
        let error = discover_models(
            &json!({"baseURL": "http://127.0.0.1:1", "api": "deepseek"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("unsupported");
        assert_eq!(error.code(), "DISCOVERY_UNSUPPORTED");
        assert_eq!(
            error.message(),
            "the protocol \"deepseek\" has no model listing this build can read; enter this provider's models by hand"
        );
    }

    #[test]
    fn the_openai_family_lists_at_base_models() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let body = r#"{"data":[{"id":"m1","name":"M1","context_length":8192},{"id":"m2"}]}"#;
        let mock = Mock::start(&LOG, 200, body);
        let fetch = fr_net::http::UreqFetch::new();
        let models = discover_models(&json!({"baseURL": mock.url(), "apiKey": "sk-test"}), &fetch)
            .expect("discovery");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0]["id"], "m1");
        assert_eq!(models[0]["name"], "M1");
        assert_eq!(models[0]["contextWindow"], json!(8192));
        // An entry without a name falls back to the id.
        assert_eq!(models[1]["name"], "m2");
        let last = {
            let requests = LOG.lock().expect("log");
            requests[requests.len() - 1].clone()
        };
        assert!(last.starts_with("GET /models"), "{last}");
        assert!(last.contains("authorization: Bearer sk-test"), "{last}");
        assert!(last.contains("accept: application/json"), "{last}");
    }

    #[test]
    fn the_anthropic_protocol_lists_at_the_root_v1_models() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let body = r#"{"data":[{"id":"a1"}]}"#;
        let mock = Mock::start(&LOG, 200, body);
        let base = format!("{}/v1", mock.url());
        let fetch = fr_net::http::UreqFetch::new();
        let models = discover_models(
            &json!({"baseURL": base, "api": "anthropic-messages", "apiKey": "sk-a"}),
            &fetch,
        )
        .expect("discovery");
        assert_eq!(models[0]["id"], "a1");
        let request = {
            let requests = LOG.lock().expect("log");
            let last = requests[requests.len() - 1].clone();
            drop(requests);
            last
        };
        // The listing URL strips one trailing /v1 from the base and then
        // re-adds the canonical /v1 segment: the path stays /v1/models,
        // and the strip is observable only when the base carries a path
        // prefix (the dsh root normalization).
        assert!(
            request.starts_with("GET /v1/models?limit=1000"),
            "the canonical listing path: {request}"
        );
        assert!(
            request.contains("anthropic-version: 2023-06-01"),
            "{request}"
        );
        assert!(request.contains("x-api-key: sk-a"), "{request}");
    }

    #[test]
    fn a_base_with_a_path_prefix_keeps_its_segments() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let body = r#"{"data":[{"id":"g1"}]}"#;
        let mock = Mock::start(&LOG, 200, body);
        let base = format!("{}/gateway/openai/v1", mock.url());
        discover_models(
            &json!({"baseURL": base, "api": "anthropic-messages"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect("discovery");
        let request = {
            let requests = LOG.lock().expect("log");
            let last = requests[requests.len() - 1].clone();
            drop(requests);
            last
        };
        assert!(
            request.starts_with("GET /gateway/openai/v1/models?limit=1000"),
            "the deployment path is preserved: {request}"
        );
    }

    #[test]
    fn an_unreachable_endpoint_refuses_with_could_not_reach() {
        // Port 1 on loopback refuses connections deterministically.
        let error = discover_models(
            &json!({"baseURL": "http://127.0.0.1:1", "apiKey": "sk-test"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("unreachable");
        assert_eq!(error.code(), "DISCOVERY_FAILED");
        assert!(
            error
                .message()
                .starts_with("could not reach http://127.0.0.1:1")
        );
    }

    #[test]
    fn error_statuses_carry_the_verbatim_text_and_key_hint() {
        static LOG_401: Mutex<Vec<String>> = Mutex::new(Vec::new());
        static LOG_500: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mock = Mock::start(&LOG_401, 401, "{}");
        let error = discover_models(
            &json!({"baseURL": mock.url(), "apiKey": "sk-test"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("401");
        assert_eq!(
            error.message(),
            format!("{}/models answered 401; check the API key", mock.url())
        );
        let mock = Mock::start(&LOG_500, 500, "{}");
        let error = discover_models(
            &json!({"baseURL": mock.url(), "apiKey": "sk-test"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("500");
        assert_eq!(
            error.message(),
            format!("{}/models answered 500", mock.url())
        );
    }

    #[test]
    fn a_non_json_answer_refuses_verbatim() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mock = Mock::start(&LOG, 200, "<html>not json</html>");
        let error = discover_models(
            &json!({"baseURL": mock.url(), "apiKey": "sk-test"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("not json");
        assert!(
            error
                .message()
                .starts_with(&format!("{}/models did not answer with JSON", mock.url())),
            "{error}"
        );
    }

    #[test]
    fn an_oversized_answer_refuses_verbatim() {
        // A declared content-length over the ceiling is refused without
        // transferring the body (the two-stage shape).
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let head =
                    "HTTP/1.1 200 X\r\ncontent-length: 9999999999\r\nconnection: close\r\n\r\n";
                let _written = std::io::Write::write_all(&mut stream, head.as_bytes());
            }
        });
        let error = discover_models(
            &json!({"baseURL": format!("http://{addr}"), "apiKey": "sk-test"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("oversized");
        assert_eq!(
            error.message(),
            format!("http://{addr}/models answered with more than 4194304 bytes")
        );
    }

    #[test]
    fn an_enriched_models_map_is_read_like_the_data_array() {
        let body = json!({
            "models": {
                "gateway-model": {"name": "Gateway", "limit": {"context": 4096, "output": 512}},
            },
        });
        let listing = super::read_listing(&body).expect("map read");
        assert_eq!(listing[0]["id"], "gateway-model");
        assert_eq!(listing[0]["name"], "Gateway");
        assert_eq!(listing[0]["contextWindow"], json!(4096));
        assert_eq!(listing[0]["maxTokens"], json!(512));
        let bad = json!({"neither": true});
        let error = super::read_listing(&bad).expect_err("no listing");
        assert!(
            error
                .message()
                .contains("has neither a \"data\" array nor a \"models\" object")
        );
    }

    #[test]
    fn listing_url_normalizes_the_trailing_v1() {
        assert_eq!(
            listing_url("http://x/", "openai-completions"),
            "http://x/models"
        );
        assert_eq!(
            listing_url("http://x/v1", "anthropic-messages"),
            "http://x/v1/models?limit=1000"
        );
        assert_eq!(
            listing_url("http://x", "anthropic-messages"),
            "http://x/v1/models?limit=1000"
        );
    }

    #[test]
    fn entry_projection_walks_the_candidate_chains() {
        let raw = json!({
            "id": "m",
            "display_name": "Shown",
            "max_output_tokens": 1024,
            "top_provider": {"max_completion_tokens": 2048},
        });
        let model = entry_model(None, &raw).expect("entry");
        assert_eq!(model["name"], "Shown");
        assert_eq!(model["maxTokens"], json!(1024));
        // Zero and non-integer capacities are unusable (the dsh
        // positive-integer gate).
        let zero = json!({"id": "z", "contextWindow": 0});
        let model = entry_model(None, &zero).expect("entry");
        assert!(model.get("contextWindow").is_none());
    }

    #[test]
    fn a_blank_probe_key_refuses_before_any_request() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mock = Mock::start(&LOG, 200, "{}");
        let error = discover_models(
            &json!({"baseURL": mock.url(), "apiKey": "   "}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("blank key");
        assert!(error.message().contains("this provider's API key is blank"));
        let error = discover_models(
            &json!({"baseURL": mock.url(), "apiKey": "sk\tbad"}),
            &fr_net::http::UreqFetch::new(),
        )
        .expect_err("illegal key");
        assert!(
            error
                .message()
                .contains("contains characters no HTTP header can carry")
        );
        assert!(LOG.lock().expect("log").is_empty(), "no request left");
    }

    /// The body reader helper stays referenced (the mock answers carry
    /// bodies the tests parse through `discover_models` directly).
    #[test]
    fn body_helper_reads_a_response_to_end() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mock = Mock::start(&LOG, 200, "ok");
        let response = fr_net::http::UreqFetch::new()
            .fetch_raw(fr_net::http::HttpRequest {
                method: fr_net::http::HttpMethod::Get,
                url: mock.url(),
                headers: Vec::new(),
                body: None,
            })
            .expect("fetch");
        assert_eq!(body_text(response), "ok");
    }
}
