// Rust guideline compliant 2026-11-23
//! The response-body cursor table (appendix v3 §4.4).
//!
//! A large response body (an `/api/file` image or a session-export ZIP) cannot
//! ride one dylib reply (the 16 MiB `outbound::MAX_REPLY_CAPACITY` ceiling), so
//! the handler stores the bytes under a cursor and the carrier pulls
//! `webApi#body-chunk` in `BODY_CHUNK_BYTES` slices until `end`. A cursor is
//! removed once its last chunk is pulled, or on `cancel-body` (the carrier's
//! write failed / the client went away). The table is bounded by the number of
//! in-flight large responses, which the carrier serializes per connection.

use std::collections::BTreeMap;

/// One body-chunk reply (`{data, end}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyChunk {
    /// The chunk bytes.
    pub data: Vec<u8>,
    /// Whether this chunk ends the body.
    pub end: bool,
}

/// The cursor table.
#[derive(Debug, Default)]
pub struct BodyStore {
    next: u64,
    bodies: BTreeMap<String, BodyCursor>,
    /// The streaming upload accumulator ((conn, route) → the frames' bytes;
    /// the connection token isolates concurrent uploads).
    uploads: BTreeMap<(String, String), Vec<u8>>,
    /// The per-(conn, route) received-frame count (the `seq` continuity
    /// counter; reset with the buffer on take).
    upload_frames: BTreeMap<(String, String), usize>,
}

/// One stored body and its read offset.
#[derive(Debug)]
struct BodyCursor {
    bytes: Vec<u8>,
    offset: usize,
}

impl BodyStore {
    /// Appends one streaming upload frame (the `body-frame` mechanism's
    /// consumer side; (conn, route) keys the buffer so two concurrent
    /// uploads never merge their frames).
    pub fn push_upload_frame(&mut self, conn: &str, route: &str, chunk: &[u8]) {
        let key = (conn.to_owned(), route.to_owned());
        self.uploads
            .entry(key.clone())
            .or_default()
            .extend_from_slice(chunk);
        *self.upload_frames.entry(key).or_default() += 1;
    }

    /// The accumulated frame count for one (conn, route) upload (the
    /// carrier numbers its body frames 0,1,2,…; the continuity check reads
    /// this before append).
    pub fn upload_frame_count(&mut self, conn: &str, route: &str) -> usize {
        self.upload_frames
            .get(&(conn.to_owned(), route.to_owned()))
            .copied()
            .unwrap_or(0)
    }

    /// Takes one upload's accumulated bytes (the terminal frame's consumer;
    /// the buffer clears so a replayed frame reads nothing).
    pub fn take_upload_body(&mut self, conn: &str, route: &str) -> Option<Vec<u8>> {
        let key = (conn.to_owned(), route.to_owned());
        self.upload_frames.remove(&key);
        self.uploads.remove(&key)
    }

    /// Stores one body and answers its cursor id.
    pub fn store(&mut self, bytes: Vec<u8>) -> String {
        self.next += 1;
        let cursor = format!("b{}", self.next);
        self.bodies
            .insert(cursor.clone(), BodyCursor { bytes, offset: 0 });
        cursor
    }

    /// Pulls one chunk (≤ `chunk_bytes`) and answers `(data, end)`.
    ///
    /// A missing cursor answers an empty terminal chunk (the carrier's pull
    /// races a cancel; an unknown cursor never hangs the connection).
    pub fn pull(&mut self, cursor: &str, chunk_bytes: usize) -> BodyChunk {
        let Some(body) = self.bodies.get_mut(cursor) else {
            return BodyChunk {
                data: Vec::new(),
                end: true,
            };
        };
        let remaining = body.bytes.len().saturating_sub(body.offset);
        let take = remaining.min(chunk_bytes.max(1));
        let data = body.bytes[body.offset..body.offset + take].to_vec();
        body.offset += take;
        let end = body.offset >= body.bytes.len();
        if end {
            self.bodies.remove(cursor);
        }
        BodyChunk { data, end }
    }

    /// Releases one cursor (the carrier's early write failure / disconnect).
    pub fn cancel(&mut self, cursor: &str) {
        self.bodies.remove(cursor);
    }

    /// The number of live cursors (the teardown drain check).
    #[must_use]
    pub fn live(&self) -> usize {
        self.bodies.len()
    }

    /// Drops every live cursor (the activation teardown).
    pub fn clear(&mut self) {
        self.bodies.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::BodyStore;

    #[test]
    fn a_body_pulls_in_chunks_until_end() {
        let mut store = BodyStore::default();
        let cursor = store.store((0..10).collect());
        let first = store.pull(&cursor, 4);
        assert_eq!(first.data, vec![0, 1, 2, 3]);
        assert!(!first.end);
        let second = store.pull(&cursor, 4);
        assert_eq!(second.data, vec![4, 5, 6, 7]);
        assert!(!second.end);
        let last = store.pull(&cursor, 4);
        assert_eq!(last.data, vec![8, 9]);
        assert!(last.end);
        // The cursor is gone after the terminal chunk.
        assert_eq!(store.live(), 0);
        let gone = store.pull(&cursor, 4);
        assert!(gone.end, "an unknown cursor answers a terminal chunk");
        assert_eq!(gone.data, [] as [u8; 0]);
    }

    #[test]
    fn cancel_releases_the_cursor() {
        let mut store = BodyStore::default();
        let cursor = store.store(vec![1, 2, 3]);
        assert_eq!(store.live(), 1);
        store.cancel(&cursor);
        assert_eq!(store.live(), 0);
    }

    #[test]
    fn clear_drops_every_cursor() {
        let mut store = BodyStore::default();
        let _a = store.store(vec![1]);
        let _b = store.store(vec![2]);
        assert_eq!(store.live(), 2);
        store.clear();
        assert_eq!(store.live(), 0);
    }

    #[test]
    fn an_empty_body_answers_one_terminal_chunk() {
        let mut store = BodyStore::default();
        let cursor = store.store(Vec::new());
        let chunk = store.pull(&cursor, 4);
        assert!(chunk.end);
        assert_eq!(chunk.data, [] as [u8; 0]);
        assert_eq!(store.live(), 0);
    }
}
