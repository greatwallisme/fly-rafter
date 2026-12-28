//! Derived tables: narrow, rebuildable tables of facts read out of events,
//! keyed by the event they describe (dsh `derive.ts` + `derivations.ts`).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};
use serde_json::Value as JsonValue;

use super::row::{EventRow, RowData, decode_row};
use super::sql;

/// One derived value stored in a column.
pub type DerivedValue = Value;

/// The envelope members a derivation reads.
#[derive(Debug, Clone)]
pub struct DerivedEvent {
    /// Any stored event type.
    pub type_name: String,
    /// The event's Session sequence.
    pub seq: u64,
    /// Unix milliseconds.
    pub time: i64,
    /// Untrusted stored `data` JSON.
    pub data: JsonValue,
    /// Source event sequences, when stored.
    pub source_event_seqs: Option<Vec<u64>>,
    /// Surface operation text, when stored.
    pub surface_op: Option<String>,
}

/// One derived table and the events it is read from.
#[derive(Debug)]
pub struct Derivation {
    /// Table name, lowercase snake case.
    pub name: &'static str,
    /// Changes whenever the table's shape or derivation changes.
    pub version: i64,
    /// Event types this derivation reads.
    pub types: &'static [&'static str],
    /// Column names mapped to their SQLite type and constraints.
    pub columns: &'static [(&'static str, &'static str)],
    /// Secondary indexes, each a list of this table's columns.
    pub indexes: &'static [&'static [&'static str]],
    /// Further views by name, each a `SELECT` over this table.
    pub views: &'static [(&'static str, &'static str)],
    /// Reads one row out of an event.
    pub derive: fn(&DerivedEvent) -> Option<Vec<DerivedValue>>,
}

/// The built-in derivations, in the order their views depend on each other.
pub const BUILTIN_DERIVATIONS: &[Derivation] = &[
    Derivation {
        name: "llm_calls",
        version: 1,
        types: &["assistant/message", "compaction/summary"],
        columns: &[
            ("time", "INTEGER NOT NULL"),
            ("provider", "TEXT NOT NULL"),
            ("model", "TEXT NOT NULL"),
            ("turn", "INTEGER"),
            ("step", "INTEGER"),
            ("input_tokens", "INTEGER NOT NULL"),
            ("output_tokens", "INTEGER NOT NULL"),
            ("cache_read_tokens", "INTEGER"),
            ("cache_write_tokens", "INTEGER"),
            ("reasoning_tokens", "INTEGER"),
        ],
        indexes: &[],
        views: &[],
        derive: derive_llm_call,
    },
    Derivation {
        name: "tool_calls",
        version: 1,
        types: &["tool/call"],
        columns: &[
            ("time", "INTEGER NOT NULL"),
            ("tool", "TEXT NOT NULL"),
            ("turn", "INTEGER NOT NULL"),
            ("step", "INTEGER NOT NULL"),
        ],
        indexes: &[],
        views: &[],
        derive: derive_tool_call,
    },
    Derivation {
        name: "tool_results",
        version: 1,
        types: &["tool/result"],
        columns: &[
            ("time", "INTEGER NOT NULL"),
            ("call_seq", "INTEGER"),
            ("is_error", "INTEGER NOT NULL"),
            ("error_code", "TEXT"),
        ],
        indexes: &[&["segment_id", "call_seq"]],
        views: &[("session_tools", sql::SQL_DERIVED_SESSION_TOOLS)],
        derive: derive_tool_result,
    },
    Derivation {
        name: "compactions",
        version: 1,
        types: &["compaction/prune", "compaction/summary"],
        columns: &[
            ("time", "INTEGER NOT NULL"),
            ("kind", "TEXT NOT NULL"),
            ("shadowed_tokens", "INTEGER NOT NULL"),
            ("shadowed_start", "INTEGER NOT NULL"),
            ("shadowed_end", "INTEGER NOT NULL"),
        ],
        indexes: &[],
        views: &[],
        derive: derive_compaction,
    },
];

fn int_field(value: &JsonValue, key: &str) -> Option<i64> {
    value.get(key).and_then(JsonValue::as_i64)
}

fn str_field<'a>(value: &'a JsonValue, key: &str) -> Option<&'a str> {
    value.get(key).and_then(JsonValue::as_str)
}

fn usage_tokens(usage: &JsonValue) -> Option<Vec<DerivedValue>> {
    let input = int_field(usage, "inputTokens")?;
    let output = int_field(usage, "outputTokens")?;
    let optional = |key: &str| {
        usage
            .get(key)
            .and_then(JsonValue::as_i64)
            .map_or(Value::Null, Value::Integer)
    };
    Some(vec![
        Value::Integer(input),
        Value::Integer(output),
        optional("cacheReadTokens"),
        optional("cacheWriteTokens"),
        optional("reasoningTokens"),
    ])
}

fn derive_llm_call(event: &DerivedEvent) -> Option<Vec<DerivedValue>> {
    if event.type_name == "compaction/summary" {
        let provider = str_field(&event.data, "provider")?;
        let model = str_field(&event.data, "model")?;
        let usage = event.data.get("usage")?;
        let mut values = vec![
            Value::Integer(event.time),
            Value::Text(provider.to_owned()),
            Value::Text(model.to_owned()),
            Value::Null,
            Value::Null,
        ];
        values.extend(usage_tokens(usage)?);
        return Some(values);
    }
    let turn = int_field(&event.data, "turn")?;
    let step = int_field(&event.data, "step")?;
    let usage = event.data.get("usage")?;
    let source = event.data.get("message")?.get("source")?;
    let provider = str_field(source, "provider")?;
    let model = str_field(source, "model")?;
    let mut values = vec![
        Value::Integer(event.time),
        Value::Text(provider.to_owned()),
        Value::Text(model.to_owned()),
        Value::Integer(turn),
        Value::Integer(step),
    ];
    values.extend(usage_tokens(usage)?);
    Some(values)
}

fn derive_tool_call(event: &DerivedEvent) -> Option<Vec<DerivedValue>> {
    let turn = int_field(&event.data, "turn")?;
    let step = int_field(&event.data, "step")?;
    let name = str_field(&event.data, "name")?;
    Some(vec![
        Value::Integer(event.time),
        Value::Text(name.to_owned()),
        Value::Integer(turn),
        Value::Integer(step),
    ])
}

fn derive_tool_result(event: &DerivedEvent) -> Option<Vec<DerivedValue>> {
    let message = event.data.get("message")?;
    let is_error = message
        .get("isError")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let error_code = event
        .data
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(JsonValue::as_str)
        .map_or(Value::Null, |code| Value::Text(code.to_owned()));
    let call_seq = if event.surface_op.as_deref() == Some("append") {
        event
            .source_event_seqs
            .as_ref()
            .and_then(|seqs| seqs.first())
            .map_or(Value::Null, |seq| {
                Value::Integer(i64::try_from(*seq).unwrap_or(i64::MAX))
            })
    } else {
        Value::Null
    };
    Some(vec![
        Value::Integer(event.time),
        call_seq,
        Value::Integer(i64::from(is_error)),
        error_code,
    ])
}

fn derive_compaction(event: &DerivedEvent) -> Option<Vec<DerivedValue>> {
    let tokens = int_field(&event.data, "shadowedTokenCount")?;
    let range = event.data.get("shadowedRange")?;
    let start = int_field(range, "start")?;
    let end = int_field(range, "end")?;
    let kind = if event.type_name == "compaction/prune" {
        "prune"
    } else {
        "summary"
    };
    Some(vec![
        Value::Integer(event.time),
        Value::Text(kind.to_owned()),
        Value::Integer(tokens),
        Value::Integer(start),
        Value::Integer(end),
    ])
}

/// One failure that left derived tables without a row, or stopped their
/// rebuild (dsh `DerivationFailure`).
#[derive(Debug, Clone)]
pub enum DerivationFailure {
    /// A derivation refused the row of one event.
    Row {
        /// The derivation name.
        derivation: &'static str,
        /// The event sequence.
        seq: u64,
        /// The Segment holding the event, when known.
        segment: Option<i64>,
        /// The refusal text.
        error: String,
    },
    /// A rebuild could not decode one stored event.
    Event {
        /// The event row identity.
        event_no: i64,
        /// The refusal text.
        error: String,
    },
    /// A rebuild stopped.
    Rebuild {
        /// The refusal text.
        error: String,
    },
}

impl DerivationFailure {
    /// The dsh log wording for this failure.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Row {
                derivation,
                seq,
                segment,
                error,
            } => {
                let segment =
                    segment.map_or_else(String::new, |segment| format!(" in Segment {segment}"));
                format!(
                    "Derived table {derivation} skipped the row of event {seq}{segment}; \
its later skipped rows are not logged until restart: {error}"
                )
            }
            Self::Event { event_no, error } => format!(
                "Derived tables passed over stored event {event_no}, which cannot be decoded; \
later undecodable events are not logged until restart: {error}"
            ),
            Self::Rebuild { error } => {
                format!("Derived tables stopped rebuilding and resume at the next start: {error}")
            }
        }
    }
}

/// The derived tables of one store: schema installation, row derivation, and
/// rebuilding from events.
pub struct DerivedTables {
    by_type: HashMap<&'static str, Vec<&'static Derivation>>,
    reported: HashSet<String>,
    report: Arc<dyn Fn(String) + Send + Sync>,
}

impl std::fmt::Debug for DerivedTables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DerivedTables")
            .field("types", &self.by_type.len())
            .finish_non_exhaustive()
    }
}

impl DerivedTables {
    /// Builds the derived-table registry over the built-in derivations.
    #[must_use]
    pub fn new(report: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        let mut by_type: HashMap<&'static str, Vec<&'static Derivation>> = HashMap::new();
        for derivation in BUILTIN_DERIVATIONS {
            for type_name in derivation.types {
                by_type.entry(type_name).or_default().push(derivation);
            }
        }
        Self {
            by_type,
            reported: HashSet::new(),
            report,
        }
    }

    fn fail(&mut self, failure: &DerivationFailure) {
        let key = match &failure {
            DerivationFailure::Row { derivation, .. } => format!("row {derivation}"),
            DerivationFailure::Event { .. } => "event".to_owned(),
            DerivationFailure::Rebuild { .. } => "rebuild".to_owned(),
        };
        if self.reported.insert(key) {
            (self.report)(failure.describe());
        }
    }

    /// Creates every missing table, view and index, schedules a rebuild for
    /// each table that is missing or whose stored version differs, and marks
    /// each stored table without a derivation here as behind.
    ///
    /// # Errors
    ///
    /// Returns the SQL failure.
    pub fn install(&mut self, conn: &Connection, populated: bool) -> Result<(), rusqlite::Error> {
        conn.execute_batch(sql::SQL_DERIVED_CREATE_REGISTRY)?;
        let names: Vec<&str> = BUILTIN_DERIVATIONS.iter().map(|d| d.name).collect();
        let names_json = serde_json::to_string(&names).unwrap_or_else(|_| "[]".to_owned());
        conn.execute(sql::SQL_DERIVED_MARK_UNMAINTAINED_BEHIND, [&names_json])?;
        let mut stored: HashMap<String, i64> = HashMap::new();
        {
            let mut statement = conn.prepare(sql::SQL_DERIVED_REGISTERED_VERSIONS)?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (name, version) = row?;
                stored.insert(name, version);
            }
        }
        let mut present: HashSet<String> = HashSet::new();
        {
            let mut statement = conn.prepare(sql::SQL_STORE_OBJECT_NAMES)?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                present.insert(row?);
            }
        }
        let stale: Vec<&Derivation> = BUILTIN_DERIVATIONS
            .iter()
            .filter(|derivation| {
                stored.get(derivation.name) != Some(&derivation.version)
                    || !objects(derivation)
                        .iter()
                        .all(|name| present.contains(name))
            })
            .collect();
        for derivation in stale.iter().rev() {
            for (view, _) in derivation.views.iter().rev() {
                conn.execute_batch(&format!("DROP VIEW IF EXISTS {view}"))?;
            }
            conn.execute_batch(&format!("DROP VIEW IF EXISTS session_{}", derivation.name))?;
            for index in derivation.indexes {
                conn.execute_batch(&format!(
                    "DROP INDEX IF EXISTS {}",
                    index_name(derivation, index)
                ))?;
            }
            conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", derivation.name))?;
        }
        for derivation in &stale {
            let mut script = format!(
                "CREATE TABLE {} (segment_id INTEGER NOT NULL, seq INTEGER NOT NULL, ",
                derivation.name
            );
            for (column, column_type) in derivation.columns {
                let _ = write!(script, "{column} {column_type}, ");
            }
            script.push_str("PRIMARY KEY(segment_id, seq)) STRICT, WITHOUT ROWID; ");
            for index in derivation.indexes {
                let columns = index.join(", ");
                let _ = write!(
                    script,
                    "CREATE INDEX {} ON {}({columns}); ",
                    index_name(derivation, index),
                    derivation.name
                );
            }
            let _ = write!(
                script,
                "CREATE VIEW session_{} AS SELECT p.session_id, d.* FROM session_segments p \
JOIN {} d ON d.segment_id = p.segment_id AND d.seq < p.end_seq; ",
                derivation.name, derivation.name
            );
            for (view, select) in derivation.views {
                let _ = write!(script, "CREATE VIEW {view} AS {select}; ");
            }
            conn.execute_batch(&script)?;
            let cursor: Option<i64> = populated.then_some(0);
            conn.execute(
                sql::SQL_DERIVED_RECORD_DERIVATION,
                rusqlite::params![derivation.name, derivation.version, cursor],
            )?;
        }
        let has_statistics: bool = conn
            .query_row(sql::SQL_STORE_HAS_STATISTICS, [], |_| Ok(true))
            .unwrap_or(false);
        if !has_statistics {
            conn.execute_batch(sql::SQL_STORE_ANALYZE)?;
        }
        Ok(())
    }

    /// Derives the rows of one event.
    pub fn rows(
        &mut self,
        event: &DerivedEvent,
        wanted: impl Fn(&Derivation) -> bool,
    ) -> Vec<(&'static str, Vec<DerivedValue>)> {
        let derivations = self.by_type.get(event.type_name.as_str()).cloned();
        let mut rows = Vec::new();
        for derivation in derivations.unwrap_or_default() {
            if !wanted(derivation) {
                continue;
            }
            if let Some(values) = (derivation.derive)(event) {
                rows.push((derivation.name, values));
            }
        }
        rows
    }

    /// Stores derived rows beside their event, replacing a row a rebuild
    /// already wrote.
    ///
    /// # Errors
    ///
    /// Returns a transaction-ending SQL failure; a refused row is reported
    /// and skipped.
    pub fn insert(
        &mut self,
        conn: &Connection,
        segment: i64,
        seq: u64,
        rows: &[(&'static str, Vec<DerivedValue>)],
    ) -> Result<(), rusqlite::Error> {
        for (name, values) in rows {
            let placeholders = vec!["?"; values.len() + 2].join(", ");
            let sql = format!("INSERT OR REPLACE INTO {name} VALUES ({placeholders})");
            let mut bound: Vec<Value> = Vec::with_capacity(values.len() + 2);
            bound.push(Value::Integer(segment));
            bound.push(Value::Integer(i64::try_from(seq).unwrap_or(i64::MAX)));
            bound.extend(values.iter().cloned());
            if let Err(error) = conn.execute(&sql, params_from_iter(bound.iter())) {
                if conn.is_autocommit() {
                    return Err(error);
                }
                self.fail(&DerivationFailure::Row {
                    derivation: name,
                    seq,
                    segment: Some(segment),
                    error: error.to_string(),
                });
            }
        }
        Ok(())
    }

    /// Derives one bounded run of stored events for the tables that are
    /// behind, inside the caller's write transaction.
    ///
    /// # Errors
    ///
    /// Returns the SQL failure.
    pub fn rebuild(&mut self, conn: &Connection) -> Result<bool, rusqlite::Error> {
        let mut behind: Vec<(&'static Derivation, i64)> = Vec::new();
        {
            let mut statement = conn.prepare(sql::SQL_DERIVED_TABLES_BEHIND)?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (name, cursor) = row?;
                if let Some(derivation) = BUILTIN_DERIVATIONS
                    .iter()
                    .find(|candidate| candidate.name == name)
                {
                    behind.push((derivation, cursor));
                }
            }
        }
        if behind.is_empty() {
            return Ok(false);
        }
        let min_cursor = behind.iter().map(|(_, cursor)| *cursor).min().unwrap_or(0);
        let types: Vec<&str> = self.by_type.keys().copied().collect();
        let types_json = serde_json::to_string(&types).unwrap_or_else(|_| "[]".to_owned());
        let stored = load_events_after(conn, min_cursor, &types_json)?;
        let mut scanned = 0_i64;
        for (event_no, segment_id, row) in &stored {
            scanned = *event_no;
            let event = match derived_event_from_row(row) {
                Ok(event) => event,
                Err(error) => {
                    self.fail(&DerivationFailure::Event {
                        event_no: *event_no,
                        error,
                    });
                    continue;
                }
            };
            let due: Vec<&Derivation> = behind
                .iter()
                .filter(|(derivation, cursor)| {
                    *cursor < *event_no && derivation.types.contains(&event.type_name.as_str())
                })
                .map(|(derivation, _)| *derivation)
                .collect();
            let mut rows = Vec::new();
            for derivation in due {
                if let Some(values) = (derivation.derive)(&event) {
                    rows.push((derivation.name, values));
                }
            }
            self.insert(conn, *segment_id, row.seq, &rows)?;
        }
        let caught_up = stored.len() < 500;
        for (derivation, cursor) in &behind {
            let next = if caught_up {
                None
            } else {
                Some(scanned.max(*cursor))
            };
            conn.execute(
                sql::SQL_DERIVED_ADVANCE_CURSOR,
                rusqlite::params![next, derivation.name],
            )?;
        }
        Ok(!caught_up)
    }
}

fn load_events_after(
    conn: &Connection,
    min_cursor: i64,
    types_json: &str,
) -> Result<Vec<(i64, i64, EventRow)>, rusqlite::Error> {
    let mut stored = Vec::new();
    let mut statement = conn.prepare(sql::SQL_DERIVED_EVENTS_AFTER)?;
    let rows = statement.query_map(rusqlite::params![min_cursor, types_json, 500_i64], |row| {
        let event_no: i64 = row.get(0)?;
        let segment_id: i64 = row.get(1)?;
        let seq: i64 = row.get(2)?;
        let type_name: String = row.get(3)?;
        let time: i64 = row.get(4)?;
        let surface_op: Option<String> = row.get(5)?;
        let source_seqs: Option<String> = row.get(6)?;
        let ignorable: Option<i64> = row.get(7)?;
        let codec: i64 = row.get(8)?;
        let data: Value = row.get(9)?;
        let data = match data {
            Value::Text(text) => RowData::Text(text),
            Value::Blob(bytes) => RowData::Blob(bytes),
            _ => RowData::Blob(Vec::new()),
        };
        Ok((
            event_no,
            segment_id,
            EventRow {
                seq: u64::try_from(seq).unwrap_or(0),
                type_name,
                time,
                surface_op,
                source_seqs,
                ignorable,
                codec,
                data,
            },
        ))
    })?;
    for row in rows {
        stored.push(row?);
    }
    Ok(stored)
}

fn derived_event_from_row(row: &EventRow) -> Result<DerivedEvent, String> {
    let value = decode_row(row).map_err(|error| error.to_string())?;
    let data = value.get("data").cloned().unwrap_or(JsonValue::Null);
    let source_event_seqs = value
        .get("sourceEventSeqs")
        .and_then(JsonValue::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(JsonValue::as_u64)
                .collect::<Vec<u64>>()
        });
    let surface_op = value
        .get("surfaceOp")
        .and_then(JsonValue::as_str)
        .map(ToOwned::to_owned);
    Ok(DerivedEvent {
        type_name: row.type_name.clone(),
        seq: row.seq,
        time: row.time,
        data,
        source_event_seqs,
        surface_op,
    })
}

fn index_name(derivation: &Derivation, columns: &[&str]) -> String {
    format!("{}_by_{}", derivation.name, columns.join("_"))
}

fn objects(derivation: &Derivation) -> Vec<String> {
    let mut names = vec![
        derivation.name.to_owned(),
        format!("session_{}", derivation.name),
    ];
    for index in derivation.indexes {
        names.push(index_name(derivation, index));
    }
    for (view, _) in derivation.views {
        names.push((*view).to_owned());
    }
    names
}
