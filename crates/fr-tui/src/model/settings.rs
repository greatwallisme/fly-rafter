use super::Model;

/// One row of the interactive `/settings` overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingEntry {
    /// The config key (and persistence path segment).
    pub key: &'static str,
    /// The display label.
    pub label: &'static str,
    /// The current value label.
    pub value: String,
    /// The one-line description.
    pub description: &'static str,
}

/// The open interactive `/settings` overlay state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsOverlay {
    /// The search/filter text.
    pub filter: String,
    /// Caret byte offset inside `filter`.
    pub caret: usize,
    /// Selected row index in the filtered list.
    pub selected: usize,
    /// Theme submenu selection index, when the theme selector is open.
    pub theme_menu: Option<usize>,
}

/// The theme choices offered by the `/theme` selector.
pub const THEME_CHOICES: [&str; 3] = ["auto", "dark", "light"];

impl Model {
    /// The interactive TUI settings rows with their current values.
    #[must_use]
    pub fn setting_entries(&self) -> Vec<SettingEntry> {
        vec![
            SettingEntry {
                key: "theme",
                label: "Theme",
                value: match self.theme {
                    crate::theme::Theme::Auto => "auto",
                    crate::theme::Theme::Dark => "dark",
                    crate::theme::Theme::Light => "light",
                }
                .to_owned(),
                description: "Terminal palette: auto (system), dark, or light",
            },
            SettingEntry {
                key: "tui-mode",
                label: "TUI mode",
                value: self.tui_mode.clone(),
                description: "Presentation mode: fullscreen (alternate screen) or regular",
            },
            SettingEntry {
                key: "show-reasoning",
                label: "Show reasoning",
                value: self.show_reasoning.to_string(),
                description: "Render model reasoning blocks in the timeline",
            },
            SettingEntry {
                key: "editor-padding-x",
                label: "Editor padding",
                value: self.editor_padding_x.to_string(),
                description: "Horizontal padding inside the composer (0..=3)",
            },
            SettingEntry {
                key: "output-pad",
                label: "Output padding",
                value: self.output_pad.to_string(),
                description: "Horizontal transcript padding (0 or 1)",
            },
            SettingEntry {
                key: "show-hardware-cursor",
                label: "Hardware cursor",
                value: self.show_hardware_cursor.to_string(),
                description: "Use the terminal cursor instead of a drawn block cursor",
            },
            SettingEntry {
                key: "autocomplete-max-visible",
                label: "Completion rows",
                value: self.autocomplete_max_visible.to_string(),
                description: "Maximum visible autocomplete rows (3..=20)",
            },
        ]
    }
    /// The settings rows surviving the overlay's current search filter.
    #[must_use]
    pub fn filtered_settings(&self) -> Vec<SettingEntry> {
        let filter = self
            .settings
            .as_ref()
            .map_or("", |overlay| overlay.filter.trim())
            .to_lowercase();
        self.setting_entries()
            .into_iter()
            .filter(|entry| {
                filter.is_empty()
                    || entry.label.to_lowercase().contains(&filter)
                    || entry.key.to_lowercase().contains(&filter)
                    || entry.value.to_lowercase().contains(&filter)
                    || entry.description.to_lowercase().contains(&filter)
            })
            .collect()
    }
    /// Applies one setting value in memory (the palette update/persist is
    /// the loop's job). Returns the effective typed value (clamped).
    pub fn apply_setting(
        &mut self,
        key: &str,
        value: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        match key {
            "theme" => {
                let name = value.as_str()?;
                self.theme = crate::theme::Theme::parse(Some(name));
                Some(serde_json::json!(self.theme.spelling()))
            }
            "tui-mode" => {
                let mode = value.as_str()?;
                let normalized = match mode {
                    "regular" => "regular",
                    "fullscreen" => "fullscreen",
                    _ => return None,
                };
                normalized.clone_into(&mut self.tui_mode);
                Some(serde_json::json!(self.tui_mode))
            }
            "show-reasoning" => {
                let enabled = value.as_bool()?;
                self.show_reasoning = enabled;
                Some(serde_json::json!(enabled))
            }
            "editor-padding-x" => {
                let pad = u16::try_from(value.as_u64()?).ok()?.min(3);
                self.editor_padding_x = pad;
                Some(serde_json::json!(pad))
            }
            "output-pad" => {
                let pad = u16::try_from(value.as_u64()?).ok()?.min(1);
                self.output_pad = pad;
                Some(serde_json::json!(pad))
            }
            "show-hardware-cursor" => {
                let enabled = value.as_bool()?;
                self.show_hardware_cursor = enabled;
                Some(serde_json::json!(enabled))
            }
            "autocomplete-max-visible" => {
                let rows = u16::try_from(value.as_u64()?).ok()?.clamp(3, 20);
                self.autocomplete_max_visible = rows;
                Some(serde_json::json!(rows))
            }
            _ => None,
        }
    }
}
