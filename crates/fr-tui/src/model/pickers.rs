use super::{Model, Block};
use crate::picker::Picker;
use serde_json::Value;

/// One pending approval dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalDialog {
    /// The tool about to run.
    pub tool: String,
    /// The permission kind (`command`/`network`/`filesystem`).
    pub kind: String,
    /// The evaluated command/operation text.
    pub command: String,
    /// The highlighted option (0 yes, 1 session, 2 no).
    pub selected: usize,
    /// The queue depth including this ask.
    pub queued: usize,
    /// The asking session.
    pub agent: String,
}

/// One question option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionOptionView {
    /// The option label.
    pub label: String,
    /// The optional description.
    pub description: Option<String>,
}

/// One question in the modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionView {
    /// The stable id.
    pub id: String,
    /// The optional short header.
    pub header: Option<String>,
    /// The question text.
    pub question: String,
    /// The optional detail text.
    pub detail: Option<String>,
    /// The options.
    pub options: Vec<QuestionOptionView>,
    /// Whether multiple options may be selected.
    pub multi_select: bool,
    /// The plan-review approve label, when the intent names one.
    pub approve: Option<String>,
    /// Whether the ask carries the `plan-review` intent (a non-approve
    /// answer cancels the review).
    pub plan_review: bool,
}

/// One free-text editor state (the question dialog's `Other` field).
///
/// The caret is a byte offset into the text; the undo/redo stacks hold
/// `(text, caret)` snapshots so an accidental edit can be reverted without
/// leaving the field. `None` in `caret` means "end of text".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestionOtherEdit {
    /// Caret byte offset (`None` = end of text).
    pub caret: Option<usize>,
    /// Undo snapshots (oldest first).
    pub(crate) undo: Vec<(String, usize)>,
    /// Redo snapshots (oldest first).
    pub(crate) redo: Vec<(String, usize)>,
}

impl QuestionOtherEdit {
    /// The effective caret clamped to `text`.
    #[must_use]
    pub fn caret_in(&self, text: &str) -> usize {
        let mut caret = self.caret.unwrap_or(text.len()).min(text.len());
        while caret > 0 && !text.is_char_boundary(caret) {
            caret -= 1;
        }
        caret
    }

    /// Places the caret at `caret` (clamped to a character boundary).
    pub fn set_caret(&mut self, text: &str, mut caret: usize) {
        caret = caret.min(text.len());
        while caret > 0 && !text.is_char_boundary(caret) {
            caret -= 1;
        }
        self.caret = Some(caret);
    }

    /// Pushes one undo snapshot (bounded, clears redo).
    pub fn push_undo(&mut self, text: &str, caret: usize) {
        pub(super) const UNDO_LIMIT: usize = 1000;
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push((text.to_owned(), caret));
        self.redo.clear();
    }

    /// Restores the previous undo snapshot into `text`.
    pub fn undo(&mut self, text: &mut String) -> bool {
        pub(super) const UNDO_LIMIT: usize = 1000;
        let Some((previous, caret)) = self.undo.pop() else {
            return false;
        };
        if self.redo.len() >= UNDO_LIMIT {
            self.redo.remove(0);
        }
        self.redo.push((text.clone(), self.caret_in(text)));
        *text = previous;
        self.set_caret(text, caret);
        true
    }

    /// Re-applies the most recent undone snapshot into `text`.
    pub fn redo(&mut self, text: &mut String) -> bool {
        pub(super) const UNDO_LIMIT: usize = 1000;
        let Some((next, caret)) = self.redo.pop() else {
            return false;
        };
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push((text.clone(), self.caret_in(text)));
        *text = next;
        self.set_caret(text, caret);
        true
    }
}

/// The full-screen question dialog state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionDialog {
    /// The questions.
    pub questions: Vec<QuestionView>,
    /// The current page (`questions.len()` is the review page).
    pub page: usize,
    /// The highlighted row on the page (options, then Other).
    pub cursor: usize,
    /// Per-question selected flags.
    pub selected: Vec<Vec<bool>>,
    /// Per-question free-text answers.
    pub other: Vec<String>,
    /// Per-question free-text caret/undo state.
    pub other_edit: Vec<QuestionOtherEdit>,
    /// Whether the Other row is being edited.
    pub editing_other: bool,
    /// The review page's highlighted button (0 submit, 1 cancel).
    pub review_selected: usize,
    /// The calling session.
    pub agent: String,
    /// The call id, when the ask carried one.
    pub call_id: Option<String>,
}

impl QuestionDialog {
    /// The review page marker.
    #[must_use]
    pub const fn on_review(&self) -> bool {
        self.page >= self.questions.len()
    }

    /// Advances to the next question page (clamped at the review page).
    pub const fn next_page(&mut self) {
        if self.page < self.questions.len() {
            self.page += 1;
        }
        self.cursor = 0;
        self.editing_other = false;
    }

    /// Steps back one question page.
    pub const fn prev_page(&mut self) {
        self.page = self.page.saturating_sub(1);
        self.cursor = 0;
        self.editing_other = false;
    }

    /// The answer batch (`{answers:[{id, selected, custom?}]}`).
    #[must_use]
    pub fn answer_batch(&self) -> Value {
        let mut answers = Vec::new();
        for (index, question) in self.questions.iter().enumerate() {
            let selected: Vec<String> = question
                .options
                .iter()
                .enumerate()
                .filter(|(option, _)| {
                    self.selected
                        .get(index)
                        .and_then(|flags| flags.get(*option))
                        .copied()
                        .unwrap_or(false)
                })
                .map(|(_, option)| option.label.clone())
                .collect();
            let custom = self
                .other
                .get(index)
                .filter(|text| !text.trim().is_empty())
                .cloned();
            let mut item = serde_json::json!({ "id": question.id });
            if question.multi_select {
                item["selected"] = serde_json::json!(selected);
            } else {
                item["selected"] = serde_json::json!(if custom.is_some() {
                    Vec::<String>::new()
                } else {
                    selected
                });
            }
            if let Some(custom) = custom {
                item["custom"] = serde_json::json!(custom);
            }
            answers.push(item);
        }
        serde_json::json!({ "answers": answers })
    }
}

/// One screen cell coordinate for a screen selection anchor/focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionPoint {
    /// Terminal column (0-based).
    pub column: u16,
    /// Terminal row (0-based).
    pub row: u16,
}

/// The active screen selection (terminal-cell coordinates captured by drag).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// Where the drag started.
    pub anchor: SelectionPoint,
    /// Where the pointer/caret currently ends.
    pub focus: SelectionPoint,
    /// Whether a drag gesture is still in progress.
    pub dragging: bool,
}

impl Selection {
    /// The normalized (top-left, bottom-right) corners in row-major order.
    #[must_use]
    pub const fn ordered(self) -> (SelectionPoint, SelectionPoint) {
        let anchor_first = self.anchor.row < self.focus.row
            || (self.anchor.row == self.focus.row && self.anchor.column <= self.focus.column);
        if anchor_first {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

/// The inline rename prompt opened from the resume picker (`Ctrl+R`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePrompt {
    /// The session id being renamed.
    pub target: String,
    /// The editable title.
    pub text: String,
    /// Caret byte offset inside `text`.
    pub caret: usize,
}

impl Model {
    /// Folds one durable `agent/inbox/spliced` mutation into the pending
    /// mirror and the queued preview.
    ///
    /// The payload names the target list, the splice position, the
    /// removed count (absent means zero), the inserted messages, and the
    /// outcome (`canceled` = the removed messages were dropped). The
    /// mirror maps the removal range back to message ids, which is the
    /// only way a preview row can learn that its submission left the
    /// inbox: a canceled removal kills the row immediately, while a
    /// claim marks it — the turn admits it (`user/message`) or the turn
    /// end drops it.
    pub(super) fn apply_inbox_splice(&mut self, data: &serde_json::Map<String, Value>) {
        let Some(target) = data.get("target").and_then(Value::as_str) else {
            return;
        };
        let start = data.get("start").and_then(Value::as_u64).unwrap_or(0);
        let removed = data
            .get("removedCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let inserted: Vec<String> = data
            .get("inserted")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .filter_map(|message| {
                        message.get("id").and_then(Value::as_str).map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let canceled = data.get("outcome").and_then(Value::as_str) == Some("canceled");
        let list = self.inbox_mirror.entry(target.to_owned()).or_default();
        let start = usize::try_from(start).unwrap_or(usize::MAX).min(list.len());
        let end = start
            .saturating_add(usize::try_from(removed).unwrap_or(usize::MAX))
            .min(list.len());
        let removed_ids: Vec<String> = list.splice(start..end, inserted).collect();
        for id in removed_ids {
            // A replace-in-place splice reinserts the same id: the row
            // is still pending and must stay queued.
            if list.contains(&id) {
                continue;
            }
            if canceled {
                self.queue.retain(|queued| queued.id != id);
            } else if let Some(row) = self.queue.iter_mut().find(|queued| queued.id == id) {
                row.claimed = true;
            }
        }
    }
    /// Opens a picker overlay and retires the completion menu (the menu
    /// was a consequence of the editor text the command just consumed).
    pub fn open_picker(&mut self, picker: Picker) {
        self.completion = None;
        self.completion_query = None;
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_empty = false;
        self.completion_due_ms = None;
        self.picker = Some(picker);
        self.picker_hover = None;
    }
    /// Closes the open picker, if any.
    pub fn close_picker(&mut self) {
        self.picker = None;
        self.picker_hover = None;
    }
    /// Adds one steer notice (the dsh `Steer: {instruction}` row).
    pub fn steer(&mut self, text: impl Into<String>) {
        self.blocks.push(Block::Steer(text.into()));
        self.scroll_to_bottom_if_following();
        self.mark_blocks_dirty();
    }
    /// Whether screen selection is allowed in the current UI state (no modal
    /// or overlay owns the screen).
    #[must_use]
    pub const fn selection_allowed(&self) -> bool {
        self.plan_preview.is_none()
            && self.file_preview.is_none()
            && self.job_output.is_none()
            && self.subagent_preview.is_none()
            && self.info_panel.is_none()
            && self.terminal.is_none()
            && self.picker.is_none()
            && self.approval.is_none()
            && self.question.is_none()
            && self.secret_prompt.is_none()
            && self.subagent_prompt.is_none()
            && self.settings.is_none()
            && !self.help
            && self.search.is_none()
            && self.rename_prompt.is_none()
            && self.completion.is_none()
    }
    /// The text covered by the active screen selection, read from the last
    /// drawn frame's cell symbols (trailing blanks trimmed per row).
    #[must_use]
    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        let (start, end) = selection.ordered();
        let mut lines = Vec::new();
        for row_index in start.row..=end.row {
            let Some(row) = self.frame_rows.get(usize::from(row_index)) else {
                continue;
            };
            if row.is_empty() {
                continue;
            }
            let first_column = if row_index == start.row {
                usize::from(start.column)
            } else {
                0
            };
            let last_column = if row_index == end.row {
                usize::from(end.column)
            } else {
                row.len().saturating_sub(1)
            };
            if last_column < first_column {
                continue;
            }
            let mut line = String::new();
            for cell in row.iter().take(last_column + 1).skip(first_column) {
                line.push_str(cell);
            }
            lines.push(line.trim_end().to_owned());
        }
        let text = lines.join("\n");
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }
}
