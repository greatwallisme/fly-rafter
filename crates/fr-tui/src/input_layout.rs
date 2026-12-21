// Rust guideline compliant 2026-12-14
//! Shared display layout for the TUI input editor and wrapped text panels.
//!
//! The editor renders exactly the rows this module computes and places the
//! caret from the same result, so measurement, drawing, and caret position
//! can never drift apart. Wrapping is greedy by display cell with one column
//! reserved for the caret (the pi `layoutWidth = contentWidth - 1` rule), so
//! a caret at the end of a full row still lands inside the frame.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::paste;

/// One visual row's byte range in the source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualRow {
    /// Inclusive byte start.
    pub start: usize,
    /// Exclusive byte end (never includes the hard newline).
    pub end: usize,
}

/// The visual rows of an input buffer and the caret's position among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputLayout {
    /// One entry per visual row (at least one for any input).
    pub rows: Vec<VisualRow>,
    /// The visual row containing the caret.
    pub caret_row: u16,
    /// The display column of the caret within that row.
    pub caret_col: u16,
}

/// The virtual-prefixed composer layout: a display-only pill string is
/// prepended to the input for wrapping and caret placement without ever
/// entering the editable buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerLayout {
    /// The rendered text: the optional pill followed by the input.
    pub display: String,
    /// The pill's byte length in `display` (0 when no pill).
    pub prefix_len: usize,
    /// The rows/caret layout over `display`.
    pub layout: InputLayout,
}

/// Lays out the composer with an optional display-only prefix (the IDE
/// selection pill). The prefix occupies the leading cells of the first
/// visual row and shifts the caret by its display width.
#[must_use]
pub fn layout_composer(
    input: &str,
    caret: usize,
    width: u16,
    prefix: Option<&str>,
) -> ComposerLayout {
    let prefix = prefix.unwrap_or_default();
    let prefix_len = prefix.len();
    let mut display = String::with_capacity(prefix_len.saturating_add(input.len()));
    display.push_str(prefix);
    display.push_str(input);
    let caret = caret.min(input.len());
    let layout = layout(&display, prefix_len.saturating_add(caret), width);
    ComposerLayout {
        display,
        prefix_len,
        layout,
    }
}

/// Maps a visual row click column back to an input byte offset, ignoring
/// the display-only prefix.
#[must_use]
pub fn composer_caret_for_row(
    composer: &ComposerLayout,
    row: VisualRow,
    target_col: usize,
    input_len: usize,
) -> usize {
    let combined = caret_for_row(&composer.display, row, target_col);
    let mut offset = combined.saturating_sub(composer.prefix_len).min(input_len);
    while offset > 0 && !composer.display[composer.prefix_len..].is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Splits one logical line into atomic byte spans: paste markers stay
/// whole, everything else is segmented by grapheme cluster.
fn line_atoms(line: &str) -> Vec<(usize, usize)> {
    let markers = paste::marker_spans(line);
    let mut marker_index = 0_usize;
    let mut atoms = Vec::new();
    let mut cursor = 0_usize;
    while cursor < line.len() {
        if let Some(&(start, end, _)) = markers.get(marker_index)
            && start == cursor
        {
            atoms.push((start, end));
            cursor = end;
            marker_index += 1;
            continue;
        }
        if let Some(&(_, end, _)) = markers.get(marker_index)
            && cursor >= end
        {
            marker_index += 1;
            continue;
        }
        let grapheme = line[cursor..]
            .graphemes(true)
            .next()
            .unwrap_or_else(|| &line[cursor..]);
        let end = cursor + grapheme.len();
        atoms.push((cursor, end));
        cursor = end;
    }
    atoms
}

/// Lays out `input` at `width` display cells and locates `caret`.
#[must_use]
pub fn layout(input: &str, caret: usize, width: u16) -> InputLayout {
    let wrap_width = usize::from(width.saturating_sub(1).max(1));
    let caret = char_boundary_at_or_before(input, caret.min(input.len()));
    let max_col = usize::from(width.saturating_sub(1));
    let mut rows: Vec<VisualRow> = Vec::new();
    let mut caret_position: Option<(usize, usize)> = None;
    let mut line_start = 0_usize;
    loop {
        let newline = input[line_start..].find('\n');
        let line_end = newline.map_or(input.len(), |offset| line_start + offset);
        let line = &input[line_start..line_end];
        let first_row = rows.len();
        let mut segment_start = 0_usize;
        let mut column = 0_usize;
        for (atom_start, atom_end) in line_atoms(line) {
            let atom = &line[atom_start..atom_end];
            let cells = UnicodeWidthStr::width(atom);
            if cells > wrap_width {
                if column > 0 {
                    rows.push(VisualRow {
                        start: line_start + segment_start,
                        end: line_start + atom_start,
                    });
                    segment_start = atom_start;
                    column = 0;
                }
                // A paste marker wider than a row stays logically atomic for
                // editing, but is split visually at grapheme boundaries.
                for (offset, grapheme) in atom.grapheme_indices(true) {
                    let width = UnicodeWidthStr::width(grapheme);
                    let absolute = atom_start + offset;
                    if column > 0 && column + width > wrap_width {
                        rows.push(VisualRow {
                            start: line_start + segment_start,
                            end: line_start + absolute,
                        });
                        segment_start = absolute;
                        column = 0;
                    }
                    column += width;
                }
                continue;
            }
            if column > 0 && column + cells > wrap_width {
                rows.push(VisualRow {
                    start: line_start + segment_start,
                    end: line_start + atom_start,
                });
                segment_start = atom_start;
                column = 0;
            }
            column += cells;
        }
        rows.push(VisualRow {
            start: line_start + segment_start,
            end: line_end,
        });
        if caret_position.is_none() && caret >= line_start && caret <= line_end {
            let row_index = rows[first_row..]
                .iter()
                .position(|row| caret <= row.end)
                .map_or_else(|| rows.len().saturating_sub(1), |index| first_row + index);
            let row = rows.get(row_index).copied().unwrap_or(VisualRow {
                start: line_start,
                end: line_start,
            });
            let column = UnicodeWidthStr::width(&input[row.start..caret]);
            caret_position = Some((row_index, column));
        }
        let Some(_) = newline else {
            break;
        };
        line_start = line_end + 1;
    }
    let (row, column) = caret_position.unwrap_or((0, 0));
    InputLayout {
        rows,
        caret_row: u16::try_from(row).unwrap_or(u16::MAX),
        caret_col: u16::try_from(column.min(max_col)).unwrap_or(u16::MAX),
    }
}

/// Maps a target display column onto the closest grapheme boundary in `row`.
///
/// Used by vertical caret movement and click placement: the column is sticky
/// while the byte offset is clamped to the row's actual content.
#[must_use]
pub fn caret_for_row(input: &str, row: VisualRow, target_col: usize) -> usize {
    let line = &input[row.start..row.end];
    let mut boundary = row.start;
    let mut column = 0_usize;
    let mut cursor = 0_usize;
    for (start, end) in line_atoms(line) {
        if start < cursor {
            continue;
        }
        let cells = UnicodeWidthStr::width(&line[start..end]);
        if column + cells > target_col {
            break;
        }
        column += cells;
        boundary = row.start + end;
        cursor = end;
    }
    boundary
}

/// Wraps one logical line at `width` display cells, keeping display order.
#[must_use]
pub fn wrap_line(line: &str, width: u16) -> Vec<String> {
    let wrap_width = usize::from(width.max(1));
    let mut parts: Vec<String> = Vec::new();
    let mut segment_start = 0_usize;
    let mut column = 0_usize;
    for (offset, grapheme) in line.grapheme_indices(true) {
        let cells = UnicodeWidthStr::width(grapheme);
        if column > 0 && column + cells > wrap_width {
            parts.push(line[segment_start..offset].to_owned());
            segment_start = offset;
            column = 0;
        }
        column += cells;
    }
    parts.push(line[segment_start..].to_owned());
    parts
}

/// Wraps a list of logical lines at `width` display cells.
#[must_use]
pub fn wrap_lines(lines: &[String], width: u16) -> Vec<String> {
    let mut wrapped = Vec::new();
    for line in lines {
        wrapped.extend(wrap_line(line, width));
    }
    wrapped
}

/// Floors `caret` to a UTF-8 character boundary.
const fn char_boundary_at_or_before(text: &str, caret: usize) -> usize {
    let mut boundary = caret;
    while boundary > 0 && !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    boundary
}

#[cfg(test)]
mod tests {
    use super::{VisualRow, caret_for_row, layout, wrap_line};

    #[test]
    fn rows_and_caret_share_one_wrapping_rule() {
        // width 10 reserves one cell for the caret, so nine cells wrap.
        let placed = layout("0123456789", 10, 10);
        assert_eq!(placed.rows.len(), 2);
        assert_eq!(
            &"0123456789"[placed.rows[0].start..placed.rows[0].end],
            "012345678"
        );
        assert_eq!(&"0123456789"[placed.rows[1].start..placed.rows[1].end], "9");
        assert_eq!((placed.caret_row, placed.caret_col), (1, 1));

        let boundary = layout("0123456789", 9, 10);
        assert_eq!((boundary.caret_row, boundary.caret_col), (0, 9));

        let exact = layout("012345678", 9, 10);
        assert_eq!(exact.rows.len(), 1);
        assert_eq!((exact.caret_row, exact.caret_col), (0, 9));
    }

    #[test]
    fn hard_newlines_and_empty_lines_occupy_rows() {
        let placed = layout("ab\n\ncd", 6, 20);
        assert_eq!(placed.rows.len(), 3);
        assert_eq!((placed.caret_row, placed.caret_col), (2, 2));
        let before = layout("ab\n\ncd", 3, 20);
        assert_eq!((before.caret_row, before.caret_col), (1, 0));
        let at_newline = layout("ab\n\ncd", 2, 20);
        assert_eq!((at_newline.caret_row, at_newline.caret_col), (0, 2));
    }

    #[test]
    fn wide_and_combining_characters_wrap_by_display_width() {
        let text = "你a\u{301}好";
        let wrapped = wrap_line(text, 3);
        assert_eq!(wrapped.len(), 2);
        assert_eq!(wrapped[0], "你a\u{301}");
        assert_eq!(wrapped[1], "好");
        let placed = layout(text, text.len(), 4);
        assert_eq!(placed.rows.len(), 2);
        assert_eq!((placed.caret_row, placed.caret_col), (1, 2));
    }

    #[test]
    fn caret_for_row_lands_on_grapheme_boundaries() {
        let placed = layout("abcdef\nghij", 0, 20);
        let target = placed.rows[1];
        assert_eq!(caret_for_row("abcdef\nghij", target, 2), 9);
        assert_eq!(caret_for_row("abcdef\nghij", target, 9), 11);
        let wide = layout("你好", 0, 20);
        assert_eq!(caret_for_row("你好", wide.rows[0], 1), 0);
        assert_eq!(caret_for_row("你好", wide.rows[0], 3), 3);
        let combined = "e\u{301}x";
        assert_eq!(
            caret_for_row(
                combined,
                VisualRow {
                    start: 0,
                    end: combined.len()
                },
                0
            ),
            0
        );
        assert_eq!(
            caret_for_row(
                combined,
                VisualRow {
                    start: 0,
                    end: combined.len()
                },
                1
            ),
            3
        );
    }

    #[test]
    fn degenerate_widths_stay_in_bounds() {
        let placed = layout("abc", 3, 0);
        assert_eq!(placed.rows.len(), 3);
        assert_eq!(placed.caret_col, 0);
        assert_eq!(wrap_line("abc", 0), vec!["a", "b", "c"]);
    }
    #[test]
    fn paste_markers_stay_atomic_when_they_fit_and_snap_clicks() {
        let marker = "[paste #1 +12 lines]";
        let text = format!("ab {marker} cd");
        let placed = layout(&text, text.len(), 30);
        assert_eq!(placed.rows.len(), 1);
        assert_eq!(
            caret_for_row(&text, placed.rows[0], 10),
            3,
            "a click inside the marker snaps to its start"
        );
        assert_eq!(caret_for_row(&text, placed.rows[0], 25), 25);
        let narrow = layout(&format!("{marker} tail"), 25, 10);
        assert!(
            narrow.rows.len() > 2,
            "a marker wider than the row splits visually"
        );
    }
}
