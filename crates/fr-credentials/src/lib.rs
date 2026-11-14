//! The credential seam's shared vocabulary (dsh `packages/credentials/credentials`
//! 1:1): the `CredentialRef`/`CredentialKey` grammars and the wire DTOs both
//! the `credentials` service and its consumers speak. Service method numbers
//! and event names live in `fr_wire::services::credentials` (the cross-plugin
//! contract single file); this crate is the pure type face.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// The reference grammar (dsh `REF_PATTERN`): a POSIX shell identifier such
/// as `DEEPSEEK_API_KEY`.
const REF_PATTERN: &str = "^[A-Za-z_][A-Za-z0-9_]*$";

/// Both halves of a [`CredentialKey`] (dsh `KEY_SEGMENT_PATTERN`): a
/// lowercase hyphenated identifier; the `/` between them is what keeps a key
/// out of the reference grammar.
const KEY_SEGMENT_PATTERN: &str = "^[a-z][a-z0-9-]*$";

/// Whether a raw string matches the reference grammar without building it
/// (dsh `isCredentialRefName`).
#[must_use]
pub fn is_credential_ref_name(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether a raw string could be a [`CredentialKey`] segment (dsh
/// `isCredentialKeySegment`).
#[must_use]
pub fn is_credential_key_segment(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// One validated credential reference (dsh `CredentialRef` brand).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CredentialRef(String);

impl CredentialRef {
    /// Validates and brands a raw reference (dsh `credentialRef`).
    ///
    /// # Errors
    ///
    /// Returns the dsh verbatim refusal naming the grammar.
    pub fn new(value: &str) -> Result<Self, String> {
        if !is_credential_ref_name(value) {
            return Err(format!(
                "credential ref \"{value}\" must match {REF_PATTERN}"
            ));
        }
        Ok(Self(value.to_owned()))
    }

    /// The reference as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CredentialRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One validated `<scope>/<id>` credential record address (dsh
/// `CredentialKey` brand).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CredentialKey(String);

impl CredentialKey {
    /// Brands a scope and an id (dsh `credentialKey`).
    ///
    /// # Errors
    ///
    /// Returns the dsh verbatim refusal naming the offending segment.
    pub fn new(scope: &str, id: &str) -> Result<Self, String> {
        for segment in [scope, id] {
            if !is_credential_key_segment(segment) {
                return Err(format!(
                    "credential key segment \"{segment}\" must match {KEY_SEGMENT_PATTERN}"
                ));
            }
        }
        Ok(Self(format!("{scope}/{id}")))
    }

    /// Parses a stored joined key (dsh `parseCredentialKey`).
    ///
    /// # Errors
    ///
    /// Returns the dsh verbatim refusal when the value is not exactly two
    /// valid segments.
    pub fn parse(value: &str) -> Result<Self, String> {
        let segments: Vec<&str> = value.split('/').collect();
        if segments.len() != 2 {
            return Err(format!(
                "credential key \"{value}\" must be \"<scope>/<id>\""
            ));
        }
        Self::new(segments[0], segments[1])
    }

    /// The owning plugin's name for this key (dsh `credentialKeyScope`).
    #[must_use]
    pub fn scope(&self) -> &str {
        &self.0[..self.0.find('/').unwrap_or(0)]
    }

    /// The owning plugin's addressing unit (dsh `credentialKeyId`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.0[self.0.find('/').map_or(0, |at| at + 1)..]
    }

    /// The key as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CredentialKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The managed-store source id (dsh local provider: `file`).
pub const SOURCE_FILE: &str = "file";
/// The inherited-process-environment source id (dsh: `env`).
pub const SOURCE_ENV: &str = "env";
/// The project `.env` source id (dsh: `project-env`).
pub const SOURCE_PROJECT_ENV: &str = "project-env";
/// The home `.env` source id (dsh: `user-env`).
pub const SOURCE_USER_ENV: &str = "user-env";

/// One resolved credential value and the source layer that supplied it (dsh
/// `ResolvedCredential`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedCredential {
    /// The non-empty secret value.
    pub value: String,
    /// Source layer id (one of the `SOURCE_*` constants).
    pub source: String,
}

/// Source and writability facts for one reference, safe for configuration
/// surfaces — never the value (dsh `CredentialInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialInfo {
    /// Whether resolving the reference would currently return a value.
    pub configured: bool,
    /// Source layer currently supplying the value; absent while
    /// unconfigured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Whether the active provider can write this reference.
    pub writable: bool,
}

/// An api-key credential record (dsh `ApiKeyRecord`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyRecord {
    /// The non-empty secret value, when this credential is a key at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Provider environment values such as `AWS_PROFILE`; names are POSIX
    /// identifiers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<std::collections::BTreeMap<String, String>>,
}

/// An authorization-grant credential record (dsh `GrantRecord`); the payload
/// is opaque to the seam.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantRecord {
    /// Owner-defined JSON value; opaque to the seam and every other plugin.
    pub payload: serde_json::Value,
}

/// One durable credential record, tagged by what the seam may do with it
/// (dsh `CredentialRecord`; the `kind` tag is the serde discriminant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CredentialRecord {
    /// An api-key record.
    #[serde(rename = "api-key")]
    ApiKey(ApiKeyRecord),
    /// A grant record.
    Grant(GrantRecord),
}

impl CredentialRecord {
    /// The record's discriminant (dsh `CredentialRecord['kind']`).
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::ApiKey(_) => "api-key",
            Self::Grant(_) => "grant",
        }
    }
}

/// Presence and writability facts for one record, safe for configuration
/// UIs — never the value (dsh `CredentialRecordInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRecordInfo {
    /// Whether a record is stored.
    pub configured: bool,
    /// Discriminant of the stored record; absent while none is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Whether a modify would currently succeed.
    pub writable: bool,
}

/// One stored record's address and tag, for enumeration — never its value
/// (dsh `CredentialRecordEntry`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRecordEntry {
    /// The record's address.
    pub key: CredentialKey,
    /// Discriminant of the stored record.
    pub kind: String,
}

/// The consumer-side resolution chain (the 36f wiring).
///
/// The managed store first through the wire face; the ambient
/// environment stays the caller's fallback arm. `None` marks the absent
/// service, an unconfigured reference, or a name outside the reference
/// grammar (a non-reference reads as "not set", never as an error — dsh
/// `isCredentialRefName`'s rule).
#[must_use]
pub fn resolve_credential(
    require: impl FnOnce(&str, u32, &[u8]) -> Result<Vec<u8>, String>,
    r#ref: &str,
) -> Option<String> {
    if !is_credential_ref_name(r#ref) {
        return None;
    }
    let payload = serde_json::json!({ "ref": r#ref }).to_string();
    let reply = require(
        fr_wire::services::credentials::SERVICE_NAME,
        fr_wire::services::credentials::METHOD_RESOLVE,
        payload.as_bytes(),
    )
    .ok()?;
    let resolved: ResolvedCredential = serde_json::from_slice(&reply).ok()?;
    if resolved.value.is_empty() {
        return None;
    }
    Some(resolved.value)
}

#[cfg(test)]
mod tests {
    use super::{CredentialKey, CredentialRef, is_credential_key_segment, is_credential_ref_name};

    #[test]
    fn credential_grammar_ref_matches_posix() {
        assert!(is_credential_ref_name("DEEPSEEK_API_KEY"));
        assert!(is_credential_ref_name("_private"));
        assert!(!is_credential_ref_name("9LEAD"));
        assert!(!is_credential_ref_name("WITH-DASH"));
        assert!(!is_credential_ref_name(""));
        assert_eq!(
            CredentialRef::new("WITH-DASH"),
            Err("credential ref \"WITH-DASH\" must match ^[A-Za-z_][A-Za-z0-9_]*$".to_owned())
        );
        assert_eq!(CredentialRef::new("OK").expect("valid").as_str(), "OK");
    }

    #[test]
    fn credential_grammar_key_matches_segments() {
        assert!(is_credential_key_segment("llm-pi-ai"));
        assert!(!is_credential_key_segment("Llm"));
        assert!(!is_credential_key_segment("9l"));
        assert!(!is_credential_key_segment(""));
        let key = CredentialKey::new("llm-pi-ai", "route-1").expect("valid");
        assert_eq!(key.as_str(), "llm-pi-ai/route-1");
        assert_eq!(key.scope(), "llm-pi-ai");
        assert_eq!(key.id(), "route-1");
        assert_eq!(
            CredentialKey::parse("one"),
            Err("credential key \"one\" must be \"<scope>/<id>\"".to_owned())
        );
        CredentialKey::parse("a/b/c").expect_err("three segments refused");
        CredentialKey::parse("A/b").expect_err("uppercase segment refused");
    }

    #[test]
    fn credential_dto_record_carries_the_kind_tag() {
        let record = super::CredentialRecord::ApiKey(super::ApiKeyRecord {
            key: Some("sk-x".to_owned()),
            env: None,
        });
        let json = serde_json::to_value(&record).expect("serialize");
        assert_eq!(json["kind"], "api-key");
        assert_eq!(json["key"], "sk-x");
        let back: super::CredentialRecord = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, record);
        assert_eq!(back.kind(), "api-key");
        let grant = super::CredentialRecord::Grant(super::GrantRecord {
            payload: serde_json::json!({"token": "t"}),
        });
        let json = serde_json::to_value(&grant).expect("serialize");
        assert_eq!(json["kind"], "grant");
        assert_eq!(json["payload"]["token"], "t");
    }

    #[test]
    fn resolve_credential_chains_the_wire_face() {
        let require = |service: &str, method: u32, payload: &[u8]| {
            assert_eq!(service, fr_wire::services::credentials::SERVICE_NAME);
            assert_eq!(method, fr_wire::services::credentials::METHOD_RESOLVE);
            assert_eq!(payload, br#"{"ref":"DEEPSEEK_API_KEY"}"#);
            Ok(br#"{"value":"sk-store","source":"file"}"#.to_vec())
        };
        assert_eq!(
            super::resolve_credential(require, "DEEPSEEK_API_KEY"),
            Some("sk-store".to_owned())
        );
        // The absent service falls through to the caller's ambient arm.
        let absent = |_service: &str, _method: u32, _payload: &[u8]| Err("undeclared".to_owned());
        assert_eq!(super::resolve_credential(absent, "DEEPSEEK_API_KEY"), None);
        // A name outside the grammar never reaches the wire.
        assert_eq!(super::resolve_credential(absent, "not-a-ref"), None);
    }

    #[test]
    fn credential_dto_info_has_no_value_slot() {
        let info = super::CredentialInfo {
            configured: true,
            source: Some(super::SOURCE_FILE.to_owned()),
            writable: true,
        };
        let json = serde_json::to_value(&info).expect("serialize");
        assert_eq!(json["source"], "file");
        assert!(json.get("value").is_none());
    }
}
