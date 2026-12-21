//! Selection cache and rendering.
//!
//! One cache covers every connected `VSCode` window, keyed by the connection
//! port. Readers aggregate the most recently written owned snapshot and
//! honor per-connection dismissal watermarks (an identical re-send does not
//! resurrect a dismissed pill; a genuinely new selection does).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use fr_wire::services::ide::IdeSelection;

use crate::scope;

/// The pill's inner-text cap (characters) so the prefix stays short.
pub const PILL_INNER_CHARS: usize = 32;

/// The longest selected-text span that may enter the prompt context.
pub const IDE_TEXT_BUDGET_CHARS: usize = 200_000;

/// The pill's leading glyph (U+29C9).
const PILL_GLYPH: char = '\u{29C9}';

type Slots = BTreeMap<u16, (u64, IdeSelection)>;

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A thread-safe, per-connection-keyed snapshot cache.
#[derive(Debug, Clone, Default)]
pub struct CachedSelection {
    slots: Arc<RwLock<Slots>>,
    dismissed: Arc<RwLock<BTreeMap<u16, u64>>>,
    clock: Arc<AtomicU64>,
}

impl CachedSelection {
    /// Creates an empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// True when `selection` belongs to the workspace rooted at `root`.
    fn owns(root: &str, selection: &IdeSelection) -> bool {
        scope::contains(root, &selection.file_path)
    }

    /// Replaces one connection's snapshot. Returns true when it changed.
    #[must_use]
    ///
    /// An identical re-send is a total no-op: it preserves the dismissal
    /// watermark nor advances the write order.
    pub fn update(&self, port: u16, selection: IdeSelection) -> bool {
        let mut slots = write_lock(&self.slots);
        let unchanged = slots
            .get(&port)
            .is_some_and(|(_, previous)| *previous == selection);
        if unchanged {
            return false;
        }
        let order = self.clock.fetch_add(1, Ordering::Relaxed);
        slots.insert(port, (order, selection));
        drop(slots);
        write_lock(&self.dismissed).remove(&port);
        true
    }

    /// The newest owned, non-dismissed, non-empty snapshot with its port.
    #[must_use]
    pub fn get_with_key(&self, root: &str) -> Option<(u16, IdeSelection)> {
        let dismissed = read_lock(&self.dismissed);
        read_lock(&self.slots)
            .iter()
            .filter(|(_, (_, selection))| !selection.is_no_editor())
            .filter(|(port, (order, _))| dismissed.get(port) != Some(order))
            .filter(|(_, (_, selection))| Self::owns(root, selection))
            .max_by_key(|(_, (order, _))| *order)
            .map(|(port, (_, selection))| (*port, selection.clone()))
    }

    /// The newest owned snapshot for `root`.
    #[must_use]
    pub fn get_for(&self, root: &str) -> Option<IdeSelection> {
        self.get_with_key(root).map(|(_, selection)| selection)
    }

    /// Retires the current owned snapshot from the pill and injection faces.
    #[must_use]
    pub fn dismiss_current(&self, root: &str) -> bool {
        let Some((port, _)) = self.get_with_key(root) else {
            return false;
        };
        let Some(order) = read_lock(&self.slots).get(&port).map(|(order, _)| *order) else {
            return false;
        };
        write_lock(&self.dismissed).insert(port, order);
        true
    }

    /// Consumes the current owned snapshot (the submit half of the pill).
    #[must_use]
    pub fn consume_current(&self, root: &str) -> bool {
        self.dismiss_current(root)
    }

    /// Clears one connection's snapshot and dismissal watermark.
    /// Returns true when a cached entry was removed.
    #[must_use]
    pub fn clear(&self, port: u16) -> bool {
        write_lock(&self.dismissed).remove(&port);
        write_lock(&self.slots).remove(&port).is_some()
    }

    /// Number of connections holding a cached snapshot.
    #[must_use]
    pub fn connected_count(&self) -> usize {
        read_lock(&self.slots).len()
    }
}

/// Truncates the middle of `text` to at most `max` chars, keeping both ends.
fn truncate_middle(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_owned();
    }
    let budget = max.saturating_sub(1);
    let head_len = budget / 2;
    let tail_len = budget - head_len;
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(count - tail_len).collect();
    format!("{head}\u{2026}{tail}")
}

/// Flattens a display fragment to one row: inner `]` becomes `)`, newlines
/// become spaces.
fn flatten_one_row(text: &str) -> String {
    text.replace(']', ")").replace(['\r', '\n'], " ")
}

/// The input-band pill for one selection snapshot.
#[must_use]
pub fn pill_label(selection: &Option<IdeSelection>) -> Option<String> {
    let selection = selection.as_ref()?;
    if selection.is_no_editor() {
        return None;
    }
    let inner = if selection.has_selection() {
        let count = selection.selection_line_count();
        format!(
            "{PILL_GLYPH} {count} {} selected",
            if count == 1 { "line" } else { "lines" }
        )
    } else {
        format!("{PILL_GLYPH} In {}", file_name_of(&selection.file_path))
    };
    let flattened = flatten_one_row(&inner);
    Some(format!(
        "[{}] ",
        truncate_middle(&flattened, PILL_INNER_CHARS)
    ))
}

/// The one-line dim digest shown under the user's prompt in the timeline.
#[must_use]
pub fn timeline_summary(selection: &Option<IdeSelection>) -> String {
    let Some(selection) = selection else {
        return String::new();
    };
    if selection.is_no_editor() {
        return String::new();
    }
    let name = file_name_of(&selection.file_path);
    if selection.has_selection() {
        flatten_one_row(&format!(
            "{PILL_GLYPH} {name} \u{7b2c} {}-{} \u{884c} \u{b7} {} \u{884c}",
            selection.start_line_display(),
            selection.end_line_display(),
            selection.selection_line_count()
        ))
    } else {
        flatten_one_row(&format!("{PILL_GLYPH} {name}"))
    }
}

/// The display name of a file path: its final component, or the whole path.
fn file_name_of(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_owned()
}

/// Renders the `<ide-context>` block for prompt injection.
#[must_use]
pub fn render_ide_context(selection: &Option<IdeSelection>) -> String {
    let Some(selection) = selection else {
        return String::new();
    };
    if selection.is_no_editor() {
        return String::new();
    }
    let file_path = neutralize_ide_tags(&flatten_one_row(&selection.file_path));
    if selection.has_selection() {
        format!(
            "<ide-context>\ncurrent file: {file_path}\nselected: lines {}-{}\n{}\n</ide-context>\n",
            selection.start_line_display(),
            selection.end_line_display(),
            render_selected_text(&selection.text),
        )
    } else {
        format!("<ide-context>\ncurrent file: {file_path}\n</ide-context>\n")
    }
}

/// Neutralizes delimiter text embedded in untrusted workspace-controlled
/// values so a file name or selection cannot forge the block boundary.
fn neutralize_ide_tags(text: &str) -> String {
    text.replace("<ide-context>", "< ide-context>")
        .replace("</ide-context>", "< /ide-context>")
}

/// Wraps the selected text in the bounded context body and neutralizes any
/// embedded delimiter text so the selection cannot forge the block boundary.
fn render_selected_text(text: &str) -> String {
    let bounded: String = if text.chars().count() > IDE_TEXT_BUDGET_CHARS {
        let head: String = text.chars().take(IDE_TEXT_BUDGET_CHARS).collect();
        format!("{head}\n[selection truncated at {IDE_TEXT_BUDGET_CHARS} characters]")
    } else {
        text.to_owned()
    };
    neutralize_ide_tags(&bounded)
}
