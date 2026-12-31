// Rust guideline compliant 2026-11-09
//! The command registry: global and per-agent scoped layers with the
//! scoped layer shadowing a same-named global command for that agent.
//!
//! Registration validates the name regex, the non-empty description,
//! and the non-empty hint; a duplicate in the same layer fails with the
//! dsh wording.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::types::{CommandDefinition, Descriptor};

/// The command-name rule (dsh `COMMAND_NAME`).
pub const COMMAND_NAME_PATTERN: &str = "/^[a-z][a-z0-9_-]*$/u";

/// The global duplicate text (dsh verbatim).
#[must_use]
pub fn duplicate_global(name: &str) -> String {
    format!(
        "command \"{name}\" is already registered (for a per-agent variant, mount a \
         command-injected plugin under that agent's `agent.ctx`)"
    )
}

/// The scoped duplicate text (dsh verbatim).
#[must_use]
pub fn duplicate_scoped(name: &str) -> String {
    format!("command \"{name}\" is already registered in this scope")
}

/// The name-rule refusal (dsh verbatim).
fn invalid_name(name: &str) -> String {
    format!("command name \"{name}\" must match {COMMAND_NAME_PATTERN}")
}

/// Validates one definition's name and non-empty text fields.
///
/// # Errors
///
/// The dsh validation texts.
pub fn validate(definition: &CommandDefinition) -> Result<(), String> {
    let name = &definition.name;
    if !name_is_valid(name) {
        return Err(invalid_name(name));
    }
    if definition.description.trim().is_empty() {
        return Err(format!("command \"{name}\" description must not be empty"));
    }
    if definition
        .hint
        .as_ref()
        .is_some_and(|hint| hint.trim().is_empty())
    {
        return Err(format!("command \"{name}\" input hint must not be empty"));
    }
    Ok(())
}

/// Whether one name matches `/^[a-z][a-z0-9_-]*$/u`.
#[must_use]
pub fn name_is_valid(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
}

/// The two-layer registry.
#[derive(Debug, Default)]
pub struct Registry {
    global: BTreeMap<String, Arc<CommandDefinition>>,
    scoped: HashMap<String, BTreeMap<String, Arc<CommandDefinition>>>,
}

impl Registry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers one global command.
    ///
    /// # Errors
    ///
    /// The validation text or the global duplicate text.
    pub fn register_global(&mut self, definition: CommandDefinition) -> Result<(), String> {
        validate(&definition)?;
        if self.global.contains_key(&definition.name) {
            return Err(duplicate_global(&definition.name));
        }
        self.global
            .insert(definition.name.clone(), Arc::new(definition));
        Ok(())
    }

    /// Registers one command in an agent-scoped layer (shadowing a
    /// same-named global for that agent only).
    ///
    /// # Errors
    ///
    /// The validation text or the scoped duplicate text.
    pub fn register_scoped(
        &mut self,
        agent: &str,
        definition: CommandDefinition,
    ) -> Result<(), String> {
        validate(&definition)?;
        let layer = self.scoped.entry(agent.to_owned()).or_default();
        if layer.contains_key(&definition.name) {
            return Err(duplicate_scoped(&definition.name));
        }
        layer.insert(definition.name.clone(), Arc::new(definition));
        Ok(())
    }

    /// Removes one agent-scoped command and reclaims the layer once it is
    /// empty.
    ///
    /// The aggregate-layer reclamation is the dsh `ScopedLayers` undo
    /// arm: a layer whose last registration is withdrawn disappears from
    /// the scoped map instead of leaving an empty entry behind.
    ///
    /// Returns whether a command was removed.
    pub fn unregister_scoped(&mut self, agent: &str, name: &str) -> bool {
        let Some(layer) = self.scoped.get_mut(agent) else {
            return false;
        };
        let removed = layer.remove(name).is_some();
        if layer.is_empty() {
            self.scoped.remove(agent);
        }
        removed
    }

    /// Withdraws every command one agent registered, reclaiming its layer
    /// (the dsh registration-effect disposal face).
    ///
    /// Returns the number of commands removed.
    pub fn unregister_agent(&mut self, agent: &str) -> usize {
        self.scoped.remove(agent).map_or(0, |layer| layer.len())
    }

    /// The number of agent layers the registry currently holds (the
    /// reclamation probe).
    #[must_use]
    pub fn scoped_layer_count(&self) -> usize {
        self.scoped.len()
    }

    /// Whether a global command with this name exists.
    #[must_use]
    pub fn contains_global(&self, name: &str) -> bool {
        self.global.contains_key(name)
    }

    /// Whether an agent-scoped command with this name exists.
    #[must_use]
    pub fn contains_scoped(&self, agent: &str, name: &str) -> bool {
        self.scoped
            .get(agent)
            .is_some_and(|layer| layer.contains_key(name))
    }

    /// The effective definition for one agent (the scoped layer wins).
    #[must_use]
    pub fn find(&self, agent: &str, name: &str) -> Option<Arc<CommandDefinition>> {
        self.scoped
            .get(agent)
            .and_then(|layer| layer.get(name))
            .cloned()
            .or_else(|| self.global.get(name).cloned())
    }

    /// The effective descriptors in name order.
    #[must_use]
    pub fn list(&self, agent: &str) -> Vec<Descriptor> {
        let mut merged: BTreeMap<&str, &Arc<CommandDefinition>> = BTreeMap::new();
        for (name, definition) in &self.global {
            merged.insert(name, definition);
        }
        if let Some(layer) = self.scoped.get(agent) {
            for (name, definition) in layer {
                merged.insert(name, definition);
            }
        }
        merged
            .into_values()
            .map(|definition| Descriptor {
                name: definition.name.clone(),
                description: definition.description.clone(),
                hint: definition.hint.clone(),
                definition_id: definition.definition_id.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Registry, duplicate_global, duplicate_scoped};
    use crate::types::{CommandDefinition, CommandResult};
    use std::sync::Arc;

    fn definition(name: &str) -> CommandDefinition {
        CommandDefinition {
            definition_id: None,
            name: name.to_owned(),
            description: "test command".to_owned(),
            hint: None,
            attachments: false,
            record_input: true,
            handler: Arc::new(|_| Ok(CommandResult::silent())),
        }
    }

    #[test]
    fn scoped_layer_shadows_the_global_for_one_agent() {
        let mut registry = Registry::new();
        registry
            .register_global(definition("alpha"))
            .expect("global");
        registry
            .register_global(definition("zeta"))
            .expect("global");
        registry
            .register_scoped("agent-a", definition("alpha"))
            .expect("scoped");
        let names: Vec<String> = registry
            .list("agent-a")
            .into_iter()
            .map(|descriptor| descriptor.name)
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        let names: Vec<String> = registry
            .list("agent-b")
            .into_iter()
            .map(|descriptor| descriptor.name)
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        assert!(registry.find("agent-a", "alpha").is_some());
        assert!(registry.find("agent-b", "alpha").is_some());
    }

    /// The scoped table is reclaimed like the dsh `ScopedLayers` undo
    /// arm: a layer disappears with its last command, so per-agent
    /// registrations cannot accumulate empty entries.
    #[test]
    fn an_emptied_scoped_layer_is_reclaimed() {
        let mut registry = Registry::new();
        registry
            .register_scoped("agent-a", definition("alpha"))
            .expect("scoped");
        registry
            .register_scoped("agent-a", definition("beta"))
            .expect("scoped");
        assert_eq!(registry.scoped_layer_count(), 1);

        assert!(registry.unregister_scoped("agent-a", "alpha"));
        assert_eq!(registry.scoped_layer_count(), 1, "one command remains");
        assert!(registry.unregister_scoped("agent-a", "beta"));
        assert_eq!(
            registry.scoped_layer_count(),
            0,
            "the emptied layer leaves the table"
        );
        assert!(!registry.unregister_scoped("agent-a", "alpha"));
        assert_eq!(registry.list("agent-a").len(), 0);
    }

    /// The whole agent layer withdraws in one call (the registration
    /// effect's disposal face) and reports how many commands it held.
    #[test]
    fn deregistering_an_agent_withdraws_its_whole_layer() {
        let mut registry = Registry::new();
        registry
            .register_scoped("agent-a", definition("alpha"))
            .expect("scoped");
        registry
            .register_scoped("agent-b", definition("beta"))
            .expect("scoped");
        assert_eq!(registry.unregister_agent("agent-a"), 1);
        assert_eq!(registry.scoped_layer_count(), 1);
        assert_eq!(registry.unregister_agent("agent-a"), 0);
        assert!(registry.find("agent-b", "beta").is_some());
    }

    #[test]
    fn duplicate_layers_carry_the_dsh_texts() {
        let mut registry = Registry::new();
        registry
            .register_global(definition("alpha"))
            .expect("first");
        let error = registry
            .register_global(definition("alpha"))
            .expect_err("duplicate");
        assert_eq!(error, duplicate_global("alpha"));
        registry
            .register_scoped("a", definition("alpha"))
            .expect("scoped");
        let error = registry
            .register_scoped("a", definition("alpha"))
            .expect_err("duplicate");
        assert_eq!(error, duplicate_scoped("alpha"));
    }

    #[test]
    fn descriptors_carry_the_optional_definition_identity() {
        let mut registry = Registry::new();
        let mut identified = definition("identified");
        identified.definition_id = Some("fr-command-demo".to_owned());
        registry.register_global(identified).expect("identified");
        registry
            .register_global(definition("plain"))
            .expect("plain");
        let descriptors = registry.list("agent");
        let identified = descriptors
            .iter()
            .find(|descriptor| descriptor.name == "identified")
            .expect("identified descriptor");
        assert_eq!(identified.definition_id.as_deref(), Some("fr-command-demo"));
        let plain = descriptors
            .iter()
            .find(|descriptor| descriptor.name == "plain")
            .expect("plain descriptor");
        assert_eq!(plain.definition_id, None);
        let wire = serde_json::to_value(identified).expect("wire");
        assert_eq!(wire["definitionId"], "fr-command-demo");
        let wire = serde_json::to_value(plain).expect("wire");
        assert!(wire.get("definitionId").is_none());
    }

    #[test]
    fn invalid_names_and_empty_texts_are_refused() {
        let mut registry = Registry::new();
        let mut bad = definition("Bad");
        let error = registry.register_global(bad).expect_err("name");
        assert!(error.contains("must match"), "{error}");
        bad = definition("good");
        bad.description = "  ".to_owned();
        let error = registry.register_global(bad).expect_err("description");
        assert_eq!(error, "command \"good\" description must not be empty");
        let mut bad = definition("good");
        bad.hint = Some(" ".to_owned());
        let error = registry.register_global(bad).expect_err("hint");
        assert_eq!(error, "command \"good\" input hint must not be empty");
    }
}
