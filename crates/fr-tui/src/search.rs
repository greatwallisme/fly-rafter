// Rust guideline compliant 2026-12-14
//! Transcript search state and matching (IX-04).
//!
//! Search is a UI-local modal: it scans the model's transcript blocks
//! case-insensitively, keeps a bounded match list with snippets, and jumps
//! the timeline viewport to the selected match's block.

use crate::model::{Block, Model};

/// The maximum number of matches retained for one query.
pub const MAX_SEARCH_MATCHES: usize = 200;

/// One transcript match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    /// Index of the block in `Model::blocks`.
    pub block_index: usize,
    /// The matched source line.
    pub line: String,
    /// Match start byte offset inside `line`.
    pub start: usize,
    /// Match end byte offset inside `line`.
    pub end: usize,
}

/// The open transcript search overlay state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchState {
    /// The query text.
    pub query: String,
    /// Caret byte offset inside `query`.
    pub caret: usize,
    /// The selected match index.
    pub selected: usize,
    /// Cached matches for the last refresh.
    pub matches: Vec<SearchMatch>,
    /// Whether the match list was capped.
    pub truncated: bool,
    /// The `blocks_rev` the cached matches were built against.
    pub(crate) matches_rev: u64,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            query: String::new(),
            caret: 0,
            selected: 0,
            matches: Vec::new(),
            truncated: false,
            matches_rev: u64::MAX,
        }
    }
}

impl SearchState {
    /// Marks cached matches stale after a query edit.
    pub const fn invalidate(&mut self) {
        self.matches_rev = u64::MAX;
    }
}

/// The searchable lines of one block.
fn block_lines(block: &Block, show_reasoning: bool) -> Vec<String> {
    let text_lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    match block {
        Block::User(text) | Block::Assistant(text) | Block::Compaction(text) => text_lines(text),
        Block::Reasoning(text) if show_reasoning => text_lines(text),
        Block::Reasoning(_) => Vec::new(),
        Block::Context(card) => {
            let mut lines = vec![format!("Context · {}", card.label)];
            if card.expanded {
                lines.extend(text_lines(&card.text));
            }
            lines
        }
        Block::Notice(notice) => text_lines(&notice.text),
        Block::Tool(card) => {
            let mut lines = vec![card.name.clone()];
            lines.extend(text_lines(&card.arguments));
            if let Some(result) = &card.result {
                lines.extend(text_lines(result));
            }
            lines
        }
        Block::Command { name, done, .. } => {
            let mut lines = vec![format!("/{name}")];
            if let Some(done) = done {
                lines.extend(text_lines(&done.text));
            }
            lines
        }
        Block::Steer(text) => vec![format!("Steer: {text}")],
    }
}

/// Recomputes the search matches when the query/block revision changed.
pub fn refresh(model: &mut Model) {
    let Some(state) = model.search.as_ref() else {
        return;
    };
    let rev = model.blocks_rev;
    if state.matches_rev == rev {
        return;
    }
    let query = state.query.trim().to_ascii_lowercase();
    let mut matches = Vec::new();
    let mut truncated = false;
    if !query.is_empty() {
        'blocks: for (block_index, block) in model.blocks.iter().enumerate() {
            for line in block_lines(block, model.show_reasoning) {
                let lower = line.to_ascii_lowercase();
                for (start, _) in lower.match_indices(&query) {
                    if matches.len() >= MAX_SEARCH_MATCHES {
                        truncated = true;
                        break 'blocks;
                    }
                    matches.push(SearchMatch {
                        block_index,
                        line: line.clone(),
                        start,
                        end: start + query.len(),
                    });
                }
            }
        }
    }
    if let Some(state) = model.search.as_mut() {
        state.matches = matches;
        state.truncated = truncated;
        state.matches_rev = rev;
        if state.selected >= state.matches.len() {
            state.selected = 0;
        }
    }
}

/// Moves the timeline viewport to the selected match's block.
pub fn reveal_selected(model: &mut Model) {
    refresh(model);
    let block_index = model.search.as_ref().and_then(|state| {
        state
            .matches
            .get(state.selected)
            .map(|entry| entry.block_index)
    });
    let Some(block_index) = block_index else {
        return;
    };
    let offset = model
        .timeline_cache
        .blocks
        .iter()
        .filter(|entry| entry.block_index < block_index)
        .fold(0_usize, |total, entry| total.saturating_add(entry.height));
    model.scroll = offset.min(model.max_scroll);
    model.follow = model.scroll >= model.max_scroll;
}

/// Marks the search state stale and recomputes it, keeping the selection in
/// bounds. Used by key/paste handlers after a query edit.
pub fn query_changed(model: &mut Model) {
    if let Some(state) = model.search.as_mut() {
        state.invalidate();
        state.selected = 0;
    }
    refresh(model);
}

#[cfg(test)]
mod tests {
    use super::{MAX_SEARCH_MATCHES, SearchState, refresh};
    use crate::model::{Block, Model};

    #[test]
    fn search_matches_blocks_case_insensitively_and_caps_results() {
        let mut model = Model::new("s", "/work");
        model.blocks.push(Block::User("Needle one".to_owned()));
        model
            .blocks
            .push(Block::Assistant("another needle".to_owned()));
        model.search = Some(SearchState {
            query: "needle".to_owned(),
            ..SearchState::default()
        });
        refresh(&mut model);
        let state = model.search.as_ref().expect("search");
        assert_eq!(state.matches.len(), 2);
        assert_eq!(state.matches[0].block_index, 0);
        assert_eq!(state.matches[1].block_index, 1);

        let mut capped = Model::new("s", "/work");
        capped
            .blocks
            .push(Block::User("x ".repeat(MAX_SEARCH_MATCHES + 5)));
        capped.search = Some(SearchState {
            query: "x".to_owned(),
            ..SearchState::default()
        });
        refresh(&mut capped);
        let state = capped.search.as_ref().expect("search");
        assert_eq!(state.matches.len(), MAX_SEARCH_MATCHES);
        assert!(state.truncated);
    }
}
