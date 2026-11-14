//! The `.credentials.yaml` document face (dsh `credentials-local/src/index.ts`
//! 1:1).
//!
//! The version-1 layout's parse rules with dsh-verbatim refusals, the
//! owner-only permission gate, and the comment-preserving edit renderers.
//! The read path parses through `serde_yaml_ng` (error text is sanitized —
//! a diagnostic never quotes a source line, because in this document a line
//! is a secret); the edit path renders through `yaml-edit` (the `yaml` npm
//! Document model's Rust counterpart, so comments and the formatting of
//! every untouched entry survive).

use std::collections::BTreeMap;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use fr_credentials::{CredentialKey, CredentialRecord, CredentialRef};

/// Basename of the credentials document inside the harness home (dsh
/// `CREDENTIALS_FILENAME`).
pub const CREDENTIALS_FILENAME: &str = ".credentials.yaml";

/// The document layout this build reads and writes (dsh `DOCUMENT_VERSION`).
pub const DOCUMENT_VERSION: u32 = 1;

/// One parsed credentials document (dsh `CredentialsDocument`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialsDocument {
    /// Reference entries, keyed by reference.
    pub refs: BTreeMap<String, String>,
    /// Stored records, keyed by credential key.
    pub records: BTreeMap<String, CredentialRecord>,
    /// Top-level keys this build does not read; they stay on disk and
    /// resolve nothing.
    pub ignored_keys: Vec<String>,
}

/// Permission bits outside the owner; a credentials document must have none
/// of them (dsh `GROUP_OTHER_BITS`).
const GROUP_OTHER_BITS: u32 = 0o077;

/// Rejects a credentials document other OS users can read, before its
/// contents are read at all (dsh `assertOwnerOnly`).
///
/// POSIX only: Windows has no mode to inspect, so the check is skipped
/// rather than faked.
///
/// # Errors
///
/// Returns the dsh-verbatim refusal naming the mode and the chmod remedy,
/// or the underlying stat failure for a non-absent path.
pub fn assert_owner_only(filename: &Path) -> Result<(), String> {
    let metadata = match std::fs::metadata(filename) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "credentials-local: {}: {error}",
                filename.display()
            ));
        }
    };
    // POSIX only: Windows has no mode to inspect — its ACLs are not
    // expressible here — so the check is skipped rather than faked (the
    // dsh win32 arm).
    #[cfg(unix)]
    {
        let mode = metadata.permissions().mode();
        let offending = mode & GROUP_OTHER_BITS;
        if offending != 0 {
            return Err(format!(
                "credentials-local: {} is readable beyond its owner (mode {:o}); run \"chmod 600 {}\" before starting again",
                filename.display(),
                mode & 0o777,
                filename.display()
            ));
        }
    }
    Ok(())
}

/// Whether a filesystem error means absence; every non-ENOENT failure must
/// surface (dsh `isENOENT`).
#[must_use]
pub fn is_enoent(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

/// Describes one YAML parse failure without quoting the source (dsh
/// `describeYamlError`'s rule: only the code and position leave this
/// function — the parser's own message embeds the offending line, which
/// here holds a secret).
fn describe_yaml_error(error: &serde_yaml_ng::Error) -> String {
    error.location().map_or_else(
        || "invalid YAML".to_owned(),
        |location| {
            format!(
                "invalid YAML at line {}, column {}",
                location.line(),
                location.column()
            )
        },
    )
}

/// Parses one credentials document (dsh `parseCredentialsDocument`, all
/// refusal texts verbatim).
///
/// Everything inside `refs` and `records` is rejected rather than skipped;
/// an unknown top-level key lands in `ignored_keys`; an empty document is
/// the empty store and needs no version.
///
/// # Errors
///
/// Returns the dsh-verbatim refusal (invalid YAML, non-mapping root,
/// pre-release flat layout, wrong version, or a bad entry).
pub fn parse_document(text: &str, filename: &Path) -> Result<CredentialsDocument, String> {
    let value: serde_json::Value = serde_yaml_ng::from_str(text).map_err(|error| {
        format!(
            "credentials-local: invalid document at {}: {}",
            filename.display(),
            describe_yaml_error(&error)
        )
    })?;
    // An empty (or comment-only) document parses as null: the empty store,
    // no version needed (dsh `document.toJS() ?? {}`).
    if value.is_null() {
        return Ok(CredentialsDocument {
            refs: BTreeMap::new(),
            records: BTreeMap::new(),
            ignored_keys: Vec::new(),
        });
    }
    let root = value.as_object().ok_or_else(|| {
        format!(
            "credentials-local: {} must be a mapping",
            filename.display()
        )
    })?;
    if root.is_empty() {
        return Ok(CredentialsDocument {
            refs: BTreeMap::new(),
            records: BTreeMap::new(),
            ignored_keys: Vec::new(),
        });
    }
    let Some(version) = root.get("version") else {
        let count = root.len();
        return Err(format!(
            "credentials-local: {} uses the pre-release flat layout. Add `version: {DOCUMENT_VERSION}` and nest the existing {count} {} under `refs:`. No values need to change.",
            filename.display(),
            if count == 1 { "entry" } else { "entries" }
        ));
    };
    if version.as_u64() != Some(u64::from(DOCUMENT_VERSION)) {
        return Err(format!(
            "credentials-local: {} declares version {}; this build reads version {DOCUMENT_VERSION}",
            filename.display(),
            serde_json::to_string(version).unwrap_or_default()
        ));
    }
    let refs = parse_refs(root.get("refs"), filename)?;
    let records = parse_records(root.get("records"), filename)?;
    let ignored_keys = root
        .keys()
        .filter(|key| {
            key.as_str() != "version" && key.as_str() != "refs" && key.as_str() != "records"
        })
        .cloned()
        .collect();
    Ok(CredentialsDocument {
        refs,
        records,
        ignored_keys,
    })
}

/// One section of the document as a plain mapping; absent and null both
/// mean empty (dsh `asSection`).
fn as_section<'a>(
    section: Option<&'a serde_json::Value>,
    name: &str,
    filename: &Path,
) -> Result<Option<&'a serde_json::Map<String, serde_json::Value>>, String> {
    match section {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(format!(
            "credentials-local: \"{name}\" in {} must be a mapping",
            filename.display()
        )),
    }
}

/// Admits a `refs` section: POSIX-identifier keys over non-empty string
/// values (dsh `parseRefs`).
fn parse_refs(
    section: Option<&serde_json::Value>,
    filename: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let mut entries = BTreeMap::new();
    for (key, value) in as_section(section, "refs", filename)?.into_iter().flatten() {
        CredentialRef::new(key).map_err(|error| format!("credentials-local: {error}"))?;
        let Some(text) = value.as_str() else {
            return Err(format!(
                "credentials-local: the value for \"{key}\" in {} must be a string",
                filename.display()
            ));
        };
        if text.is_empty() {
            return Err(format!(
                "credentials-local: the value for \"{key}\" in {} is empty; remove the key instead",
                filename.display()
            ));
        }
        entries.insert(key.clone(), text.to_owned());
    }
    Ok(entries)
}

/// Admits a `records` section: `<scope>/<id>` keys over tagged record
/// mappings (dsh `parseRecords`).
fn parse_records(
    section: Option<&serde_json::Value>,
    filename: &Path,
) -> Result<BTreeMap<String, CredentialRecord>, String> {
    let mut entries = BTreeMap::new();
    for (key, value) in as_section(section, "records", filename)?
        .into_iter()
        .flatten()
    {
        CredentialKey::parse(key).map_err(|error| format!("credentials-local: {error}"))?;
        let record: CredentialRecord = serde_json::from_value(value.clone()).map_err(|_error| {
            format!(
                "credentials-local: record \"{key}\" in {} is not a well-formed api-key or grant record",
                filename.display()
            )
        })?;
        validate_record(key, &record, filename)?;
        entries.insert(key.clone(), record);
    }
    Ok(entries)
}

/// Re-applies the record field rules the dsh reader enforces (unknown
/// fields, empty key/env values) so a hand-written document fails at boot,
/// not on first use (dsh `parseRecord`/`assertStorableApiKey`).
fn validate_record(key: &str, record: &CredentialRecord, filename: &Path) -> Result<(), String> {
    match record {
        CredentialRecord::ApiKey(api_key) => {
            if api_key.key.as_deref() == Some("") {
                return Err(format!(
                    "credentials-local: record \"{key}\" in {} has a non-string or empty key",
                    filename.display()
                ));
            }
            if let Some(env) = &api_key.env {
                for (name, value) in env {
                    CredentialRef::new(name)
                        .map_err(|error| format!("credentials-local: {error}"))?;
                    if value.is_empty() {
                        return Err(format!(
                            "credentials-local: record \"{key}\" env \"{name}\" in {} must be a non-empty string",
                            filename.display()
                        ));
                    }
                }
            }
            Ok(())
        }
        CredentialRecord::Grant(_) => Ok(()),
    }
}

/// The comment-preserving mutable tree one edit renders from (dsh
/// `mutableDocument`): an absent document starts a fresh one; the version
/// stamp is (re)written on every edit.
fn mutable_document(text: Option<&str>) -> yaml_edit::Document {
    let document = text.map_or_else(yaml_edit::Document::new_mapping, |text| {
        yaml_edit::Document::from_str_relaxed(text).0
    });
    if let Some(root) = document.as_mapping() {
        root.set("version", DOCUMENT_VERSION);
    }
    document
}

/// Renders the next document text with one reference set or deleted (dsh
/// `renderRef`).
///
/// # Errors
///
/// Returns the refusal when the current text is not a mapping document.
pub fn render_ref(text: Option<&str>, r#ref: &str, value: Option<&str>) -> Result<String, String> {
    let document = mutable_document(text);
    let root = document
        .as_mapping()
        .ok_or_else(|| "credentials-local: the document root is not a mapping".to_owned())?;
    match value {
        Some(value) => {
            if !root.modify_mapping("refs", |refs| refs.set(r#ref, value)) {
                let mut section = BTreeMap::new();
                section.insert(r#ref.to_owned(), yaml_edit::YamlValue::from(value));
                root.set("refs", section);
            }
        }
        None => {
            root.modify_mapping("refs", |refs| {
                refs.remove(r#ref);
            });
        }
    }
    Ok(document.to_string())
}

/// Converts an admitted JSON value into the yaml-edit node tree (records
/// are machine-written, so no formatting inside one needs preserving).
fn json_to_yaml(value: &serde_json::Value) -> yaml_edit::YamlValue {
    match value {
        serde_json::Value::Null => yaml_edit::YamlValue::Scalar(yaml_edit::ScalarValue::null()),
        serde_json::Value::Bool(value) => yaml_edit::YamlValue::from(*value),
        serde_json::Value::Number(value) => value.as_i64().map_or_else(
            || yaml_edit::YamlValue::from(value.as_f64().unwrap_or_default()),
            yaml_edit::YamlValue::from,
        ),
        serde_json::Value::String(value) => yaml_edit::YamlValue::from(value.as_str()),
        serde_json::Value::Array(values) => {
            yaml_edit::YamlValue::Sequence(values.iter().map(json_to_yaml).collect())
        }
        serde_json::Value::Object(values) => yaml_edit::YamlValue::Mapping(
            values
                .iter()
                .map(|(key, value)| (key.clone(), json_to_yaml(value)))
                .collect(),
        ),
    }
}

/// Renders the next document text with one record written or deleted (dsh
/// `renderRecord`).
///
/// The record node is replaced wholesale (records are machine-written, so
/// there is no hand formatting inside one to preserve).
///
/// # Errors
///
/// Returns the refusal when the current text is not a mapping document or
/// the record fails to serialize.
pub fn render_record(
    text: Option<&str>,
    key: &str,
    record: Option<&CredentialRecord>,
) -> Result<String, String> {
    let document = mutable_document(text);
    let root = document
        .as_mapping()
        .ok_or_else(|| "credentials-local: the document root is not a mapping".to_owned())?;
    match record {
        Some(record) => {
            let value = serde_json::to_value(record)
                .map_err(|error| format!("credentials-local: record encode failed: {error}"))?;
            let node = json_to_yaml(&value);
            if !root.modify_mapping("records", |records| {
                records.set(key, node.clone());
            }) {
                let mut section = BTreeMap::new();
                section.insert(key.to_owned(), node);
                root.set("records", section);
            }
        }
        None => {
            root.modify_mapping("records", |records| {
                records.remove(key);
            });
        }
    }
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        CredentialsDocument, assert_owner_only, parse_document, render_record, render_ref,
    };
    use fr_credentials::{ApiKeyRecord, CredentialRecord};
    use std::collections::BTreeMap;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    const FILE: &str = "/home/u/.fly-rafter/.credentials.yaml";

    #[test]
    fn document_parse_admits_a_versioned_document() {
        let text = "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-1\nrecords:\n  llm-pi/route:\n    kind: api-key\n    key: sk-2\n";
        let document = parse_document(text, Path::new(FILE)).expect("valid document");
        assert_eq!(document.refs["DEEPSEEK_API_KEY"], "sk-1");
        assert_eq!(document.records.len(), 1);
        assert_eq!(document.ignored_keys, [] as [String; 0]);
    }

    #[test]
    fn document_parse_collects_ignored_keys() {
        let text = "version: 1\nrefs:\n  A: x\nforeign: true\n";
        let document = parse_document(text, Path::new(FILE)).expect("valid document");
        assert_eq!(document.ignored_keys, vec!["foreign".to_owned()]);
    }

    #[test]
    fn document_parse_rejects_pre_release_verbatim() {
        let error = parse_document("A: x\n", Path::new(FILE)).expect_err("flat layout refused");
        assert!(
            error.contains("uses the pre-release flat layout. Add `version: 1`"),
            "{error}"
        );
    }

    #[test]
    fn document_parse_rejects_wrong_version_verbatim() {
        let error = parse_document("version: 2\n", Path::new(FILE)).expect_err("version refused");
        assert!(
            error.contains("declares version 2; this build reads version 1"),
            "{error}"
        );
    }

    #[test]
    fn document_parse_rejects_bad_entries_verbatim() {
        let cases = [
            ("version: 1\nrefs:\n  9BAD: x\n", "credential ref"),
            ("version: 1\nrefs:\n  GOOD: 3\n", "must be a string"),
            (
                "version: 1\nrefs:\n  GOOD: \"\"\n",
                "is empty; remove the key instead",
            ),
            ("version: 1\nrecords:\n  bad: {}\n", "credential key"),
            (
                "version: 1\nrecords:\n  s/i:\n    kind: api-key\n    key: \"\"\n",
                "empty key",
            ),
            (
                "version: 1\nrecords:\n  s/i:\n    kind: grant\n",
                "well-formed",
            ),
            ("version: 1\nrefs: []\n", "\"refs\""),
        ];
        for (text, needle) in cases {
            let error =
                parse_document(text, Path::new(FILE)).expect_err(&format!("refusal for {needle}"));
            assert!(error.contains(needle), "{needle} missing in {error}");
        }
    }

    #[test]
    fn document_parse_error_hides_the_source_line() {
        let error = parse_document("version: 1\nrefs: [unclosed\n", Path::new(FILE))
            .expect_err("invalid yaml refused");
        assert!(error.contains("invalid document"), "{error}");
        assert!(
            !error.contains("unclosed"),
            "the source line leaked: {error}"
        );
    }

    #[test]
    fn document_parse_admits_empty_document() {
        let document = parse_document("", Path::new(FILE)).expect("empty store");
        assert_eq!(
            document,
            CredentialsDocument {
                refs: BTreeMap::default(),
                records: BTreeMap::default(),
                ignored_keys: Vec::new()
            }
        );
    }

    #[test]
    fn permission_gate_rejects_group_readable_files() {
        let dir = std::env::temp_dir().join(format!("fr-cred-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join(".credentials.yaml");
        std::fs::write(&file, "version: 1\n").expect("write");
        let mut perms = std::fs::metadata(&file).expect("metadata").permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&file, perms).expect("chmod");
        let error = assert_owner_only(&file).expect_err("group-readable refused");
        assert!(error.contains("chmod 600"), "{error}");
        let mut perms = std::fs::metadata(&file).expect("metadata").permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(&file, perms).expect("chmod");
        assert_owner_only(&file).expect("owner-only admitted");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn render_ref_preserves_comments_and_foreign_keys() {
        let text = "# my credentials\nversion: 1\nrefs:\n  # the main key\n  A: x\nforeign: keep\n";
        let rendered = render_ref(Some(text), "B", Some("y")).expect("render");
        assert!(rendered.contains("# my credentials"), "{rendered}");
        assert!(rendered.contains("# the main key"), "{rendered}");
        assert!(rendered.contains("foreign: keep"), "{rendered}");
        assert!(rendered.contains("B: y"), "{rendered}");
        let reparsed = parse_document(&rendered, Path::new(FILE)).expect("round trip");
        assert_eq!(reparsed.refs["A"], "x");
        assert_eq!(reparsed.refs["B"], "y");
        assert_eq!(reparsed.ignored_keys, vec!["foreign".to_owned()]);
    }

    #[test]
    fn render_ref_delete_removes_only_the_entry() {
        let text = "version: 1\nrefs:\n  A: x\n  B: y\n";
        let rendered = render_ref(Some(text), "A", None).expect("render");
        let reparsed = parse_document(&rendered, Path::new(FILE)).expect("round trip");
        assert!(!reparsed.refs.contains_key("A"));
        assert_eq!(reparsed.refs["B"], "y");
    }

    #[test]
    fn render_record_replaces_wholesale() {
        let text = "version: 1\nrefs:\n  A: x\n";
        let record = CredentialRecord::ApiKey(ApiKeyRecord {
            key: Some("sk-9".to_owned()),
            env: None,
        });
        let rendered = render_record(Some(text), "llm-pi/route", Some(&record)).expect("render");
        let reparsed = parse_document(&rendered, Path::new(FILE)).expect("round trip");
        assert_eq!(reparsed.records["llm-pi/route"], record);
        assert_eq!(reparsed.refs["A"], "x");
        let deleted = render_record(Some(&rendered), "llm-pi/route", None).expect("render");
        let reparsed = parse_document(&deleted, Path::new(FILE)).expect("round trip");
        assert!(reparsed.records.is_empty());
    }

    #[test]
    fn render_stamps_version_on_a_fresh_document() {
        let rendered = render_ref(None, "A", Some("x")).expect("render");
        let reparsed = parse_document(&rendered, Path::new(FILE)).expect("round trip");
        assert_eq!(reparsed.refs["A"], "x");
    }
}
