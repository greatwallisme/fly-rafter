// Rust guideline compliant 2026-12-29
//! The dsh `fs-patch` port: Codex-style patch parsing and pure text
//! hunk application.
//!
//! Adapted from dsh `packages/fs/fs-patch/src/{parse,apply,types}.ts`
//! (itself following Codex rust-v0.158.0). Parsing is pure and
//! never touches the filesystem; `apply_hunks` matches against the
//! original text and returns either the complete new text or the first
//! unmatched hunk, never a partial update.

use serde::{Deserialize, Serialize};

/// Patch header opening the document.
const BEGIN: &str = "*** Begin Patch";
/// Patch header closing the document.
const END: &str = "*** End Patch";
/// Hunk marker anchoring the last hunk to the file end.
const EOF: &str = "*** End of File";
/// Move destination header prefix.
const MOVE: &str = "*** Move to: ";
/// Add-file header prefix.
const ADD: &str = "*** Add File: ";
/// Delete-file header prefix.
const DELETE: &str = "*** Delete File: ";
/// Update-file header prefix.
const UPDATE: &str = "*** Update File: ";
/// The rejected environment-selector header prefix.
const ENVIRONMENT_ID: &str = "*** Environment ID:";

/// One contiguous update (dsh `PatchHunk`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchHunk {
    /// One-based input line containing the marker or first implicit
    /// hunk line.
    pub line_number: usize,
    /// Text following `@@ `, used as a search anchor by the matcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Context and removed lines, without patch prefixes or line endings.
    pub old_lines: Vec<String>,
    /// Context and added lines, without patch prefixes or line endings.
    pub new_lines: Vec<String>,
    /// Whether `*** End of File` follows this hunk.
    pub is_end_of_file: bool,
}

/// Ordered file operation; a move is an update with a destination path
/// (dsh `PatchOperation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchOperation {
    /// Create a new file with the added content.
    Add {
        /// Path spelled in the patch.
        path: String,
        /// One-based line of the operation header.
        line_number: usize,
        /// Added lines joined with LF, including a final LF per line.
        content: String,
    },
    /// Remove a file.
    Delete {
        /// Path spelled in the patch.
        path: String,
        /// One-based line of the operation header.
        line_number: usize,
    },
    /// Update a file, optionally moving it.
    Update {
        /// Path spelled in the patch.
        path: String,
        /// One-based line of the operation header.
        line_number: usize,
        /// Move destination when `*** Move to: ` followed the header.
        move_to: Option<String>,
        /// Ordered hunks; non-empty after parsing.
        hunks: Vec<PatchHunk>,
    },
}

impl PatchOperation {
    /// The path spelled in the patch.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Add { path, .. } | Self::Delete { path, .. } | Self::Update { path, .. } => path,
        }
    }

    /// The one-based patch line of the operation header.
    #[must_use]
    pub const fn line_number(&self) -> usize {
        match self {
            Self::Add { line_number, .. }
            | Self::Delete { line_number, .. }
            | Self::Update { line_number, .. } => *line_number,
        }
    }
}

/// Syntax failure with a one-based line in the original input, including
/// any wrapper (dsh `PatchParseError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchParseError {
    /// One-based line number of the failing input line.
    pub line_number: usize,
    /// The reason text after the `Invalid patch at line N:` prefix.
    pub reason: String,
}

impl std::fmt::Display for PatchParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Invalid patch at line {}: {}",
            self.line_number, self.reason
        )
    }
}

impl std::error::Error for PatchParseError {}

/// The stage of the failed hunk search (dsh `stage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkFailureStage {
    /// The `@@ context` anchor did not match.
    Context,
    /// The hunk's old lines did not match.
    OldLines,
}

impl HunkFailureStage {
    /// The wire spelling (`context` / `oldLines`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::OldLines => "oldLines",
        }
    }
}

/// The first hunk whose anchor or old lines could not be located
/// (dsh `HunkApplyFailure`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkApplyFailure {
    /// One-based line of the failing hunk in the patch input.
    pub hunk_line_number: usize,
    /// The failed anchor or old-content search.
    pub stage: HunkFailureStage,
    /// Zero-based sequential search cursor.
    pub search_start: usize,
    /// Original anchor or old lines.
    pub pattern: Vec<String>,
}

impl HunkApplyFailure {
    /// The provider-level refusal message (`patchText`).
    #[must_use]
    pub fn provider_message(&self, display_path: &str) -> String {
        format!(
            "cannot patch \"{display_path}\": hunk at patch line {} ({}) does not match",
            self.hunk_line_number,
            self.stage.as_str()
        )
    }

    /// The preflight message with the first pattern line preview (up to
    /// 80 characters).
    #[must_use]
    pub fn preflight_message(&self, display_path: &str) -> String {
        let first = self.pattern.first().map(String::as_str).unwrap_or_default();
        let characters: Vec<char> = first.chars().collect();
        let preview = if characters.len() > 80 {
            format!("{}…", characters[..80].iter().collect::<String>())
        } else {
            first.to_owned()
        };
        format!(
            "cannot patch \"{display_path}\": hunk at patch line {} ({}) does not match — {preview}",
            self.hunk_line_number,
            self.stage.as_str()
        )
    }
}

/// JavaScript `\p{White_Space}` (Unicode `White_Space` property).
const fn is_white_space(character: char) -> bool {
    character.is_whitespace()
}

/// JavaScript `String.prototype.trim` whitespace: `White_Space` plus BOM.
const fn is_trim_white_space(character: char) -> bool {
    character.is_whitespace() || character == '\u{feff}'
}

fn trim(value: &str) -> &str {
    value.trim_matches(is_trim_white_space)
}

fn trim_end(value: &str) -> &str {
    value.trim_end_matches(is_trim_white_space)
}

/// Trims `White_Space` (the dsh `trimWhitespace(value, leading)` helper;
/// `leading == true` trims both sides, `false` only the end).
fn trim_whitespace(value: &str, leading: bool) -> &str {
    if leading {
        value.trim_matches(is_white_space)
    } else {
        value.trim_end_matches(is_white_space)
    }
}

/// Normalizes typographic punctuation after leading-whitespace trim
/// (dsh `normalizePunctuation`).
fn normalize_punctuation(value: &str) -> String {
    trim_whitespace(value, true)
        .chars()
        .map(|character| match character {
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{2018}'..='\u{201B}' => '\'',
            '\u{201C}'..='\u{201F}' => '"',
            '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

/// One input line with its one-based patch line number.
#[derive(Clone)]
struct InputLine {
    text: String,
    number: usize,
}

fn parse_error(line_number: usize, reason: impl Into<String>) -> PatchParseError {
    PatchParseError {
        line_number,
        reason: reason.into(),
    }
}

/// Splits the patch into lines, strips an optional literal heredoc
/// wrapper, and checks the Begin/End markers (dsh `patchLines`).
fn patch_lines(patch: &str) -> Result<Vec<InputLine>, PatchParseError> {
    let leading_length = patch
        .char_indices()
        .find(|(_, character)| !is_white_space(*character))
        .map_or(patch.len(), |(index, _)| index);
    let leading = &patch[..leading_length];
    let offset = leading.matches('\n').count();
    let trimmed = trim(patch);
    let mut lines: Vec<InputLine> = trimmed
        .split('\n')
        .enumerate()
        .map(|(index, text)| InputLine {
            text: text.to_owned(),
            number: offset + index + 1,
        })
        .collect();
    let non_final = lines.len().saturating_sub(1);
    for line in lines.iter_mut().take(non_final) {
        if let Some(stripped) = line.text.strip_suffix('\r') {
            line.text = stripped.to_owned();
        }
    }
    let first = lines
        .first()
        .ok_or_else(|| parse_error(1, "Expected a patch"))?;
    let last = lines
        .last()
        .ok_or_else(|| parse_error(1, "Expected a patch"))?;
    if matches!(first.text.as_str(), "<<EOF" | "<<'EOF'" | "<<\"EOF\"")
        && last.text.ends_with("EOF")
        && lines.len() >= 4
    {
        lines = lines[1..lines.len() - 1].to_vec();
    }
    let start = lines
        .first()
        .ok_or_else(|| parse_error(1, "Expected a patch"))?;
    let end = lines
        .last()
        .ok_or_else(|| parse_error(1, "Expected a patch"))?;
    if trim(&start.text) != BEGIN {
        return Err(parse_error(start.number, format!("Expected '{BEGIN}'")));
    }
    if trim(&end.text) != END {
        return Err(parse_error(end.number, format!("Expected '{END}'")));
    }
    Ok(lines)
}

const fn empty_hunk(hunk: &PatchHunk) -> bool {
    hunk.old_lines.is_empty() && hunk.new_lines.is_empty()
}

fn ensure_update(
    operation: Option<&PatchOperation>,
    line_number: usize,
) -> Result<(), PatchParseError> {
    let Some(PatchOperation::Update {
        path,
        line_number: operation_line,
        hunks,
        ..
    }) = operation
    else {
        return Ok(());
    };
    let Some(last) = hunks.last() else {
        return Err(parse_error(
            *operation_line,
            format!("Update for '{path}' requires at least one hunk"),
        ));
    };
    if empty_hunk(last) {
        return Err(parse_error(
            line_number,
            "Update hunk must contain context, added, or removed lines",
        ));
    }
    Ok(())
}

const fn new_hunk(line_number: usize) -> PatchHunk {
    PatchHunk {
        line_number,
        context: None,
        old_lines: Vec::new(),
        new_lines: Vec::new(),
        is_end_of_file: false,
    }
}

fn read_update(operation: &mut PatchOperation, line: &InputLine) -> Result<(), PatchParseError> {
    let PatchOperation::Update { move_to, hunks, .. } = operation else {
        return Ok(());
    };
    let text = trim_end(&line.text);
    let previous_end_of_file = hunks.last().is_some_and(|hunk| hunk.is_end_of_file);
    let marker = text == "@@" || text.starts_with("@@ ");
    if previous_end_of_file {
        if text.is_empty() {
            return Ok(());
        }
        if !marker {
            return Err(parse_error(
                line.number,
                "Expected '@@' after '*** End of File'",
            ));
        }
    }
    if hunks.is_empty()
        && move_to.is_none()
        && let Some(rest) = text.strip_prefix(MOVE)
    {
        *move_to = Some(rest.to_owned());
        return Ok(());
    }
    if marker {
        if hunks.last().is_some_and(empty_hunk) {
            return Err(parse_error(
                line.number,
                "Update hunk must contain context, added, or removed lines",
            ));
        }
        let mut hunk = new_hunk(line.number);
        if let Some(context) = text.strip_prefix("@@ ") {
            hunk.context = Some(context.to_owned());
        }
        hunks.push(hunk);
        return Ok(());
    }
    if text == EOF {
        if let Some(previous) = hunks.last_mut() {
            if empty_hunk(previous) {
                return Err(parse_error(
                    line.number,
                    "Update hunk must contain context, added, or removed lines",
                ));
            }
            previous.is_end_of_file = true;
        }
        return Ok(());
    }
    let prefix = line.text.chars().next();
    if !line.text.is_empty() && !matches!(prefix, Some(' ' | '+' | '-')) {
        return Err(parse_error(
            line.number,
            "Expected a context (' '), added ('+'), removed ('-') line, or '@@'",
        ));
    }
    let hunk = if let Some(hunk) = hunks.last_mut() {
        hunk
    } else {
        hunks.push(new_hunk(line.number));
        hunks
            .last_mut()
            .ok_or_else(|| parse_error(line.number, "hunk allocation failed"))?
    };
    let content = line.text.get(1..).unwrap_or_default().to_owned();
    match prefix {
        Some('+') => hunk.new_lines.push(content),
        Some('-') => hunk.old_lines.push(content),
        _ => {
            hunk.old_lines.push(content.clone());
            hunk.new_lines.push(content);
        }
    }
    Ok(())
}

/// Parses a complete Codex-style patch without reading or modifying files
/// (dsh `parsePatch`).
///
/// # Errors
///
/// Returns the first syntax failure with its one-based input line.
pub fn parse_patch(patch: &str) -> Result<Vec<PatchOperation>, PatchParseError> {
    let lines = patch_lines(patch)?;
    let mut operations: Vec<PatchOperation> = Vec::new();
    let mut ended = false;
    let last_index = lines.len().saturating_sub(1);
    for (index, line) in lines.iter().enumerate().skip(1) {
        let is_last = index == last_index;
        let operation = operations.last();
        let header = if matches!(operation, Some(PatchOperation::Update { .. })) && !is_last {
            trim_end(&line.text)
        } else {
            trim(&line.text)
        };
        if ended && !is_last {
            if !trim(&line.text).is_empty() {
                return Err(parse_error(
                    line.number,
                    format!("Unexpected content after '{END}'"),
                ));
            }
            continue;
        }
        if header == END {
            ensure_update(operations.last(), line.number)?;
            ended = true;
        } else if let Some(rest) = header.strip_prefix(ADD) {
            ensure_update(operations.last(), line.number)?;
            operations.push(PatchOperation::Add {
                path: rest.to_owned(),
                line_number: line.number,
                content: String::new(),
            });
        } else if let Some(rest) = header.strip_prefix(DELETE) {
            ensure_update(operations.last(), line.number)?;
            operations.push(PatchOperation::Delete {
                path: rest.to_owned(),
                line_number: line.number,
            });
        } else if let Some(rest) = header.strip_prefix(UPDATE) {
            ensure_update(operations.last(), line.number)?;
            operations.push(PatchOperation::Update {
                path: rest.to_owned(),
                line_number: line.number,
                move_to: None,
                hunks: Vec::new(),
            });
        } else if operations.is_empty() && header.starts_with(ENVIRONMENT_ID) {
            return Err(parse_error(
                line.number,
                "Environment ID headers are unsupported; the caller selects the filesystem provider",
            ));
        } else if matches!(operations.last(), Some(PatchOperation::Add { .. }))
            && let Some(content) = line.text.strip_prefix('+')
        {
            if let Some(PatchOperation::Add { content: added, .. }) = operations.last_mut() {
                added.push_str(content);
                added.push('\n');
            }
        } else if matches!(operations.last(), Some(PatchOperation::Update { .. })) {
            if let Some(operation) = operations.last_mut() {
                read_update(operation, line)?;
            }
        } else {
            return Err(parse_error(
                line.number,
                "Expected an Add File, Delete File, or Update File header; added content must start with +",
            ));
        }
    }
    Ok(operations)
}

/// The four matcher normalization passes (dsh `MATCH_PASSES`).
fn match_passes() -> [fn(&str) -> String; 4] {
    [
        str::to_owned,
        |value| trim_whitespace(value, false).to_owned(),
        |value| trim_whitespace(value, true).to_owned(),
        normalize_punctuation,
    ]
}

/// Finds `pattern` in `lines` from `start`, or only at the tail when
/// `eof` (dsh `seekSequence`).
fn seek_sequence(lines: &[String], pattern: &[String], start: usize, eof: bool) -> Option<usize> {
    if pattern.is_empty() {
        return Some(start);
    }
    if pattern.len() > lines.len() {
        return None;
    }
    let last = lines.len() - pattern.len();
    let first = if eof { last } else { start };
    if first > last {
        return None;
    }
    for normalize in match_passes() {
        let expected: Vec<String> = pattern.iter().map(|line| normalize(line)).collect();
        for index in first..=last {
            if expected
                .iter()
                .enumerate()
                .all(|(offset, line)| normalize(&lines[index + offset]) == *line)
            {
                return Some(index);
            }
        }
    }
    None
}

/// One pending line replacement.
struct Replacement {
    start: usize,
    old_length: usize,
    new_lines: Vec<String>,
}

/// Applies parsed hunks to LF-normalized text without I/O (dsh
/// `applyHunks`).
///
/// All searches use the original text; a failed search returns the first
/// unmatched hunk. Successful nonempty output ends in LF, including
/// initially unterminated text.
///
/// # Errors
///
/// Returns the first hunk whose anchor or old lines did not match.
pub fn apply_hunks(before: &str, hunks: &[PatchHunk]) -> Result<String, HunkApplyFailure> {
    let mut original: Vec<String> = before.split('\n').map(str::to_owned).collect();
    if original.last().is_some_and(String::is_empty) {
        original.pop();
    }
    let mut replacements: Vec<Replacement> = Vec::new();
    let mut line_index = 0_usize;
    for hunk in hunks {
        if let Some(context) = &hunk.context {
            let pattern = vec![context.clone()];
            let Some(found) = seek_sequence(&original, &pattern, line_index, false) else {
                return Err(HunkApplyFailure {
                    hunk_line_number: hunk.line_number,
                    stage: HunkFailureStage::Context,
                    search_start: line_index,
                    pattern,
                });
            };
            line_index = found + 1;
        }
        if hunk.old_lines.is_empty() {
            let start = if original.last().is_some_and(String::is_empty) {
                original.len() - 1
            } else {
                original.len()
            };
            replacements.push(Replacement {
                start,
                old_length: 0,
                new_lines: hunk.new_lines.clone(),
            });
            continue;
        }
        let mut pattern = hunk.old_lines.clone();
        let mut new_lines = hunk.new_lines.clone();
        let mut found = seek_sequence(&original, &pattern, line_index, hunk.is_end_of_file);
        if found.is_none() && pattern.last().is_some_and(String::is_empty) {
            pattern.pop();
            if new_lines.last().is_some_and(String::is_empty) {
                new_lines.pop();
            }
            found = seek_sequence(&original, &pattern, line_index, hunk.is_end_of_file);
        }
        let Some(found) = found else {
            return Err(HunkApplyFailure {
                hunk_line_number: hunk.line_number,
                stage: HunkFailureStage::OldLines,
                search_start: line_index,
                pattern: hunk.old_lines.clone(),
            });
        };
        line_index = found + pattern.len();
        replacements.push(Replacement {
            start: found,
            old_length: pattern.len(),
            new_lines,
        });
    }
    // Stable ordering also preserves patch order for insertions at the
    // same source index.
    replacements.sort_by_key(|replacement| replacement.start);
    let mut lines = original;
    for replacement in replacements.iter().rev() {
        let mut next =
            Vec::with_capacity(lines.len() - replacement.old_length + replacement.new_lines.len());
        next.extend(lines[..replacement.start].iter().cloned());
        next.extend(replacement.new_lines.iter().cloned());
        next.extend(
            lines[replacement.start + replacement.old_length..]
                .iter()
                .cloned(),
        );
        lines = next;
    }
    if !lines.last().is_some_and(String::is_empty) {
        lines.push(String::new());
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests;
