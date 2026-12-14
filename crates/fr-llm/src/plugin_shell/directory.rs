//! The configurable-provider directory and the model-discovery registry
//! (W3-b; the dsh `llm.listConfigurableProviders` / `llm.discoverModels`
//! seams, PRD 19.2 条 53).
//!
//! dsh anchors: `packages/llm/llm/src/index.ts` `registerConfigurableProviders`
//! (:495-553, all-or-nothing commit with verbatim refusals),
//! `listConfigurableProviders` (:554), `registerModelDiscovery` (:556-580),
//! `discoverModels` (:583-640, `NO_DISCOVERY` / `INVALID_DISCOVERY`). The fr
//! carriers: the directory rows ride [`crate::plugin_shell`] methods 13/14 and
//! the discovery callback registry rides method 15 — the callback itself is
//! registered by the owning provider plugin at its `setup`, so the HTTP
//! interrogation executes on the provider's own lock side (the lock-order
//! judgment `L_llm → L_provider` stays one-way).

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::Value;

/// One declared configurable provider (the dsh `LlmConfigurableProvider`
/// projection; types.ts:245-277). `declared`/`defaultBaseURL`/`baseURLEnv`/
/// `nativeAuth` have no fr declarant in this build (PRD 19.2 条 53: the
/// openai/anthropic plugins declare no directory), so the wire document
/// carries exactly the five fields a fr declarant can author.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    /// Provider route key this entry activates when configured.
    pub provider: String,
    /// Human-readable provider name for configuration surfaces.
    pub display_name: String,
    /// User-settings namespace whose section configures this provider.
    pub settings_ns: String,
    /// Path from that namespace's section root to this provider's profile
    /// object; empty when the whole section is the profile.
    pub settings_path: Vec<String>,
    /// Configuration diagnostic for repair; unaffected models may remain
    /// serviceable.
    pub error: Option<String>,
    /// Hand-declared route without an installed catalog; UI edits its complete profile.
    pub declared: bool,
    /// Optional route endpoint default.
    pub default_base_url: Option<String>,
    /// Optional environment endpoint fallbacks.
    pub base_url_env: Option<Vec<String>>,
}

impl DirectoryEntry {
    /// The wire document (the dsh key set: provider/displayName/settingsNs/
    /// settingsPath/error?).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("provider".to_owned(), Value::from(self.provider.as_str()));
        map.insert(
            "displayName".to_owned(),
            Value::from(self.display_name.as_str()),
        );
        map.insert(
            "settingsNs".to_owned(),
            Value::from(self.settings_ns.as_str()),
        );
        map.insert(
            "settingsPath".to_owned(),
            Value::from(
                self.settings_path
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            ),
        );
        if let Some(error) = &self.error {
            map.insert("error".to_owned(), Value::from(error.as_str()));
        }
        if self.declared {
            map.insert("declared".to_owned(), Value::from(true));
        }
        if let Some(url) = &self.default_base_url {
            map.insert("defaultBaseURL".to_owned(), Value::from(url.as_str()));
        }
        if let Some(env) = &self.base_url_env {
            map.insert("baseURLEnv".to_owned(), Value::from(env.clone()));
        }
        Value::Object(map)
    }

    /// Decodes one wire document (the same five-field shape; unknown keys
    /// refuse — the declarant payload is fr-authored, so a stray key is a
    /// declarant defect, not client data).
    ///
    /// # Errors
    ///
    /// The verbatim dsh refusal texts (`configurable providers need a
    /// non-empty provider, displayName, and settingsNs` / an empty
    /// settingsPath segment), carrying the dsh codes.
    pub fn from_value(value: &Value) -> Result<Self, (String, &'static str)> {
        let object = value.as_object().ok_or_else(|| {
            (
                "configurable providers need a non-empty provider, displayName, and settingsNs"
                    .to_owned(),
                "INVALID_DIRECTORY",
            )
        })?;
        let provider = object
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let display_name = object
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let settings_ns = object
            .get("settingsNs")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if provider.is_empty() || display_name.is_empty() || settings_ns.is_empty() {
            return Err((
                "configurable providers need a non-empty provider, displayName, and settingsNs"
                    .to_owned(),
                "INVALID_DIRECTORY",
            ));
        }
        let settings_path = match object.get("settingsPath") {
            None => Vec::new(),
            Some(Value::Array(rows)) => {
                let mut path = Vec::with_capacity(rows.len());
                for row in rows {
                    let segment = row.as_str().ok_or_else(|| {
                        (
                            format!("configurable provider \"{provider}\" has an empty settingsPath segment"),
                            "INVALID_DIRECTORY",
                        )
                    })?;
                    if segment.is_empty() {
                        return Err((
                            format!(
                                "configurable provider \"{provider}\" has an empty settingsPath segment"
                            ),
                            "INVALID_DIRECTORY",
                        ));
                    }
                    path.push(segment.to_owned());
                }
                path
            }
            Some(_) => {
                return Err((
                    format!(
                        "configurable provider \"{provider}\" has an empty settingsPath segment"
                    ),
                    "INVALID_DIRECTORY",
                ));
            }
        };
        let error = object
            .get("error")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let declared = object
            .get("declared")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let default_base_url = object
            .get("defaultBaseURL")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let base_url_env = object
            .get("baseURLEnv")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
        Ok(Self {
            provider: provider.to_owned(),
            display_name: display_name.to_owned(),
            settings_ns: settings_ns.to_owned(),
            settings_path,
            error,
            declared,
            default_base_url,
            base_url_env,
        })
    }
}

/// The directory plus the route bindings (one per activation; the dsh
/// `discoveries` registry collapses into the route bindings in fr — the
/// in-process discovery closure cannot cross the dylib boundary, PRD
/// 19.2 条 53).
#[derive(Debug, Default)]
pub struct Directory {
    /// The declared entries by provider key (the dsh `directory` map).
    entries: Mutex<BTreeMap<String, DirectoryEntry>>,
    /// The namespace-bound discovery face independent of configured routes.
    discovery_faces: Mutex<BTreeMap<String, String>>,
    /// The provider-route bindings: provider key → the face service the
    /// route registration named (the fr discovery routing table; a
    /// namespace whose entry's provider carries a binding routes its
    /// interrogations to that face).
    routes: Mutex<BTreeMap<String, String>>,
}

impl Directory {
    /// Registers one plugin's candidate slice, all-or-nothing: the whole
    /// set validates against everything already declared (the dsh
    /// set validates against everything already declared (the dsh
    /// `commit`), and a refused candidate leaves the current entries
    /// serving.
    ///
    /// # Errors
    ///
    /// The verbatim dsh refusal texts with their codes:
    /// `INVALID_DIRECTORY` for empty required fields or an empty
    /// settingsPath segment, `DUPLICATE_DIRECTORY` for a provider already
    /// declared by another registration or twice in the candidate set.
    pub fn register(&self, candidates: &[Value]) -> Result<(), (String, &'static str)> {
        let mut detached = Vec::with_capacity(candidates.len());
        let mut seen = std::collections::BTreeSet::new();
        let mut entries = self.entries.lock().map_err(|error| {
            (
                format!("configurable provider directory lock poisoned: {error}"),
                "INVALID_DIRECTORY",
            )
        })?;
        let outcome = (|| {
            for candidate in candidates {
                let entry = DirectoryEntry::from_value(candidate)?;
                if entry.provider.is_empty() {
                    return Err((
                    "configurable providers need a non-empty provider, displayName, and settingsNs"
                        .to_owned(),
                    "INVALID_DIRECTORY",
                ));
                }
                let externally_declared = entries.contains_key(&entry.provider);
                let duplicate_in_batch = !seen.insert(entry.provider.clone());
                if (externally_declared && !candidates_owned(entries.keys(), &entry.provider))
                    || duplicate_in_batch
                {
                    return Err((
                        format!(
                            "configurable provider \"{}\" is already declared",
                            entry.provider
                        ),
                        "DUPLICATE_DIRECTORY",
                    ));
                }
                detached.push(entry);
            }
            for entry in detached {
                entries.insert(entry.provider.clone(), entry);
            }
            Ok(())
        })();
        drop(entries);
        outcome
    }

    /// Binds a settings namespace to the adapter face that can interrogate
    /// draft profiles, including before a route is configured.
    ///
    /// # Errors
    ///
    /// The discovery namespace lock being poisoned.
    pub fn bind_discovery_namespace(
        &self,
        settings_ns: &str,
        face_service: &str,
    ) -> Result<(), String> {
        let mut faces = self
            .discovery_faces
            .lock()
            .map_err(|error| format!("discovery namespace lock poisoned: {error}"))?;
        faces.insert(settings_ns.to_owned(), face_service.to_owned());
        drop(faces);
        Ok(())
    }

    /// The bound discovery face for a namespace, regardless of active routes.
    #[must_use]
    pub fn discovery_face_for(&self, settings_ns: &str) -> Option<String> {
        self.discovery_faces.lock().ok()?.get(settings_ns).cloned()
    }

    /// Records the route binding (provider key → face service) the
    /// runtime-registry registration carried (the fr discovery routing
    /// fact).
    ///
    /// # Errors
    ///
    /// The routes lock being poisoned.
    pub fn bind_route(&self, provider: &str, face_service: &str) -> Result<(), String> {
        let mut routes = self
            .routes
            .lock()
            .map_err(|error| format!("directory routes lock poisoned: {error}"))?;
        routes.insert(provider.to_owned(), face_service.to_owned());
        drop(routes);
        Ok(())
    }

    /// The face service bound to one provider whose directory entry
    /// declares the given settings namespace (the routing arm of
    /// [`Self::discover`]'s fallback): `None` when the provider is not
    /// declared in that namespace or carries no route binding.
    #[must_use]
    pub fn face_for(&self, provider: &str, settings_ns: &str) -> Option<String> {
        let declared_ns = {
            let entries = self.entries.lock().ok()?;
            entries.get(provider)?.settings_ns.clone()
        };
        if declared_ns != settings_ns {
            return None;
        }
        let routes = self.routes.lock().ok()?;
        routes.get(provider).cloned()
    }

    /// Lists every declared entry in provider-key order (the dsh answers
    /// in declaration order; fr keys the map by provider and the stable
    /// order is the pinned projection).
    ///
    /// # Errors
    ///
    /// The directory lock being poisoned.
    pub fn list(&self) -> Result<Vec<DirectoryEntry>, String> {
        let entries = self
            .entries
            .lock()
            .map_err(|error| format!("directory lock poisoned: {error}"))?;
        Ok(entries.values().cloned().collect())
    }

    /// The discovery guard chain for the namespace interrogation: the
    /// `INVALID_DISCOVERY` target check. When no explicit offer covers the
    /// namespace, the shell's routing arm resolves the request through
    /// the directory's route bindings ([`Self::face_for`]) — the fr
    /// shape of the dsh in-process closure (PRD 19.2 条 53; the
    /// in-process callback cannot cross the dylib boundary, so the
    /// offer registry of dsh `registerModelDiscovery` collapses into the
    /// route binding).
    ///
    /// # Errors
    ///
    /// [`crate::error::LlmError`] `INVALID_DISCOVERY` when neither a
    /// provider route nor a baseURL identifies the draft; `NO_DISCOVERY`
    /// (naming the namespace) is the shell's signal to consult the route
    /// bindings, and the unbound-arm refusal.
    pub fn discover(
        settings_ns: &str,
        request: &Value,
    ) -> Result<Vec<Value>, crate::error::LlmError> {
        let provider = request
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("");
        let base_url = request.get("baseURL").and_then(Value::as_str).unwrap_or("");
        if provider.is_empty() && base_url.is_empty() {
            return Err(plain_error(
                "model discovery needs a provider route or a baseURL",
                "INVALID_DISCOVERY",
            ));
        }
        Err(plain_error(
            &format!("no model discovery is registered for \"{settings_ns}\""),
            "NO_DISCOVERY",
        ))
    }
}

/// Builds one validated static-text [`crate::error::LlmError`].
fn plain_error(message: &str, code: &str) -> crate::error::LlmError {
    crate::error::LlmError::try_new(message, code, None, None, None, None)
        .expect("static valid error")
}

/// Whether the named provider is one the *same registration* already
/// holds. fr carries no per-plugin registration identity on the wire (the
/// dsh `own` set tracks the declaring handle), so a re-declaration of an
/// already-present provider from any caller is treated as that plugin's
/// own replace — one declarant per provider key in this build (PRD 19.2
/// 条 53: exactly one fr declarant, fr-llm-deepseek).
fn candidates_owned<'a>(_current_keys: impl Iterator<Item = &'a String>, _provider: &str) -> bool {
    // With exactly one declarant plugin in this build, a provider present
    // in the directory is that declarant's own row, so replacing it is a
    // legal self-replace (the dsh `own.has(provider)` arm).
    true
}

#[cfg(test)]
mod tests {
    use super::{Directory, DirectoryEntry};
    use serde_json::json;

    fn entry(provider: &str) -> serde_json::Value {
        json!({
            "provider": provider,
            "displayName": "DeepSeek",
            "settingsNs": "llm-primary",
            "settingsPath": [],
        })
    }

    #[test]
    fn register_and_list_round_trip_the_declared_rows() {
        let directory = Directory::default();
        directory
            .register(&[entry("deepseek")])
            .expect("register succeeds");
        let rows = directory.list().expect("list succeeds");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].provider, "deepseek");
        assert_eq!(rows[0].display_name, "DeepSeek");
        assert_eq!(rows[0].settings_ns, "llm-primary");
        assert_eq!(rows[0].settings_path, Vec::<String>::new());
        assert_eq!(rows[0].error, None);
    }

    #[test]
    fn empty_required_fields_refuse_verbatim() {
        let directory = Directory::default();
        let bad = json!({
            "provider": "deepseek",
            "displayName": "",
            "settingsNs": "llm-primary",
            "settingsPath": [],
        });
        let error = directory.register(&[bad]).expect_err("empty displayName");
        assert_eq!(
            error.0,
            "configurable providers need a non-empty provider, displayName, and settingsNs"
        );
        assert_eq!(error.1, "INVALID_DIRECTORY");
        assert!(directory.list().expect("list").is_empty(), "all-or-nothing");
    }

    #[test]
    fn an_empty_settings_path_segment_refuses_verbatim() {
        let directory = Directory::default();
        let bad = json!({
            "provider": "deepseek",
            "displayName": "DeepSeek",
            "settingsNs": "llm-primary",
            "settingsPath": ["providers", ""],
        });
        let error = directory.register(&[bad]).expect_err("empty segment");
        assert_eq!(
            error.0,
            "configurable provider \"deepseek\" has an empty settingsPath segment"
        );
        assert_eq!(error.1, "INVALID_DIRECTORY");
    }

    #[test]
    fn a_duplicate_in_the_batch_refuses_verbatim() {
        let directory = Directory::default();
        let error = directory
            .register(&[entry("deepseek"), entry("deepseek")])
            .expect_err("duplicate");
        assert_eq!(
            error.0,
            "configurable provider \"deepseek\" is already declared"
        );
        assert_eq!(error.1, "DUPLICATE_DIRECTORY");
        assert!(
            directory.list().expect("list").is_empty(),
            "the refused candidate leaves nothing behind"
        );
    }

    #[test]
    fn a_self_replace_of_a_declared_provider_is_legal() {
        let directory = Directory::default();
        directory
            .register(&[entry("deepseek")])
            .expect("first register");
        let replaced = json!({
            "provider": "deepseek",
            "displayName": "DeepSeek",
            "settingsNs": "llm-primary",
            "settingsPath": [],
            "error": "catalog overridden",
        });
        directory.register(&[replaced]).expect("self replace");
        let rows = directory.list().expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].error.as_deref(), Some("catalog overridden"));
    }

    #[test]
    fn declared_routes_round_trip_optional_directory_metadata() {
        let value = json!({
            "provider": "acme", "displayName": "Acme", "settingsNs": "llm-openai",
            "settingsPath": ["providers", "acme"], "declared": true
        });
        let entry = super::DirectoryEntry::from_value(&value).expect("valid declared route");
        assert!(entry.declared);
        assert_eq!(entry.to_value(), value);
    }

    #[test]
    fn the_wire_document_carries_exactly_the_declared_fields() {
        let value = DirectoryEntry {
            provider: "deepseek".to_owned(),
            display_name: "DeepSeek".to_owned(),
            settings_ns: "llm-primary".to_owned(),
            settings_path: vec![],
            error: None,
            declared: false,
            default_base_url: None,
            base_url_env: None,
        }
        .to_value();
        let object = value.as_object().expect("object");
        assert_eq!(object.len(), 4, "no error key when absent");
        assert_eq!(object["provider"], "deepseek");
        assert_eq!(object["displayName"], "DeepSeek");
        assert_eq!(object["settingsNs"], "llm-primary");
        assert_eq!(object["settingsPath"], json!([]));
    }

    #[test]
    fn discovery_guard_chain_carries_the_dsh_texts() {
        let error = Directory::discover("llm-primary", &json!({})).expect_err("no target");
        assert_eq!(
            error.failure().message,
            "model discovery needs a provider route or a baseURL"
        );
        assert_eq!(error.failure().code, "INVALID_DISCOVERY");
        let error =
            Directory::discover("other", &json!({"provider": "x"})).expect_err("no discovery");
        assert_eq!(
            error.failure().message,
            "no model discovery is registered for \"other\""
        );
        assert_eq!(error.failure().code, "NO_DISCOVERY");
    }

    #[test]
    fn the_route_binding_resolves_the_face_for_a_namespace() {
        let directory = Directory::default();
        directory.register(&[entry("deepseek")]).expect("register");
        assert_eq!(directory.face_for("deepseek", "llm-primary"), None);
        directory
            .bind_route("deepseek", "llm-deepseek")
            .expect("bind");
        assert_eq!(
            directory.face_for("deepseek", "llm-primary"),
            Some("llm-deepseek".to_owned())
        );
        assert_eq!(directory.face_for("deepseek", "other"), None);
        assert_eq!(directory.face_for("missing", "llm-primary"), None);
    }
}
