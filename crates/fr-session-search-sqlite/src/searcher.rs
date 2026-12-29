//! Ranked reads over the index (dsh `session-search-sqlite/searcher.ts` 1:1).
//!
//! Trigram postings narrow candidates for terms of three or more code points;
//! every candidate is verified against its stored text, and queries made only
//! of shorter terms scan stored text newest first. Candidates are taken newest
//! first, so a query that runs while the index is still being built answers
//! from the recent history the build already holds.

use std::collections::{HashMap, HashSet};

use fr_wire::session_search::{
    SessionSearchError, SessionSearchErrorCode, SessionSearchField, SessionSearchMatch,
    SessionSearchNumberRange, SessionSearchSessionHit,
};
use rusqlite::Connection;
use rusqlite::types::Value as SqlValue;

use crate::matcher::{CompiledQuery, build_excerpt, match_score, match_text};
use crate::query_plan::{
    CompiledSessionPredicate, ResolvedSessionSearchQuery, ResolvedWithinSearchQuery,
};
use crate::sql;
use crate::text::{StoredText, TextFolder, decode_stored_text};
use crate::writer::{field_code, field_of_code, stored_from_sql};

/// Relative weight of each field; a match's score is multiplied by its
/// field's weight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchWeights {
    /// Weight of title matches.
    pub title: f64,
    /// Weight of text the user sent.
    pub prompt: f64,
    /// Weight of assistant response text.
    pub response: f64,
    /// Weight of assistant reasoning.
    pub thinking: f64,
    /// Weight of tool names and arguments.
    pub tool_call: f64,
    /// Weight of tool result text.
    pub tool_result: f64,
}

impl Default for SearchWeights {
    fn default() -> Self {
        Self {
            title: 4.0,
            prompt: 3.0,
            response: 2.0,
            thinking: 1.0,
            tool_call: 1.5,
            tool_result: 0.5,
        }
    }
}

impl SearchWeights {
    /// The weight of one field code.
    #[must_use]
    pub const fn by_code(&self, code: i64) -> f64 {
        match code {
            0 => self.title,
            1 => self.prompt,
            2 => self.response,
            3 => self.thinking,
            4 => self.tool_call,
            _ => self.tool_result,
        }
    }
}

/// Read-side tuning shared by both search shapes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearcherConfig {
    /// Relative field weights.
    pub weights: SearchWeights,
    /// Excerpt length in Unicode code points.
    pub snippet_chars: usize,
    /// Newest candidate texts one cross-session search verifies and ranks
    /// together in its first pass.
    pub candidate_limit: usize,
    /// Candidate texts one cross-session search verifies at most.
    pub candidate_depth: usize,
    /// Texts one window of a short-query scan verifies before its new
    /// sessions are sent.
    pub candidate_window: usize,
}

/// Immutable header facts of one indexed session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    /// Local session key.
    pub session_key: i64,
    /// Public session id.
    pub session_id: String,
    /// Canonical working directory.
    pub cwd: Option<String>,
    /// Creation timestamp in epoch milliseconds.
    pub created_at: i64,
    /// Direct parent session id.
    pub parent_session: Option<String>,
}

/// One joined session/doc row tuple read by the title and verify queries.
type SessionRowTuple = (
    i64,
    String,
    Option<String>,
    i64,
    Option<String>,
    i64,
    i64,
    i64,
    i64,
    SqlValue,
);

/// One scored match row.
#[derive(Debug, Clone)]
struct MatchRow {
    session: SessionRow,
    doc_id: i64,
    seq: i64,
    time: i64,
    field: i64,
    score: f64,
}

/// Matching texts of one session gathered during a cross-session search.
struct SessionMatches {
    session: SessionRow,
    best: MatchRow,
    content: Option<MatchRow>,
}

fn better(left: &MatchRow, right: &MatchRow) -> bool {
    left.score > right.score
        || (left.score.total_cmp(&right.score) == std::cmp::Ordering::Equal
            && left.time > right.time)
}

fn rank(left: &SessionMatches, right: &SessionMatches) -> std::cmp::Ordering {
    right
        .best
        .score
        .partial_cmp(&left.best.score)
        .unwrap_or(std::cmp::Ordering::Equal)
        .then_with(|| right.best.time.cmp(&left.best.time))
        .then_with(|| left.session.session_key.cmp(&right.session.session_key))
}

fn index_error(error: impl std::fmt::Display) -> SessionSearchError {
    SessionSearchError::new(
        SessionSearchErrorCode::IndexFailed,
        format!("session search index read failed: {error}"),
    )
}

/// Position of the next unscanned text in newest-first order.
#[derive(Debug, Clone, Copy)]
struct RecencyCursor {
    time: i64,
    doc_id: i64,
}

/// Above every stored text, where a newest-first scan starts.
const BELOW_EVERYTHING: RecencyCursor = RecencyCursor {
    time: i64::MAX,
    doc_id: i64::MAX,
};

/// The postings table and expression that narrow candidates for a query.
struct Postings<'a> {
    table: &'static str,
    expression: &'a str,
}

fn postings_query(query: &CompiledQuery) -> Option<Postings<'_>> {
    if let Some(trigrams) = &query.trigrams {
        return Some(Postings {
            table: "docs_fts",
            expression: trigrams,
        });
    }
    query.cjk.as_deref().map(|cjk| Postings {
        table: "cjk_fts",
        expression: cjk,
    })
}

fn range_clauses(
    column: &str,
    range: Option<SessionSearchNumberRange>,
    params: &mut Vec<SqlValue>,
) -> Vec<String> {
    let mut clauses = Vec::new();
    if let Some(range) = range {
        if let Some(from) = range.from {
            clauses.push(format!("{column} >= ?"));
            params.push(SqlValue::Integer(i64::try_from(from).unwrap_or(i64::MAX)));
        }
        if let Some(to) = range.to {
            clauses.push(format!("{column} <= ?"));
            params.push(SqlValue::Integer(i64::try_from(to).unwrap_or(i64::MAX)));
        }
    }
    clauses
}

fn where_clauses(clauses: &[String]) -> String {
    clauses.iter().fold(String::new(), |mut acc, clause| {
        acc.push_str(" AND ");
        acc.push_str(clause);
        acc
    })
}

/// Executes ranked reads; owns no transaction and never writes.
pub struct SessionSearcher<'a> {
    conn: &'a Connection,
    config: &'a SearcherConfig,
    folder: &'a TextFolder,
}

impl std::fmt::Debug for SessionSearcher<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSearcher")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<'a> SessionSearcher<'a> {
    /// Builds a searcher over one open connection.
    #[must_use]
    pub const fn new(
        conn: &'a Connection,
        config: &'a SearcherConfig,
        folder: &'a TextFolder,
    ) -> Self {
        Self {
            conn,
            config,
            folder,
        }
    }

    /// Scores one stored text against the query and field weight.
    fn score(&self, stored: &StoredText, field: i64, query: &CompiledQuery) -> Option<f64> {
        let text = decode_stored_text(stored);
        let matched = match_text(&text, &query.terms, self.folder)?;
        Some(match_score(&matched) * self.config.weights.by_code(field))
    }

    /// Searches across sessions, returning ranked batches and whether more
    /// sessions match beyond the limit (dsh `SessionSearcher.sessions`).
    ///
    /// # Errors
    ///
    /// The index read failure.
    pub fn sessions(
        &self,
        spec: &ResolvedSessionSearchQuery,
        query: &CompiledQuery,
        predicate: &CompiledSessionPredicate,
        prefer_content: bool,
    ) -> Result<(Vec<Vec<SessionSearchSessionHit>>, bool), SessionSearchError> {
        let mut found: HashMap<i64, SessionMatches> = HashMap::new();
        if spec.search_title {
            for row in self.title_matches(spec, predicate, query)? {
                collect(&mut found, row, false);
            }
        }
        if spec.event_fields.is_empty() {
            return self.ranked(found, query, spec.limit);
        }
        if let Some(postings) = postings_query(query) {
            let statement = sql::POSTINGS.replace("{{table}}", postings.table);
            let mut prepared = self.conn.prepare(&statement).map_err(index_error)?;
            let candidates = prepared
                .query_map(
                    rusqlite::params![
                        postings.expression,
                        i64::try_from(self.config.candidate_depth).unwrap_or(i64::MAX)
                    ],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(index_error)?;
            let mut batch: Vec<i64> = Vec::new();
            let mut batches: Vec<Vec<SessionSearchSessionHit>> = Vec::new();
            for candidate in candidates {
                batch.push(candidate.map_err(index_error)?);
                if batch.len() < self.config.candidate_limit {
                    continue;
                }
                for row in self.verify(spec, predicate, &batch, query)? {
                    collect(&mut found, row, prefer_content);
                }
                batch.clear();
                if found.len() as u64 > spec.limit {
                    break;
                }
            }
            if !batch.is_empty() {
                for row in self.verify(spec, predicate, &batch, query)? {
                    collect(&mut found, row, prefer_content);
                }
            }
            let (ranked_batches, has_more) = self.ranked(found, query, spec.limit)?;
            batches.extend(ranked_batches);
            return Ok((batches, has_more));
        }
        // Short terms outside CJK have no postings: scan stored text newest
        // first and send each window's new sessions.
        let mut below = BELOW_EVERYTHING;
        let mut emitted: HashSet<i64> = HashSet::new();
        let mut batches: Vec<Vec<SessionSearchSessionHit>> = Vec::new();
        let mut scanned = 0usize;
        while scanned < self.config.candidate_depth {
            let size = self
                .config
                .candidate_window
                .min(self.config.candidate_depth - scanned);
            let window = self.scanned_matches(spec, predicate, below, size, query)?;
            below = window.below;
            for row in window.rows {
                if !emitted.contains(&row.session.session_key) {
                    collect(&mut found, row, prefer_content);
                }
            }
            let mut fresh: Vec<SessionMatches> = found.drain().map(|(_, entry)| entry).collect();
            fresh.sort_by(rank);
            let remaining = usize::try_from(spec.limit.saturating_sub(emitted.len() as u64))
                .unwrap_or(usize::MAX);
            let batch: Vec<SessionMatches> = fresh.iter().take(remaining).cloned().collect();
            for entry in &batch {
                emitted.insert(entry.session.session_key);
            }
            if !batch.is_empty() {
                let mut hits = Vec::with_capacity(batch.len());
                for entry in &batch {
                    hits.push(self.hit(entry, query)?);
                }
                batches.push(hits);
            }
            if fresh.len() > batch.len() {
                return Ok((batches, true));
            }
            if window.exhausted {
                return Ok((batches, false));
            }
            scanned += size;
        }
        Ok((batches, false))
    }

    /// Reads the header facts of one indexed session.
    ///
    /// # Errors
    ///
    /// The index read failure.
    pub fn session(&self, session_id: &str) -> Result<Option<SessionRow>, SessionSearchError> {
        let mut statement = self.conn.prepare(sql::HEADER).map_err(index_error)?;
        let row = statement
            .query_row([session_id], |row| {
                Ok(SessionRow {
                    session_key: row.get(0)?,
                    session_id: row.get(1)?,
                    cwd: row.get(2)?,
                    created_at: row.get(3)?,
                    parent_session: row.get(4)?,
                })
            })
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(index_error(other)),
            })?;
        Ok(row)
    }

    /// Ranks matches inside one session (dsh `SessionSearcher.withinSession`).
    ///
    /// # Errors
    ///
    /// The index read failure.
    pub fn within_session(
        &self,
        spec: &ResolvedWithinSearchQuery,
        query: &CompiledQuery,
        session_key: i64,
    ) -> Result<Vec<SessionSearchMatch>, SessionSearchError> {
        let mut fields: Vec<i64> = Vec::new();
        if spec.search_title {
            fields.push(field_code(SessionSearchField::Title));
        }
        fields.extend(spec.event_fields.iter().map(|field| field_code(*field)));
        let fields_json = serde_json::to_string(&fields).unwrap_or_else(|_| "[]".to_owned());
        let mut params: Vec<SqlValue> =
            vec![SqlValue::Integer(session_key), SqlValue::Text(fields_json)];
        let mut clauses = range_clauses("d.seq", spec.seq, &mut params);
        clauses.extend(range_clauses("d.time", spec.time, &mut params));
        if let Some(postings) = postings_query(query) {
            clauses.push(
                sql::WITHIN_POSTINGS
                    .replace("{{table}}", postings.table)
                    .trim()
                    .to_owned(),
            );
            params.push(SqlValue::Text(postings.expression.to_owned()));
        }
        let statement = sql::WITHIN.replace("/*ranges*/", &where_clauses(&clauses));
        let mut prepared = self.conn.prepare(&statement).map_err(index_error)?;
        let rows: Vec<(i64, i64, i64, i64, SqlValue)> = prepared
            .query_map(rusqlite::params_from_iter(params), |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(index_error)?
            .collect::<Result<_, _>>()
            .map_err(index_error)?;
        let mut ranked_rows: Vec<(f64, i64, i64, i64, i64, String)> = Vec::new();
        for (doc_id, seq, time, field, stored) in rows {
            let stored = stored_from_sql(stored);
            let Some(score) = self.score(&stored, field, query) else {
                continue;
            };
            ranked_rows.push((score, seq, time, field, doc_id, decode_stored_text(&stored)));
        }
        ranked_rows.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.1.cmp(&right.1))
        });
        let limit = usize::try_from(spec.limit).unwrap_or(usize::MAX);
        let mut hits = Vec::new();
        for (_, seq, time, field, _, text) in ranked_rows.into_iter().take(limit + 1) {
            let (snippet, highlights) =
                build_excerpt(&text, &query.terms, self.config.snippet_chars, self.folder);
            hits.push(SessionSearchMatch {
                field: field_of_code(field)?,
                seq: Some(u64::try_from(seq).unwrap_or(0)),
                time,
                snippet,
                highlights,
            });
        }
        Ok(hits)
    }

    fn title_matches(
        &self,
        spec: &ResolvedSessionSearchQuery,
        predicate: &CompiledSessionPredicate,
        query: &CompiledQuery,
    ) -> Result<Vec<MatchRow>, SessionSearchError> {
        let mut params: Vec<SqlValue> = predicate.params.clone();
        let mut clauses = range_clauses("d.time", spec.event_time, &mut params);
        clauses.extend(range_clauses("d.seq", spec.event_seq, &mut params));
        let statement = sql::TITLES
            .replace("/*ranges*/", &where_clauses(&clauses))
            .replace("/*sessions*/", &predicate.sql);
        let mut prepared = self.conn.prepare(&statement).map_err(index_error)?;
        let rows: Vec<SessionRowTuple> = prepared
            .query_map(rusqlite::params_from_iter(params), |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                ))
            })
            .map_err(index_error)?
            .collect::<Result<_, _>>()
            .map_err(index_error)?;
        let mut matches = Vec::new();
        for (
            session_key,
            session_id,
            cwd,
            created_at,
            parent_session,
            doc_id,
            seq,
            time,
            field,
            stored,
        ) in rows
        {
            let stored = stored_from_sql(stored);
            let Some(score) = self.score(&stored, field, query) else {
                continue;
            };
            matches.push(MatchRow {
                session: SessionRow {
                    session_key,
                    session_id,
                    cwd,
                    created_at,
                    parent_session,
                },
                doc_id,
                seq,
                time,
                field,
                score,
            });
        }
        Ok(matches)
    }

    fn verify(
        &self,
        spec: &ResolvedSessionSearchQuery,
        predicate: &CompiledSessionPredicate,
        doc_ids: &[i64],
        query: &CompiledQuery,
    ) -> Result<Vec<MatchRow>, SessionSearchError> {
        let doc_ids_json = serde_json::to_string(doc_ids).unwrap_or_else(|_| "[]".to_owned());
        let fields_json = serde_json::to_string(
            &spec
                .event_fields
                .iter()
                .map(|field| field_code(*field))
                .collect::<Vec<_>>(),
        )
        .unwrap_or_else(|_| "[]".to_owned());
        let mut params: Vec<SqlValue> =
            vec![SqlValue::Text(doc_ids_json), SqlValue::Text(fields_json)];
        let mut clauses = range_clauses("d.time", spec.event_time, &mut params);
        clauses.extend(range_clauses("d.seq", spec.event_seq, &mut params));
        params.extend(predicate.params.iter().cloned());
        let statement = sql::VERIFY
            .replace("/*ranges*/", &where_clauses(&clauses))
            .replace("/*sessions*/", &predicate.sql);
        let mut prepared = self.conn.prepare(&statement).map_err(index_error)?;
        let rows: Vec<SessionRowTuple> = prepared
            .query_map(rusqlite::params_from_iter(params), |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                ))
            })
            .map_err(index_error)?
            .collect::<Result<_, _>>()
            .map_err(index_error)?;
        let mut matches = Vec::new();
        for (
            session_key,
            session_id,
            cwd,
            created_at,
            parent_session,
            doc_id,
            seq,
            time,
            field,
            stored,
        ) in rows
        {
            let stored = stored_from_sql(stored);
            let Some(score) = self.score(&stored, field, query) else {
                continue;
            };
            matches.push(MatchRow {
                session: SessionRow {
                    session_key,
                    session_id,
                    cwd,
                    created_at,
                    parent_session,
                },
                doc_id,
                seq,
                time,
                field,
                score,
            });
        }
        Ok(matches)
    }

    fn scanned_matches(
        &self,
        spec: &ResolvedSessionSearchQuery,
        predicate: &CompiledSessionPredicate,
        below: RecencyCursor,
        size: usize,
        query: &CompiledQuery,
    ) -> Result<ScannedWindow, SessionSearchError> {
        let mut statement = self.conn.prepare(sql::RECENT).map_err(index_error)?;
        let window: Vec<(i64, i64)> = statement
            .query_map(
                rusqlite::params![
                    below.time,
                    below.doc_id,
                    i64::try_from(size).unwrap_or(i64::MAX)
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(index_error)?
            .collect::<Result<_, _>>()
            .map_err(index_error)?;
        let last = window.last().copied();
        let rows = if last.is_some() {
            let doc_ids: Vec<i64> = window.iter().map(|(doc_id, _)| *doc_id).collect();
            self.verify(spec, predicate, &doc_ids, query)?
        } else {
            Vec::new()
        };
        Ok(ScannedWindow {
            rows,
            exhausted: window.len() < size,
            below: last.map_or(below, |(doc_id, time)| RecencyCursor { time, doc_id }),
        })
    }

    fn ranked(
        &self,
        found: HashMap<i64, SessionMatches>,
        query: &CompiledQuery,
        limit: u64,
    ) -> Result<(Vec<Vec<SessionSearchSessionHit>>, bool), SessionSearchError> {
        let mut ranked: Vec<SessionMatches> = found.into_values().collect();
        ranked.sort_by(rank);
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let has_more = ranked.len() > limit;
        if ranked.is_empty() {
            return Ok((Vec::new(), has_more));
        }
        let mut hits = Vec::new();
        for entry in ranked.iter().take(limit) {
            hits.push(self.hit(entry, query)?);
        }
        Ok((vec![hits], has_more))
    }

    fn hit(
        &self,
        entry: &SessionMatches,
        query: &CompiledQuery,
    ) -> Result<SessionSearchSessionHit, SessionSearchError> {
        let best = if entry.best.field == 0 {
            entry.content.as_ref().unwrap_or(&entry.best)
        } else {
            &entry.best
        };
        let mut statement = self.conn.prepare(sql::EXCERPT).map_err(index_error)?;
        let texts: Vec<SqlValue> = statement
            .query_map(
                rusqlite::params![best.doc_id, entry.session.session_key],
                |row| row.get(1),
            )
            .map_err(index_error)?
            .collect::<Result<_, _>>()
            .map_err(index_error)?;
        let decoded: Vec<String> = texts
            .into_iter()
            .map(|value| decode_stored_text(&stored_from_sql(value)))
            .collect();
        let best_text = decoded.first().cloned().unwrap_or_default();
        let title = decoded.get(1).cloned();
        let (snippet, highlights) = build_excerpt(
            &best_text,
            &query.terms,
            self.config.snippet_chars,
            self.folder,
        );
        Ok(SessionSearchSessionHit {
            session_id: entry.session.session_id.clone(),
            title,
            cwd: entry.session.cwd.clone(),
            created_at: entry.session.created_at,
            parent_session: entry.session.parent_session.clone(),
            r#match: SessionSearchMatch {
                field: field_of_code(best.field)?,
                seq: Some(u64::try_from(best.seq).unwrap_or(0)),
                time: best.time,
                snippet,
                highlights,
            },
        })
    }
}

/// One short-query scan window's result.
struct ScannedWindow {
    rows: Vec<MatchRow>,
    exhausted: bool,
    below: RecencyCursor,
}

impl Clone for SessionMatches {
    fn clone(&self) -> Self {
        Self {
            session: self.session.clone(),
            best: self.best.clone(),
            content: self.content.clone(),
        }
    }
}

fn collect(found: &mut HashMap<i64, SessionMatches>, row: MatchRow, content: bool) {
    let key = row.session.session_key;
    match found.get_mut(&key) {
        None => {
            found.insert(
                key,
                SessionMatches {
                    session: row.session.clone(),
                    best: row,
                    content: None,
                },
            );
        }
        Some(entry) => {
            let is_title_best = entry.best.field == 0;
            if better(&row, &entry.best) {
                entry.best = row.clone();
            }
            if content
                && is_title_best
                && entry
                    .content
                    .as_ref()
                    .is_none_or(|current| better(&row, current))
            {
                entry.content = Some(row);
            }
        }
    }
}
