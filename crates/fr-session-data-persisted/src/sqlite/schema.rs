//! Opening a Segment database at the current schema: creation in an empty
//! file, ordered upgrades from older versions, and refusals for anything else
//! (dsh `migrations/index.ts`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use fr_session::persist::{JsonlCompression, PersistError};
use fr_wire::event::SessionEvent;
use rusqlite::Connection;
use serde_json::Value;

use super::row::{EVENT_CODEC_UNREADABLE, RowData, encode_row};
use super::sql;
use super::store::sqlite_error;

/// Segment storage schema version.
pub const SCHEMA_VERSION: i64 = 3;
/// SQLite `application_id` of a Segment store.
pub const APPLICATION_ID: i64 = 0x4453_5043;
/// Tables every current database holds.
pub const TABLES: &[&str] = &[
    "events",
    "segment_paths",
    "segments",
    "sessions",
    "cold_segments",
];

/// Receives each upgrade step before it runs.
pub type StepNotice<'a> = &'a mut dyn FnMut(i64, i64);
/// Receives each part of stored data a step could not carry over.
pub type SetAsideNotice<'a> = &'a mut dyn FnMut(&str, String);

/// Brings an opened database to the current schema inside the caller's write
/// transaction.
///
/// # Errors
///
/// Returns `Format` for an unrelated, foreign, newer, or incomplete database
/// and `Upgrade` when an upgrade step fails.
pub fn prepare_schema(
    conn: &Connection,
    path: &Path,
    compression: JsonlCompression,
    on_step: StepNotice<'_>,
    on_set_aside: SetAsideNotice<'_>,
) -> Result<(), PersistError> {
    let refuse = |reason: &str| {
        PersistError::Format(format!(
            "SQLite persistence database \"{}\" {reason}; it is left unchanged",
            path.display()
        ))
    };
    let mut version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(sqlite_error)?;
    let application: i64 = conn
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .map_err(sqlite_error)?;
    if version == 0 && application == 0 {
        if !table_names(conn)?.is_empty() {
            return Err(refuse("is not a Session database"));
        }
        conn.execute_batch(sql::SQL_SCHEMA_V3)
            .map_err(sqlite_error)?;
        conn.execute_batch(&format!(
            "PRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = {SCHEMA_VERSION};"
        ))
        .map_err(sqlite_error)?;
        return Ok(());
    }
    if application != APPLICATION_ID {
        return Err(refuse("belongs to another application"));
    }
    if version > SCHEMA_VERSION {
        return Err(refuse(&format!(
            "has schema version {version}, newer than version {SCHEMA_VERSION} of this build; \
open it with the release that wrote it"
        )));
    }
    while version < SCHEMA_VERSION {
        let from = version;
        let to = from + 1;
        match from {
            1 => {
                on_step(from, to);
                frames_to_events(conn, compression, on_set_aside)
                    .map_err(|error| upgrade_error(path, from, to, &error))?;
            }
            2 => {
                on_step(from, to);
                cold_storage(conn).map_err(|error| upgrade_error(path, from, to, &error))?;
            }
            _ => {
                return Err(refuse(&format!(
                    "has schema version {version}, which this build cannot upgrade"
                )));
            }
        }
        version = to;
        conn.execute_batch(&format!("PRAGMA user_version = {version};"))
            .map_err(sqlite_error)?;
    }
    let present = table_names(conn)?;
    if !TABLES.iter().all(|name| present.contains(*name)) {
        return Err(refuse(&format!(
            "has schema version {version} without its tables"
        )));
    }
    Ok(())
}

fn upgrade_error(path: &Path, from: i64, to: i64, error: &str) -> PersistError {
    PersistError::Upgrade(format!(
        "Upgrading SQLite persistence database \"{}\" from schema version {from} to {to} failed; \
it is left unchanged. Restore a backup, or open it with the release that wrote it: {error}",
        path.display()
    ))
}

fn table_names(conn: &Connection) -> Result<HashSet<String>, PersistError> {
    let mut statement = conn
        .prepare(sql::SQL_STORE_TABLE_NAMES)
        .map_err(sqlite_error)?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(sqlite_error)?;
    let mut names = HashSet::new();
    for row in rows {
        names.insert(row.map_err(sqlite_error)?);
    }
    Ok(names)
}

fn cold_storage(conn: &Connection) -> Result<(), String> {
    let present = table_names(conn).map_err(|error| error.to_string())?;
    for name in ["events", "segment_paths", "segments", "sessions"] {
        if !present.contains(name) {
            return Err("schema version 2 is stored without the event-row tables".to_owned());
        }
    }
    conn.execute_batch(sql::SQL_UPGRADE_2_TO_3_ADD_COLD_STORAGE)
        .map_err(|error| error.to_string())
}

fn frames_to_events(
    conn: &Connection,
    compression: JsonlCompression,
    on_set_aside: SetAsideNotice<'_>,
) -> Result<(), String> {
    let present = table_names(conn).map_err(|error| error.to_string())?;
    for name in ["frames", "traces", "segments", "segment_ancestors"] {
        if !present.contains(name) {
            return Err(
                "schema version 1 is stored without the tables of the frame layout".to_owned(),
            );
        }
    }
    conn.execute_batch(sql::SQL_UPGRADE_1_TO_2_RETIRE_V1_OBJECTS)
        .map_err(|error| error.to_string())?;
    conn.execute_batch(sql::SQL_SCHEMA_V2)
        .map_err(|error| error.to_string())?;
    let segments = read_v1_segments(conn)?;
    validate_v1_segments(&segments)?;
    insert_v1_segments(conn, &segments)?;
    conn.execute_batch(sql::SQL_UPGRADE_1_TO_2_INSERT_SESSIONS)
        .map_err(|error| error.to_string())?;
    let mut damaged = Vec::new();
    migrate_frames(conn, compression, &mut damaged, on_set_aside)?;
    collect_orphan_frames(conn, &mut damaged, on_set_aside)?;
    if !damaged.is_empty() {
        conn.execute_batch(sql::SQL_UPGRADE_1_TO_2_CREATE_FRAMES_SET_ASIDE)
            .map_err(|error| error.to_string())?;
        let ids = serde_json::to_string(&damaged).map_err(|error| error.to_string())?;
        conn.execute(sql::SQL_UPGRADE_1_TO_2_SET_ASIDE_FRAMES, [ids])
            .map_err(|error| error.to_string())?;
    }
    conn.execute_batch(sql::SQL_UPGRADE_1_TO_2_DROP_V1_TABLES)
        .map_err(|error| error.to_string())?;
    Ok(())
}

struct V1Segment {
    uuid: String,
    parent: Option<String>,
    parent_end: Option<i64>,
    base: i64,
}

fn read_v1_segments(conn: &Connection) -> Result<Vec<V1Segment>, String> {
    let mut segments = Vec::new();
    let mut statement = conn
        .prepare(sql::SQL_UPGRADE_1_TO_2_SEGMENTS_PARENTS_FIRST)
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    for row in rows {
        let (uuid, parent, parent_end, base) = row.map_err(|error| error.to_string())?;
        segments.push(V1Segment {
            uuid,
            parent,
            parent_end,
            base,
        });
    }
    Ok(segments)
}

fn validate_v1_segments(segments: &[V1Segment]) -> Result<(), String> {
    let bases: HashMap<&str, i64> = segments
        .iter()
        .map(|segment| (segment.uuid.as_str(), segment.base))
        .collect();
    for segment in segments {
        if let Some(parent) = &segment.parent {
            let parent_base = bases.get(parent.as_str()).ok_or_else(|| {
                format!(
                    "schema version 1 Segment \"{}\" names parent \"{parent}\", which is not stored",
                    segment.uuid
                )
            })?;
            let parent_end = segment.parent_end.unwrap_or(0);
            if segment.base != parent_base + parent_end {
                return Err(format!(
                    "schema version 1 Segment \"{}\" starts at {}, not at its parent's end {}",
                    segment.uuid,
                    segment.base,
                    parent_base + parent_end
                ));
            }
        }
    }
    Ok(())
}

fn insert_v1_segments(conn: &Connection, segments: &[V1Segment]) -> Result<(), String> {
    let mut statement = conn
        .prepare(sql::SQL_UPGRADE_1_TO_2_INSERT_SEGMENT)
        .map_err(|error| error.to_string())?;
    for segment in segments {
        statement
            .execute(rusqlite::params![
                segment.uuid,
                segment.parent,
                segment.base
            ])
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

struct V1Frame {
    frame: i64,
    segment: i64,
    uuid: String,
    base: i64,
    start: i64,
    end: i64,
    codec: i64,
    payload: Vec<u8>,
}

fn migrate_frames(
    conn: &Connection,
    compression: JsonlCompression,
    damaged: &mut Vec<i64>,
    on_set_aside: SetAsideNotice<'_>,
) -> Result<(), String> {
    let mut insert = conn
        .prepare(sql::SQL_UPGRADE_1_TO_2_INSERT_EVENT)
        .map_err(|error| error.to_string())?;
    let mut select = conn
        .prepare(sql::SQL_UPGRADE_1_TO_2_FRAMES_BY_SEGMENT)
        .map_err(|error| error.to_string())?;
    let rows = select
        .query_map([], |row| {
            Ok(V1Frame {
                frame: row.get(0)?,
                segment: row.get(1)?,
                uuid: row.get(2)?,
                base: row.get(3)?,
                start: row.get(4)?,
                end: row.get(5)?,
                codec: row.get(6)?,
                payload: row.get(7)?,
            })
        })
        .map_err(|error| error.to_string())?;
    let mut time = 0_i64;
    let mut time_segment: Option<i64> = None;
    for row in rows {
        let frame = row.map_err(|error| error.to_string())?;
        if time_segment != Some(frame.segment) {
            time = 0;
            time_segment = Some(frame.segment);
        }
        migrate_frame(
            &mut insert,
            &frame,
            compression,
            &mut time,
            damaged,
            on_set_aside,
        )?;
    }
    Ok(())
}

fn migrate_frame(
    insert: &mut rusqlite::Statement<'_>,
    frame: &V1Frame,
    compression: JsonlCompression,
    time: &mut i64,
    damaged: &mut Vec<i64>,
    on_set_aside: SetAsideNotice<'_>,
) -> Result<(), String> {
    let mut set_aside = |error: String| {
        if damaged.last() == Some(&frame.frame) {
            return;
        }
        damaged.push(frame.frame);
        on_set_aside(
            &format!(
                "frame at {} of Segment {}",
                frame.base + frame.start,
                frame.uuid
            ),
            error,
        );
    };
    let bytes = match decode_frame_payload(frame) {
        Ok(bytes) => bytes,
        Err(error) => {
            set_aside(error);
            stand_in_range(insert, frame, *time)?;
            return Ok(());
        }
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            set_aside(error.to_string());
            stand_in_range(insert, frame, *time)?;
            return Ok(());
        }
    };
    let lines: Vec<&str> = text.split('\n').collect();
    for index in 0..(frame.end - frame.start) {
        let seq = frame.base + frame.start + index;
        let Some(line) = lines.get(usize::try_from(index).unwrap_or(usize::MAX)) else {
            set_aside(format!(
                "SQLite frame at {} holds {} of its {} recorded events",
                frame.start,
                lines.len(),
                frame.end - frame.start
            ));
            stand_in(insert, frame.segment, seq, *time)?;
            continue;
        };
        let event = match decode_v1_envelope(line, seq) {
            Ok(event) => event,
            Err(error) => {
                set_aside(error);
                stand_in(insert, frame.segment, seq, *time)?;
                continue;
            }
        };
        *time = event.time;
        let row = encode_row(&event, compression).map_err(|error| error.to_string())?;
        insert_row(insert, frame.segment, &row)?;
    }
    Ok(())
}

fn decode_frame_payload(frame: &V1Frame) -> Result<Vec<u8>, String> {
    if frame.codec == 1 {
        fr_session::persist::zstd::decompress_zstd_frame(&frame.payload)
            .map_err(|error| error.to_string())
    } else {
        Ok(frame.payload.clone())
    }
}

fn stand_in_range(
    insert: &mut rusqlite::Statement<'_>,
    frame: &V1Frame,
    time: i64,
) -> Result<(), String> {
    for seq in (frame.base + frame.start)..(frame.base + frame.end) {
        stand_in(insert, frame.segment, seq, time)?;
    }
    Ok(())
}

fn stand_in(
    insert: &mut rusqlite::Statement<'_>,
    segment: i64,
    seq: i64,
    time: i64,
) -> Result<(), String> {
    insert
        .execute(rusqlite::params![
            segment,
            seq,
            "storage/unreadable",
            time,
            Option::<String>::None,
            Option::<String>::None,
            Option::<i64>::None,
            EVENT_CODEC_UNREADABLE,
            Vec::<u8>::new(),
        ])
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn insert_row(
    insert: &mut rusqlite::Statement<'_>,
    segment: i64,
    row: &super::row::EventRow,
) -> Result<(), String> {
    let data = match &row.data {
        RowData::Text(text) => rusqlite::types::Value::Text(text.clone()),
        RowData::Blob(bytes) => rusqlite::types::Value::Blob(bytes.clone()),
    };
    insert
        .execute(rusqlite::params![
            segment,
            i64::try_from(row.seq).unwrap_or(i64::MAX),
            row.type_name,
            row.time,
            row.surface_op,
            row.source_seqs,
            row.ignorable,
            row.codec,
            data,
        ])
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn collect_orphan_frames(
    conn: &Connection,
    damaged: &mut Vec<i64>,
    on_set_aside: SetAsideNotice<'_>,
) -> Result<(), String> {
    let mut statement = conn
        .prepare(sql::SQL_UPGRADE_1_TO_2_ORPHAN_FRAMES)
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    for row in rows {
        let (frame, uuid, start) = row.map_err(|error| error.to_string())?;
        damaged.push(frame);
        on_set_aside(
            &format!("frame at {start} of Segment {uuid}"),
            "the Segment of this frame is not stored, so no Session reaches it".to_owned(),
        );
    }
    Ok(())
}

fn decode_v1_envelope(line: &str, expected_seq: i64) -> Result<SessionEvent, String> {
    let value: Value = serde_json::from_str(line).map_err(|error| error.to_string())?;
    let object = value
        .as_object()
        .ok_or_else(|| "stored event is not an object".to_owned())?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "type" | "seq" | "time" | "data" | "ignorable" | "sourceEventSeqs" | "surfaceOp"
        ) {
            return Err(format!("stored event has unexpected field {key}"));
        }
    }
    if object.get("type").and_then(Value::as_str).is_none() {
        return Err("stored event type must be a string".to_owned());
    }
    if object.get("time").and_then(Value::as_i64).is_none() {
        return Err("stored event time must be an integer".to_owned());
    }
    if object.get("data").is_none() {
        return Err("stored event data is missing".to_owned());
    }
    if let Some(ignorable) = object.get("ignorable")
        && ignorable.as_bool() != Some(true)
    {
        return Err("stored event ignorable must be true when present".to_owned());
    }
    let seq = object
        .get("seq")
        .and_then(Value::as_i64)
        .ok_or_else(|| "stored event seq must be an integer".to_owned())?;
    if seq != expected_seq {
        return Err(format!(
            "SQLite frame event {seq} is out of sequence (expected {expected_seq})"
        ));
    }
    let event: SessionEvent = serde_json::from_value(value).map_err(|error| error.to_string())?;
    Ok(event)
}
