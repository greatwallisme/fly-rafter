//! Event row encoding: one stored row per Session event.
//!
//! The envelope fields are columns, and `data` is JSON text or, for a large
//! value under `zstd` compression, one Zstandard frame of that text (dsh
//! `row.ts`).

use fr_session::admission::validate_event_data;
use fr_session::persist::v4_checks::{V4CheckError, assert_v4_row_admission};
use fr_session::persist::{JsonlCompression, PersistError};
use fr_session::vocabulary::EventVocabulary;
use fr_wire::event::{SessionEvent, SurfaceOp};
use serde_json::Value;

/// Stored `events.codec` for JSON text.
pub const EVENT_CODEC_JSON: i64 = 0;
/// Stored `events.codec` for one Zstandard frame of JSON text.
pub const EVENT_CODEC_ZSTD: i64 = 1;
/// Stored `events.codec` of a row whose payload is in a cold archive.
pub const EVENT_CODEC_COLD: i64 = 254;
/// Stored `events.codec` of a row that stands in for an event a schema
/// upgrade could not read.
pub const EVENT_CODEC_UNREADABLE: i64 = 255;

/// JSON text length from which `data` is compressed.
const COMPRESS_MIN_LENGTH: usize = 1024;

/// One event as bound to, or selected from, the `events` table without its
/// Segment.
#[derive(Debug, Clone)]
pub struct EventRow {
    /// The event's Session sequence.
    pub seq: u64,
    /// The event type name.
    pub type_name: String,
    /// Unix milliseconds.
    pub time: i64,
    /// Surface operation text (`append` or a replace JSON object).
    pub surface_op: Option<String>,
    /// Source event sequence JSON array text.
    pub source_seqs: Option<String>,
    /// `1` when the event is ignorable.
    pub ignorable: Option<i64>,
    /// The `data` codec.
    pub codec: i64,
    /// The `data` payload (JSON text or compressed bytes).
    pub data: RowData,
}

/// The `data` column storage class.
#[derive(Debug, Clone)]
pub enum RowData {
    /// JSON text (`codec` 0).
    Text(String),
    /// Bytes (`codec` 1, 254, or 255).
    Blob(Vec<u8>),
}

impl RowData {
    /// The text when this is a text payload.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Blob(_) => None,
        }
    }

    /// The bytes when this is a blob payload.
    #[must_use]
    pub fn as_blob(&self) -> Option<&[u8]> {
        match self {
            Self::Text(_) => None,
            Self::Blob(bytes) => Some(bytes),
        }
    }
}

/// Encodes one event as a row.
///
/// # Errors
///
/// Returns `Corruption` when the event payload cannot be serialized.
pub fn encode_row(
    event: &SessionEvent,
    compression: JsonlCompression,
) -> Result<EventRow, PersistError> {
    let text = serde_json::to_string(&event.data)
        .map_err(|error| PersistError::Corruption(format!("event data encode failed: {error}")))?;
    let mut codec = EVENT_CODEC_JSON;
    let mut data = RowData::Text(text.clone());
    if compression == JsonlCompression::Zstd && text.len() >= COMPRESS_MIN_LENGTH {
        let frame = fr_session::persist::zstd::compress_zstd_frame(text.as_bytes())?;
        if frame.len() < text.len() {
            codec = EVENT_CODEC_ZSTD;
            data = RowData::Blob(frame);
        }
    }
    let surface_op = match &event.surface_op {
        None => None,
        Some(SurfaceOp::Append(_)) => Some("append".to_owned()),
        Some(SurfaceOp::Replace(op)) => Some(
            serde_json::to_string(op)
                .map_err(|error| PersistError::Corruption(format!("surfaceOp encode: {error}")))?,
        ),
    };
    let source_seqs = match &event.source_event_seqs {
        None => None,
        Some(seqs) => {
            let values: Vec<u64> = seqs.iter().map(|seq| seq.get()).collect();
            Some(serde_json::to_string(&values).map_err(|error| {
                PersistError::Corruption(format!("sourceEventSeqs encode: {error}"))
            })?)
        }
    };
    Ok(EventRow {
        seq: event.seq.get(),
        type_name: event.event_type().to_owned(),
        time: event.time,
        surface_op,
        source_seqs,
        ignorable: event.ignorable.is_some().then_some(1),
        codec,
        data,
    })
}

/// Rebuilds the logical event JSON value of one stored row.
///
/// # Errors
///
/// Returns `Corruption` for an unknown codec, a `data` storage class that
/// contradicts it, damaged Zstandard bytes, or malformed JSON.
pub fn decode_row(row: &EventRow) -> Result<Value, PersistError> {
    let text = match (row.codec, &row.data) {
        (EVENT_CODEC_JSON, RowData::Text(text)) => text.clone(),
        (EVENT_CODEC_ZSTD, RowData::Blob(bytes)) => {
            let plaintext = fr_session::persist::zstd::decompress_zstd_frame(bytes)?;
            String::from_utf8(plaintext).map_err(|error| {
                PersistError::Corruption(format!("SQLite event data is not UTF-8: {error}"))
            })?
        }
        (codec, data) => {
            let class = match data {
                RowData::Text(_) => "text",
                RowData::Blob(_) => "bytes",
            };
            return Err(PersistError::Corruption(format!(
                "SQLite event codec {codec} does not match its stored {class}"
            )));
        }
    };
    let data: Value = serde_json::from_str(&text).map_err(|error| {
        PersistError::Corruption(format!("SQLite event data is not valid JSON: {error}"))
    })?;
    let surface_op: Option<Value> = match &row.surface_op {
        None => None,
        Some(text) if text.starts_with('{') => {
            Some(serde_json::from_str(text).map_err(|error| {
                PersistError::Corruption(format!("SQLite surface_op is not valid JSON: {error}"))
            })?)
        }
        Some(text) => Some(Value::String(text.clone())),
    };
    let source_seqs: Option<Value> = match &row.source_seqs {
        None => None,
        Some(text) => Some(serde_json::from_str(text).map_err(|error| {
            PersistError::Corruption(format!("SQLite source_seqs is not valid JSON: {error}"))
        })?),
    };
    let mut object = serde_json::Map::new();
    object.insert("type".to_owned(), Value::String(row.type_name.clone()));
    object.insert("seq".to_owned(), Value::from(row.seq));
    object.insert("time".to_owned(), Value::from(row.time));
    object.insert("data".to_owned(), data);
    if row.ignorable == Some(1) {
        object.insert("ignorable".to_owned(), Value::Bool(true));
    }
    if let Some(source_seqs) = source_seqs {
        object.insert("sourceEventSeqs".to_owned(), source_seqs);
    }
    if let Some(surface_op) = surface_op {
        object.insert("surfaceOp".to_owned(), surface_op);
    }
    Ok(Value::Object(object))
}

/// Decodes one stored row into a validated logical event.
///
/// # Errors
///
/// Returns `Unsupported` for a vocabulary refusal and `Corruption` for any
/// other decode or admission refusal.
pub fn decode_event(row: &EventRow, known: &EventVocabulary) -> Result<SessionEvent, PersistError> {
    let value = decode_row(row)?;
    assert_v4_row_admission(&value, known).map_err(|error| match error {
        V4CheckError::UnsupportedMigration(message) => PersistError::Unsupported(message),
        V4CheckError::Format(message) => PersistError::Corruption(message),
    })?;
    let event: SessionEvent = serde_json::from_value(value).map_err(|error| {
        PersistError::Corruption(format!("stored event failed validation: {error}"))
    })?;
    validate_event_data(&event).map_err(|error| PersistError::Corruption(error.message))?;
    Ok(event)
}
