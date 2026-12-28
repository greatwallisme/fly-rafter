//! Durable whole-Session JSONL archives owned by the SQLite store (dsh
//! `cold.ts`).

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use fr_session::admission::validate_event_data;
use fr_session::persist::header_line::{
    assert_no_retired_header_fields, from_header_line, logical_header_value,
};
use fr_session::persist::v4_checks::{
    V4CheckError, assert_released_v4_header, assert_v4_row_admission, restore_released_v4_artifact,
};
use fr_session::persist::{PersistError, SESSION_FORMAT_VERSION};
use fr_session::session::Session;
use fr_session::vocabulary::EventVocabulary;
use fr_wire::event::{SessionEvent, SessionHeader};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Uncompressed JSONL cap per archived Session.
pub const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
/// Compressed frame cap (uncompressed cap plus Zstandard framing headroom).
pub const MAX_COMPRESSED_BYTES: u64 = (MAX_ARCHIVE_BYTES + 1024 * 1024) as u64;

/// File identity and checksum pinned by the database before it releases the
/// inline payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColdArchive {
    /// Archive file stem (UUID).
    pub archive: String,
    /// Lowercase hex SHA-256 of the compressed bytes.
    pub sha256: String,
    /// Compressed byte length.
    pub bytes: u64,
}

/// Validated Session header, inherited cut, and decoded logical events read
/// from a cold archive.
#[derive(Debug, Clone)]
pub struct ColdSnapshot {
    /// The validated header.
    pub meta: SessionHeader,
    /// The exact inherited prefix length.
    pub inherited_event_count: u64,
    /// The complete logical event log.
    pub events: Vec<SessionEvent>,
}

/// Publishes a synced archive before the database can refer to it.
///
/// # Errors
///
/// Returns the filesystem or compression failure; `Ok(None)` when the event
/// count disagrees or the archive would exceed the byte cap.
pub fn archive_session(
    directory: &Path,
    header: &SessionHeader,
    inherited_count: u64,
    events: &[SessionEvent],
    event_count: u64,
) -> Result<Option<ColdArchive>, PersistError> {
    if u64::try_from(events.len()).unwrap_or(u64::MAX) != event_count {
        return Ok(None);
    }
    let mut header_value = logical_header_value(header);
    if header.is_seeded
        && let Some(object) = header_value.as_object_mut()
    {
        object.insert(
            "inheritedEventCount".to_owned(),
            Value::from(inherited_count),
        );
    }
    let mut text = Vec::new();
    text.extend_from_slice(
        serde_json::to_string(&header_value)
            .map_err(|error| PersistError::Corruption(format!("archive header encode: {error}")))?
            .as_bytes(),
    );
    text.push(b'\n');
    for event in events {
        let line = serde_json::to_string(event)
            .map_err(|error| PersistError::Corruption(format!("archive event encode: {error}")))?;
        text.extend_from_slice(line.as_bytes());
        text.push(b'\n');
        if text.len() > MAX_ARCHIVE_BYTES {
            return Ok(None);
        }
    }
    let mut compressor = zstd::bulk::Compressor::new(12).map_err(PersistError::Io)?;
    compressor
        .set_parameter(zstd::zstd_safe::CParameter::ChecksumFlag(true))
        .map_err(PersistError::Io)?;
    let compressed = compressor.compress(&text).map_err(PersistError::Io)?;
    if compressed.len() as u64 > MAX_COMPRESSED_BYTES {
        return Ok(None);
    }
    let archive = uuid::Uuid::new_v4().to_string();
    let destination = directory.join(format!("{archive}.jsonl.zst"));
    let staging = directory.join(format!("{archive}.tmp"));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staging)
        .map_err(PersistError::Io)?;
    let write_result = file
        .write_all(&compressed)
        .and_then(|()| file.sync_all())
        .map_err(PersistError::Io);
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    let publish_result = std::fs::hard_link(&staging, &destination).map_err(PersistError::Io);
    let _ = std::fs::remove_file(&staging);
    publish_result?;
    if let Ok(directory_handle) = std::fs::File::open(directory) {
        let _ = directory_handle.sync_all();
    }
    let mut hasher = Sha256::new();
    hasher.update(&compressed);
    let sha256 = format!("{:x}", hasher.finalize());
    Ok(Some(ColdArchive {
        archive,
        sha256,
        bytes: compressed.len() as u64,
    }))
}

/// Verifies and decodes the complete archive.
///
/// # Errors
///
/// Returns `Corruption` for a missing, mismatched, or malformed archive and
/// `Unsupported` for a foreign format version.
pub fn read_archive(
    directory: &Path,
    locator: &ColdArchive,
    known: &EventVocabulary,
) -> Result<ColdSnapshot, PersistError> {
    let path = directory.join(format!("{}.jsonl.zst", locator.archive));
    let mut file = std::fs::File::open(&path).map_err(PersistError::Io)?;
    let expected = usize::try_from(locator.bytes).unwrap_or(usize::MAX);
    let mut compressed = Vec::with_capacity(expected.min(MAX_ARCHIVE_BYTES));
    std::io::Read::by_ref(&mut file)
        .take(locator.bytes.saturating_add(1))
        .read_to_end(&mut compressed)
        .map_err(PersistError::Io)?;
    if compressed.len() as u64 != locator.bytes {
        return Err(PersistError::Corruption(
            "Cold Session archive does not match its recorded length and checksum".to_owned(),
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(&compressed);
    if format!("{:x}", hasher.finalize()) != locator.sha256 {
        return Err(PersistError::Corruption(
            "Cold Session archive does not match its recorded length and checksum".to_owned(),
        ));
    }
    let text = decompress_bounded(&compressed)?;
    scan_archive(&text, known)
}

fn decompress_bounded(compressed: &[u8]) -> Result<Vec<u8>, PersistError> {
    let mut decoder = zstd::stream::Decoder::new(compressed).map_err(PersistError::Io)?;
    let mut plaintext = Vec::new();
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        let read = decoder.read(&mut chunk).map_err(PersistError::Io)?;
        if read == 0 {
            return Ok(plaintext);
        }
        if plaintext.len() + read > MAX_ARCHIVE_BYTES {
            return Err(PersistError::Corruption(
                "Cold Session archive exceeds the uncompressed byte cap".to_owned(),
            ));
        }
        plaintext.extend_from_slice(&chunk[..read]);
    }
}

fn scan_archive(text: &[u8], known: &EventVocabulary) -> Result<ColdSnapshot, PersistError> {
    if text.is_empty() || text.last() != Some(&0x0A) {
        return Err(PersistError::Corruption(
            "Cold Session archive is not a complete JSONL log".to_owned(),
        ));
    }
    let first_end = text.iter().position(|byte| *byte == 0x0A).ok_or_else(|| {
        PersistError::Corruption("Cold Session archive is not a complete JSONL log".to_owned())
    })?;
    let mut header_value: Value = serde_json::from_slice(&text[..first_end]).map_err(|error| {
        PersistError::Corruption(format!(
            "Cold Session archive header is not valid JSON: {error}"
        ))
    })?;
    let version = header_value.get("version").and_then(Value::as_u64);
    if version != Some(SESSION_FORMAT_VERSION) {
        return Err(PersistError::Unsupported(format!(
            "Cold Session archive uses unsupported format version {}",
            version.map_or_else(|| "missing".to_owned(), |version| version.to_string())
        )));
    }
    let inherited_event_count = match header_value
        .as_object_mut()
        .and_then(|object| object.remove("inheritedEventCount"))
    {
        None | Some(Value::Null) => 0,
        Some(Value::Number(number)) => number.as_u64().ok_or_else(|| {
            PersistError::Corruption(
                "Cold Session archive inheritedEventCount must be a non-negative integer"
                    .to_owned(),
            )
        })?,
        Some(_) => {
            return Err(PersistError::Corruption(
                "Cold Session archive inheritedEventCount must be a non-negative integer"
                    .to_owned(),
            ));
        }
    };
    assert_no_retired_header_fields(&header_value)?;
    assert_released_v4_header(&header_value).map_err(v4_error)?;
    let meta = from_header_line(&header_value);
    let mut events = Vec::new();
    let mut values = Vec::new();
    let mut position = first_end + 1;
    while position < text.len() {
        let end = text[position..]
            .iter()
            .position(|byte| *byte == 0x0A)
            .map(|offset| position + offset)
            .ok_or_else(|| {
                PersistError::Corruption(
                    "Cold Session archive is not a complete JSONL log".to_owned(),
                )
            })?;
        let value: Value = serde_json::from_slice(&text[position..end]).map_err(|error| {
            PersistError::Corruption(format!(
                "Cold Session archive event is not valid JSON: {error}"
            ))
        })?;
        assert_v4_row_admission(&value, known).map_err(v4_error)?;
        let event: SessionEvent = serde_json::from_value(value.clone()).map_err(|error| {
            PersistError::Corruption(format!(
                "Cold Session archive event failed validation: {error}"
            ))
        })?;
        validate_event_data(&event).map_err(|error| PersistError::Corruption(error.message))?;
        events.push(event);
        values.push(value);
        position = end + 1;
    }
    let header_value = logical_header_value(&meta);
    restore_released_v4_artifact(&header_value, inherited_event_count, &values, known)
        .map_err(v4_error)?;
    Session::from_seed_parts(meta.clone(), events.clone(), inherited_event_count)
        .map_err(|error| PersistError::Corruption(error.to_string()))?;
    Ok(ColdSnapshot {
        meta,
        inherited_event_count,
        events,
    })
}

fn v4_error(error: V4CheckError) -> PersistError {
    match error {
        V4CheckError::UnsupportedMigration(message) => PersistError::Unsupported(message),
        V4CheckError::Format(message) => PersistError::Corruption(message),
    }
}
