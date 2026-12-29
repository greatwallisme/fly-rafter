//! Text normalization shared by indexing, queries, verification, and excerpts
//! (dsh `session-search-sqlite/text.ts` 1:1).
//!
//! Stored text is NFC with whitespace runs collapsed; matching compares the
//! folded form, which maps each code point independently so a substring of a
//! text always folds to a substring of the folded text.

use std::collections::HashMap;
use std::sync::Mutex;

use unicode_normalization::UnicodeNormalization;

use crate::casefold::{cherokee_fold, fold_special};

/// Unicode data version used to normalize and fold indexed text (the dsh
/// `TEXT_FOLD_VERSION`; the version string is part of the index options key).
pub const TEXT_FOLD_VERSION: &str = "nfkc-15.1-fold-15.1";

/// Folded text with the stored-text offset each folded UTF-16 unit came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldedText {
    /// Folded text, equal to [`TextFolder::fold_text`] of the source.
    pub folded: String,
    /// `starts[i]` is the UTF-16 offset of the source code point that produced
    /// folded unit `i`; `starts[folded_units]` is the source length.
    pub starts: Vec<usize>,
    /// `ends[i]` is the source UTF-16 offset just after that code point.
    pub ends: Vec<usize>,
}

/// Folds text for matching and remembers each code point's fold. Folding is a
/// pure function of the code point, so the memo only grows; its owner discards
/// it with the instance.
#[derive(Debug, Default)]
pub struct TextFolder {
    code_points: Mutex<HashMap<char, String>>,
}

impl TextFolder {
    /// Builds an empty folder.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies NFKC to one code point, then Unicode default full case folding
    /// to the result (dsh `foldCodePoint`).
    #[must_use]
    pub fn fold_code_point(&self, code_point: char) -> String {
        if code_point.is_ascii() {
            return code_point.to_ascii_lowercase().to_string();
        }
        if let Ok(cache) = self.code_points.lock()
            && let Some(folded) = cache.get(&code_point)
        {
            return folded.clone();
        }
        let folded = fold_code_point_uncached(code_point);
        if let Ok(mut cache) = self.code_points.lock() {
            cache.insert(code_point, folded.clone());
        }
        folded
    }

    /// Folds text for matching, equal to [`TextFolder::fold_code_point`]
    /// applied to each code point (dsh `foldText`).
    #[must_use]
    pub fn fold_text(&self, text: &str) -> String {
        if text.is_ascii() {
            return text.to_ascii_lowercase();
        }
        let mut out = String::with_capacity(text.len());
        for code_point in text.chars() {
            out.push_str(&self.fold_code_point(code_point));
        }
        out
    }

    /// Whether some code point of a text folds to something other than its
    /// lowercase, such as `ß`, a final sigma, or a compatibility form (dsh
    /// `foldsBeyondLowercase`).
    #[must_use]
    pub fn folds_beyond_lowercase(&self, text: &str) -> bool {
        if text.is_ascii() {
            return false;
        }
        text.chars().any(|code_point| {
            code_point.len_utf16() > 1
                || code_point == '\u{3A3}'
                || self.fold_code_point(code_point) != code_point.to_lowercase().collect::<String>()
        })
    }

    /// Folds text and records where each folded UTF-16 unit came from, so
    /// folded match intervals map back to intervals of the stored text (dsh
    /// `foldWithOffsets`).
    #[must_use]
    pub fn fold_with_offsets(&self, text: &str) -> FoldedText {
        let mut folded = String::with_capacity(text.len());
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        let mut offset = 0usize;
        for code_point in text.chars() {
            let piece = self.fold_code_point(code_point);
            let end = offset + code_point.len_utf16();
            for _ in 0..piece.encode_utf16().count() {
                starts.push(offset);
                ends.push(end);
            }
            folded.push_str(&piece);
            offset = end;
        }
        starts.push(offset);
        ends.push(offset);
        FoldedText {
            folded,
            starts,
            ends,
        }
    }
}

/// Folds one non-ASCII code point without the memo: NFKC, then full case
/// folding per resulting code point.
fn fold_code_point_uncached(code_point: char) -> String {
    let normalized: String = code_point.to_string().nfkc().collect();
    let mut out = String::new();
    for ch in normalized.chars() {
        if let Some(mapped) = fold_special(ch) {
            out.push_str(mapped);
        } else if let Some(cherokee) = cherokee_fold(ch) {
            out.push(cherokee);
        } else {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

/// Normalizes extracted text for storage: canonical composition, NUL removal,
/// and one space for every whitespace run (dsh `cleanText`).
#[must_use]
pub fn clean_text(text: &str) -> String {
    let composed: String = text.nfc().collect();
    let replaced = composed.replace('\0', " ");
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Counts the Unicode code points of a string (dsh `codePointLength`).
#[must_use]
pub fn code_point_length(text: &str) -> usize {
    text.chars().count()
}

/// Whether a code point belongs to a script written without spaces between
/// words (Han, Hiragana, Katakana, Hangul), indexed as character bigrams.
#[must_use]
pub const fn is_cjk_char(code: char) -> bool {
    let value = code as u32;
    matches!(
        value,
        0x1100..=0x11FF
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x3130..=0x318F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2EBEF
            | 0x2F800..=0x2FA1F
            | 0x30000..=0x323AF
    )
}

/// Whether a folded term is CJK text only (dsh `isCjk`).
#[must_use]
pub fn is_cjk(folded: &str) -> bool {
    !folded.is_empty() && folded.chars().all(is_cjk_char)
}

/// Space-separated CJK grams of folded text (dsh `cjkGrams`).
///
/// Each pair of adjacent characters in a CJK run, and the run's last
/// character alone, so every one- and two-character CJK substring is a token
/// or a token prefix.
#[must_use]
pub fn cjk_grams(folded: &str) -> String {
    let mut grams: Vec<String> = Vec::new();
    let mut run: Vec<char> = Vec::new();
    let flush = |run: &mut Vec<char>, grams: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        for pair in run.windows(2) {
            grams.push(pair.iter().collect());
        }
        if let Some(last) = run.last() {
            grams.push(last.to_string());
        }
        run.clear();
    };
    for code in folded.chars() {
        if is_cjk_char(code) {
            run.push(code);
        } else {
            flush(&mut run, &mut grams);
        }
    }
    flush(&mut run, &mut grams);
    grams.join(" ")
}

/// Stored text of one doc: plain text or a Zstandard frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredText {
    /// Plain UTF-8 text.
    Text(String),
    /// A Zstandard-compressed UTF-8 frame.
    Blob(Vec<u8>),
}

/// Encodes stored text for the index: long text becomes a Zstandard frame
/// (dsh `encodeStoredText`).
#[must_use]
pub fn encode_stored_text(text: &str, compress_from_bytes: usize) -> StoredText {
    if compress_from_bytes == 0 || text.len().saturating_mul(3) < compress_from_bytes {
        return StoredText::Text(text.to_owned());
    }
    let bytes = text.as_bytes();
    if bytes.len() < compress_from_bytes {
        return StoredText::Text(text.to_owned());
    }
    zstd::encode_all(bytes, 3)
        .map_or_else(|_error| StoredText::Text(text.to_owned()), StoredText::Blob)
}

/// Decodes text written by [`encode_stored_text`] (dsh `decodeStoredText`).
#[must_use]
pub fn decode_stored_text(stored: &StoredText) -> String {
    match stored {
        StoredText::Text(text) => text.clone(),
        StoredText::Blob(bytes) => zstd::decode_all(bytes.as_slice())
            .ok()
            .and_then(|decoded| String::from_utf8(decoded).ok())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests;
