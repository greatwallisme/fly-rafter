//! Row-config reader for the web tool family.
//!
//! Reads the `fr-tools-builtin` row's web sections (`web`, `tool-web`,
//! `web-deepseek-api`, `web-fetch-http`, `web-search-deepseek`,
//! `web-search-exa`, `web-search-perplexity`) into the runtime values the
//! web tools and providers consume. The schema rail validates the types;
//! this reader fills the defaulted fields and applies the dsh
//! `tool-web` positive-integer checks the schema does not express.

use serde_json::{Map, Value};

use crate::web_tools::{
    DEFAULT_FETCH_MAX_OUTPUT_CHARS, DEFAULT_WEB_TOOL_TIMEOUT_MS, WEB_SEARCH_MAX_QUERIES,
    WEB_SEARCH_MAX_RESULTS, WEB_SEARCH_SUMMARY_MAX_CHARS,
};

/// Largest exactly representable integer accepted from a config number.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Resolved web tool configuration over one `fr-tools-builtin` row.
///
/// The provider sections stay as raw config objects so each provider's
/// existing option resolver applies its own defaults and environment
/// fallbacks, exactly as the dsh plugin config did.
#[derive(Debug, Clone, PartialEq)]
pub struct WebConfig {
    /// `web.search-provider` pin; `None` lets the seam auto-select.
    pub search_provider: Option<String>,
    /// `web.fetch-provider` pin; `None` lets the seam auto-select.
    pub fetch_provider: Option<String>,
    /// `tool-web.search`: register `web_search`.
    pub search: bool,
    /// `tool-web.fetch`: register `web_fetch`.
    pub fetch: bool,
    /// `tool-web.search-max-results`.
    pub search_max_results: usize,
    /// `tool-web.search-max-queries`.
    pub search_max_queries: usize,
    /// `tool-web.search-summary-max-chars`.
    pub search_summary_max_chars: usize,
    /// `tool-web.search-timeout-ms`.
    pub search_timeout_ms: f64,
    /// `tool-web.fetch-timeout-ms`.
    pub fetch_timeout_ms: f64,
    /// `tool-web.fetch-max-output-chars`.
    pub fetch_max_output_chars: usize,
    /// `web-deepseek-api` section.
    pub deepseek_api: Value,
    /// `web-fetch-http` section.
    pub fetch_http: Value,
    /// `web-search-deepseek` section.
    pub search_deepseek: Value,
    /// `web-search-exa` section.
    pub search_exa: Value,
    /// `web-search-perplexity` section.
    pub search_perplexity: Value,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            search_provider: None,
            fetch_provider: None,
            search: true,
            fetch: true,
            search_max_results: WEB_SEARCH_MAX_RESULTS,
            search_max_queries: WEB_SEARCH_MAX_QUERIES,
            search_summary_max_chars: WEB_SEARCH_SUMMARY_MAX_CHARS,
            search_timeout_ms: DEFAULT_WEB_TOOL_TIMEOUT_MS,
            fetch_timeout_ms: DEFAULT_WEB_TOOL_TIMEOUT_MS,
            fetch_max_output_chars: DEFAULT_FETCH_MAX_OUTPUT_CHARS,
            deepseek_api: Value::Null,
            fetch_http: Value::Null,
            search_deepseek: Value::Null,
            search_exa: Value::Null,
            search_perplexity: Value::Null,
        }
    }
}

impl WebConfig {
    /// Parse one `fr-tools-builtin` row config into resolved web settings.
    ///
    /// `null` and every omitted or null field resolve to the schema default.
    ///
    /// # Errors
    ///
    /// A text naming the offending group or field when its type is not the
    /// expected shape or a `tool-web` numeric field is not a positive integer.
    pub fn parse(config: &Value) -> Result<Self, String> {
        let root = match config {
            Value::Null => None,
            Value::Object(map) => Some(map),
            _ => return Err("tools-builtin: config must be an object or null".to_owned()),
        };
        let web = group(root, "web")?;
        let tool_web = group(root, "tool-web")?;
        Ok(Self {
            search_provider: optional_string(web, "search-provider", "web.search-provider")?,
            fetch_provider: optional_string(web, "fetch-provider", "web.fetch-provider")?,
            search: boolean(tool_web, "search", "tool-web.search", true)?,
            fetch: boolean(tool_web, "fetch", "tool-web.fetch", true)?,
            search_max_results: positive_usize(
                tool_web,
                "search-max-results",
                "searchMaxResults",
                WEB_SEARCH_MAX_RESULTS,
            )?,
            search_max_queries: positive_usize(
                tool_web,
                "search-max-queries",
                "searchMaxQueries",
                WEB_SEARCH_MAX_QUERIES,
            )?,
            search_summary_max_chars: positive_usize(
                tool_web,
                "search-summary-max-chars",
                "searchSummaryMaxChars",
                WEB_SEARCH_SUMMARY_MAX_CHARS,
            )?,
            search_timeout_ms: positive_number(
                tool_web,
                "search-timeout-ms",
                "searchTimeoutMs",
                DEFAULT_WEB_TOOL_TIMEOUT_MS,
            )?,
            fetch_timeout_ms: positive_number(
                tool_web,
                "fetch-timeout-ms",
                "fetchTimeoutMs",
                DEFAULT_WEB_TOOL_TIMEOUT_MS,
            )?,
            fetch_max_output_chars: positive_usize(
                tool_web,
                "fetch-max-output-chars",
                "fetchMaxOutputChars",
                DEFAULT_FETCH_MAX_OUTPUT_CHARS,
            )?,
            deepseek_api: section(root, "web-deepseek-api")?,
            fetch_http: section(root, "web-fetch-http")?,
            search_deepseek: section(root, "web-search-deepseek")?,
            search_exa: section(root, "web-search-exa")?,
            search_perplexity: section(root, "web-search-perplexity")?,
        })
    }
}

fn lookup<'a>(group: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    group
        .and_then(|map| map.get(key))
        .filter(|value| !value.is_null())
}

fn group<'a>(
    root: Option<&'a Map<String, Value>>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, String> {
    match root.and_then(|map| map.get(key)) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(format!("{key} must be an object or null")),
    }
}

fn section(root: Option<&Map<String, Value>>, key: &str) -> Result<Value, String> {
    Ok(group(root, key)?.map_or(Value::Null, |map| Value::Object(map.clone())))
}

fn optional_string(
    group: Option<&Map<String, Value>>,
    key: &str,
    label: &str,
) -> Result<Option<String>, String> {
    match lookup(group, key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("{label} must be a string")),
    }
}

fn boolean(
    group: Option<&Map<String, Value>>,
    key: &str,
    label: &str,
    default: bool,
) -> Result<bool, String> {
    match lookup(group, key) {
        None => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("{label} must be a boolean")),
    }
}

fn positive_number(
    group: Option<&Map<String, Value>>,
    key: &str,
    camel: &str,
    default: f64,
) -> Result<f64, String> {
    match lookup(group, key) {
        None => Ok(default),
        Some(value) => {
            let Some(number) = value.as_f64() else {
                return Err(format!("tool-web: {camel} must be a positive integer"));
            };
            if !number.is_finite()
                || number.fract() != 0.0
                || number < 1.0
                || number > MAX_SAFE_INTEGER
            {
                return Err(format!("tool-web: {camel} must be a positive integer"));
            }
            Ok(number)
        }
    }
}

fn positive_usize(
    group: Option<&Map<String, Value>>,
    key: &str,
    camel: &str,
    default: usize,
) -> Result<usize, String> {
    match lookup(group, key) {
        None => Ok(default),
        Some(value) => {
            let Some(number) = value.as_f64() else {
                return Err(format!("tool-web: {camel} must be a positive integer"));
            };
            if !number.is_finite()
                || number.fract() != 0.0
                || number < 1.0
                || number > MAX_SAFE_INTEGER
            {
                return Err(format!("tool-web: {camel} must be a positive integer"));
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "validated above as a positive integer within the safe-integer range"
            )]
            Ok(number as usize)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WebConfig;
    use crate::web_tools::{
        DEFAULT_FETCH_MAX_OUTPUT_CHARS, DEFAULT_WEB_TOOL_TIMEOUT_MS, WEB_SEARCH_MAX_QUERIES,
        WEB_SEARCH_MAX_RESULTS,
    };
    use serde_json::json;

    #[test]
    fn null_and_empty_configs_follow_the_schema_defaults() {
        let expected = WebConfig::default();
        assert_eq!(
            WebConfig::parse(&serde_json::Value::Null).expect("null parses"),
            expected
        );
        assert_eq!(
            WebConfig::parse(&json!({})).expect("empty parses"),
            expected
        );
        assert_eq!(expected.search_provider, None);
        assert_eq!(expected.fetch_provider, None);
        assert!(expected.search);
        assert!(expected.fetch);
        assert_eq!(expected.search_max_results, WEB_SEARCH_MAX_RESULTS);
        assert_eq!(expected.search_max_queries, WEB_SEARCH_MAX_QUERIES);
        assert!((expected.search_timeout_ms - DEFAULT_WEB_TOOL_TIMEOUT_MS).abs() < f64::EPSILON);
        assert!((expected.fetch_timeout_ms - DEFAULT_WEB_TOOL_TIMEOUT_MS).abs() < f64::EPSILON);
        assert_eq!(
            expected.fetch_max_output_chars,
            DEFAULT_FETCH_MAX_OUTPUT_CHARS
        );
        assert_eq!(expected.deepseek_api, serde_json::Value::Null);
    }

    #[test]
    fn row_values_override_every_web_setting() {
        let config = json!({
            "web": {
                "search-provider": "exa",
                "fetch-provider": "deepseek-fetch-api",
            },
            "tool-web": {
                "search": false,
                "fetch": true,
                "search-max-results": 12,
                "search-max-queries": 2,
                "search-timeout-ms": 45_000,
                "fetch-timeout-ms": 15_000,
                "fetch-max-output-chars": 99_000,
            },
            "web-deepseek-api": {
                "api-key-env": "OTHER_KEY",
                "base-url": "https://deepseek.invalid/v1/tools",
                "count": 3,
            },
            "web-fetch-http": { "max-redirects": 2 },
            "web-search-deepseek": {
                "api-key": "sk-literal",
                "model": "deepseek-search-test",
                "max-uses": 2,
            },
            "web-search-exa": { "api-key": "exa-key", "search-type": "keyword" },
            "web-search-perplexity": { "api-key": "pp-key", "model": "sonar-pro" },
        });
        let parsed = WebConfig::parse(&config).expect("configured row parses");
        assert_eq!(parsed.search_provider.as_deref(), Some("exa"));
        assert_eq!(parsed.fetch_provider.as_deref(), Some("deepseek-fetch-api"));
        assert!(!parsed.search);
        assert!(parsed.fetch);
        assert_eq!(parsed.search_max_results, 12);
        assert_eq!(parsed.search_max_queries, 2);
        assert!((parsed.search_timeout_ms - 45_000.0).abs() < f64::EPSILON);
        assert!((parsed.fetch_timeout_ms - 15_000.0).abs() < f64::EPSILON);
        assert_eq!(parsed.fetch_max_output_chars, 99_000);
        assert_eq!(parsed.deepseek_api["count"], json!(3));
        assert_eq!(parsed.fetch_http["max-redirects"], json!(2));
        assert_eq!(parsed.search_deepseek["api-key"], json!("sk-literal"));
        assert_eq!(parsed.search_exa["search-type"], json!("keyword"));
        assert_eq!(parsed.search_perplexity["model"], json!("sonar-pro"));
    }

    #[test]
    fn non_positive_integer_bounds_are_refused() {
        for (key, value) in [
            ("search-max-results", json!(0)),
            ("search-max-queries", json!(1.5)),
            ("search-timeout-ms", json!(-1)),
            ("fetch-timeout-ms", json!(true)),
            ("fetch-max-output-chars", json!("10")),
        ] {
            let config = json!({ "tool-web": { key: value } });
            let error = WebConfig::parse(&config).expect_err("must refuse");
            assert!(error.starts_with("tool-web: "), "{error}");
            assert!(error.ends_with("must be a positive integer"), "{error}");
        }
    }

    #[test]
    fn wrong_group_shapes_are_refused() {
        WebConfig::parse(&json!({ "web": [] })).expect_err("an array web group is refused");
        WebConfig::parse(&json!({ "tool-web": "on" }))
            .expect_err("a string tool-web group is refused");
        WebConfig::parse(&json!({ "web": { "search-provider": 7 } }))
            .expect_err("a numeric provider pin is refused");
        WebConfig::parse(&json!({ "tool-web": { "search": "yes" } }))
            .expect_err("a string search gate is refused");
    }
}
