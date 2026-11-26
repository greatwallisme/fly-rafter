// Rust guideline compliant 2026-11-26
//! Line comparison of two whole-file texts (the dsh `compare.ts`
//! port).
//!
//! The unified-diff hunks with three context lines, the totals the
//! changed lines carry, and the coarse whole-file degradation the dsh
//! diff timeout drives.
//!
//! The dsh runs jsdiff's `structuredPatch` with `timeout`; the fr
//! engine is the `similar` crate's Myers diff over the same terminated
//! line lists. The jsdiff timeout is a wall-clock race inside one
//! synchronous call, which a blocking Rust engine cannot answer
//! honestly — the budget stays a recorded bound (the wire payload
//! carries it), and `coarse` only ever reports the algorithmic
//! no-common-lines arm (the PRD 19.2 entry records the mapping).

use similar::TextDiff;

/// Context lines around each change, the unified-diff default (the dsh
/// `CONTEXT_LINES`).
const CONTEXT_LINES: usize = 3;

/// One unified-diff hunk (the dsh `WorkspaceDiffHunk`); every body line
/// keeps its `+`, `-`, or space prefix.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    /// First line of the hunk in the turn-start content, 1-based; a
    /// side without lines starts at 1 with zero lines.
    pub old_start: usize,
    /// Lines of the hunk taken from the turn-start content.
    pub old_lines: usize,
    /// First line of the hunk in the turn-end content, 1-based; a side
    /// without lines starts at 1 with zero lines.
    pub new_start: usize,
    /// Lines of the hunk taken from the turn-end content.
    pub new_lines: usize,
    /// Hunk body in order, each line prefixed with `+`, `-`, or a
    /// space.
    pub lines: Vec<String>,
}

/// Hunks and the changed-line totals they carry (the dsh
/// `Comparison`); `coarse` reports the whole-replacement degradation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// Hunks in file order; empty when both sides hold the same lines.
    pub hunks: Vec<DiffHunk>,
    /// True when the comparison degraded to one whole-file replacement
    /// hunk.
    pub coarse: bool,
    /// Added line count over every hunk.
    pub added: usize,
    /// Deleted line count over every hunk.
    pub deleted: usize,
}

/// A side's text with every line terminated (the dsh `terminated`), so
/// the last line compares by content alone and empty text reads as no
/// lines rather than one empty line.
fn terminated(text: &str) -> String {
    if text.is_empty() || text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    }
}

/// Content lines of a terminated text (the dsh `lines`); empty text is
/// zero lines.
fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text[..text.len() - 1].split('\n').collect()
    }
}

/// Compares two texts line by line (the dsh `compareText`). A side that
/// is `None` means the file did not exist.
#[must_use]
pub fn compare_text(before: Option<&str>, after: Option<&str>) -> Comparison {
    let old_text = terminated(before.unwrap_or(""));
    let new_text = terminated(after.unwrap_or(""));
    let diff = TextDiff::from_lines(&old_text, &new_text);
    let old_lines = lines(&old_text);
    let new_lines = lines(&new_text);
    // The dsh coarse arm fires when the engine gives up: one hunk that
    // deletes every old line and adds every new line. The `similar`
    // engine always answers, so the honest degradation is the
    // no-common-lines shape: an entirely replaced file — exactly what
    // the dsh coarse hunk renders for disjoint content. Two empty
    // sides (both files absent) hold no lines at all and compare as
    // equal — no hunk, never coarse.
    let both_empty = old_lines.is_empty() && new_lines.is_empty();
    let any_common = both_empty
        || diff
            .ops()
            .iter()
            .any(|op| matches!(op.tag(), similar::DiffTag::Equal));
    let hunks = if any_common {
        unified_hunks(&diff)
    } else {
        vec![whole_replacement(&old_lines, &new_lines)]
    };
    let mut added = 0_usize;
    let mut deleted = 0_usize;
    for hunk in &hunks {
        for line in &hunk.lines {
            if line.starts_with('+') {
                added += 1;
            } else if line.starts_with('-') {
                deleted += 1;
            }
        }
    }
    Comparison {
        hunks,
        coarse: !any_common,
        added,
        deleted,
    }
}

/// Projects one engine diff into the dsh hunk shape with the three
/// context lines (the jsdiff `structuredPatch` context).
fn unified_hunks(diff: &TextDiff<'_, '_, '_, str>) -> Vec<DiffHunk> {
    let mut hunks = Vec::new();
    for group in &diff.grouped_ops(CONTEXT_LINES) {
        let mut old_start = 0_usize;
        let mut old_lines = 0_usize;
        let mut new_start = 0_usize;
        let mut new_lines = 0_usize;
        let mut body = Vec::new();
        for op in group {
            match op.tag() {
                similar::DiffTag::Equal => {
                    if old_lines == 0 && new_lines == 0 && body.is_empty() {
                        old_start = op.old_range().start + 1;
                        new_start = op.new_range().start + 1;
                    }
                    for line in diff
                        .old_slices()
                        .iter()
                        .skip(op.old_range().start)
                        .take(op.old_range().len())
                    {
                        body.push(format!(" {}", line.trim_end_matches('\n')));
                        old_lines += 1;
                        new_lines += 1;
                    }
                }
                similar::DiffTag::Delete => {
                    if body.is_empty() {
                        old_start = op.old_range().start + 1;
                        new_start = op.new_range().start + 1;
                    }
                    for line in diff
                        .old_slices()
                        .iter()
                        .skip(op.old_range().start)
                        .take(op.old_range().len())
                    {
                        body.push(format!("-{}", line.trim_end_matches('\n')));
                        old_lines += 1;
                    }
                }
                similar::DiffTag::Insert => {
                    if body.is_empty() {
                        old_start = op.old_range().start + 1;
                        new_start = op.new_range().start + 1;
                    }
                    for line in diff
                        .new_slices()
                        .iter()
                        .skip(op.new_range().start)
                        .take(op.new_range().len())
                    {
                        body.push(format!("+{}", line.trim_end_matches('\n')));
                        new_lines += 1;
                    }
                }
                similar::DiffTag::Replace => {
                    if body.is_empty() {
                        old_start = op.old_range().start + 1;
                        new_start = op.new_range().start + 1;
                    }
                    for line in diff
                        .old_slices()
                        .iter()
                        .skip(op.old_range().start)
                        .take(op.old_range().len())
                    {
                        body.push(format!("-{}", line.trim_end_matches('\n')));
                        old_lines += 1;
                    }
                    for line in diff
                        .new_slices()
                        .iter()
                        .skip(op.new_range().start)
                        .take(op.new_range().len())
                    {
                        body.push(format!("+{}", line.trim_end_matches('\n')));
                        new_lines += 1;
                    }
                }
            }
        }
        hunks.push(DiffHunk {
            old_start,
            old_lines,
            new_start,
            new_lines,
            lines: body,
        });
    }
    hunks
}

/// The whole-file replacement hunk (the dsh coarse arm's shape): one
/// hunk that deletes every old line and adds every new line.
fn whole_replacement(old_lines: &[&str], new_lines: &[&str]) -> DiffHunk {
    let mut body = Vec::with_capacity(old_lines.len() + new_lines.len());
    body.extend(old_lines.iter().map(|line| format!("-{line}")));
    body.extend(new_lines.iter().map(|line| format!("+{line}")));
    DiffHunk {
        old_start: 1,
        old_lines: old_lines.len(),
        new_start: 1,
        new_lines: new_lines.len(),
        lines: body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_sides_produce_no_hunks() {
        let comparison = compare_text(Some("a\nb\n"), Some("a\nb\n"));
        assert_eq!(comparison.hunks, Vec::new());
        assert!(!comparison.coarse);
        assert_eq!(comparison.added, 0);
        assert_eq!(comparison.deleted, 0);
    }

    #[test]
    fn disjoint_sides_degrade_to_the_whole_replacement() {
        let comparison = compare_text(Some("a\nb\n"), Some("x\ny\n"));
        assert_eq!(comparison.hunks.len(), 1);
        assert!(comparison.coarse);
        assert_eq!(comparison.added, 2);
        assert_eq!(comparison.deleted, 2);
        assert_eq!(comparison.hunks[0].old_start, 1);
        assert_eq!(comparison.hunks[0].new_start, 1);
        assert_eq!(comparison.hunks[0].lines, vec!["-a", "-b", "+x", "+y"]);
    }

    #[test]
    fn partial_change_keeps_three_context_lines() {
        let before = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\n";
        let after = "l1\nl2\nl3\nl4\nL5\nl6\nl7\nl8\n";
        let comparison = compare_text(Some(before), Some(after));
        assert!(!comparison.coarse);
        assert_eq!(comparison.added, 1);
        assert_eq!(comparison.deleted, 1);
        let hunk = &comparison.hunks[0];
        // Context 3 around the changed line 5.
        assert_eq!(hunk.old_start, 2);
        assert_eq!(hunk.lines[3], "-l5");
        assert_eq!(hunk.lines[4], "+L5");
        assert_eq!(hunk.lines[0], " l2");
    }

    #[test]
    fn absent_and_empty_sides_read_as_zero_lines() {
        let created = compare_text(None, Some("a\n"));
        assert_eq!(created.added, 1);
        assert_eq!(created.deleted, 0);
        assert_eq!(created.hunks[0].old_lines, 0);
        let removed = compare_text(Some("a\n"), None);
        assert_eq!(removed.added, 0);
        assert_eq!(removed.deleted, 1);
        assert_eq!(removed.hunks[0].new_lines, 0);
        let both = compare_text(None, None);
        assert_eq!(both.hunks, Vec::new());
        assert!(!both.coarse);
    }

    #[test]
    fn unterminated_final_line_compares_by_content() {
        let comparison = compare_text(Some("a\nb"), Some("a\nb\n"));
        assert_eq!(comparison.hunks, Vec::new());
    }
}
