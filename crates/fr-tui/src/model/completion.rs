use super::Model;
use crate::complete::CompletionItem;
use crate::complete::CompletionState;
use crate::complete::at_mention_at;
use crate::complete::mention_escape;
use crate::complete::slash_query;

/// The completion debounce from PRD 18.2 (milliseconds).
pub const COMPLETION_DEBOUNCE_MS: i64 = 120;

/// The two completion trigger families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    /// A `/` command-name query.
    Command,
    /// An `@` file-mention query.
    File,
    /// An ordinary file-path token (`./`, `../`, `~/`, relative or absolute path).
    Path,
}

/// One pending completion query and the byte range a candidate replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionQuery {
    /// Which candidate universe applies.
    pub kind: CompletionKind,
    /// The text after the trigger (`/` or `@` removed).
    pub query: String,
    /// Replace range start (the trigger byte).
    pub start: usize,
    /// Replace range end (the token end).
    pub end: usize,
}

/// Derives the active completion query from the buffer and caret.
pub(super) fn current_completion_query(model: &Model) -> Option<CompletionQuery> {
    if let Some(query) = slash_query(&model.input) {
        let trimmed = model.input.trim_start();
        let start = model.input.len() - trimmed.len();
        return Some(CompletionQuery {
            kind: CompletionKind::Command,
            query,
            start,
            end: model.input.len(),
        });
    }
    if let Some(mention) = at_mention_at(&model.input, model.caret)
        && mention.looks_like_a_path()
    {
        return Some(CompletionQuery {
            kind: CompletionKind::File,
            query: mention.path.clone(),
            start: mention.start,
            end: mention.end,
        });
    }
    let (query, start, end) = crate::complete::path_token_at(&model.input, model.caret)?;
    Some(CompletionQuery {
        kind: CompletionKind::Path,
        query,
        start,
        end,
    })
}

impl Model {
    /// Recomputes the completion query and re-arms the debounce when the
    /// query changed (`now_ms` is the loop clock; tests pass a fake one).
    ///
    /// A query CHANGE keeps the open menu and marks it stale (the edit arm
    /// has already re-armed the debounce; the tick re-arms AGAIN from the
    /// tick clock, which is harmless — the arm is monotonic in `now_ms`).
    /// The menu only disappears when the query itself disappears (the
    /// trigger token is gone) or the operator closes it.
    pub fn refresh_completion(&mut self, now_ms: i64) {
        let next = current_completion_query(self);
        if next == self.completion_query {
            return;
        }
        if next.is_none() {
            self.completion = None;
            self.completion_stale = false;
            self.completion_loading = false;
        } else {
            if self.completion.is_some() {
                self.completion_stale = true;
            }
            self.completion_loading = true;
        }
        self.completion_empty = false;
        self.completion_query = next;
        self.completion_due_ms = self
            .completion_query
            .as_ref()
            .map(|_| now_ms.saturating_add(COMPLETION_DEBOUNCE_MS));
    }
    /// Returns the query once its debounce elapsed (the caller computes the
    /// candidate universe and calls [`Model::set_completion`]). An open
    /// stale menu no longer blocks the recompute — replacing it is the
    /// whole point of the debounce.
    pub fn poll_completion(&mut self, now_ms: i64) -> Option<CompletionQuery> {
        let due = self.completion_due_ms?;
        if now_ms < due {
            return None;
        }
        let query = self.completion_query.clone();
        self.completion_due_ms = None;
        query
    }
    /// Installs the ranked candidates for the active query (empty closes).
    pub fn set_completion(&mut self, items: Vec<CompletionItem>) {
        self.completion_empty = items.is_empty();
        self.completion = if items.is_empty() {
            None
        } else {
            Some(CompletionState::new(items))
        };
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_due_ms = None;
    }
    /// Parks the open menu when a FILE query answered empty (the operator
    /// is mid-word on a directory level that does not exist yet): the stale
    /// rows keep rendering and the debounce re-arms so the next settle of
    /// the query replaces them.
    pub fn defer_completion(&mut self, query: CompletionQuery, now_ms: i64) {
        self.completion_query = Some(query);
        self.completion_stale = self.completion.is_some();
        self.completion_loading = false;
        self.completion_empty = self.completion.is_none();
        self.completion_due_ms = Some(now_ms.saturating_add(COMPLETION_DEBOUNCE_MS));
    }
    /// Closes the menu and forgets the pending query.
    pub fn close_completion(&mut self) {
        self.completion = None;
        self.completion_query = None;
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_empty = false;
        self.completion_due_ms = None;
    }
    /// Applies the selected candidate to the input buffer; returns the
    /// applied label, or `None` when nothing is selected. A stale menu
    /// (its candidates answer an older query) never applies.
    pub fn apply_completion(&mut self) -> Option<String> {
        if self.completion_stale {
            return None;
        }
        let selected = self.completion.as_ref()?.selected_label()?.to_owned();
        let query = self.completion_query.clone()?;
        let replacement = match query.kind {
            CompletionKind::Command => format!("{selected} "),
            CompletionKind::File => format!("@{} ", mention_escape(&selected)),
            CompletionKind::Path => {
                if selected.ends_with('/') {
                    selected.clone()
                } else {
                    format!("{selected} ")
                }
            }
        };
        self.input
            .replace_range(query.start..query.end, &replacement);
        self.caret = query.start + replacement.len();
        self.close_completion();
        Some(selected)
    }
    /// Records one submitted prompt or command line in the prompt history
    /// (and in the attached workspace history store, when there is one).
    pub fn push_history(&mut self, line: String) {
        crate::history::record(self, line);
    }
    /// The INVALIDATION arm for a buffer EDIT inside the token the menu is
    /// completing: the query changed, so the open menu's rows answer an
    /// older query. The menu stays (marked stale) and the debounce re-arms
    /// against `now_ms` — wiping it here collapsed the layout twice per
    /// keystroke, the exact bounce this module exists to prevent.
    /// `invalidate_completion` remains the hard-close arm for edits that
    /// REPLACE the whole buffer (history jumps, submission) where no
    /// carry-over row is meaningful.
    pub const fn edit_invalidated_completion(&mut self, now_ms: i64) {
        if self.completion.is_some() {
            self.completion_stale = true;
        }
        if self.completion_query.is_some() {
            self.completion_loading = true;
            self.completion_empty = false;
        }
        self.completion_due_ms = Some(now_ms.saturating_add(COMPLETION_DEBOUNCE_MS));
    }
    /// Drops the open menu after an input edit (the next tick re-arms).
    pub fn invalidate_completion(&mut self) {
        self.completion = None;
        self.completion_query = None;
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_empty = false;
        self.completion_due_ms = None;
    }
}
