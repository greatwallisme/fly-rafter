//! The `fr-acp` row configuration (the dsh `AcpConfig`): the deployment
//! provider/model selection used for ACP-created agents plus the
//! `session/list` page size (default 100).
//!
//! The entry row's config is baked by the host into the boot facts
//! document under `entryConfig` (the assembly preserves the declared row
//! config there while it injects `app`/`model`), so the parser reads that
//! section when present and treats a bare config document as the row
//! config itself.

use serde_json::Value;

/// The default `session/list` page size (dsh
/// `DEFAULT_SESSION_LIST_PAGE_SIZE`).
pub const DEFAULT_SESSION_LIST_PAGE_SIZE: u64 = 100;

/// The ACP row configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Provider route for created agents.
    pub provider: Option<String>,
    /// Model name for created agents.
    pub model: Option<String>,
    /// Maximum summaries returned by one `session/list` page.
    pub session_list_page_size: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            session_list_page_size: DEFAULT_SESSION_LIST_PAGE_SIZE,
        }
    }
}

/// The row-config section of one setup document.
///
/// The host bakes the boot facts (`app`/`model`) into the entry row
/// config and preserves the declared row config under `entryConfig`; a
/// bare config document (a direct patch row, a unit test) carries no
/// `app` key and is used as-is.
#[must_use]
pub fn row_section(document: &Value) -> Value {
    if document.get("app").is_some() {
        document
            .get("entryConfig")
            .filter(|section| !section.is_null())
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}))
    } else {
        document.clone()
    }
}

impl Config {
    /// Parses the row configuration out of the setup document (the facts
    /// document's `entryConfig` section, or a bare config document).
    ///
    /// # Errors
    ///
    /// Returns the field refusal for a non-string provider/model or an
    /// unsafe page size.
    pub fn parse(document: &Value) -> Result<Self, String> {
        let section = row_section(document);
        let section = &section;
        let text = |key: &str| -> Result<Option<String>, String> {
            match section.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(value)) => Ok(Some(value.clone())),
                Some(_) => Err(format!("fr-acp {key} must be a string")),
            }
        };
        let session_list_page_size = match section.get("session-list-page-size") {
            None | Some(Value::Null) => DEFAULT_SESSION_LIST_PAGE_SIZE,
            Some(value) => match value.as_u64() {
                Some(size) if size >= 1 => size,
                Some(_) | None => {
                    return Err(
                        "fr-acp session-list-page-size must be a positive safe integer".to_owned(),
                    );
                }
            },
        };
        Ok(Self {
            provider: text("provider")?,
            model: text("model")?,
            session_list_page_size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, DEFAULT_SESSION_LIST_PAGE_SIZE};
    use serde_json::json;

    #[test]
    fn bare_document_parses_with_defaults() {
        let config = Config::parse(&json!({})).expect("empty config");
        assert_eq!(config, Config::default());
        assert_eq!(config.session_list_page_size, 100);
        assert_eq!(DEFAULT_SESSION_LIST_PAGE_SIZE, 100);
    }

    #[test]
    fn entry_config_section_wins_over_the_facts_envelope() {
        let facts = json!({
            "app": { "argv": [] },
            "model": { "provider": "ignored", "model": "ignored" },
            "entryConfig": {
                "provider": "deepseek-official",
                "model": "deepseek-flash",
                "session-list-page-size": 7
            }
        });
        let config = Config::parse(&facts).expect("facts config");
        assert_eq!(config.provider.as_deref(), Some("deepseek-official"));
        assert_eq!(config.model.as_deref(), Some("deepseek-flash"));
        assert_eq!(config.session_list_page_size, 7);
    }

    #[test]
    fn page_size_must_be_a_positive_integer() {
        for bad in [json!(0), json!(-1), json!(1.5), json!("10")] {
            let error = Config::parse(&json!({ "session-list-page-size": bad }))
                .expect_err("refused page size");
            assert!(error.contains("positive safe integer"), "{error}");
        }
    }

    #[test]
    fn provider_and_model_must_be_strings() {
        let error = Config::parse(&json!({ "provider": 5 })).expect_err("refused provider type");
        assert!(error.contains("provider must be a string"), "{error}");
    }
}
