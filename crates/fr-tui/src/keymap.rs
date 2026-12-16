// Rust guideline compliant 2026-12-14
//! User-configurable TUI key bindings (IX-07).
//!
//! The accepted config shape is a string map under `keybindings`, for example
//! `{ "search": "ctrl+shift+f", "external-editor": "ctrl+g" }`. Only the
//! declared action names are accepted; duplicate chords keep the first action
//! so a typo cannot silently create two actions on one key.

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;

/// The configurable action vocabulary.
pub const ACTIONS: &[&str] = &[
    "search",
    "external-editor",
    "copy-assistant",
    "paste-image",
    "undo",
    "redo",
    "newline",
    "submit",
    "help",
    "task-panel",
    "subagent-panel",
    "toggle-card",
    "scroll-half-page-up",
    "scroll-half-page-down",
    "scroll-line-up",
    "scroll-line-down",
    "scroll-top",
    "scroll-bottom",
    "search-next",
    "search-previous",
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

/// Parses the `keybindings` map from one activation config section.
#[must_use]
pub fn parse_config(config: Option<&Value>) -> Bindings {
    let Some(map) = config
        .and_then(|value| value.get("keybindings"))
        .and_then(Value::as_object)
    else {
        return Bindings::new();
    };
    let known: HashSet<&str> = ACTIONS.iter().copied().collect();
    let mut bindings = Bindings::new();
    let mut used_chords = Vec::new();
    for (action, chord) in map {
        if !known.contains(action.as_str()) {
            continue;
        }
        let Some(chord) = chord.as_str() else {
            continue;
        };
        let Some(event) = parse_chord(chord) else {
            continue;
        };
        let signature = (event.code, event.modifiers);
        if used_chords.contains(&signature) {
            continue;
        }
        used_chords.push(signature);
        bindings.insert(action.clone(), event);
    }
    bindings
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

#[cfg(test)]
mod tests {
    use super::{action_for, parse_chord, parse_config};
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
}
