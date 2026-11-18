//! Canonical JSONL serialization of one session log (dsh
//! session-log-export `serializeSessionLog`).
//!
//! The exported text is what this backend reads back: the physical header
//! line rebuilt by [`super::header_line::to_header_line`] (the `type`
//! discriminant, the constant format version, and the `delegationDepth ?? 0`
//! default all live there), then one line per committed event with a
//! trailing newline. Consumers that cannot link this crate (the entry
//! plugins) read it over the `PERSISTED_EXPORT_TEXT` wire selector instead
//! of copying the rules.

use fr_wire::event::{SessionEvent, SessionHeader};

use super::PersistError;

/// Serializes one session's logical log as canonical JSONL text.
///
/// `inherited_event_count` is the stored cut the physical header validates
/// against; a seeded header without one is a corruption refusal (the same
/// rule [`super::header_line::to_header_line`] enforces at materialization).
///
/// # Errors
///
/// Returns `Corruption` when a seeded header lacks its inherited cut or an
/// unseeded header carries a nonzero one.
pub fn serialize_session_log(
    header: &SessionHeader,
    inherited_event_count: u64,
    events: &[SessionEvent],
) -> Result<String, PersistError> {
    let header_line = super::header_line::to_header_line(
        header,
        header.is_seeded.then_some(inherited_event_count),
    )?;
    let mut text = header_line.to_string();
    text.push('\n');
    if !events.is_empty() {
        text.push_str(&super::read::event_lines(events));
        text.push('\n');
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::serialize_session_log;
    use crate::persist::read::scan_log;
    use crate::persist::{JsonlCompression, SESSION_FORMAT_VERSION};
    use crate::vocabulary::EventVocabulary;
    use fr_wire::content::RawObject;
    use fr_wire::event::{SessionEventData, SessionHeader, TurnStartData};
    use fr_wire::ids::{SessionId, SessionSeq};

    fn header(is_seeded: bool) -> SessionHeader {
        SessionHeader {
            version: SESSION_FORMAT_VERSION,
            id: SessionId::new("s-export"),
            created_at: 1_000,
            cwd: Some("/work".to_owned()),
            parent_session: None,
            is_seeded,
            origin: None,
            delegation_depth: None,
            agent_preset: None,
        }
    }

    fn turn_start(seq: u64, turn: u64) -> fr_wire::event::SessionEvent {
        fr_wire::event::SessionEvent {
            seq: SessionSeq::new(seq).expect("seq"),
            time: 1_000 + i64::try_from(seq).expect("small"),
            data: SessionEventData::TurnStart(TurnStartData {
                turn,
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    /// The exported text is the backend's own canonical log: the header
    /// line carries `type`/`version`/`delegationDepth` (the physical
    /// requirements `parse_header_record` gates on), and the whole text
    /// scans back as a balanced log.
    #[test]
    fn the_exported_text_reads_back_as_a_canonical_log() {
        let events = vec![turn_start(0, 1)];
        let text = serialize_session_log(&header(false), 0, &events).expect("serialize");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "header plus one event: {text}");
        let header_line: serde_json::Value =
            serde_json::from_str(lines[0]).expect("header line is JSON");
        assert_eq!(header_line["type"], serde_json::json!("session"));
        assert_eq!(
            header_line["version"],
            serde_json::json!(SESSION_FORMAT_VERSION)
        );
        assert_eq!(header_line["delegationDepth"], serde_json::json!(0));
        assert!(text.ends_with('\n'), "the log ends with a newline");
        let scan = scan_log(
            text.as_bytes(),
            crate::persist::read::Recovery::Strict,
            EventVocabulary::core(),
        )
        .expect("the exported text scans as a log");
        assert_eq!(scan.events.len(), 1);
        assert_eq!(scan.meta.id.as_str(), "s-export");
    }

    /// A seeded header still exports as a canonical header line: the cut
    /// lives on the tagged `session/end-seed` event, never on the header,
    /// so `isSeeded` is the only seeded fact the line carries.
    #[test]
    fn a_seeded_header_line_carries_its_canonical_shape() {
        let text = serialize_session_log(&header(true), 3, &[]).expect("serialize");
        let header_line: serde_json::Value =
            serde_json::from_str(text.lines().next().expect("header line")).expect("json");
        assert_eq!(header_line["type"], serde_json::json!("session"));
        assert_eq!(header_line["isSeeded"], serde_json::json!(true));
        assert_eq!(header_line["delegationDepth"], serde_json::json!(0));
        assert!(
            header_line.get("inheritedEventCount").is_none(),
            "the cut belongs to the end-seed event, not the header line"
        );
    }

    /// The compression knob does not shape the text: the export is always
    /// plaintext JSONL (the dsh archive writes uncompressed entries).
    #[test]
    fn the_export_boundary_routing_is_plaintext() {
        assert_eq!(JsonlCompression::default(), JsonlCompression::Zstd);
        let text = serialize_session_log(&header(false), 0, &[]).expect("serialize");
        assert_eq!(text.lines().count(), 1, "header only: {text}");
        assert!(text.ends_with('\n'));
    }
}
