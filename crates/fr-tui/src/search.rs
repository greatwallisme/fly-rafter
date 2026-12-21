// Rust guideline compliant 2026-12-17
//! Transcript search state and matching (IX-04, G-06).
//!
//! Search is a UI-local state over the *rendered* transcript lines (the
//! timeline cache when built, raw block lines as a cold fallback) plus the
//! live stream tail. Matches retain their block/line/byte range so the
//! timeline renderer can highlight every occurrence and reveal the selected
//! one precisely.

use ratatui::text::Line;

use crate::model::{Block, Model};

/// The maximum number of matches retained for one query.
pub const MAX_SEARCH_MATCHES: usize = 200;

/// One transcript match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    /// Index of the block in `Model::blocks` (the stream tail uses
    /// `blocks.len()` and sets `stream = true`).
    pub block_index: usize,
    /// Whether the match belongs to the live stream tail.
    pub stream: bool,
    /// For stream matches: whether the line is in the reasoning tail.
    pub reasoning: bool,
    /// The logical line index inside the block's rendered lines (or the
    /// stream cache's reasoning/text line vector).
    pub line_index: usize,
    /// The matched rendered line text.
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

/// The plain text of one styled rendered line.
fn plain_line(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

/// The searchable raw lines of one block (the cold-cache fallback).
fn raw_block_lines(block: &Block, show_reasoning: bool) -> Vec<String> {
    let text_lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    match block {
        Block::User(text) | Block::Assistant(text) | Block::Compaction(text) => text_lines(text),
        Block::Reasoning(text) if show_reasoning => text_lines(text),
        Block::Reasoning(_) => vec!["Thinking...".to_owned()],
        Block::Context(card) => {
            let mut lines = vec![format!("Context · {}", card.label)];
            if card.expanded {
                lines.extend(text_lines(&card.text));
            }
            lines
        }
        Block::TaskNotification(notice) => {
            crate::model::format_task_notification_lines(notice, notice.expanded)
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
        Block::IdeSummary(_) => Vec::new(),
    }
}

/// The searchable rendered lines of one settled block: the timeline cache
/// entries when they are fresh, otherwise the raw fallback lines.
fn rendered_block_lines(model: &Model, block_index: usize) -> Vec<(usize, String)> {
    let cache_fresh =
        model.timeline_cache.valid && model.timeline_cache.blocks_rev == model.blocks_rev;
    if cache_fresh
        && let Some(entry) = model
            .timeline_cache
            .blocks
            .iter()
            .find(|entry| entry.block_index == block_index)
    {
        return entry
            .lines
            .iter()
            .enumerate()
            .map(|(index, line)| (index, plain_line(line)))
            .collect();
    }
    if cache_fresh {
        return Vec::new();
    }
    model
        .blocks
        .get(block_index)
        .map_or_else(Vec::new, |block| {
            raw_block_lines(block, model.show_reasoning)
                .into_iter()
                .enumerate()
                .collect()
        })
}

/// The stream tail's searchable lines: `(reasoning, line_index, text)`.
fn rendered_stream_lines(model: &Model) -> Vec<(bool, usize, String)> {
    let mut lines = Vec::new();
    if let Some(stream) = &model.stream {
        if !model.stream_cache.reasoning_lines.is_empty() {
            for (index, line) in model.stream_cache.reasoning_lines.iter().enumerate() {
                lines.push((true, index, plain_line(line)));
            }
        } else if model.show_reasoning && !stream.reasoning.is_empty() {
            lines.push((true, 0, "Reasoning".to_owned()));
            for (index, line) in stream.reasoning.lines().enumerate() {
                lines.push((true, index + 1, line.to_owned()));
            }
        }
        if model.stream_cache.text_lines.is_empty() {
            for (index, line) in stream.text.lines().enumerate() {
                lines.push((false, index, line.to_owned()));
            }
        } else {
            for (index, line) in model.stream_cache.text_lines.iter().enumerate() {
                lines.push((false, index, plain_line(line)));
            }
        }
    }
    lines
}

/// Folds `text` to lowercase while recording, for every folded byte offset,
/// the corresponding byte offset in the original text (Unicode-aware
/// case-insensitive matching without losing original byte ranges).
fn fold_with_map(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::new();
    let mut map = Vec::new();
    for (index, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            let start = folded.len();
            folded.push(lower);
            for _ in start..folded.len() {
                map.push(index);
            }
        }
    }
    map.push(text.len());
    (folded, map)
}

/// Finds all non-overlapping occurrences of the folded `query` in `line`,
/// returning original byte ranges.
pub(crate) fn find_folded(line: &str, query: &str) -> Vec<(usize, usize)> {
    let (folded, map) = fold_with_map(line);
    folded
        .match_indices(query)
        .filter_map(|(start, matched)| {
            let end = start + matched.len();
            let original_start = *map.get(start)?;
            let original_end = map.get(end).copied().unwrap_or(line.len());
            (original_start < original_end).then_some((original_start, original_end))
        })
        .collect()
}

/// Recomputes the search matches against the rendered transcript and stream
/// tail.
pub fn refresh(model: &mut Model) {
    let Some(query) = model
        .search
        .as_ref()
        .map(|state| state.query.trim().to_lowercase())
        .filter(|query| !query.is_empty())
    else {
        if let Some(state) = model.search.as_mut() {
            state.matches.clear();
            state.truncated = false;
            state.matches_rev = model.blocks_rev;
        }
        return;
    };
    let mut matches = Vec::new();
    let mut truncated = false;
    'blocks: for block_index in 0..model.blocks.len() {
        for (line_index, line) in rendered_block_lines(model, block_index) {
            for (start, end) in find_folded(&line, &query) {
                if matches.len() >= MAX_SEARCH_MATCHES {
                    truncated = true;
                    break 'blocks;
                }
                matches.push(SearchMatch {
                    block_index,
                    stream: false,
                    reasoning: false,
                    line_index,
                    line: line.clone(),
                    start,
                    end,
                });
            }
        }
    }
    if !truncated {
        let stream_block = model.blocks.len();
        for (reasoning, line_index, line) in rendered_stream_lines(model) {
            for (start, end) in find_folded(&line, &query) {
                if matches.len() >= MAX_SEARCH_MATCHES {
                    truncated = true;
                    break;
                }
                matches.push(SearchMatch {
                    block_index: stream_block,
                    stream: true,
                    reasoning,
                    line_index,
                    line: line.clone(),
                    start,
                    end,
                });
            }
            if truncated {
                break;
            }
        }
    }
    if let Some(state) = model.search.as_mut() {
        state.matches = matches;
        state.truncated = truncated;
        state.matches_rev = model.blocks_rev;
        if state.selected >= state.matches.len() {
            state.selected = 0;
        }
    }
}

/// Moves the timeline viewport to the selected match's rendered line.
pub fn reveal_selected(model: &mut Model) {
    refresh(model);
    let Some((block_index, stream, reasoning, line_index)) =
        model.search.as_ref().and_then(|state| {
            state.matches.get(state.selected).map(|entry| {
                (
                    entry.block_index,
                    entry.stream,
                    entry.reasoning,
                    entry.line_index,
                )
            })
        })
    else {
        return;
    };
    let width = model.timeline_cache.width.max(1);
    let mut offset = 0_usize;
    if stream {
        for entry in &model.timeline_cache.blocks {
            offset = offset.saturating_add(entry.height);
        }
        let prefix = if reasoning {
            &model.stream_cache.reasoning_lines
        } else {
            &model.stream_cache.text_lines
        };
        for line in prefix.iter().take(line_index) {
            offset =
                offset.saturating_add(crate::ui::wrapped_height(std::slice::from_ref(line), width));
        }
    } else {
        for entry in &model.timeline_cache.blocks {
            if entry.block_index < block_index {
                offset = offset.saturating_add(entry.height);
                continue;
            }
            if entry.block_index == block_index {
                for line in entry.lines.iter().take(line_index) {
                    offset = offset.saturating_add(crate::ui::wrapped_height(
                        std::slice::from_ref(line),
                        width,
                    ));
                }
                break;
            }
        }
    }
    let viewport = usize::from(model.timeline_viewport_height().max(1));
    let target = offset.saturating_sub(viewport / 3).min(model.max_scroll);
    model.scroll = target;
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

    #[test]
    fn search_folds_non_ascii_case_and_maps_original_byte_ranges() {
        let mut model = Model::new("s", "/work");
        model
            .blocks
            .push(Block::User("Ärger und ÄRGER hier".to_owned()));
        model.search = Some(SearchState {
            query: "ärger".to_owned(),
            ..SearchState::default()
        });
        refresh(&mut model);
        let state = model.search.as_ref().expect("search");
        assert_eq!(state.matches.len(), 2, "non-ASCII case folds both ways");
        for entry in &state.matches {
            assert_eq!(
                entry.line[entry.start..entry.end].to_lowercase(),
                "ärger",
                "the byte range slices the original line"
            );
        }
    }
}
