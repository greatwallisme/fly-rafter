// Rust guideline compliant 2026-12-17
//! User-configurable TUI key bindings and the action registry (G-17).
//!
//! The accepted config shape is a string map under `keybindings`, for example
//! `{ "search": "ctrl+shift+f", "external-editor": "ctrl+g" }`. The registry
//! carries every action's default chords, category and description; a user
//! override replaces the default chord for that action, and duplicate/unknown
//! entries are reported as diagnostics instead of silently creating two
//! actions on one key.

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;

/// One action's registry metadata (id, category, default chords, description).
#[derive(Debug, Clone, Copy)]
pub struct ActionSpec {
    /// Stable action id used in the `keybindings` config map.
    pub id: &'static str,
    /// Display category for `/hotkeys`.
    pub category: &'static str,
    /// Default chords (the first is the primary default).
    pub defaults: &'static [&'static str],
    /// One-line human description.
    pub description: &'static str,
}

/// The complete TUI action registry.
pub const ACTIONS: &[ActionSpec] = &[
    ActionSpec {
        id: "submit",
        category: "Editing",
        defaults: &["enter"],
        description: "Send the prompt (steer while running)",
    },
    ActionSpec {
        id: "newline",
        category: "Editing",
        defaults: &["shift+enter", "ctrl+enter", "ctrl+j"],
        description: "Insert a newline",
    },
    ActionSpec {
        id: "undo",
        category: "Editing",
        defaults: &["ctrl+-"],
        description: "Undo the last edit",
    },
    ActionSpec {
        id: "redo",
        category: "Editing",
        defaults: &["ctrl+shift+z"],
        description: "Redo the last undone edit",
    },
    ActionSpec {
        id: "follow-up",
        category: "Editing",
        defaults: &["alt+enter"],
        description: "Queue a follow-up (while running)",
    },
    ActionSpec {
        id: "restore-queue",
        category: "Editing",
        defaults: &["alt+up"],
        description: "Restore queued messages to the editor",
    },
    ActionSpec {
        id: "external-editor",
        category: "Editing",
        defaults: &["ctrl+g"],
        description: "Open external editor",
    },
    ActionSpec {
        id: "paste-image",
        category: "Editing",
        defaults: &["ctrl+v"],
        description: "Paste an image from the clipboard",
    },
    ActionSpec {
        id: "copy-assistant",
        category: "Application",
        defaults: &["ctrl+x"],
        description: "Copy selection or last assistant message",
    },
    ActionSpec {
        id: "search",
        category: "Application",
        defaults: &["ctrl+shift+f"],
        description: "Search the transcript",
    },
    ActionSpec {
        id: "search-next",
        category: "Application",
        defaults: &["f3"],
        description: "Jump to the next search match",
    },
    ActionSpec {
        id: "search-previous",
        category: "Application",
        defaults: &["shift+f3"],
        description: "Jump to the previous search match",
    },
    ActionSpec {
        id: "toggle-card",
        category: "Application",
        defaults: &["ctrl+o"],
        description: "Toggle all tool/context output cards",
    },
    ActionSpec {
        id: "task-panel",
        category: "Application",
        defaults: &["ctrl+t"],
        description: "Toggle the task panel",
    },
    ActionSpec {
        id: "subagent-panel",
        category: "Application",
        defaults: &["ctrl+r"],
        description: "Toggle the subagent panel",
    },
    ActionSpec {
        id: "help",
        category: "Application",
        defaults: &["?"],
        description: "Toggle this help overlay",
    },
    ActionSpec {
        id: "suspend",
        category: "Application",
        defaults: &["ctrl+z"],
        description: "Suspend the TUI process",
    },
    ActionSpec {
        id: "scroll-top",
        category: "Movement",
        defaults: &["ctrl+home"],
        description: "Scroll the transcript to the top",
    },
    ActionSpec {
        id: "scroll-bottom",
        category: "Movement",
        defaults: &["ctrl+end"],
        description: "Scroll to the bottom and follow",
    },
    ActionSpec {
        id: "previous-prompt",
        category: "Movement",
        defaults: &["ctrl+up", "ctrl+shift+up"],
        description: "Jump to the previous user prompt",
    },
    ActionSpec {
        id: "next-prompt",
        category: "Movement",
        defaults: &["ctrl+down", "ctrl+shift+down"],
        description: "Jump to the next user prompt",
    },
    ActionSpec {
        id: "scroll-half-page-up",
        category: "Movement",
        defaults: &[],
        description: "Scroll up half a page",
    },
    ActionSpec {
        id: "scroll-half-page-down",
        category: "Movement",
        defaults: &[],
        description: "Scroll down half a page",
    },
    ActionSpec {
        id: "scroll-line-up",
        category: "Movement",
        defaults: &[],
        description: "Scroll up one line",
    },
    ActionSpec {
        id: "scroll-line-down",
        category: "Movement",
        defaults: &[],
        description: "Scroll down one line",
    },
    ActionSpec {
        id: "approval-confirm",
        category: "Approval",
        defaults: &["enter", "y"],
        description: "Confirm the pending tool approval",
    },
    ActionSpec {
        id: "approval-allow-session",
        category: "Approval",
        defaults: &["a"],
        description: "Allow this command for the TUI session",
    },
    ActionSpec {
        id: "approval-deny",
        category: "Approval",
        defaults: &["n"],
        description: "Deny the pending tool approval",
    },
];

/// Action name → parsed key event.
pub type Bindings = HashMap<String, KeyEvent>;

/// Parses one chord spelling such as `ctrl+shift+f` or `alt+up`.
#[must_use]
pub fn parse_chord(chord: &str) -> Option<KeyEvent> {
    let mut modifiers = KeyModifiers::NONE;
    let mut key = None;
    for part in chord.split('+') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers.insert(KeyModifiers::CONTROL),
            "shift" => modifiers.insert(KeyModifiers::SHIFT),
            "alt" | "meta" => modifiers.insert(KeyModifiers::ALT),
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(parse_key_name(part)?);
            }
        }
    }
    Some(KeyEvent::new(key?, modifiers))
}

fn parse_key_name(name: &str) -> Option<KeyCode> {
    let lower = name.to_ascii_lowercase();
    let code = match lower.as_str() {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "backspace" | "bs" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "insert" | "ins" => KeyCode::Insert,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdn" => KeyCode::PageDown,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "space" => KeyCode::Char(' '),
        _ => {
            if let Some(number) = lower.strip_prefix('f')
                && let Ok(number) = number.parse::<u8>()
                && (1..=24).contains(&number)
            {
                KeyCode::F(number)
            } else {
                let mut chars = name.chars();
                let ch = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                KeyCode::Char(ch)
            }
        }
    };
    Some(code)
}

/// Formats one key event as the canonical chord spelling.
#[must_use]
pub fn format_chord(key: KeyEvent) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        parts.push("ctrl");
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        parts.push("alt");
    }
    if key.modifiers.contains(KeyModifiers::SHIFT) {
        parts.push("shift");
    }
    let key_name = match key.code {
        KeyCode::Enter => "enter".to_owned(),
        KeyCode::Esc => "esc".to_owned(),
        KeyCode::Tab => "tab".to_owned(),
        KeyCode::BackTab => "backtab".to_owned(),
        KeyCode::Backspace => "backspace".to_owned(),
        KeyCode::Delete => "delete".to_owned(),
        KeyCode::Insert => "insert".to_owned(),
        KeyCode::Home => "home".to_owned(),
        KeyCode::End => "end".to_owned(),
        KeyCode::PageUp => "pageup".to_owned(),
        KeyCode::PageDown => "pagedown".to_owned(),
        KeyCode::Up => "up".to_owned(),
        KeyCode::Down => "down".to_owned(),
        KeyCode::Left => "left".to_owned(),
        KeyCode::Right => "right".to_owned(),
        KeyCode::F(number) => format!("f{number}"),
        KeyCode::Char(' ') => "space".to_owned(),
        KeyCode::Char(ch) => ch.to_ascii_lowercase().to_string(),
        _ => "?".to_owned(),
    };
    parts.push(&key_name);
    // `parts` borrows `key_name` for the last element; format before returning.
    let mut result = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            result.push('+');
        }
        result.push_str(part);
    }
    result
}

/// Parses the `keybindings` map from one activation config section, keeping
/// the first action on a conflicting chord (the legacy shape).
#[must_use]
pub fn parse_config(config: Option<&Value>) -> Bindings {
    parse_config_with_diagnostics(config).0
}

/// Parses the `keybindings` map and returns human-readable diagnostics for
/// unknown actions, malformed chords, and conflicts.
#[must_use]
pub fn parse_config_with_diagnostics(config: Option<&Value>) -> (Bindings, Vec<String>) {
    let Some(map) = config
        .and_then(|value| value.get("keybindings"))
        .and_then(Value::as_object)
    else {
        return (Bindings::new(), Vec::new());
    };
    let known: HashSet<&str> = ACTIONS.iter().map(|spec| spec.id).collect();
    let mut bindings = Bindings::new();
    let mut used_chords: Vec<(KeyEvent, String)> = Vec::new();
    let mut diagnostics = Vec::new();
    for (action, chord) in map {
        if !known.contains(action.as_str()) {
            diagnostics.push(format!("unknown keybinding action \"{action}\" ignored"));
            continue;
        }
        let Some(chord) = chord.as_str() else {
            diagnostics.push(format!(
                "keybinding \"{action}\" must be a chord string; ignored"
            ));
            continue;
        };
        let Some(event) = parse_chord(chord) else {
            diagnostics.push(format!(
                "invalid keybinding chord \"{chord}\" for \"{action}\"; ignored"
            ));
            continue;
        };
        let signature = (event.code, event.modifiers);
        if let Some((_, existing)) = used_chords
            .iter()
            .find(|(bound, _)| (bound.code, bound.modifiers) == signature)
        {
            diagnostics.push(format!(
                "keybinding conflict: \"{chord}\" is already bound to \"{existing}\"; keeping \"{existing}\""
            ));
            continue;
        }
        used_chords.push((event, action.clone()));
        bindings.insert(action.clone(), event);
    }
    diagnostics.sort();
    (bindings, diagnostics)
}

/// Matches one key press against the configured bindings, ignoring event kind
/// (Press vs Repeat) so held keys still route.
#[must_use]
pub fn action_for(bindings: &Bindings, key: KeyEvent) -> Option<String> {
    bindings
        .iter()
        .find(|(_, bound)| bound.code == key.code && bound.modifiers == key.modifiers)
        .map(|(action, _)| action.clone())
}

/// Keymap-derived approval card hint labels (custom chords replace defaults).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalHints {
    /// Confirm chord label.
    pub confirm: String,
    /// Session-allow chord label.
    pub allow: String,
    /// Deny chord label.
    pub deny: String,
    /// Whether any approval action has a custom binding.
    pub custom: bool,
}

/// Builds the approval card's key hints from the current bindings.
#[must_use]
pub fn approval_hints(bindings: &Bindings) -> ApprovalHints {
    let label = |action: &str, fallback: &str| {
        bindings
            .get(action)
            .map_or_else(|| fallback.to_owned(), |key| format_chord(*key))
    };
    ApprovalHints {
        confirm: label("approval-confirm", "enter"),
        allow: label("approval-allow-session", "a"),
        deny: label("approval-deny", "n"),
        custom: [
            "approval-confirm",
            "approval-allow-session",
            "approval-deny",
        ]
        .iter()
        .any(|action| bindings.contains_key(*action)),
    }
}

/// Builds the `/hotkeys` table rows from the registry plus user overrides.
#[must_use]
pub fn hotkey_lines(bindings: &Bindings) -> Vec<String> {
    let mut lines = Vec::new();
    let categories = ["Editing", "Movement", "Application", "Approval"];
    for category in categories {
        let mut first = true;
        for spec in ACTIONS.iter().filter(|spec| spec.category == category) {
            if first {
                lines.push(category.to_owned());
                first = false;
            }
            let chord = bindings.get(spec.id).map_or_else(
                || {
                    if spec.defaults.is_empty() {
                        "(unbound)".to_owned()
                    } else {
                        spec.defaults.join(" / ")
                    }
                },
                |key| format!("{} (custom)", format_chord(*key)),
            );
            lines.push(format!("  {chord:<24} {}", spec.description));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{
        ACTIONS, action_for, format_chord, hotkey_lines, parse_chord, parse_config,
        parse_config_with_diagnostics,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use serde_json::json;

    #[test]
    fn keymap_parses_chords_and_keeps_first_on_conflict() {
        let event = parse_chord("ctrl+shift+f").expect("chord");
        assert_eq!(event.code, KeyCode::Char('f'));
        assert!(event.modifiers.contains(KeyModifiers::CONTROL));
        assert!(event.modifiers.contains(KeyModifiers::SHIFT));
        assert_eq!(
            parse_chord("alt+up").map(|event| event.code),
            Some(KeyCode::Up)
        );
        assert!(parse_chord("bogus+key+extra").is_none());
        assert_eq!(format_chord(event), "ctrl+shift+f");

        let bindings = parse_config(Some(&json!({
            "keybindings": {
                "search": "ctrl+s",
                "help": "ctrl+s",
                "unknown": "ctrl+x",
                "external-editor": "ctrl+e"
            }
        })));
        assert_eq!(bindings.len(), 2);
        assert!(bindings.contains_key("search"));
        assert!(bindings.contains_key("external-editor"));
        let action = action_for(
            &bindings,
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        );
        assert_eq!(action.as_deref(), Some("search"));
    }

    #[test]
    fn approval_hints_follow_custom_bindings() {
        let default = super::approval_hints(&super::Bindings::new());
        assert_eq!(default.confirm, "enter");
        assert_eq!(default.allow, "a");
        assert_eq!(default.deny, "n");
        assert!(!default.custom);
        let mut bindings = super::Bindings::new();
        bindings.insert(
            "approval-confirm".to_owned(),
            super::parse_chord("ctrl+y").expect("chord"),
        );
        let custom = super::approval_hints(&bindings);
        assert_eq!(custom.confirm, "ctrl+y");
        assert!(custom.custom);
    }

    #[test]
    fn keymap_registry_reports_diagnostics_and_builds_hotkeys() {
        let (bindings, diagnostics) = parse_config_with_diagnostics(Some(&json!({
            "keybindings": {
                "search": "ctrl+s",
                "unknown": "ctrl+x",
                "external-editor": "not+a+real+chord",
                "help": "ctrl+h"
            }
        })));
        assert!(
            diagnostics
                .iter()
                .any(|line| line.contains("unknown keybinding action")),
            "{diagnostics:?}"
        );
        assert!(
            diagnostics
                .iter()
                .any(|line| line.contains("invalid keybinding chord")),
            "{diagnostics:?}"
        );
        assert!(!bindings.contains_key("unknown"));
        assert!(!bindings.contains_key("external-editor"));
        assert!(bindings.contains_key("search") && bindings.contains_key("help"));
        let (bindings2, diagnostics2) = parse_config_with_diagnostics(Some(&json!({
            "keybindings": {
                "search": "ctrl+s",
                "task-panel": "ctrl+s"
            }
        })));
        assert!(
            diagnostics2
                .iter()
                .any(|line| line.contains("keeping \"search\"")),
            "{diagnostics2:?}"
        );
        assert!(bindings2.contains_key("search"));
        assert!(!bindings2.contains_key("task-panel"));
        assert_eq!(ACTIONS.len(), 28);
        let lines = hotkey_lines(&bindings2);
        let joined = lines.join("\n");
        assert!(joined.contains("ctrl+s (custom)"), "{joined}");
        assert!(
            joined.contains("Toggle all tool/context output cards"),
            "{joined}"
        );
        assert!(joined.contains("ctrl+z"), "{joined}");
        assert!(joined.contains("(unbound)"), "{joined}");
    }
}
