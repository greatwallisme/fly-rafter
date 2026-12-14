// Ported from shadow-tui (Apache-2.0): crates/shadow-tui/src/complete.rs.
// Fly Rafter M2 port (2026-11-09); see PRD 18.2 code-porting decision 16.
//! Pure completion matching and menu state (contract 142).
//!
//! No I/O and no business decisions: the interactive host assembles the
//! candidate universe (commands, skills, project files) and feeds the typed
//! prompt through these functions to get a filtered, ranked menu. Two
//! matching algorithms coexist deliberately, mirroring the reference
//! implementations: file candidates use a score table over structured path
//! fields, command/skill names use subsequence fuzzy matching.

/// One menu row: the identity the item applies as (`label`) plus a
/// display-only description that never participates in matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// The applied text (`/name` for commands and skills, a project path for
    /// files).
    pub label: String,
    /// Display-only description column.
    pub description: String,
}

/// The open menu state: filtered candidates plus the selection cursor.
/// The host owns when the menu opens/closes; this type only moves the
/// cursor and reports the selected label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletionState {
    /// Filtered candidates, ranked best-first.
    pub items: Vec<CompletionItem>,
    /// Selection index into [`Self::items`].
    pub selected: usize,
}

impl CompletionState {
    /// Builds a menu over ranked items (selection starts at the top).
    #[must_use]
    pub const fn new(items: Vec<CompletionItem>) -> Self {
        Self { items, selected: 0 }
    }

    /// True when nothing is offered (the host closes the menu).
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Moves the selection up one row, wrapping to the bottom.
    pub const fn move_up(&mut self) {
        let len = self.items.len();
        if len == 0 {
            return;
        }
        self.selected = if self.selected == 0 {
            len - 1
        } else {
            self.selected - 1
        };
    }

    /// Moves the selection down one row, wrapping to the top.
    pub const fn move_down(&mut self) {
        let len = self.items.len();
        if len == 0 {
            return;
        }
        self.selected = (self.selected + 1) % len;
    }

    /// The selected item's label, when anything is offered.
    #[must_use]
    pub fn selected_label(&self) -> Option<&str> {
        self.items
            .get(self.selected)
            .map(|item| item.label.as_str())
    }

    /// The visible slice bounds for a viewport of `height` rows.
    ///
    /// The selection is the anchor: the window scrolls just enough to keep it
    /// on screen, so a catalog larger than the menu (eight built-in commands
    /// plus N skills) stays reachable with the arrow keys instead of being
    /// permanently cut off at the first page.
    ///
    /// Returns `(first, end)` row indexes, `end` exclusive.
    #[must_use]
    pub fn viewport(&self, height: usize) -> (usize, usize) {
        let len = self.items.len();
        if height == 0 || len == 0 {
            return (0, 0);
        }
        let height = height.min(len);
        // Keep one row of context above the selection once scrolled, then
        // clamp so the last page is full.
        let max_first = len - height;
        let first = self.selected.saturating_sub(height - 1).min(max_first);
        (first, first + height)
    }
}

/// One live `@` mention in the buffer: the token's byte range and the path it
/// resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionToken {
    /// Byte offset where the mention starts — always the `@` itself.
    pub start: usize,
    /// Byte offset just past the token's last character — the replace end.
    pub end: usize,
    /// The path the mention resolves to: escapes already unescaped, a drill
    /// segment (a second `@` after a `/`) folded into its prefix. The menu
    /// ranks against it and the submit face reads it — one spelling for both,
    /// so the two consumers cannot disagree about which file a mention names.
    pub path: String,
}

impl MentionToken {
    /// Whether the completion menu should open for this mention.
    ///
    /// The menu opens for ANY non-empty mention body: the operator types `@`
    /// and   expects the file universe immediately, without knowing in advance
    /// whether the name carries a separator. A bare word that names nothing on
    /// disk simply yields no candidate (the caller closes an empty menu), so
    /// opening the menu can never produce a wrong answer — only a missing one
    /// if we gated too early.
    ///
    /// This is deliberately NOT the same question as "must the submit face
    /// read a file for this token": prose abbreviations (`@handle`) are
    /// mention-shaped but resolve to nothing, and the submit face already
    /// stays quiet when the path does not exist. The two consumers read
    /// different faces of the same token, so gating completion on the submit
    /// predicate was the defect: an operator typing `@sr` never saw a
    /// candidate for `src/`, because `sr` carries neither `/` nor `.`.
    #[must_use]
    pub const fn looks_like_a_path(&self) -> bool {
        !self.path.is_empty()
    }

    /// Whether this mention carries a path separator or a dot — the shape
    /// that makes a bare word read as a filesystem reference rather than an
    /// abbreviation (the submit face's quiet arm).
    #[must_use]
    pub fn has_path_shape(&self) -> bool {
        self.path.contains('/') || self.path.contains('.')
    }
}

/// Characters that END a mention body because prose puts them right after a
/// path: sentence punctuation (ASCII plus the CJK fullwidth forms an IME
/// produces) and closing brackets / quotes.
///
/// The ASCII colon is deliberately absent: `C:\` opens a Windows path and
/// `@a.rs:12` is a line selector an operator may type — neither may be cut.
const MENTION_TERMINATORS: [char; 23] = [
    ',', ';', '!', '?', ')', ']', '}', '"', '\'', '，', '。', '、', '；', '：', '！', '？', '）',
    '」', '』', '】', '》', '”', '’',
];

/// Characters that may open a mention from their left: the openers prose wraps
/// a path in — `(@a.rs)` / `「@a.rs」`. Whitespace is the common case and is
/// tested separately by the caller.
const fn opens_a_mention(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '<' | '"' | '\'' | '「' | '『' | '【' | '（' | '“' | '‘'
    )
}

/// True when the byte at `offset` sits behind an odd number of backslashes —
/// the standard escape-parity test (`\\@` is a literal backslash then a real
/// mention; `\@` is a literal `@`).
fn is_escaped(text: &str, offset: usize) -> bool {
    text[..offset]
        .chars()
        .rev()
        .take_while(|ch| *ch == '\\')
        .count()
        % 2
        == 1
}

/// Whether a backslash before `ch` is an ESCAPE rather than a literal
/// backslash.
///
/// Only the characters the grammar reserves need one: whitespace (a token
/// boundary), a [`MENTION_TERMINATORS`] entry (prose punctuation that ends a
/// path), the escape introducer itself, and `@` (dropped as a drill segment
/// after a `/`). Every other `\X` stays BOTH characters — that is what keeps a
/// Windows path (`@C:\Users\me\a.rs`) and a Unix file name carrying a backslash
/// (`@a\b.txt`) naming the file the operator meant.
fn is_reserved_after_backslash(ch: char) -> bool {
    ch == '\\' || ch == '@' || ch.is_whitespace() || MENTION_TERMINATORS.contains(&ch)
}

/// Consumes one mention body starting just past its `@`; returns the byte end
/// and the resolved path.
///
/// `\X` contributes `X` when `X` is one of the characters the grammar reserves
/// (see [`is_reserved_after_backslash`]), which is how a path carrying a space,
/// a `@` or a backslash stays ONE mention; any other `\X` stays both characters
/// so a platform path separator is not eaten. A `@` directly after a `/` is a
/// drill segment (`@crates/x/` + `@comp`) and contributes nothing — that is
/// exactly the shape a directory apply leaves behind.
fn consume_mention_body(text: &str, body_start: usize) -> (usize, String) {
    let mut path = String::new();
    let mut chars = text[body_start..].char_indices().peekable();
    let mut end = text.len();
    while let Some((offset, ch)) = chars.next() {
        let absolute = body_start + offset;
        if ch.is_whitespace() || MENTION_TERMINATORS.contains(&ch) {
            end = absolute;
            break;
        }
        if ch == '\\' {
            // An escape needs a character after it; a trailing backslash with
            // nothing left contributes itself (the operator is mid-typing).
            match chars.peek() {
                Some((_, escaped)) if is_reserved_after_backslash(*escaped) => {
                    path.push(*escaped);
                    chars.next();
                }
                // Not an escape: the backslash is path text (a Windows
                // separator, or a file name carrying one).
                _ => path.push('\\'),
            }
            continue;
        }
        if ch == '@' && path.ends_with('/') {
            continue;
        }
        path.push(ch);
    }
    (end, path)
}

/// Escapes a path so [`mentions_in`] reads it back as the SAME path
/// (REQ-SHADOW-054-APPLY).
///
/// A completion candidate is written into the operator's line and the submit
/// face parses that line with this same module, so the writer and the reader
/// must agree on every reserved character. Both ride
/// `is_reserved_after_backslash`, so the two cannot drift: escape exactly the
/// characters the reader un-escapes.
#[must_use]
pub fn mention_escape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        if is_reserved_after_backslash(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Every `@` mention in `text`, in buffer order (REQ-SHADOW-054-TOKEN).
///
/// One scanner backs both public faces: [`at_mention_at`] is this list filtered
/// by the caret, so the completion menu and the submit-time expansion cannot
/// disagree about where a mention starts, where it ends, or which path it
/// names.
///
/// Scanning walks CHAR boundaries — a byte offset +1 inside a multi-byte space
/// (full-width U+3000, NBSP) would panic the slice.
#[must_use]
pub fn mentions_in(text: &str) -> Vec<MentionToken> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(offset) = text[from..].find('@') {
        let at = from + offset;
        from = at + 1;
        let opened = at == 0
            || text[..at]
                .chars()
                .next_back()
                .is_some_and(|prev| prev.is_whitespace() || opens_a_mention(prev));
        if !opened || is_escaped(text, at) {
            continue;
        }
        let (end, path) = consume_mention_body(text, at + 1);
        out.push(MentionToken {
            start: at,
            end,
            path,
        });
        // The body consumed everything up to `end`; a mention inside it was
        // already folded (a drill segment) or is a literal `@` in a file name.
        from = end.max(from);
    }
    out
}

/// The live `@` mention under `caret` (contract 142), or `None` when no
/// mention covers it.
///
/// `caret` is inclusive on BOTH ends: a caret parked right after the last
/// character is still "in" the mention the operator just typed, while a caret
/// past it sits in the next token and closes the mention rather than
/// resurrecting it.
#[must_use]
pub fn at_mention_at(text: &str, caret: usize) -> Option<MentionToken> {
    // Clamp onto a char boundary, not just to the length: this is a `pub` API,
    // so a caller deriving the caret from a display/byte offset can hand in an
    // index inside a multi-byte char. Rounding DOWN keeps the caret inside the
    // char it landed in, which is the token the operator sees.
    let mut caret = caret.min(text.len());
    while caret > 0 && !text.is_char_boundary(caret) {
        caret -= 1;
    }
    mentions_in(text)
        .into_iter()
        .find(|mention| mention.start <= caret && caret <= mention.end)
}

/// The query after a `/` trigger (contract 142): the whole buffer is one
/// slash token (`/`, `/cmp`); once a space is typed the operator left the
/// name field, so the menu hides.
#[must_use]
pub fn slash_query(text: &str) -> Option<String> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix('/')?;
    if rest.contains(char::is_whitespace) {
        return None;
    }
    Some(rest.to_owned())
}

/// The path token under `caret` when it looks like an ordinary file path
/// (`./`, `../`, `~/`, or any relative/absolute token containing `/`).
///
/// Slash commands at the start of the buffer are excluded: `/model` is a
/// command, while `/attach ./src/` carries a path token after the command.
#[must_use]
pub fn path_token_at(text: &str, caret: usize) -> Option<(String, usize, usize)> {
    let mut caret = caret.min(text.len());
    while caret > 0 && !text.is_char_boundary(caret) {
        caret -= 1;
    }
    let start = text[..caret]
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(index, ch)| index + ch.len_utf8());
    let end = text[caret..]
        .char_indices()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(text.len(), |(offset, _)| caret + offset);
    let token = &text[start..end];
    if token.is_empty() || token.starts_with('@') {
        return None;
    }
    if start == 0 && token.starts_with('/') {
        return None;
    }
    let looks_like_path = token.starts_with("./")
        || token.starts_with("../")
        || token.starts_with("~/")
        || token.contains('/');
    looks_like_path.then(|| (token.to_owned(), start, end))
}

/// Case-insensitive subsequence fuzzy score (contract 142).
///
/// Every query character must appear in order inside the name; lower is
/// better.
/// Word-boundary hits weigh -10, consecutive runs -5 per carried character,
/// each skipped gap character +2 — so for `dep`, `deploy` (-20: three
/// consecutive hits) outranks `deep` (-25: the p lands one gap later).
#[must_use]
pub fn fuzzy_score(name: &str, query: &str) -> Option<i64> {
    if query.is_empty() {
        // An empty query offers everything, neutrally ranked.
        return Some(0);
    }
    let name_chars: Vec<char> = name.to_lowercase().chars().collect();
    let mut score = 0i64;
    let mut search_from = 0usize;
    let mut prev_hit: Option<usize> = None;
    for qc in query.to_lowercase().chars() {
        let hit = search_from + name_chars[search_from..].iter().position(|&nc| nc == qc)?;
        let boundary = hit == 0 || !name_chars[hit - 1].is_alphanumeric();
        match prev_hit {
            Some(prev) if prev + 1 == hit => score -= 5,
            Some(prev) => score += 2 * i64::try_from(hit - prev - 1).unwrap_or(i64::MAX),
            None => {}
        }
        if boundary {
            score -= 10;
        }
        prev_hit = Some(hit);
        search_from = hit + 1;
    }
    Some(score)
}

/// Directory basenames never offered or traversed (contract 142).
///
/// The dsh `DEFAULT_FILE_SEARCH_EXCLUDED_DIRECTORIES` list, verbatim:
/// version control, dependency stores, and build-output names. `lib` is
/// deliberately absent — Ruby gems and npm packages keep sources there, and
/// excluding it would make `@` miss those sources silently.
pub const EXCLUDED_DIRECTORIES: [&str; 15] = [
    ".git",
    "node_modules",
    "dist",
    "build",
    "out",
    "coverage",
    "target",
    ".next",
    ".nuxt",
    ".turbo",
    ".venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".gradle",
];

/// Whether one directory basename stays out of the candidate universe.
#[must_use]
pub fn is_excluded_directory(name: &str) -> bool {
    EXCLUDED_DIRECTORIES.contains(&name)
}

/// Whether a path may surface for a BARE (no `/`) query (contract 142).
///
/// The dsh `visibleForGlobalQuery` gate: a query that itself starts with
/// `.` or contains `/.` opts into hidden segments; any other query never
/// matches a path carrying one.
#[must_use]
pub fn visible_for_global_query(path: &str, query: &str) -> bool {
    if query.starts_with('.') || query.contains("/.") {
        return true;
    }
    !path.split('/').any(|segment| segment.starts_with('.'))
}

/// Case-insensitive subsequence gap score (the dsh `subsequenceScore`):
/// every query char must appear in order in the target; the score decays by
/// one per skipped char and floors at 0.
fn subsequence_score(target: &str, query: &str) -> Option<i64> {
    let chars: Vec<char> = target.chars().collect();
    let mut cursor = 0_usize;
    let mut gap = 0_i64;
    for qc in query.chars() {
        let found = cursor + chars[cursor..].iter().position(|&tc| tc == qc)?;
        gap += i64::try_from(found - cursor).unwrap_or(i64::MAX);
        cursor = found + 1;
    }
    Some((100 - gap).max(0))
}

/// File-candidate score for one query (contract 142).
///
/// The dsh `scoreCandidate` table: exact name 1000 > name prefix 900 > name
/// substring 700 > full-path substring 500 > subsequence 300 + gap decay,
/// with a +25 directory bonus so drill-down targets surface first. `None`
/// means no match.
#[must_use]
pub fn score_candidate(path: &str, is_dir: bool, query: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let lowered = path.to_lowercase();
    let needle = query.to_lowercase();
    let name = lowered.rsplit('/').next().unwrap_or(&lowered);
    let bonus = i64::from(is_dir) * 25;
    if name == needle {
        return Some(1_000 + bonus);
    }
    if name.starts_with(&needle) {
        return Some(900 + bonus);
    }
    if name.contains(&needle) {
        return Some(700 + bonus);
    }
    if lowered.contains(&needle) {
        return Some(500 + bonus);
    }
    subsequence_score(&lowered, &needle).map(|subsequence| 300 + subsequence + bonus)
}

/// The path-string face of [`score_candidate`]: a trailing `/` marks a
/// directory (the collected-candidate spelling), no match scores 0.
#[must_use]
pub fn score_path(path: &str, query: &str) -> i64 {
    score_candidate(path, path.ends_with('/'), query).unwrap_or(0)
}

/// How many file candidates survive ranking (contract 142 decision).
pub const MAX_FILE_CANDIDATES: usize = 20;

/// Ranks project paths against one `@` query (contract 142): matched paths
/// only, best score first, capped at [`MAX_FILE_CANDIDATES`].
///
/// The dsh `rankCandidates` tie chain decides equal scores: a directory
/// before a file, then the shorter path first (bare queries only — an empty
/// query matches everything and length carries no signal), then
/// lexicographic.
#[must_use]
pub fn rank_files(paths: &[String], query: &str) -> Vec<String> {
    let query_is_empty = query.is_empty();
    let mut scored: Vec<(i64, bool, usize, &String)> = paths
        .iter()
        .filter_map(|path| {
            let is_dir = path.ends_with('/');
            let score = score_candidate(path, is_dir, query)?;
            Some((score, is_dir, path.chars().count(), path))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| {
                if query_is_empty {
                    std::cmp::Ordering::Equal
                } else {
                    a.2.cmp(&b.2)
                }
            })
            .then_with(|| a.3.cmp(b.3))
    });
    scored.truncate(MAX_FILE_CANDIDATES);
    scored.into_iter().map(|(.., path)| path.clone()).collect()
}

#[cfg(test)]
mod tests {
    // The empty-result assertions ARE the test's point (a dropped mention
    // must yield an empty list), so the clippy lint is expected here.
    #![expect(
        clippy::assert_is_empty,
        reason = "an empty candidate list is exactly what these tests assert"
    )]
    use super::*;

    #[test]
    fn test_at_query_trigger_boundaries() {
        // The trigger fires only for an @ token at line head or after
        // whitespace (contract 142): mid-word @ stays literal text.
        let q = |text: &str| at_mention_at(text, text.len()).map(|m| m.path);
        assert_eq!(q("@Re").as_deref(), Some("Re"));
        assert_eq!(q("see @rea").as_deref(), Some("rea"));
        assert_eq!(q("src/@na"), None);
        assert_eq!(q("email@x"), None, "a mid-word @ never triggers");
        assert_eq!(q("plain"), None);
        assert_eq!(q("@").as_deref(), Some(""));
    }

    #[test]
    fn test_at_mention_located_by_caret_not_by_buffer_tail() {
        // Contract 142 revision 2026-10-29: the mention is the token under
        // the CARET. The pre-revision form read the buffer's last token, so a
        // mention typed mid-sentence could never open the menu and one typed
        // at the head was invisible to a caret parked elsewhere.
        let text = "see @RE and keep this";
        let at_re = at_mention_at(text, "see @RE".len()).expect("caret inside the mention");
        assert_eq!(at_re.path, "RE");
        assert_eq!((at_re.start, at_re.end), (4, 7));
        assert!(
            at_mention_at(text, text.len()).is_none(),
            "a caret on the token to the right belongs to a token with no @"
        );
    }

    #[test]
    fn test_second_at_carries_the_applied_prefix_as_drill() {
        // A directory apply inserts `@src/` with no separator (that IS the
        // drill-down), so a following `@` lands in the same token. The
        // leading `@` still gates the trigger, and the text between the two
        // `@`s becomes the drill prefix of the query.
        let text = "@crates/shadow-cli/src/@comp";
        let mention = at_mention_at(text, text.len()).expect("the token still starts with @");
        assert_eq!(mention.path, "crates/shadow-cli/src/comp");
        assert_eq!((mention.start, mention.end), (0, text.len()));
    }

    #[test]
    fn test_non_boundary_caret_never_panics() {
        // `at_mention_at` is a `pub` API, so a caller that derives the caret
        // from a display/byte offset can pass an index INSIDE a multi-byte
        // char. The doc promises no char-boundary panic; the pre-revision
        // clamping only capped the length, so `text[..caret]` panicked.
        // Byte 2 is inside the CJK char `\u{4f60}` (bytes 1..4): the caret
        // rounds DOWN to 1, which still sits inside the mention.
        let text = "@\u{4f60}\u{597d}r";
        let mention = at_mention_at(text, 2).expect("the token still carries @");
        assert_eq!(mention.path, "\u{4f60}\u{597d}r");
        assert_eq!((mention.start, mention.end), (0, text.len()));
        // And every byte offset in the string must be safe.
        for caret in 0..=text.len() + 3 {
            let _ = at_mention_at(text, caret);
        }
    }

    #[test]
    fn test_at_inside_a_file_name_is_not_a_drill_prefix() {
        // A nested `@` opens a new segment only when the text before it ends
        // with `/`. Without that test a file whose own name carries an `@`
        // read as "prefix + partial" and became uncompletable: `@my@n` asked
        // for `my` + `n` and matched nothing, where the pre-revision query
        // `my@n` scored `my@notes.txt` 80.
        let q = |text: &str| at_mention_at(text, text.len()).map(|m| m.path);
        assert_eq!(q("@my@n").as_deref(), Some("my@n"));
        assert_eq!(q("@icon@2x").as_deref(), Some("icon@2x"));
        assert_eq!(
            q("@img/@icon@2").as_deref(),
            Some("img/icon@2"),
            "a real drill segment still prefixes, and the @ inside the file name still stays"
        );
    }

    #[test]
    fn test_at_query_multibyte_boundary_safe() {
        // A multi-byte whitespace character (CJK full-width space) before the
        // @ token must slice on a CHAR boundary — byte+1 would panic
        // (contract 142 review fix; this is the IME path).
        assert_eq!(
            at_mention_at(
                "\u{4f60}\u{597d}\u{3000}@rea",
                "\u{4f60}\u{597d}\u{3000}@rea".len()
            )
            .map(|m| m.path)
            .as_deref(),
            Some("rea"),
            "full-width space then @token"
        );
        assert_eq!(
            at_mention_at("a\u{00a0}@x", "a\u{00a0}@x".len())
                .map(|m| m.path)
                .as_deref(),
            Some("x"),
            "NBSP"
        );
        assert_eq!(at_mention_at("\u{3000}", "\u{3000}".len()), None);
    }

    #[test]
    fn viewport_follows_the_selection_and_clamps_the_last_page() {
        let items: Vec<CompletionItem> = (0..16)
            .map(|index| CompletionItem {
                label: format!("/row{index}"),
                description: String::new(),
            })
            .collect();
        let mut menu = CompletionState::new(items);
        // The top of the list shows the first page.
        assert_eq!(menu.viewport(8), (0, 8));
        // Past the page height, the window scrolls to keep the selection.
        menu.selected = 8;
        assert_eq!(menu.viewport(8), (1, 9));
        // The last item still shows a full page ending at the tail.
        menu.selected = 15;
        assert_eq!(menu.viewport(8), (8, 16));
        // A window taller than the catalog takes the whole catalog.
        assert_eq!(menu.viewport(32), (0, 16));
        // An empty window (degenerate frame) renders nothing.
        assert_eq!(menu.viewport(0), (0, 0));
    }

    #[test]
    fn test_slash_query_hides_after_space() {
        // The name field ends at the first space (contract 142): the menu
        // hides once the operator starts typing arguments.
        assert_eq!(slash_query("/").as_deref(), Some(""));
        assert_eq!(slash_query("/cmp").as_deref(), Some("cmp"));
        assert_eq!(slash_query("/model x"), None);
        assert_eq!(slash_query("say /hi"), None);
    }

    #[test]
    fn test_mentions_in_returns_every_mention_in_order() {
        // REQ-SHADOW-054-TOKEN: the row carries all its mentions, in buffer
        // order. The submit-time expansion reads THIS list, so a mention that
        // only the caret-search can see would be silently dropped from the
        // context.
        let text = "见 @a.rs 与 @b/c.rs 两处";
        let mentions = mentions_in(text);
        let paths: Vec<&str> = mentions.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, vec!["a.rs", "b/c.rs"], "{mentions:?}");
        assert_eq!((mentions[0].start, mentions[0].end), (4, 9));
        assert_eq!(
            &text[mentions[1].start..mentions[1].end],
            "@b/c.rs",
            "the range covers the @ through the token end"
        );
    }

    #[test]
    fn test_mentions_in_and_at_mention_agree_on_the_same_token() {
        // Both faces ride ONE scanner (REQ-SHADOW-054-TOKEN): the menu's
        // mention and the submit face's mention must be the same bytes, or the
        // menu could complete a path the submit face then refuses to read.
        let text = "explain @src/a.rs and @lib/b.rs, thanks";
        for mention in mentions_in(text) {
            let under_caret = at_mention_at(text, mention.start + 1)
                .expect("a mention start is inside its own mention");
            assert_eq!(under_caret, mention);
        }
        // A caret in the prose between them belongs to neither.
        assert!(at_mention_at(text, "explain".len()).is_none());
    }

    #[test]
    fn test_escaped_space_keeps_one_path() {
        // REQ-SHADOW-054-TOKEN: `\ ` is a literal space inside the path, so an
        // applied path carrying a space stays ONE mention. The alternative
        // (quoting) would put two path spellings in one line while the submit
        // face only understands this one.
        let mentions = mentions_in("@my\\ notes.txt and");
        assert_eq!(mentions.len(), 1, "{mentions:?}");
        assert_eq!(mentions[0].path, "my notes.txt");
        assert_eq!(
            &"@my\\ notes.txt and"[mentions[0].start..mentions[0].end],
            "@my\\ notes.txt"
        );
    }

    #[test]
    fn test_escaped_at_is_literal() {
        // `\@` is a literal at-sign: the operator escapes an abbreviation that
        // must not be read as a mention, and the submit face must agree.
        assert!(mentions_in("\\@handle").is_empty());
        assert_eq!(mentions_in("@a\\@b.md")[0].path, "a@b.md");
        // A real mention after an escaped one still works.
        let mentions = mentions_in("\\@handle then @a.rs");
        assert_eq!(mentions.len(), 1, "{mentions:?}");
        assert_eq!(mentions[0].path, "a.rs");
    }

    #[test]
    fn test_escaped_backslash_is_literal() {
        // `\\` is one literal backslash — the parity rule, not a greedy
        // "escape the next character" rule.
        let mentions = mentions_in("@dir\\\\x.rs");
        assert_eq!(mentions[0].path, "dir\\x.rs");
    }

    #[test]
    fn test_mention_escape_round_trips_every_reserved_character() {
        // REQ-SHADOW-054-APPLY: what the completion menu writes into the line
        // must be what the submit face reads back. Whitespace, a terminator,
        // the escape introducer and an `@` after a slash are all characters
        // the grammar reserves for itself, so each has to survive the round
        // trip as ordinary path text.
        for path in [
            "a b.txt",
            "foo(1).txt",
            "报告（2026）.md",
            "a,b;c!.md",
            "a\\b.txt",
            "src/@scope/x.ts",
            "my dir/notes, final.md",
        ] {
            let text = format!("@{}", mention_escape(path));
            let mentions = mentions_in(&text);
            assert_eq!(mentions.len(), 1, "{path:?} -> {text:?}: {mentions:?}");
            assert_eq!(mentions[0].path, path, "{text:?}");
        }
    }

    #[test]
    fn test_unrecognised_backslash_stays_a_path_separator() {
        // A `\X` where `X` is not one of the characters the grammar reserves is
        // NOT an escape: on Windows `@C:\Users\me\a.rs` must name the file the
        // operator typed, and on Unix a name carrying a backslash must too.
        // Only whitespace, a terminator, a backslash and `@` are escapable.
        let mentions = mentions_in("@C:\\Users\\me\\a.rs");
        assert_eq!(mentions.len(), 1, "{mentions:?}");
        assert_eq!(mentions[0].path, "C:\\Users\\me\\a.rs");
        // The reserved set still escapes, so the round-trip writer keeps
        // working for a path whose real name has a space or a terminator.
        // `(` is an OPENER, not a terminator, so only the closing `)` is
        // escaped — which is exactly what `mention_escape` emits.
        assert_eq!(mentions_in("@a\\ b.txt")[0].path, "a b.txt");
        assert_eq!(mentions_in("@a(1\\).txt")[0].path, "a(1).txt");
    }

    #[test]
    fn test_bare_at_word_is_a_mention_but_not_path_shaped() {
        // REQ-SHADOW-054-BOUND: `@handle` is a mention whose body can open the
        // completion menu (the operator typed `@` and expects the file
        // universe), while its dotless, separator-free shape still tells the
        // submit face to stay quiet when nothing exists by that name.
        let mentions = mentions_in("@handle");
        assert_eq!(mentions.len(), 1);
        assert!(
            mentions[0].looks_like_a_path(),
            "the completion menu opens for any non-empty mention body"
        );
        assert!(
            !mentions[0].has_path_shape(),
            "a dotless bare word is never path-SHAPED; existence decides"
        );
        assert!(!mentions_in("@README")[0].has_path_shape());
        assert!(mentions_in("@src/a")[0].has_path_shape());
        assert!(mentions_in("@a.rs")[0].has_path_shape());
        assert!(mentions[0].looks_like_a_path() && mentions_in("@src/a")[0].looks_like_a_path());
    }

    #[test]
    fn test_every_typed_prefix_opens_the_file_menu() {
        // The operator types `@`, then letters, and only later a separator.
        // Every prefix must open the menu: gating on `has_path_shape` here made
        // `@sr` show nothing while `@src/` did (the reported defect).
        for text in ["@s", "@sr", "@src", "@RE", "@src/", "@src/m"] {
            let mention = at_mention_at(text, text.len()).expect("a live mention");
            assert!(
                mention.looks_like_a_path(),
                "{text} must open the file menu (shape: {})",
                mention.has_path_shape()
            );
        }
    }

    #[test]
    fn test_cjk_path_mention_spans_whole_path() {
        // A CJK path is a path: nothing in the scanner may treat a non-ASCII
        // char as a boundary.
        let mentions = mentions_in("@文档/设计.md 看看");
        assert_eq!(mentions.len(), 1, "{mentions:?}");
        assert_eq!(mentions[0].path, "文档/设计.md");
    }

    #[test]
    fn test_fullwidth_space_separates_mentions() {
        // IME input produces U+3000; it ends the previous token exactly like an
        // ASCII space, so `甲　@a.rs` is one mention and `@a.rs　@b.rs` is two.
        let text = "甲\u{3000}@a.rs";
        let mentions = mentions_in(text);
        assert_eq!(mentions.len(), 1, "{mentions:?}");
        assert_eq!(mentions[0].start, "甲\u{3000}".len());
        assert_eq!(mentions_in("@a.rs\u{3000}@b.rs").len(), 2);
    }

    #[test]
    fn test_email_like_at_is_not_a_mention() {
        // The `@` must open a word; an address-shaped `a@b.com` never triggers
        // (the pre-142 boundary rule, preserved through the rewrite).
        assert!(mentions_in("mail me at a@b.com").is_empty());
    }

    #[test]
    fn test_mentions_in_empty_line_is_empty() {
        assert!(mentions_in("").is_empty());
        assert!(mentions_in("   ").is_empty());
    }

    #[test]
    fn test_fuzzy_subsequence_scores() {
        // Subsequence matching with word-boundary weighting (contract 142):
        // `dep` hits deploy via three consecutive characters, outranking
        // deep where the p lands one gap later.
        assert_eq!(fuzzy_score("deploy", "deploy"), Some(-35));
        assert!(fuzzy_score("deploy", "dep").is_some());
        assert_eq!(fuzzy_score("deploy", "xyz"), None);
        // `filter_commands` retired (tui TU-10, third-party review
        // 2026-10-07): a zero-consumer parallel ranking face — the cli
        // completion assembles its own menu from `fuzzy_score` directly.
    }

    #[test]
    fn test_score_path_table() {
        // The dsh scoreCandidate table (contract 142): exact name > prefix >
        // substring > full-path > subsequence, directory bonus additive.
        assert_eq!(score_path("main.rs", "main.rs"), 1_000);
        assert_eq!(score_path("main.rs", "main"), 900);
        assert_eq!(score_path("my_main_helper.rs", "main"), 700);
        assert_eq!(score_path("src/lib/main.rs", "lib/main"), 500);
        assert_eq!(score_path("src/", ""), 0, "empty query matches neutrally");
        // A scanned directory entry carries the trailing slash, so its
        // file-name slot is empty and the match lands on the full-path
        // branch plus the dir bonus.
        assert_eq!(score_path("src/", "src"), 525);
        assert_eq!(score_path("src", "src/"), 0, "no path ends before a /");
        assert_eq!(score_path("README.md", "zzz"), 0);
        // The subsequence arm: every char in order, gap decay floored at 0.
        // "readme.md": r at 0, m at 4 → gap 3 → 300 + 97.
        assert_eq!(score_path("README.md", "rm"), 397);
        assert_eq!(
            score_candidate("a.b", false, "ab"),
            Some(399),
            "no gap keeps the full subsequence score"
        );
        // "main.rs": m at 0, r at 5 (gap 4), s at 6 (gap 0) → 300 + 96.
        assert_eq!(
            score_path("main.rs", "MRs"),
            396,
            "case folds before the subsequence walk"
        );
    }

    #[test]
    fn test_directory_kind_rank_and_hidden_gate() {
        // The dsh rankCandidates tie chain: a directory sorts before a file
        // at the same score, and a hidden segment stays invisible to a bare
        // query unless the query itself opts in.
        let ranked = rank_files(&["doc/readme.md".to_owned(), "doc/".to_owned()], "doc");
        assert_eq!(ranked.first().map(String::as_str), Some("doc/"));
        assert!(
            !visible_for_global_query("doc/.hidden.md", "hid"),
            "a hidden segment never matches a bare query"
        );
        assert!(visible_for_global_query("doc/.hidden.md", ".hid"));
        assert!(visible_for_global_query("a/./b.rs", "./b"));
        assert!(visible_for_global_query("doc/ok.md", "ok"));
        for name in EXCLUDED_DIRECTORIES {
            assert!(is_excluded_directory(name));
        }
        assert!(!is_excluded_directory("lib"));
        assert!(!is_excluded_directory("docs"));
    }

    #[test]
    fn test_rank_files_order_and_cap() {
        // Ranking is best-first and capped (contract 142): exact name beats
        // prefix beats substring, and the list never exceeds 20 entries.
        let paths: Vec<String> = [
            "my_main_helper.rs",
            "main.rs.bak",
            "main.rs",
            "docs/main.md",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let ranked = rank_files(&paths, "main");
        // Scores: "main" is the FILE-NAME PREFIX of main.rs / main.rs.bak /
        // docs/main.md alike (900 — exact equality would need a bare
        // `main`), so those three tie on score and kind; the tie then breaks
        // by the shorter path first: "main.rs" (7) < "main.rs.bak" (11) <
        // "docs/main.md" (12). my_main_helper.rs only contains (700).
        assert_eq!(
            ranked,
            vec![
                "main.rs".to_owned(),
                "main.rs.bak".to_owned(),
                "docs/main.md".to_owned(),
                "my_main_helper.rs".to_owned(),
            ]
        );
        let many: Vec<String> = (0..50).map(|i| format!("file{i}.rs")).collect();
        assert_eq!(rank_files(&many, "file").len(), MAX_FILE_CANDIDATES);
    }

    #[test]
    fn test_completion_state_wraps() {
        // The selection cursor wraps in both directions (contract 142 key
        // semantics: Up/Down loop with wraparound).
        let mut state = CompletionState::new(vec![
            CompletionItem {
                label: "/status".to_owned(),
                description: String::new(),
            },
            CompletionItem {
                label: "/help".to_owned(),
                description: String::new(),
            },
        ]);
        state.move_down();
        assert_eq!(state.selected_label(), Some("/help"));
        state.move_down();
        assert_eq!(state.selected_label(), Some("/status"), "wraps to top");
        state.move_up();
        assert_eq!(state.selected_label(), Some("/help"), "wraps to bottom");
        let mut empty = CompletionState::default();
        empty.move_down();
        assert!(empty.is_empty());
    }
    #[test]
    fn path_tokens_cover_dot_tilde_and_plain_slash_paths() {
        assert_eq!(
            path_token_at("open ./sr", 10),
            Some(("./sr".to_owned(), 5, 9))
        );
        assert_eq!(
            path_token_at("cat ../x/", 9),
            Some(("../x/".to_owned(), 4, 9))
        );
        assert_eq!(
            path_token_at("look ~/doc", 10),
            Some(("~/doc".to_owned(), 5, 10))
        );
        assert_eq!(
            path_token_at("/attach src/", 12),
            Some(("src/".to_owned(), 8, 12))
        );
        assert_eq!(
            path_token_at("/model", 6),
            None,
            "slash command is not a path"
        );
        assert_eq!(path_token_at("plain word", 5), None);
    }
}
