//! Cross-boundary identifier and sequence newtypes (dsh brand vocabulary).
//!
//! All ids are opaque branded strings on the dsh side; the Rust newtypes are
//! `serde(transparent)` so the wire carries the plain string. Sequence values
//! keep the dsh non-negative safe-integer cap so a value accepted here is
//! exactly a value a JS reader accepts.

use serde::{Deserialize, Serialize};

/// Upper bound shared by every dsh safe-integer (2^53 - 1).
pub const SAFE_INTEGER_MAX: u64 = 9_007_199_254_740_991;

/// Macro to cut boilerplate for opaque string ids.
macro_rules! opaque_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// Wraps `raw` without further validation, mirroring the dsh
            /// brand constructors that perform no validation.
            #[must_use]
            pub fn new(raw: impl Into<String>) -> Self {
                Self(raw.into())
            }

            /// The opaque id text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

opaque_id!(
    /// Stable identity of one session in the store and its persistence artifacts.
    SessionId
);
opaque_id!(
    /// Stable identity carried by one message across inbox, log, and request boundaries.
    MessageId
);
opaque_id!(
    /// Correlates a model-issued tool call with its result; provider-issued or synthesized.
    ToolCallId
);
opaque_id!(
    /// Provider-issued request identifier retained for diagnostics.
    ProviderRequestId
);
opaque_id!(
    /// Provider-issued trace identifier retained for diagnostics (dsh
    /// `ProviderTraceId`, `packages/llm/llm/src/brand.ts:58`).
    ProviderTraceId
);
opaque_id!(
    /// Adapter-owned identifier for one model's selectable reasoning effort.
    ReasoningEffortId
);
opaque_id!(
    /// Identity of one model streaming attempt, unique within one agent lifecycle.
    LlmAttemptId
);
opaque_id!(
    /// Opaque content-addressed identifier of one stored attachment.
    AttachmentId
);

/// A sequence number of one existing event in a session log.
///
/// Non-negative safe integer, mirroring the dsh `SessionSeq` admission
/// (non-negative, safe-integer, `-0` impossible on the wire as `0`).
///
/// Deserialization routes through the same admission as [`Self::new`]:
/// a JSON number beyond [`SAFE_INTEGER_MAX`] is a decode error, never a
/// constructed value. The derived `Deserialize` would pass any `u64`
/// through the transparent inner field, so it is replaced by the manual
/// impl below (the derive keeps `Serialize` transparent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize)]
#[serde(transparent)]
pub struct SessionSeq(u64);

impl<'de> Deserialize<'de> for SessionSeq {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u64::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl SessionSeq {
    /// Admits `value` when it is a non-negative safe integer.
    ///
    /// # Errors
    ///
    /// Returns the value unchanged as an error payload when it exceeds
    /// [`SAFE_INTEGER_MAX`].
    pub const fn new(value: u64) -> Result<Self, SessionSeqRangeError> {
        if value > SAFE_INTEGER_MAX {
            return Err(SessionSeqRangeError(value));
        }
        Ok(Self(value))
    }

    /// The sequence value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Error payload for a sequence value beyond the safe-integer cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionSeqRangeError(pub u64);

impl std::fmt::Display for SessionSeqRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SessionSeq must be a non-negative safe integer, got {}",
            self.0
        )
    }
}

impl std::error::Error for SessionSeqRangeError {}

/// Error payload for an offset value beyond the safe-integer cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLogOffsetRangeError(pub u64);

impl std::fmt::Display for SessionLogOffsetRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SessionLogOffset must be a non-negative safe integer, got {}",
            self.0
        )
    }
}

impl std::error::Error for SessionLogOffsetRangeError {}

/// A session log gap, prefix length, or read offset, which may equal the event count.
///
/// Same admission rules as [`SessionSeq`]. Deserialization routes through
/// the same admission as [`Self::new`]: a JSON number beyond
/// [`SAFE_INTEGER_MAX`] is a decode error, never a constructed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct SessionLogOffset(u64);

impl<'de> Deserialize<'de> for SessionLogOffset {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u64::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl SessionLogOffset {
    /// Admits `value` when it is a non-negative safe integer.
    ///
    /// # Errors
    ///
    /// Returns the value as an error payload when it exceeds
    /// [`SAFE_INTEGER_MAX`].
    pub const fn new(value: u64) -> Result<Self, SessionLogOffsetRangeError> {
        if value > SAFE_INTEGER_MAX {
            return Err(SessionLogOffsetRangeError(value));
        }
        Ok(Self(value))
    }

    /// The offset value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_ids_round_trip_verbatim() {
        let id = MessageId::new("m-1");
        assert_eq!(serde_json::to_string(&id).unwrap_or_default(), "\"m-1\"");
        let back: MessageId =
            serde_json::from_str("\"m-1\"").unwrap_or_else(|_| MessageId::new(""));
        assert_eq!(back, id);
    }

    #[test]
    fn session_seq_admits_safe_integers_and_rejects_beyond() {
        assert_eq!(SessionSeq::new(0).map(SessionSeq::get), Ok(0));
        assert_eq!(
            SessionSeq::new(SAFE_INTEGER_MAX).map(SessionSeq::get),
            Ok(SAFE_INTEGER_MAX)
        );
        let SessionSeqRangeError(v) =
            SessionSeq::new(SAFE_INTEGER_MAX + 1).expect_err("beyond the safe-integer cap");
        assert_eq!(v, SAFE_INTEGER_MAX + 1);
    }

    #[test]
    fn session_seq_wire_is_plain_number() {
        let seq = SessionSeq::new(7).unwrap_or_else(|err| match err {
            SessionSeqRangeError(v) => panic!("unexpected rejection of {v}"),
        });
        let json = serde_json::to_string(&seq).unwrap_or_default();
        assert_eq!(json, "7");
    }

    #[test]
    fn session_seq_deserialize_admits_cap_and_rejects_beyond() {
        // At the cap the wire number is a valid SessionSeq.
        let cap: SessionSeq = serde_json::from_str("9007199254740991")
            .unwrap_or_else(|_| SessionSeq::new(0).expect("0 admitted"));
        assert_eq!(cap.get(), SAFE_INTEGER_MAX);
        // Beyond the cap admission refuses: this is a decode error, not a
        // constructed value (dsh `asSafeInteger` throws the same way).
        let beyond: String = serde_json::from_str::<SessionSeq>("9007199254740992")
            .unwrap_err()
            .to_string();
        assert_eq!(
            beyond,
            "SessionSeq must be a non-negative safe integer, got 9007199254740992"
        );
        // Non-numbers are decode errors, same as before the manual impl.
        serde_json::from_str::<SessionSeq>("\"7\"").unwrap_err();
        serde_json::from_str::<SessionSeq>("-1").unwrap_err();
    }

    #[test]
    fn session_log_offset_deserialize_admits_cap_and_rejects_beyond() {
        let cap: SessionLogOffset = serde_json::from_str("9007199254740991")
            .unwrap_or_else(|_| SessionLogOffset::new(0).expect("0 admitted"));
        assert_eq!(cap.get(), SAFE_INTEGER_MAX);
        let beyond: String = serde_json::from_str::<SessionLogOffset>("9007199254740992")
            .unwrap_err()
            .to_string();
        assert_eq!(
            beyond,
            "SessionLogOffset must be a non-negative safe integer, got 9007199254740992"
        );
        serde_json::from_str::<SessionLogOffset>("\"3\"").unwrap_err();
    }

    #[test]
    fn session_event_envelope_rejects_beyond_cap_seq_and_source_seqs() {
        // The non-persisted entry faces (fr-acp plugin event listeners
        // decode `SessionEvent` values straight from plugin payloads) get
        // the cap from the envelope's own `seq` and every
        // `sourceEventSeqs` member; neither can smuggle a beyond-cap value
        // into an in-memory event anymore.
        let envelope = r#"{
            "type": "turn/start",
            "seq": 9007199254740992,
            "time": 1700000000000,
            "data": {"turn": 0}
        }"#;
        serde_json::from_str::<crate::SessionEvent>(envelope).unwrap_err();
        let sourced = r#"{
            "type": "turn/start",
            "seq": 1,
            "time": 1700000000000,
            "data": {"turn": 0},
            "sourceEventSeqs": [9007199254740992]
        }"#;
        serde_json::from_str::<crate::SessionEvent>(sourced).unwrap_err();
    }

    #[test]
    fn session_seq_round_trips_at_cap() {
        let seq = SessionSeq::new(SAFE_INTEGER_MAX).expect("cap admitted");
        let json = serde_json::to_string(&seq).unwrap_or_default();
        assert_eq!(json, "9007199254740991");
        let back: SessionSeq =
            serde_json::from_str(&json).unwrap_or_else(|_| SessionSeq::new(0).expect("0 admitted"));
        assert_eq!(back, seq);
    }
}
