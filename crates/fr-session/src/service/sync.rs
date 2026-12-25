use super::SessionService;
use fr_wire::ids::SessionId;
use std::collections::HashMap;
use std::collections::VecDeque;

/// Which store edge one mirror record carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MirrorKind {
    Created,
    Event,
    Flush,
    Disposed,
}

impl MirrorKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Event => "event",
            Self::Flush => "flush",
            Self::Disposed => "disposed",
        }
    }
}

/// One outbound mirror record: a store edge, its per-session delivery
/// cursor, and the JSON payload the host pump re-emits.
#[derive(Debug)]
pub(super) struct MirrorRecord {
    pub(super) session: SessionId,
    pub(super) kind: MirrorKind,
    pub(super) cursor: u64,
    pub(super) payload: Box<serde_json::value::RawValue>,
}

/// The outbound mirror log: per-session delivery cursors plus the global
/// record order. Unbounded by contract — the pump drains promptly, and a
/// backpressured advisory lane must not lose edges (the dsh live-write
/// buffer makes the same trade for persistence).
#[derive(Debug, Default)]
pub(super) struct OutboundLog {
    pub(super) cursors: HashMap<SessionId, u64>,
    pub(super) records: VecDeque<MirrorRecord>,
}

impl OutboundLog {
    pub(super) fn push(
        &mut self,
        session: SessionId,
        kind: MirrorKind,
        payload: Box<serde_json::value::RawValue>,
    ) {
        let cursor = self.cursors.entry(session.clone()).or_insert(0);
        *cursor += 1;
        self.records.push_back(MirrorRecord {
            session,
            kind,
            cursor: *cursor,
            payload,
        });
    }

    /// Drops every record at or below the caller's per-session floor and
    /// returns the rest with the next cursors (the highest cursor seen per
    /// session, delivered or dropped).
    pub(super) fn drain(
        &mut self,
        floors: &HashMap<String, u64>,
    ) -> (
        Vec<MirrorRecord>,
        serde_json::Map<String, serde_json::Value>,
    ) {
        let mut delivered = Vec::new();
        let mut next = serde_json::Map::new();
        while let Some(record) = self.records.pop_front() {
            let floor = floors.get(record.session.as_str()).copied().unwrap_or(0);
            if record.cursor <= floor {
                next.insert(
                    record.session.as_str().to_owned(),
                    serde_json::Value::from(record.cursor),
                );
                continue;
            }
            // Per-session cursors ascend in push order, so the last record
            // seen wins the reply cursor.
            next.insert(
                record.session.as_str().to_owned(),
                serde_json::Value::from(record.cursor),
            );
            delivered.push(record);
        }
        (delivered, next)
    }
}

impl SessionService {
    pub(super) fn sync_unstored_suffix(&self, id: &SessionId) -> Result<(), String> {
        let suffix = self
            .store
            .get(id)
            .map(|session| session.events().to_vec())
            .unwrap_or_default();
        if suffix.is_empty() {
            return Ok(());
        }
        self.backend
            .append_suffix(id, &suffix)
            .map_err(|error| error.to_string())
    }
}
