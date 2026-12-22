// Rust guideline compliant 2026-12-11
//! Modal pickers for commands whose target is an opaque id.
//!
//! The operator should never have to copy a session UUID or a
//! `provider/model` pair out of a notice and retype it into the editor.
//! Every such command opens a filterable list instead: type to narrow,
//! arrows to move, Enter to choose, Esc to cancel. The module is pure
//! state plus navigation — the host builds the rows and performs the
//! selected action.
//!
//! The interaction vocabulary follows the shadow TUI's `/resume` picker
//! (type-to-filter, wrapping cursor, current-row marker); the rendering
//! lives in [`crate::ui`], the key routing in [`crate::keys`].

use unicode_segmentation::UnicodeSegmentation;

use crate::complete::fuzzy_score;

/// What the picker selects. The host interprets the chosen row's value
/// according to this tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    /// Adopt a stored session (the `/resume` picker).
    Resume,
    /// Read-only session lineage navigation (`/tree`).
    Tree,
    /// Choose a provider/model route (the `/model` picker).
    Model,
    /// Choose a reasoning effort for the pending route (the `/model`
    /// picker's second stage).
    Effort,
    /// Choose an Agent preset (the `/preset` picker).
    Preset,
    /// Choose a durable fork point (the `/fork` picker).
    Fork,
    /// Choose a reminder to delete (the `/schedule delete` picker).
    ScheduleDelete,
    /// Choose a reminder whose delivery history to show (the
    /// `/schedule history` picker).
    ScheduleHistory,
    /// Choose a queued prompt to drop (the `/queue drop` picker).
    QueueDrop,
    /// Choose a queued prompt to steer (the `/queue steer` picker).
    QueueSteer,
    /// Choose a queued prompt to edit (the `/queue edit` picker; the host
    /// pre-fills the command line for in-place editing).
    QueueEdit,
    /// Browse the workspace and preview a text file (the `/files`
    /// picker).
    Files,
    /// Browse the workspace and attach the chosen file's `@` mention (the
    /// `/attach` picker).
    Attach,
    /// Choose a settings namespace (`/config`).
    Config,
    /// Choose one changed file from the latest turn (`/changes`).
    Changes,
    /// Choose a retained terminal (`/terminal`).
    Terminal,
    /// Choose the shell for a new terminal (`/terminal new`).
    Shell,
}

impl PickerKind {
    /// The footer hint for this picker's key vocabulary.
    #[must_use]
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Resume => {
                "tab scope · ^S/^N/^P · ^R/^D · ^V preview · ^Y copy · enter confirm · esc cancel"
            }
            Self::Tree => "type filter · ↑/↓ · ^V preview · ^Y copy · enter open · esc cancel",
            Self::Model | Self::Preset => {
                "type to filter · ↑/↓ select · enter confirm · esc cancel"
            }
            Self::Fork => "type to filter · ↑/↓ select · enter fork · esc cancel",
            Self::Files => "type to filter · ↑/↓ select · enter open · esc cancel",
            Self::Attach | Self::Terminal => {
                "type to filter · ↑/↓ select · enter attach · esc cancel"
            }
            Self::Effort => "↑/↓ select · enter apply · esc cancel",
            Self::ScheduleDelete => "type to filter · ↑/↓ select · enter delete · esc cancel",
            Self::ScheduleHistory => "type to filter · ↑/↓ select · enter show · esc cancel",
            Self::QueueDrop => "type to filter · ↑/↓ select · enter drop · esc cancel",
            Self::QueueSteer => "type to filter · ↑/↓ select · enter steer · esc cancel",
            Self::QueueEdit => "type to filter · ↑/↓ select · enter edit · esc cancel",
            Self::Config => "type to filter · ↑/↓ select · enter inspect · esc cancel",
            Self::Changes => "type to filter · ↑/↓ select · enter diff · esc cancel",
            Self::Shell => "type to filter · ↑/↓ select · enter create · esc cancel",
        }
    }
}

/// One selectable row.
///
/// `value` is the opaque payload the host acts on; `label` and `detail`
/// are display-only. The host owns every word — the picker never parses
/// its own strings back into ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerRow {
    /// The opaque value handed back on confirmation.
    pub value: String,
    /// The primary display line (title, model name, prompt head).
    pub label: String,
    /// The secondary display line (age, route, id prefix).
    pub detail: String,
    /// Whether this row is the session's current choice.
    pub current: bool,
    /// Whether the row is shown but cannot be chosen (a catalog gap, an
    /// already-live session). The cursor skips it.
    pub disabled: bool,
    /// The session cwd for resume rows (empty for non-session pickers).
    pub cwd: String,
}

/// Collapses line breaks in display text so a two-line row stays two lines
/// (a title or prompt that slipped a newline must not shift the viewport).
fn one_line(text: String) -> String {
    if text.contains(['\n', '\r']) {
        text.replace(['\n', '\r'], " ")
    } else {
        text
    }
}

impl PickerRow {
    /// Builds one enabled row.
    #[must_use]
    pub fn new(
        value: impl Into<String>,
        label: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            value: value.into(),
            label: one_line(label.into()),
            detail: one_line(detail.into()),
            current: false,
            disabled: false,
            cwd: String::new(),
        }
    }

    /// Carries the row's session cwd (the resume scope filter/display).
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<String>) -> Self {
        self.cwd = cwd.into();
        self
    }

    /// Marks the row as the current choice (the renderer appends `*`).
    #[must_use]
    pub const fn current(mut self) -> Self {
        self.current = true;
        self
    }

    /// Marks the row as display-only (the cursor skips it).
    #[must_use]
    pub const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Whether the row survives one filter pass. The label, detail, and
    /// opaque value are all matched, so a title, an id prefix, or a
    /// provider name all narrow the list.
    fn matches(&self, needle: &str) -> bool {
        fuzzy_score(&self.label, needle).is_some()
            || fuzzy_score(&self.detail, needle).is_some()
            // Ids use substring matching, not fuzzy subsequences: a
            // UUID containing `d…o…c…s` in order must not survive a
            // title filter by accident, while an id prefix still does.
            || self
                .value
                .to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase())
    }
}

/// Whether one row matches the picker filter syntax: `re:<pattern>` regex,
/// `"exact phrase"` substring, or the default fuzzy/substring search.
fn row_matches_filter(row: &PickerRow, needle: &str) -> bool {
    if let Some(pattern) = needle.strip_prefix("re:") {
        return regex::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .is_ok_and(|regex| {
                regex.is_match(&row.label)
                    || regex.is_match(&row.detail)
                    || regex.is_match(&row.value)
            });
    }
    if needle.len() >= 2 && needle.starts_with('"') && needle.ends_with('"') {
        let phrase = needle[1..needle.len() - 1].to_lowercase();
        if phrase.is_empty() {
            return true;
        }
        return row.label.to_lowercase().contains(&phrase)
            || row.detail.to_lowercase().contains(&phrase)
            || row.value.to_lowercase().contains(&phrase);
    }
    row.matches(needle)
}

/// One open picker: the full row set, the filtered view, the filter text,
/// and the cursor.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the resume picker carries independent scope/sort/named/path toggles"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picker {
    /// What confirmation means.
    pub kind: PickerKind,
    /// The overlay title (host-owned wording).
    pub title: String,
    /// The rows visible after the current filter.
    pub rows: Vec<PickerRow>,
    /// The filter text shown in the search line.
    pub filter: String,
    /// The caret byte offset inside `filter`.
    pub filter_caret: usize,
    /// The cursor's index over `rows` (always an enabled row, when one
    /// exists).
    pub selected: usize,
    /// The pending route a second-stage picker acts on (the effort
    /// picker carries the model the operator just chose).
    pub target: Option<(String, String)>,
    /// Resume picker: show sessions from all folders instead of only the
    /// current working directory.
    pub resume_scope_all: bool,
    /// Resume picker: sort alphabetically by title instead of recency order.
    pub resume_sort_name: bool,
    /// Resume picker: hide untitled sessions.
    pub resume_named_only: bool,
    /// Resume picker: append each row's cwd path to its detail line.
    pub resume_show_path: bool,
    /// Resume picker: selected session id awaiting delete confirmation.
    pub delete_confirm: Option<String>,
    /// The current session working directory (the default resume scope).
    pub resume_cwd: String,
    /// The unfiltered open-time snapshot the filter is applied against.
    all: Vec<PickerRow>,
}

impl Picker {
    /// Opens a picker over `rows` with an empty filter. The cursor starts
    /// on the first enabled row (or the current row, when the host calls
    /// [`Self::select_value`] afterwards).
    #[must_use]
    pub fn new(kind: PickerKind, title: impl Into<String>, rows: Vec<PickerRow>) -> Self {
        let mut picker = Self {
            kind,
            title: title.into(),
            rows: Vec::new(),
            filter: String::new(),
            filter_caret: 0,
            selected: 0,
            target: None,
            resume_scope_all: false,
            resume_sort_name: false,
            resume_named_only: false,
            resume_show_path: false,
            delete_confirm: None,
            resume_cwd: String::new(),
            all: rows,
        };
        picker.refilter();
        picker
    }

    /// Carries the pending route for a second-stage picker.
    #[must_use]
    pub fn with_target(mut self, provider: impl Into<String>, model: impl Into<String>) -> Self {
        self.target = Some((provider.into(), model.into()));
        self
    }

    /// Puts the cursor on the row carrying `value`, when it is enabled
    /// and visible; returns whether it moved.
    pub fn select_value(&mut self, value: &str) -> bool {
        let Some(index) = self
            .rows
            .iter()
            .position(|row| row.value == value && !row.disabled)
        else {
            return false;
        };
        self.selected = index;
        true
    }

    /// Moves the cursor up one enabled row, wrapping.
    pub fn move_up(&mut self) {
        let Some(index) = self.previous_enabled(self.selected) else {
            return;
        };
        self.selected = index;
    }

    /// Moves the cursor down one enabled row, wrapping.
    pub fn move_down(&mut self) {
        let Some(index) = self.next_enabled(self.selected) else {
            return;
        };
        self.selected = index;
    }

    /// Moves the cursor to the first enabled row.
    pub fn select_first(&mut self) {
        if let Some(index) = self.first_enabled() {
            self.selected = index;
        }
    }

    /// Moves the cursor to the last enabled row.
    pub fn select_last(&mut self) {
        if let Some(index) = self.last_enabled() {
            self.selected = index;
        }
    }

    /// Clamps the filter caret to a UTF-8 boundary within `filter`.
    #[must_use]
    pub fn filter_caret(&self) -> usize {
        let mut caret = self.filter_caret.min(self.filter.len());
        while caret > 0 && !self.filter.is_char_boundary(caret) {
            caret -= 1;
        }
        caret
    }

    /// Inserts one printable character at the filter caret and re-applies.
    pub fn push_char(&mut self, character: char) {
        let caret = self.filter_caret();
        self.filter.insert(caret, character);
        self.filter_caret = caret + character.len_utf8();
        self.refilter();
    }

    /// Inserts pasted text at the filter caret and re-applies the filter.
    pub fn insert_filter(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let caret = self.filter_caret();
        self.filter.insert_str(caret, text);
        self.filter_caret = caret + text.len();
        self.refilter();
    }

    /// Removes the grapheme before the filter caret and re-applies.
    pub fn pop_char(&mut self) {
        let caret = self.filter_caret();
        if caret == 0 {
            return;
        }
        let previous = self.filter[..caret]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index);
        self.filter.replace_range(previous..caret, "");
        self.filter_caret = previous;
        self.refilter();
    }

    /// Removes the grapheme after the filter caret and re-applies.
    pub fn delete_filter_at(&mut self) {
        let caret = self.filter_caret();
        if caret >= self.filter.len() {
            return;
        }
        let next = self.filter[caret..]
            .grapheme_indices(true)
            .nth(1)
            .map_or(self.filter.len(), |(index, _)| caret + index);
        self.filter.replace_range(caret..next, "");
        self.filter_caret = caret;
        self.refilter();
    }

    /// Moves the filter caret one grapheme left.
    pub fn filter_left(&mut self) {
        let caret = self.filter_caret();
        self.filter_caret = self.filter[..caret]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index);
    }

    /// Moves the filter caret one grapheme right.
    pub fn filter_right(&mut self) {
        let caret = self.filter_caret();
        if caret >= self.filter.len() {
            return;
        }
        self.filter_caret = self.filter[caret..]
            .grapheme_indices(true)
            .nth(1)
            .map_or(self.filter.len(), |(index, _)| caret + index);
    }

    /// Moves the filter caret to the start of the filter line.
    pub const fn filter_home(&mut self) {
        self.filter_caret = 0;
    }

    /// Moves the filter caret to the end of the filter line.
    pub const fn filter_end(&mut self) {
        self.filter_caret = self.filter.len();
    }

    /// Clears the filter and restores the full row set.
    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.filter_caret = 0;
        self.refilter();
    }

    /// Renames one row's label after a successful session-title rename.
    pub fn rename_value(&mut self, value: &str, label: &str) {
        for row in &mut self.all {
            if row.value == value {
                label.clone_into(&mut row.label);
            }
        }
        self.refilter();
    }

    /// Sets the resume picker's current folder (the default scope).
    pub fn set_resume_cwd(&mut self, cwd: impl Into<String>) {
        self.resume_cwd = cwd.into();
        self.refilter();
    }

    /// Tab: toggle the resume scope between the current folder and all.
    pub fn toggle_resume_scope(&mut self) {
        self.resume_scope_all = !self.resume_scope_all;
        self.refilter();
    }

    /// Ctrl+S: toggle resume sorting between recency and title.
    pub fn toggle_resume_sort(&mut self) {
        self.resume_sort_name = !self.resume_sort_name;
        self.refilter();
    }

    /// Ctrl+N: toggle the named-only resume filter.
    pub fn toggle_resume_named(&mut self) {
        self.resume_named_only = !self.resume_named_only;
        self.refilter();
    }

    /// Ctrl+P: toggle the resume path column.
    pub fn toggle_resume_path(&mut self) {
        self.resume_show_path = !self.resume_show_path;
        self.refilter();
    }

    /// The selected row, when the filtered list has one.
    #[must_use]
    pub fn selected_row(&self) -> Option<&PickerRow> {
        self.rows.get(self.selected)
    }

    /// The open-time row count (the denominator of the filter's match
    /// count the overlay renders).
    #[must_use]
    pub const fn total_rows(&self) -> usize {
        self.all.len()
    }

    /// Enters the delete-confirmation state for the selected enabled row.
    #[must_use]
    pub fn begin_delete_confirm(&mut self) -> Option<String> {
        let row = self.selected_row().filter(|row| !row.disabled)?;
        let value = row.value.clone();
        self.delete_confirm = Some(value.clone());
        Some(value)
    }

    /// Cancels a pending delete confirmation without deleting anything.
    pub fn cancel_delete_confirm(&mut self) {
        self.delete_confirm = None;
    }

    /// Confirms the pending delete and clears the confirmation state.
    #[must_use]
    pub const fn confirm_delete(&mut self) -> Option<String> {
        self.delete_confirm.take()
    }

    /// The display label of the row awaiting delete confirmation.
    #[must_use]
    pub fn delete_confirm_label(&self) -> Option<&str> {
        let value = self.delete_confirm.as_deref()?;
        self.rows
            .iter()
            .find(|row| row.value == value)
            .map(|row| row.label.as_str())
    }

    /// Removes one deleted row from the snapshot and visible list.
    pub fn remove_row(&mut self, value: &str) {
        self.all.retain(|row| row.value != value);
        self.rows.retain(|row| row.value != value);
        if self.delete_confirm.as_deref() == Some(value) {
            self.delete_confirm = None;
        }
        self.refilter();
    }

    /// The choice Enter would confirm, when the selected row is enabled.
    #[must_use]
    pub fn confirm(&self) -> Option<PickerChoice> {
        let row = self.selected_row().filter(|row| !row.disabled)?;
        Some(PickerChoice {
            kind: self.kind,
            value: row.value.clone(),
            target: self.target.clone(),
        })
    }

    /// Rebuilds `rows` from the open-time snapshot, preserving the
    /// selected value when it survives the new filter.
    fn refilter(&mut self) {
        let selected_value = self.selected_row().map(|row| row.value.clone());
        let needle = self.filter.trim();
        let mut candidates: Vec<PickerRow> = self
            .all
            .iter()
            .filter(|row| {
                if self.kind == PickerKind::Resume {
                    if !self.resume_scope_all && !row.cwd.is_empty() && row.cwd != self.resume_cwd {
                        return false;
                    }
                    if self.resume_named_only && row.label == "(untitled)" {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        if self.kind == PickerKind::Resume && self.resume_sort_name {
            candidates.sort_by(|left, right| {
                left.label
                    .to_lowercase()
                    .cmp(&right.label.to_lowercase())
                    .then_with(|| left.value.cmp(&right.value))
            });
        }
        self.rows = if needle.is_empty() {
            candidates
        } else {
            candidates
                .into_iter()
                .filter(|row| row_matches_filter(row, needle))
                .collect()
        };
        if let Some(value) = selected_value
            && let Some(index) = self
                .rows
                .iter()
                .position(|row| row.value == value && !row.disabled)
        {
            self.selected = index;
            return;
        }
        if let Some(index) = self.first_enabled() {
            self.selected = index;
        } else {
            self.selected = 0;
        }
    }

    /// The first enabled row index, if any.
    fn first_enabled(&self) -> Option<usize> {
        self.rows.iter().position(|row| !row.disabled)
    }

    /// The last enabled row index, if any.
    fn last_enabled(&self) -> Option<usize> {
        self.rows.iter().rposition(|row| !row.disabled)
    }

    /// The next enabled row after `from`, wrapping to the start; `None`
    /// when the list has no enabled row.
    fn next_enabled(&self, from: usize) -> Option<usize> {
        let len = self.rows.len();
        (1..=len)
            .map(|offset| (from + offset) % len)
            .find(|&index| self.rows.get(index).is_some_and(|row| !row.disabled))
    }

    /// The previous enabled row before `from`, wrapping to the end;
    /// `None` when the list has no enabled row.
    fn previous_enabled(&self, from: usize) -> Option<usize> {
        let len = self.rows.len();
        if len == 0 {
            return None;
        }
        (1..=len)
            .map(|offset| (from + len - offset) % len)
            .find(|&index| self.rows.get(index).is_some_and(|row| !row.disabled))
    }
}

/// One confirmation: the picker kind, the chosen opaque value, and the
/// pending route for a second-stage picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerChoice {
    /// Which action the host must carry out.
    pub kind: PickerKind,
    /// The chosen row's opaque value.
    pub value: String,
    /// The provider/model the effort picker was opened for.
    pub target: Option<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<PickerRow> {
        vec![
            PickerRow::new("s-1", "Fix the parser", "2m ago · session-1"),
            PickerRow::new("s-2", "Write the docs", "3h ago · session-2"),
            PickerRow::new("s-3", "Fix the renderer", "1d ago · session-3").current(),
        ]
    }

    #[test]
    fn row_text_collapses_newlines_to_keep_two_lines_per_row() {
        let row = PickerRow::new("v\n1", "Fix\nparser", "2m\r ago");
        assert_eq!(row.value, "v\n1", "the opaque payload is never rewritten");
        assert_eq!(row.label, "Fix parser");
        assert_eq!(row.detail, "2m  ago");
    }

    #[test]
    fn ids_match_by_substring_not_subsequence() {
        let mut picker = Picker::new(
            PickerKind::Resume,
            "Resume",
            vec![PickerRow::new("session-d1o2c3s9", "Unrelated title", "")],
        );
        // The id happens to contain d…o…c…s in order; a title filter
        // must not keep the row alive through that accident.
        for character in "docs".chars() {
            picker.push_char(character);
        }
        assert_eq!(picker.rows.len(), 0);
        picker.clear_filter();
        for character in "d1o2".chars() {
            picker.push_char(character);
        }
        assert_eq!(picker.rows.len(), 1, "an id substring still matches");
    }

    #[test]
    fn the_cursor_starts_on_the_first_enabled_row_and_wraps() {
        let mut picker = Picker::new(PickerKind::Resume, "Resume", rows());
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("s-1")
        );
        picker.move_down();
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("s-2")
        );
        picker.move_down();
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("s-3")
        );
        picker.move_down();
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("s-1")
        );
        picker.move_up();
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("s-3")
        );
    }

    #[test]
    fn the_cursor_skips_disabled_rows() {
        let rows = vec![
            PickerRow::new("a", "Alpha", ""),
            PickerRow::new("b", "Beta", "").disabled(),
            PickerRow::new("c", "Gamma", ""),
        ];
        let mut picker = Picker::new(PickerKind::Model, "Models", rows);
        picker.move_down();
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("c")
        );
        picker.move_up();
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("a")
        );
    }

    #[test]
    fn typing_filters_on_title_detail_and_value_and_preserves_the_cursor() {
        let mut picker = Picker::new(PickerKind::Resume, "Resume", rows());
        picker.select_value("s-2");
        for character in "docs".chars() {
            picker.push_char(character);
        }
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("s-2")
        );
        assert_eq!(picker.rows.len(), 1, "only 'Write the docs' contains docs");
        for _ in 0..4 {
            picker.pop_char();
        }
        assert_eq!(picker.rows.len(), 3);
        // A value-prefix filter narrows to the id as well.
        for character in "session-3".chars() {
            picker.push_char(character);
        }
        assert_eq!(
            picker.selected_row().map(|row| row.value.as_str()),
            Some("s-3")
        );
        // A filter with no hits leaves no confirmation.
        picker.clear_filter();
        for character in "zzz".chars() {
            picker.push_char(character);
        }
        assert_eq!(picker.rows.len(), 0);
        assert_eq!(picker.confirm(), None);
    }

    #[test]
    fn selecting_the_current_value_marks_that_row_and_changes_confirmation() {
        let mut picker = Picker::new(PickerKind::Preset, "Presets", rows());
        assert!(picker.select_value("s-3"));
        assert!(picker.selected_row().is_some_and(|row| row.current));
        assert_eq!(
            picker.confirm().map(|choice| choice.value),
            Some("s-3".to_owned())
        );
        assert!(!picker.select_value("missing"));
    }

    #[test]
    fn a_disabled_row_never_confirms() {
        let rows = vec![PickerRow::new("only", "Only", "").disabled()];
        let mut picker = Picker::new(PickerKind::Model, "Models", rows);
        picker.select_first();
        assert_eq!(picker.confirm(), None);
        picker.move_down();
        assert_eq!(picker.selected, 0);
    }

    #[test]
    fn the_effort_picker_carries_its_pending_route() {
        let picker = Picker::new(
            PickerKind::Effort,
            "Effort",
            vec![PickerRow::new("high", "High", "high · default")],
        )
        .with_target("deepseek-official", "deepseek-flash");
        let choice = picker.confirm().expect("confirm");
        assert_eq!(
            choice.target,
            Some(("deepseek-official".to_owned(), "deepseek-flash".to_owned()))
        );
    }
    #[test]
    fn resume_picker_scope_sort_filters_and_exact_search() {
        let rows = vec![
            PickerRow::new("s1", "Beta", "2m · s1").with_cwd("/work"),
            PickerRow::new("s2", "Alpha", "3h · s2").with_cwd("/work"),
            PickerRow::new("s3", "Zed", "5m · s3").with_cwd("/other"),
            PickerRow::new("s4", "(untitled)", "6m · s4").with_cwd("/other"),
        ];
        let mut picker = Picker::new(PickerKind::Resume, "Resume Session", rows);
        picker.set_resume_cwd("/work");
        let values = |picker: &Picker| {
            picker
                .rows
                .iter()
                .map(|row| row.value.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            values(&picker),
            vec!["s1", "s2"],
            "default scope is current folder"
        );
        picker.toggle_resume_scope();
        assert_eq!(
            values(&picker),
            vec!["s1", "s2", "s3", "s4"],
            "All includes other folders"
        );
        picker.toggle_resume_named();
        assert_eq!(
            values(&picker),
            vec!["s1", "s2", "s3"],
            "named-only hides untitled"
        );
        picker.toggle_resume_sort();
        assert_eq!(
            picker
                .rows
                .iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "Beta", "Zed"],
            "sort toggles to alphabetical"
        );
        picker.toggle_resume_path();
        assert!(picker.resume_show_path);
        picker.insert_filter("\"alp");
        picker.clear_filter();
        picker.insert_filter("\"alpha\"");
        assert_eq!(values(&picker), vec!["s2"], "exact phrase search");
        picker.clear_filter();
        picker.insert_filter("re:^b");
        assert_eq!(values(&picker), vec!["s1"], "regex search");
        picker.clear_filter();
        picker.insert_filter("re:[");
        assert!(picker.rows.is_empty(), "an invalid regex matches nothing");
    }
    #[test]
    fn rename_value_updates_the_row_and_preserves_the_filter() {
        let mut picker = Picker::new(
            PickerKind::Resume,
            "Resume Session",
            vec![
                PickerRow::new("s1", "Old", "2m").with_cwd("/work"),
                PickerRow::new("s2", "Other", "3m").with_cwd("/work"),
            ],
        );
        picker.set_resume_cwd("/work");
        picker.insert_filter("Old");
        assert_eq!(picker.rows.len(), 1);
        picker.rename_value("s1", "Renamed");
        assert_eq!(picker.rows.len(), 0, "filter no longer matches");
        picker.clear_filter();
        assert!(picker.rows.iter().any(|row| row.label == "Renamed"));
    }
}
