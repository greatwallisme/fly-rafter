// Rust guideline compliant 2026-11-14
//! The provider registry (dsh `Lsp` service state).
//!
//! Id and extension reservations are published and released together per
//! provider, validation runs before any mutation, and selection routes by
//! the path's final extension only.

use std::collections::HashMap;

use serde_json::Map;

/// A provider registration was refused (dsh `LspError` codes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspFailure {
    /// The stable routing code (`LSP_INVALID_PROVIDER` / `LSP_CONFLICT`).
    pub code: &'static str,
    /// The dsh message text.
    pub message: String,
}

impl LspFailure {
    const fn invalid(message: String) -> Self {
        Self {
            code: "LSP_INVALID_PROVIDER",
            message,
        }
    }

    const fn conflict(message: String) -> Self {
        Self {
            code: "LSP_CONFLICT",
            message,
        }
    }
}

/// One selection route: the provider id to call, the provider's own service
/// face, and the language id injected into every query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// The registered provider id.
    pub provider: String,
    /// The provider plugin's own service name (the registry calls it).
    pub service: String,
    /// The LSP language id for the matched extension.
    pub language_id: String,
}

/// One provider's reserved extensions (lowercase, leading dot).
#[derive(Debug, Clone)]
struct ProviderRecord {
    extensions: Vec<String>,
}

/// The registry state: providers keyed by id, routes keyed by extension,
/// and each activation owner's provider ids.
#[derive(Debug, Default)]
pub struct LspRegistry {
    providers: HashMap<String, ProviderRecord>,
    routes: HashMap<String, Route>,
    owners: HashMap<u64, Vec<String>>,
}

/// The dsh `EXTENSION_PATTERN`: a dot followed by one or more non-dot,
/// non-separator characters.
fn is_well_formed_extension(extension: &str) -> bool {
    let Some(rest) = extension.strip_prefix('.') else {
        return false;
    };
    !rest.is_empty() && !rest.contains(['.', '/', '\\'])
}

/// Lowercase an extension and ensure it carries a leading dot.
fn normalize_extension(extension: &str) -> String {
    let lower = extension.to_lowercase();
    if lower.starts_with('.') {
        lower
    } else {
        format!(".{lower}")
    }
}

/// Extracts a file's final extension (dsh `finalExtension`): lowercased,
/// leading-dot, split on both `/` and `\`; a name with no extension or a
/// leading-dot dotfile returns `""` (no route ever matches).
#[must_use]
pub fn final_extension(file_path: &str) -> String {
    let last_slash = file_path.rfind(['/', '\\']);
    let base = last_slash.map_or(file_path, |index| &file_path[index + 1..]);
    let Some(dot) = base.rfind('.') else {
        return String::new();
    };
    if dot == 0 {
        return String::new();
    }
    base[dot..].to_lowercase()
}

impl LspRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers one provider, atomically reserving its id and every
    /// normalized extension (dsh `registerProvider`): an invalid or
    /// conflicting registration publishes nothing.
    ///
    /// # Errors
    ///
    /// [`LspFailure`] `LSP_INVALID_PROVIDER` for a malformed entry,
    /// `LSP_CONFLICT` for a duplicate id or extension.
    pub fn register_provider(
        &mut self,
        owner: u64,
        id: &str,
        extension_to_language: &Map<String, serde_json::Value>,
        service: &str,
    ) -> Result<(), LspFailure> {
        if id.trim().is_empty() {
            return Err(LspFailure::invalid(
                "an LSP provider id must be a non-empty string".to_owned(),
            ));
        }
        // A blank service would reserve routes no provider face can answer:
        // every later query would fail at the require instead of here.
        if service.trim().is_empty() {
            return Err(LspFailure::invalid(format!(
                "LSP provider \"{id}\" names an empty service"
            )));
        }
        if self.providers.contains_key(id) {
            return Err(LspFailure::conflict(format!(
                "an LSP provider with id \"{id}\" is already registered"
            )));
        }
        if extension_to_language.is_empty() {
            return Err(LspFailure::invalid(format!(
                "LSP provider \"{id}\" registers no file extensions"
            )));
        }
        let mut pending: HashMap<String, String> = HashMap::new();
        for (raw, language) in extension_to_language {
            let extension = normalize_extension(raw);
            if !is_well_formed_extension(&extension) {
                return Err(LspFailure::invalid(format!(
                    "LSP provider \"{id}\" maps an invalid extension \"{raw}\""
                )));
            }
            let Some(language) = language.as_str() else {
                return Err(LspFailure::invalid(format!(
                    "LSP provider \"{id}\" maps extension \"{extension}\" to a non-string language id"
                )));
            };
            if language.trim().is_empty() {
                return Err(LspFailure::invalid(format!(
                    "LSP provider \"{id}\" maps extension \"{extension}\" to an empty language id"
                )));
            }
            if pending
                .insert(extension.clone(), language.to_owned())
                .is_some()
            {
                return Err(LspFailure::invalid(format!(
                    "LSP provider \"{id}\" maps extension \"{extension}\" more than once"
                )));
            }
        }
        for extension in pending.keys() {
            if self.routes.contains_key(extension) {
                return Err(LspFailure::conflict(format!(
                    "extension \"{extension}\" is already handled by another LSP provider"
                )));
            }
        }
        // Every check passed: reserve the id and every extension together.
        for (extension, language_id) in &pending {
            self.routes.insert(
                extension.clone(),
                Route {
                    provider: id.to_owned(),
                    service: service.to_owned(),
                    language_id: language_id.clone(),
                },
            );
        }
        self.providers.insert(
            id.to_owned(),
            ProviderRecord {
                extensions: pending.keys().cloned().collect(),
            },
        );
        self.owners.entry(owner).or_default().push(id.to_owned());
        Ok(())
    }

    /// Releases every reservation of one owner activation; returns the
    /// number of providers removed.
    pub fn release_owner(&mut self, owner: u64) -> usize {
        let Some(providers) = self.owners.remove(&owner) else {
            return 0;
        };
        let mut removed = 0;
        for id in providers {
            let Some(record) = self.providers.remove(&id) else {
                continue;
            };
            for extension in record.extensions {
                if self
                    .routes
                    .get(&extension)
                    .is_some_and(|route| route.provider == id)
                {
                    self.routes.remove(&extension);
                }
            }
            removed += 1;
        }
        removed
    }

    /// Releases the owners a caller already proved dead (the lazy backstop
    /// for teardowns orphaned past the kernel's release delivery); returns
    /// the number of providers removed.
    ///
    /// The liveness probe is deliberately NOT taken here: it is a
    /// cross-plugin FFI call, and the shell runs it outside the registry
    /// lock so N probes never serialize every query behind foreign calls.
    /// Callers must only pass owners a definite `false` verdict reached:
    /// a transient probe failure must never delete a live owner's routes.
    pub fn prune_owners(&mut self, dead: &[u64]) -> usize {
        dead.iter().map(|owner| self.release_owner(*owner)).sum()
    }

    /// The owner activations with registered providers (the probe snapshot
    /// the shell takes before releasing the lock).
    #[must_use]
    pub fn owners(&self) -> Vec<u64> {
        self.owners.keys().copied().collect()
    }

    /// Selects the route for one path by its final extension.
    #[must_use]
    pub fn select(&self, file_path: &str) -> Option<&Route> {
        let extension = final_extension(file_path);
        if extension.is_empty() {
            return None;
        }
        self.routes.get(&extension)
    }

    /// The registered provider ids of one owner (diagnostics and tests).
    #[must_use]
    pub fn providers_of(&self, owner: u64) -> &[String] {
        self.owners.get(&owner).map_or(&[], Vec::as_slice)
    }

    /// The number of registered providers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.providers.len()
    }

    /// Whether no provider is registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn map(value: &serde_json::Value) -> Map<String, serde_json::Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    /// The dsh `finalExtension` shapes: both separators, the last dot, and
    /// the leading-dot dotfile refusal.
    #[test]
    fn lsp_final_extension_pins_the_shape() {
        assert_eq!(final_extension("src/Foo.TS"), ".ts");
        assert_eq!(final_extension("a/b/foo.d.ts"), ".ts");
        assert_eq!(final_extension("C:\\proj\\Main.CS"), ".cs");
        assert_eq!(final_extension("Makefile"), "");
        assert_eq!(final_extension(".bashrc"), "");
        assert_eq!(final_extension("dir.d/file"), "");
    }

    /// Every refusal code and the all-or-nothing rollback: a later conflict
    /// publishes nothing, including the entries that were individually
    /// valid.
    #[test]
    fn lsp_registry_refusals_are_atomic() {
        let mut registry = LspRegistry::new();
        let ok = map(&json!({".ts": "typescript"}));
        registry
            .register_provider(1, "ts", &ok, "lsp-stdio")
            .expect("the baseline registration");
        let cases = [
            ("  ", map(&json!({".py": "python"}))),
            ("empty", map(&json!({}))),
            ("bad", map(&json!({".tar.gz": "archive"}))),
            ("lang", map(&json!({".py": "  "}))),
            ("dup", map(&json!({".py": "python", "PY": "python2"}))),
        ];
        for (id, extensions) in cases {
            let error = registry
                .register_provider(2, id, &extensions, "lsp-stdio")
                .expect_err(id);
            assert_eq!(error.code, "LSP_INVALID_PROVIDER", "{id}: {error:?}");
        }
        let duplicate_id = registry
            .register_provider(
                2,
                "ts",
                &map(&json!({".tsx": "typescriptreact"})),
                "lsp-stdio",
            )
            .expect_err("duplicate id");
        assert_eq!(duplicate_id.code, "LSP_CONFLICT");
        // `.py` was individually valid in a conflicting registration: the
        // whole registration rolled back, so no route was reserved.
        let conflict = registry
            .register_provider(
                2,
                "py-ts",
                &map(&json!({".py": "python", ".ts": "x"})),
                "lsp-stdio",
            )
            .expect_err("cross-provider conflict");
        assert_eq!(conflict.code, "LSP_CONFLICT");
        assert!(registry.select("a.py").is_none(), "`.py` rolled back");
        assert_eq!(registry.len(), 1);
    }

    /// Selection is order-independent and releases with its owner; the
    /// language id rides the route.
    #[test]
    fn lsp_query_routes_by_extension() {
        let mut registry = LspRegistry::new();
        registry
            .register_provider(7, "py", &map(&json!({".py": "python"})), "lsp-stdio")
            .expect("python");
        registry
            .register_provider(8, "ts", &map(&json!({"TS": "typescript"})), "lsp-stdio")
            .expect("typescript");
        let route = registry.select("src/Main.TS").expect("the ts route");
        assert_eq!(route.provider, "ts");
        assert_eq!(route.language_id, "typescript");
        assert_eq!(
            registry.select("a.py").expect("the py route").provider,
            "py"
        );
        assert_eq!(registry.release_owner(7), 1);
        assert!(registry.select("a.py").is_none());
        assert_eq!(registry.release_owner(7), 0, "release is idempotent");
    }

    /// An unrouted path selects nothing; the owner snapshot is what the
    /// shell probes, and pruning exactly the ids it proved dead frees their
    /// routes.
    #[test]
    fn lsp_registry_select_refuses_unknown_extensions() {
        let mut registry = LspRegistry::new();
        assert!(registry.select("Makefile").is_none());
        registry
            .register_provider(3, "ts", &map(&json!({".ts": "typescript"})), "lsp-stdio")
            .expect("register");
        registry
            .register_provider(4, "py", &map(&json!({".py": "python"})), "lsp-stdio")
            .expect("register");
        let mut owners = registry.owners();
        owners.sort_unstable();
        assert_eq!(owners, vec![3, 4], "both owners are enumerated");
        // Owner 3 is dead, owner 4 is alive: only 3 prunes.
        let dead: Vec<u64> = registry
            .owners()
            .into_iter()
            .filter(|owner| *owner == 3)
            .collect();
        assert_eq!(registry.prune_owners(&dead), 1);
        assert!(
            registry.select("a.ts").is_none(),
            "the dead owner's route is gone"
        );
        assert!(
            registry.select("a.py").is_some(),
            "the live owner's route stays"
        );
        assert_eq!(registry.len(), 1);
    }

    /// A blank service is refused at the registry itself, not only at the
    /// wire shell: a route with no answerable face must never be published
    /// (session.md item 6).
    #[test]
    fn lsp_registry_refuses_a_blank_service_directly() {
        let mut registry = LspRegistry::new();
        let failure = registry
            .register_provider(1, "ts", &map(&json!({".ts": "typescript"})), "  ")
            .expect_err("blank service");
        assert_eq!(failure.code, "LSP_INVALID_PROVIDER");
        assert!(registry.is_empty());
        assert!(registry.owners().is_empty(), "no owner reservation leaks");
    }

    /// The registration owner is recorded and its ids are enumerable.
    #[test]
    fn lsp_registry_records_the_registration_owner() {
        let mut registry = LspRegistry::new();
        registry
            .register_provider(11, "ts", &map(&json!({".ts": "typescript"})), "lsp-stdio")
            .expect("register");
        assert_eq!(registry.providers_of(11), ["ts".to_owned()]);
        assert!(
            registry.providers_of(12).is_empty(),
            "an unknown owner carries no ids"
        );
    }
}
