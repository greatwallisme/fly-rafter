// Rust guideline compliant 2026-12-18
//! Matcher validation and group selection shared by both dialects
//! (dsh `hook-protocol/src/matcher.ts`).

use fancy_regex::Regex;

use crate::types::{MatcherGroup, MatcherMode};

/// Whether a pattern is one of the match-all sentinels.
fn is_match_all(matcher: Option<&str>) -> bool {
    matches!(matcher, None | Some("" | "*"))
}

/// Whether a Claude Code pattern is purely word characters plus `|`.
fn is_claude_literal(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '|')
}

/// Compile an unanchored matcher regex; an invalid pattern returns `None`.
fn compile_regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

/// Validate one matcher before a bridge accepts its config group.
#[must_use]
pub fn matcher_diagnostic(matcher: Option<&str>, mode: MatcherMode) -> Option<String> {
    if is_match_all(matcher) {
        return None;
    }
    let pattern = matcher.unwrap_or_default();
    if mode == MatcherMode::ClaudeCode && is_claude_literal(pattern) {
        return None;
    }
    if compile_regex(pattern).is_some() {
        None
    } else {
        let quoted = serde_json::to_string(pattern).unwrap_or_else(|_error| {
            // A string always serializes; the fallback only keeps the
            // diagnostic total on an impossible encoder failure.
            format!("\"{pattern}\"")
        });
        Some(format!("invalid {} regex matcher {quoted}", mode.as_str()))
    }
}

/// Whether `matcher` selects `query` under the given dialect.
#[must_use]
pub fn matches_matcher(matcher: Option<&str>, query: &str, mode: MatcherMode) -> bool {
    if is_match_all(matcher) {
        return true;
    }
    let pattern = matcher.unwrap_or_default();
    if mode == MatcherMode::ClaudeCode && is_claude_literal(pattern) {
        return pattern.split('|').any(|alternative| alternative == query);
    }
    compile_regex(pattern)
        .and_then(|regex| regex.is_match(query).ok())
        .unwrap_or(false)
}

/// Select configured groups that have command hooks and match the query.
#[must_use]
pub fn select_hook_groups<'a>(
    groups: Option<&'a [MatcherGroup]>,
    query: &str,
    mode: MatcherMode,
) -> Vec<&'a MatcherGroup> {
    groups
        .map(|groups| {
            groups
                .iter()
                .filter(|group| {
                    !group.hooks.is_empty()
                        && matches_matcher(group.matcher.as_deref(), query, mode)
                })
                .collect()
        })
        .unwrap_or_default()
}
