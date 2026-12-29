//! Substring matching: query terms, trigram candidate expressions, exact
//! verification with occurrence counts, relevance scores, and highlighted
//! excerpts (dsh `session-search-sqlite/match.ts` 1:1).
//!
//! All positions and lengths are UTF-16 code units, matching the dsh
//! JavaScript string model and the wire highlight spans.

use fr_wire::session_search::SessionSearchHighlightSpan;

use crate::text::{TextFolder, clean_text, code_point_length, is_cjk};

/// Folded terms shorter than this many code points have no trigram and are
/// verified by scanning.
const TRIGRAM_LENGTH: usize = 3;

/// Trigram tokens one candidate expression uses at most; exact verification
/// covers the rest.
const MAX_TRIGRAMS: usize = 24;

/// Occurrences recorded per term for run and proximity analysis; later
/// occurrences are only counted.
const TRACKED_OCCURRENCES: usize = 64;

/// Non-word code units allowed between two consecutive phrase terms, such as
/// `: ` or ` - `.
const PHRASE_GAP: usize = 3;

/// One query term: a quoted phrase or a whitespace-delimited word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryTerm {
    /// Folded term text, matched as a substring of folded stored text.
    pub folded: String,
    /// UTF-16 code units of the folded term.
    pub units: Vec<u16>,
    /// Code points of the folded term.
    pub length: usize,
}

/// A compiled query: every term must occur in one stored text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledQuery {
    /// Distinct terms in query order.
    pub terms: Vec<QueryTerm>,
    /// `FTS5` expression that ANDs trigrams of terms of at least three code
    /// points; absent when every term is shorter.
    pub trigrams: Option<String>,
    /// `FTS5` expression over CJK grams when every term is one or two CJK
    /// characters.
    pub cjk: Option<String>,
}

/// Splits a query into terms (dsh `compileQuery`).
///
/// A quoted span is one term and may contain spaces; an unclosed quote
/// extends to the end of the query. Other text splits on whitespace. Terms
/// that fold to nothing are dropped.
#[must_use]
pub fn compile_query(query: &str, folder: &TextFolder) -> Option<CompiledQuery> {
    let normalized = clean_text(query);
    let mut seen = std::collections::HashSet::new();
    let mut terms = Vec::new();
    for raw in split_terms(&normalized) {
        let folded_term = folder.fold_text(raw.trim());
        if folded_term.is_empty() || !seen.insert(folded_term.clone()) {
            continue;
        }
        let units: Vec<u16> = folded_term.encode_utf16().collect();
        terms.push(QueryTerm {
            length: code_point_length(&folded_term),
            units,
            folded: folded_term,
        });
    }
    if terms.is_empty() {
        return None;
    }
    let trigrams = trigram_expression(&terms);
    let cjk = (trigrams.is_none() && terms.iter().all(|term| is_cjk(&term.folded))).then(|| {
        terms
            .iter()
            .map(|term| {
                if term.length == 1 {
                    format!("\"{}\"*", term.folded)
                } else {
                    format!("\"{}\"", term.folded)
                }
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    });
    Some(CompiledQuery {
        terms,
        trigrams,
        cjk,
    })
}

/// Splits a normalized query into raw term strings (the dsh
/// `/"([^"]*)"?|(\S+)/gu` scanner).
fn split_terms(normalized: &str) -> Vec<String> {
    let chars: Vec<char> = normalized.chars().collect();
    let mut terms = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '"' {
            let start = index + 1;
            let mut end = start;
            while end < chars.len() && chars[end] != '"' {
                end += 1;
            }
            terms.push(chars[start..end].iter().collect());
            index = if end < chars.len() { end + 1 } else { end };
        } else if ch.is_whitespace() {
            index += 1;
        } else {
            let start = index;
            while index < chars.len() && !chars[index].is_whitespace() {
                index += 1;
            }
            terms.push(chars[start..index].iter().collect());
        }
    }
    terms
}

/// Builds the AND-of-trigrams FTS5 expression, sampling at most
/// [`MAX_TRIGRAMS`] grams spread across the terms.
fn trigram_expression(terms: &[QueryTerm]) -> Option<String> {
    let per_term: Vec<Vec<String>> = terms
        .iter()
        .filter(|term| term.length >= TRIGRAM_LENGTH)
        .map(|term| {
            let points: Vec<char> = term.folded.chars().collect();
            let mut grams: Vec<String> = Vec::new();
            for at in 0..=points.len().saturating_sub(TRIGRAM_LENGTH) {
                grams.push(points[at..at + TRIGRAM_LENGTH].iter().collect());
            }
            let mut seen = std::collections::HashSet::new();
            grams.retain(|gram| seen.insert(gram.clone()));
            grams
        })
        .collect();
    if per_term.is_empty() {
        return None;
    }
    let share = (MAX_TRIGRAMS / per_term.len()).max(1);
    let mut chosen: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for grams in &per_term {
        let stride = grams.len().div_ceil(share).max(1);
        let mut at = 0usize;
        while at < grams.len() {
            if seen.insert(grams[at].clone()) {
                chosen.push(grams[at].clone());
            }
            at += stride;
        }
        if let Some(last) = grams.last()
            && seen.insert(last.clone())
        {
            chosen.push(last.clone());
        }
    }
    Some(
        chosen
            .iter()
            .map(|gram| format!("\"{}\"", gram.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND "),
    )
}

/// Exact-match facts of one stored text for a compiled query (dsh
/// `TextMatch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMatch {
    /// Non-overlapping occurrences of all terms together.
    pub hits: usize,
    /// Whether the whole folded text is the query: the only term, or every
    /// term in order separated by single spaces.
    pub whole: bool,
    /// Word-boundary class each term reaches at its best occurrence, in query
    /// order: 2 both ends, 1 start only, 0 neither.
    pub words: Vec<u8>,
    /// Folded code units of the longest run of consecutive query terms found
    /// in query order, at least the longest term.
    pub run: usize,
    /// Folded code units of the shortest stretch that holds every term.
    pub span: usize,
    /// Folded code units of all terms together.
    pub query: usize,
    /// UTF-16 length of the folded text.
    pub length: usize,
}

/// Where the best stretch of a match starts, with the facts that rank it.
#[derive(Debug, Clone, PartialEq)]
struct Analysis {
    matched: TextMatch,
    /// Folded offset of the longest run when it joins two or more terms,
    /// otherwise of the shortest covering stretch.
    focus: usize,
}

/// Verifies that every term occurs in a stored text and describes the match
/// on its folded form (dsh `matchText`).
#[must_use]
pub fn match_text(text: &str, terms: &[QueryTerm], folder: &TextFolder) -> Option<TextMatch> {
    let folded_text = if folder.folds_beyond_lowercase(text) {
        folder.fold_text(text)
    } else {
        text.to_lowercase()
    };
    let units: Vec<u16> = folded_text.encode_utf16().collect();
    analyze(&units, terms).map(|analysis| analysis.matched)
}

/// Finds every term once, recording up to [`TRACKED_OCCURRENCES`] positions
/// of each; derives per-term word boundaries, the longest in-order run of
/// adjacent terms, and the shortest stretch holding every term.
fn analyze(folded: &[u16], terms: &[QueryTerm]) -> Option<Analysis> {
    let mut hits = 0usize;
    let mut words = Vec::with_capacity(terms.len());
    let mut positions: Vec<Vec<usize>> = Vec::with_capacity(terms.len());
    for term in terms {
        let first = find_units(folded, &term.units, 0)?;
        let mut best = 0u8;
        let mut found = Vec::new();
        let mut at = Some(first);
        while let Some(position) = at {
            hits += 1;
            if best < 2 {
                best = best.max(boundary_class(folded, position, &term.units));
            }
            if found.len() < TRACKED_OCCURRENCES {
                found.push(position);
            }
            at = find_units(folded, &term.units, position + term.units.len());
        }
        words.push(best);
        positions.push(found);
    }
    let lengths: Vec<usize> = terms.iter().map(|term| term.units.len()).collect();
    let query: usize = lengths.iter().sum();
    let longest = longest_run(folded, terms, &positions);
    let cover = if terms.len() == 1 {
        Cover {
            span: query,
            at: positions[0].first().copied().unwrap_or(0),
        }
    } else if longest.terms == terms.len() {
        Cover {
            span: longest.end - longest.at,
            at: longest.at,
        }
    } else {
        shortest_cover(&positions, &lengths)
    };
    let mut joined = Vec::new();
    for (index, term) in terms.iter().enumerate() {
        if index > 0 {
            joined.push(u16::from(b' '));
        }
        joined.extend_from_slice(&term.units);
    }
    let whole = folded == joined;
    let run = longest
        .units
        .max(lengths.iter().copied().max().unwrap_or(0));
    Some(Analysis {
        matched: TextMatch {
            hits,
            whole,
            words,
            run,
            span: cover.span,
            query,
            length: folded.len(),
        },
        focus: if longest.terms >= 2 {
            longest.at
        } else {
            cover.at
        },
    })
}

/// Finds `needle` in `haystack` at or after `from`, returning its UTF-16
/// offset.
fn find_units(haystack: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() || needle.len() > haystack.len() - from {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&at| &haystack[at..at + needle.len()] == needle)
}

/// Whether the code point at `index` is a word character (`[\p{L}\p{N}\p{M}_]`).
fn is_word_char(folded: &[u16], index: usize) -> bool {
    let Some(&code) = folded.get(index) else {
        return false;
    };
    let start = if (0xDC00..=0xDFFF).contains(&code) && index > 0 {
        index - 1
    } else {
        index
    };
    let Some(ch) = decode_code_point(folded, start) else {
        return false;
    };
    ch.is_alphanumeric() || ch == '_' || is_combining_mark(ch)
}

/// Decodes one code point from UTF-16 units at `start`.
fn decode_code_point(units: &[u16], start: usize) -> Option<char> {
    let first = *units.get(start)?;
    if (0xD800..=0xDBFF).contains(&first) {
        let second = *units.get(start + 1)?;
        if (0xDC00..=0xDFFF).contains(&second) {
            let value =
                0x10000 + ((u32::from(first) - 0xD800) << 10) + (u32::from(second) - 0xDC00);
            return char::from_u32(value);
        }
        return None;
    }
    char::from_u32(u32::from(first))
}

/// Whether a code point is a Unicode combining mark (`\p{M}`).
const fn is_combining_mark(ch: char) -> bool {
    let value = ch as u32;
    matches!(
        value,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

/// Word-boundary class of one term occurrence: 2 both ends, 1 start only, 0
/// neither.
fn boundary_class(folded: &[u16], at: usize, term: &[u16]) -> u8 {
    let opens_word = u8::from(!(is_word_char(term, 0) && at > 0 && is_word_char(folded, at - 1)));
    if opens_word == 0 {
        return 0;
    }
    let last_start = term.len().saturating_sub(1);
    let closes_word =
        u8::from(!(is_word_char(term, last_start) && is_word_char(folded, at + term.len())));
    opens_word + closes_word
}

/// Offset where the next term may start after one ending at `end`, skipping
/// at most [`PHRASE_GAP`] non-word units.
fn phrase_next(folded: &[u16], end: usize, next: &[u16]) -> Option<usize> {
    for gap in 0..=PHRASE_GAP {
        if gap > 0 && is_word_char(folded, end + gap - 1) {
            return None;
        }
        let at = end + gap;
        if at + next.len() <= folded.len() && &folded[at..at + next.len()] == next {
            return Some(at);
        }
    }
    None
}

/// The longest run found: its folded code units, term count, and folded start
/// and end.
#[derive(Debug, Clone, Copy)]
struct Run {
    units: usize,
    terms: usize,
    at: usize,
    end: usize,
}

/// The longest chain of consecutive query terms, in query order, separated
/// only by short non-word gaps.
fn longest_run(folded: &[u16], terms: &[QueryTerm], positions: &[Vec<usize>]) -> Run {
    let mut best = Run {
        units: 0,
        terms: 0,
        at: 0,
        end: 0,
    };
    for first in 0..terms.len().saturating_sub(1) {
        for &start in &positions[first] {
            let mut end = start + terms[first].units.len();
            let mut count = 1usize;
            let mut units = terms[first].units.len();
            for term in &terms[first + 1..] {
                let Some(at) = phrase_next(folded, end, &term.units) else {
                    break;
                };
                end = at + term.units.len();
                count += 1;
                units += term.units.len();
            }
            if count >= 2 && units > best.units {
                best = Run {
                    units,
                    terms: count,
                    at: start,
                    end,
                };
            }
            if best.terms == terms.len() {
                return best;
            }
        }
    }
    best
}

/// The shortest stretch holding one tracked occurrence of every term.
#[derive(Debug, Clone, Copy)]
struct Cover {
    span: usize,
    at: usize,
}

fn shortest_cover(positions: &[Vec<usize>], lengths: &[usize]) -> Cover {
    let mut all: Vec<(usize, usize)> = Vec::new();
    for (term, found) in positions.iter().enumerate() {
        for &at in found {
            all.push((at, term));
        }
    }
    all.sort_by_key(|&(at, _)| at);
    let mut in_window = vec![0usize; positions.len()];
    let mut covered = 0usize;
    let mut left = 0usize;
    let mut best = Cover {
        span: usize::MAX,
        at: 0,
    };
    for &(at, term) in &all {
        if in_window[term] == 0 {
            covered += 1;
        }
        in_window[term] += 1;
        while covered == positions.len() {
            let (first_at, first_term) = all[left];
            let end = (at + lengths[term]).max(first_at + lengths[first_term]);
            if end - first_at < best.span {
                best = Cover {
                    span: end - first_at,
                    at: first_at,
                };
            }
            in_window[first_term] -= 1;
            if in_window[first_term] == 0 {
                covered -= 1;
            }
            left += 1;
        }
    }
    best
}

/// Relevance of one verified match before the field weight (dsh
/// `matchScore`).
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::suboptimal_flops,
    reason = "the dsh matchScore formula is transcribed verbatim; text lengths stay far below 2^53"
)]
pub fn match_score(matched: &TextMatch) -> f64 {
    let occurrences = 1.0 + (matched.hits as f64).ln();
    let words = matched
        .words
        .iter()
        .map(|&word| f64::from(word))
        .sum::<f64>()
        / matched.words.len().max(1) as f64;
    let phrase = matched.run as f64 / matched.query.max(1) as f64;
    let near = (matched.query as f64 / matched.span.max(1) as f64).min(1.0);
    let cohesion = 1.0 + 2.0 * phrase * phrase + 0.5 * near;
    let exactness = (if matched.whole { 2.0 } else { 1.0 }) * (1.0 + 1.5 * words);
    occurrences * exactness * cohesion
        / (1.0 + (matched.length as f64 / 1000.0).ln_1p() * (1.0 - 0.5 * phrase))
}

/// Builds an excerpt of at most `max_chars` code points around the best
/// stretch of a match (dsh `buildExcerpt`).
#[must_use]
pub fn build_excerpt(
    text: &str,
    terms: &[QueryTerm],
    max_chars: usize,
    folder: &TextFolder,
) -> (String, Vec<SessionSearchHighlightSpan>) {
    if text.is_empty() {
        return (String::new(), Vec::new());
    }
    let folded_text = folder.fold_with_offsets(text);
    let folded_units: Vec<u16> = folded_text.folded.encode_utf16().collect();
    let mut spans: Vec<SessionSearchHighlightSpan> = Vec::new();
    for term in terms {
        let mut at = find_units(&folded_units, &term.units, 0);
        while let Some(position) = at {
            let start = folded_text.starts[position];
            let end = folded_text.ends[position + term.units.len() - 1];
            spans.push(SessionSearchHighlightSpan { start, end });
            at = find_units(&folded_units, &term.units, position + term.units.len());
        }
    }
    let all = merge_spans(&spans);
    let points: Vec<char> = text.chars().collect();
    if points.len() <= max_chars {
        return (text.to_owned(), all);
    }
    let mut offsets = Vec::with_capacity(points.len() + 1);
    let mut byte_offsets = Vec::with_capacity(points.len() + 1);
    offsets.push(0usize);
    byte_offsets.push(0usize);
    for point in &points {
        let last = *offsets.last().unwrap_or(&0);
        offsets.push(last + point.len_utf16());
        let last_byte = *byte_offsets.last().unwrap_or(&0);
        byte_offsets.push(last_byte + point.len_utf8());
    }
    let focus = analyze(&folded_units, terms).map(|analysis| analysis.focus);
    let focus_unit = focus.map_or_else(
        || all.first().map_or(0, |span| span.start),
        |focus| folded_text.starts[focus],
    );
    let mut match_point = 0usize;
    while match_point + 1 < points.len() && offsets[match_point + 1] <= focus_unit {
        match_point += 1;
    }
    let total = points.len();
    let fits = |start: usize, end: usize| {
        end - start + usize::from(start > 0) + usize::from(end < total) <= max_chars
    };
    let mut start_point = match_point.saturating_sub(max_chars / 4);
    let mut end_point = (start_point + max_chars).min(total);
    while !fits(start_point, end_point) {
        end_point -= 1;
    }
    if end_point == total {
        start_point = total.saturating_sub(max_chars);
        while !fits(start_point, total) {
            start_point += 1;
        }
    }
    let prefix = if start_point > 0 { "…" } else { "" };
    let suffix = if end_point < total { "…" } else { "" };
    let from = offsets[start_point];
    let to = offsets[end_point];
    let core = &text[byte_offsets[start_point]..byte_offsets[end_point]];
    let snippet = format!("{prefix}{core}{suffix}");
    let shift = prefix.encode_utf16().count();
    let visible: Vec<SessionSearchHighlightSpan> = all
        .iter()
        .filter(|span| span.end > from && span.start < to)
        .map(|span| SessionSearchHighlightSpan {
            start: span.start.max(from) - from + shift,
            end: span.end.min(to) - from + shift,
        })
        .collect();
    (snippet, merge_spans(&visible))
}

/// Orders non-empty highlight spans and merges the ones that overlap or touch
/// (dsh `mergeSpans`).
fn merge_spans(spans: &[SessionSearchHighlightSpan]) -> Vec<SessionSearchHighlightSpan> {
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|span| (span.start, span.end));
    let mut merged: Vec<SessionSearchHighlightSpan> = Vec::new();
    for span in sorted {
        if let Some(previous) = merged.last_mut()
            && span.start <= previous.end
        {
            previous.end = previous.end.max(span.end);
            continue;
        }
        merged.push(span);
    }
    merged
}

#[cfg(test)]
mod tests;
