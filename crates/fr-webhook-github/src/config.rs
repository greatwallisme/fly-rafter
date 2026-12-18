// Rust guideline compliant 2026-12-18
//! The GitHub webhook adapter configuration (dsh
//! `packages/experimental/webhook-github` Config, kebab-case keys).
//!
//! All four fields are required: `source` (adapter instance), `path` (the
//! exact HTTP route), `secret-env` (credential reference) and
//! `max-body-bytes` (positive safe-integer body ceiling). The schema rail and
//! this parser validate the same bounds (the fr dual-side check).

use fr_credentials::CredentialRef;
use serde_json::Value;

/// The largest safe JSON integer (the JS `Number.MAX_SAFE_INTEGER`).
pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// One validated adapter configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubConfig {
    /// Adapter instance name carried to rules.
    pub source: String,
    /// Exact absolute route pathname.
    pub path: String,
    /// Credential reference holding the shared webhook secret.
    pub secret_env: String,
    /// Positive raw body byte ceiling.
    pub max_body_bytes: usize,
}

/// Parses and validates one row config document.
///
/// # Errors
///
/// A missing/wrong-typed field, a whitespace-padded or empty source, an
/// invalid path shape, an invalid credential reference, or an invalid body
/// ceiling.
pub fn parse(value: &Value) -> Result<GitHubConfig, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "webhook-github config must be an object".to_owned())?;
    let text = |key: &str| -> Result<String, String> {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("webhook-github config requires string {key}"))
    };
    let source = text("source")?;
    if source.is_empty() || source.trim() != source {
        return Err("webhook-github source must be a non-empty trimmed string".to_owned());
    }
    let path = text("path")?;
    if !path.starts_with('/')
        || path == "/"
        || path.ends_with('/')
        || path.contains('?')
        || path.contains('#')
    {
        return Err(
            "webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment"
                .to_owned(),
        );
    }
    let secret_env = text("secret-env")?;
    CredentialRef::new(&secret_env)?;
    let max_body_bytes = match object.get("max-body-bytes") {
        Some(value) => positive_safe_integer(value)?,
        None => return Err("webhook-github config requires max-body-bytes".to_owned()),
    };
    let max_body_bytes = usize::try_from(max_body_bytes)
        .map_err(|_error| "webhook-github max-body-bytes exceeds the platform limit".to_owned())?;
    Ok(GitHubConfig {
        source,
        path,
        secret_env,
        max_body_bytes,
    })
}

/// Casts one range-checked non-negative integral float to u64.
const fn float_to_u64(value: f64) -> u64 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the caller checked the integral non-negative safe-integer range before the cast"
    )]
    let result = value as u64;
    result
}

/// Validates one positive safe integer JSON value (integral f64 accepted, the
/// JS `Number.isSafeInteger` semantics).
fn positive_safe_integer(value: &Value) -> Result<u64, String> {
    let number = value.as_u64().or_else(|| {
        let float = value.as_f64()?;
        (float.is_finite()
            && float.fract() == 0.0
            && (1.0..=9_007_199_254_740_991.0).contains(&float))
        .then_some(float_to_u64(float))
    });
    match number {
        Some(value) if (1..=MAX_SAFE_INTEGER).contains(&value) => Ok(value),
        _ => Err("webhook-github max-body-bytes must be a positive safe integer".to_owned()),
    }
}
