// Rust guideline compliant 2026-12-20
//! Preset and patch gating for slash-command completion.
//!
//! The TUI's `/` menu merges the commands service rows, the local command
//! table, and user-invocable skills. A command whose backing feature the
//! active Agent preset does not declare — or whose providing plugin the
//! loaded patch disabled — must not be advertised even though the host
//! service itself stays loaded process-wide.

use std::collections::BTreeSet;

/// One flattened preset plugin row from the `agentPresets` compositions face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetRow {
    /// The row's declaration id (`tool-jobs`, `command-compact`, ...).
    pub entry_id: Option<String>,
    /// The fr plugin module name (`fr-shell`, `fr-commands`, ...).
    pub module_name: String,
    /// Whether the row (and its ancestor groups) is enabled.
    pub enabled: bool,
}

/// Which slash commands the active preset and patch composition allow.
///
/// `preset_rows` is `None` when no Agent preset was resolved (a plain
/// native session) or the compositions face was unavailable: preset-scoped
/// checks then stay permissive. `disabled_modules` carries the modules the
/// loaded patch explicitly disabled; an absent module is assumed enabled by
/// the shipped bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandAvailability {
    preset_rows: Option<Vec<PresetRow>>,
    disabled_modules: BTreeSet<String>,
}

impl CommandAvailability {
    /// Builds the availability view from the active preset rows and patch
    /// module overrides.
    pub const fn new(
        preset_rows: Option<Vec<PresetRow>>,
        disabled_modules: BTreeSet<String>,
    ) -> Self {
        Self {
            preset_rows,
            disabled_modules,
        }
    }

    /// Whether the slash menu may advertise `name`.
    ///
    /// Unknown names stay available: the commands service can carry
    /// extension commands this table does not own.
    pub fn allows_command(&self, name: &str) -> bool {
        match name {
            // Commands the dsh presets mount through their own rows.
            "goal" => {
                self.preset_has_row("command-goal") && self.module_enabled("fr-tools-builtin")
            }
            "plan" => self.preset_has_row("plan-mode") && self.module_enabled("fr-tools-builtin"),
            "compact" => {
                self.preset_has_row("command-compact") && self.module_enabled("fr-compaction")
            }
            // Host-plane commands: every preset keeps them while the patch
            // keeps their provider installed.
            "feedback" | "export" => self.module_enabled("fr-commands"),
            "permission" => self.module_enabled("fr-permission-presets"),
            // TUI-local commands backed by patch-loaded host services.
            "attach" | "files" => self.module_enabled("fr-tools-builtin"),
            "archive" | "unarchive" | "pin" | "unpin" => self.module_enabled("fr-workspace"),
            "changes" => self.module_enabled("fr-changes"),
            "config" => self.module_enabled("fr-settings"),
            "jobs" => self.preset_has_row("tool-jobs") && self.module_enabled("fr-shell"),
            "key" => self.module_enabled("fr-credentials-local"),
            "mcp" => self.module_enabled("fr-mcp-resources"),
            "plugins" => self.module_enabled("fr-plugin-inventory"),
            "schedule" => {
                self.preset_has_row("tool-schedule") && self.module_enabled("fr-schedule")
            }
            "terminal" => self.preset_has_shell() && self.module_enabled("fr-shell"),
            "workflows" => {
                (self.preset_has_row("workflow-ptc") || self.preset_has_row("tool-workflow"))
                    && self.module_enabled("fr-workflow-ptc")
            }
            // Core TUI commands and service extension commands.
            _ => true,
        }
    }

    /// Whether the slash menu may list user-invocable skills.
    ///
    /// dsh's `tool-skill` row is what gives a preset's agent the skill
    /// catalog and loader.
    pub fn allows_skills(&self) -> bool {
        self.preset_has_row("tool-skill") && self.module_enabled("fr-tools-builtin")
    }

    /// Whether the active preset enabled a row with this declaration id.
    fn preset_has_row(&self, id: &str) -> bool {
        self.preset_rows.as_deref().is_none_or(|rows| {
            rows.iter()
                .any(|row| row.enabled && row.entry_id.as_deref() == Some(id))
        })
    }

    /// Whether the active preset declares any shell-family row.
    fn preset_has_shell(&self) -> bool {
        self.preset_rows.as_deref().is_none_or(|rows| {
            rows.iter().any(|row| {
                row.enabled
                    && (row.module_name == "fr-shell"
                        || matches!(
                            row.entry_id.as_deref(),
                            Some(
                                "tool-bash"
                                    | "tool-pwsh"
                                    | "pty"
                                    | "terminal-bash"
                                    | "terminal-pwsh"
                                    | "persistent-bash"
                                    | "persistent-pwsh"
                            )
                        ))
            })
        })
    }

    /// Whether the loaded patch did not explicitly disable this module.
    fn module_enabled(&self, module: &str) -> bool {
        !self.disabled_modules.contains(module)
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandAvailability, PresetRow};
    use std::collections::BTreeSet;

    fn row(entry_id: Option<&str>, module_name: &str, enabled: bool) -> PresetRow {
        PresetRow {
            entry_id: entry_id.map(str::to_owned),
            module_name: module_name.to_owned(),
            enabled,
        }
    }

    fn minimal_rows() -> Vec<PresetRow> {
        vec![
            row(Some("tool-fs"), "fr-tools", true),
            row(Some("compaction-basic"), "fr-compaction", true),
            row(Some("command-compact"), "fr-commands", true),
            row(Some("pty"), "fr-shell", true),
            row(Some("terminal-bash"), "fr-shell", true),
            row(Some("persistent-bash"), "fr-shell", true),
            row(Some("terminal-pwsh"), "fr-shell", false),
            row(Some("persistent-pwsh"), "fr-shell", false),
        ]
    }

    fn standard_rows() -> Vec<PresetRow> {
        let mut rows = minimal_rows();
        rows.extend([
            row(Some("tool-bash"), "fr-shell", true),
            row(Some("tool-jobs"), "fr-tools-builtin", true),
            row(Some("tool-schedule"), "fr-tools-builtin", true),
            row(Some("tool-skill"), "fr-tools-builtin", true),
            row(Some("skill-filesystem"), "fr-tools-builtin", true),
            row(Some("command-goal"), "fr-tools-builtin", true),
            row(Some("plan-mode"), "fr-ptc", true),
            row(Some("workflow-ptc"), "fr-workflow-ptc", true),
            row(Some("tool-workflow"), "fr-tool-workflow", true),
        ]);
        rows
    }

    #[test]
    fn minimal_preset_hides_commands_its_rows_do_not_declare() {
        let availability = CommandAvailability::new(Some(minimal_rows()), BTreeSet::new());
        for hidden in ["goal", "plan", "jobs", "schedule", "workflows"] {
            assert!(!availability.allows_command(hidden), "{hidden} must hide");
        }
        assert!(!availability.allows_skills());
        for shown in [
            "compact",
            "feedback",
            "permission",
            "terminal",
            "details",
            "model",
        ] {
            assert!(availability.allows_command(shown), "{shown} must stay");
        }
    }

    #[test]
    fn standard_preset_keeps_every_scoped_command() {
        let availability = CommandAvailability::new(Some(standard_rows()), BTreeSet::new());
        for shown in [
            "goal",
            "plan",
            "compact",
            "jobs",
            "schedule",
            "workflows",
            "skills",
        ] {
            if shown == "skills" {
                assert!(availability.allows_skills());
            } else {
                assert!(availability.allows_command(shown), "{shown} must show");
            }
        }
    }

    #[test]
    fn a_disabled_patch_module_hides_its_local_command() {
        let disabled = BTreeSet::from(["fr-workflow-ptc".to_owned()]);
        let availability = CommandAvailability::new(Some(standard_rows()), disabled);
        assert!(!availability.allows_command("workflows"));
        assert!(availability.allows_command("schedule"));
    }

    #[test]
    fn a_disabled_skills_module_hides_skills() {
        let disabled = BTreeSet::from(["fr-tools-builtin".to_owned()]);
        let availability = CommandAvailability::new(Some(standard_rows()), disabled);
        assert!(!availability.allows_skills());
    }

    #[test]
    fn a_plain_session_without_preset_rows_stays_permissive() {
        let availability = CommandAvailability::default();
        for shown in ["goal", "plan", "jobs", "schedule", "workflows"] {
            assert!(availability.allows_command(shown));
        }
        assert!(availability.allows_skills());
    }
}
