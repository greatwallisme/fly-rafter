//! The canonical session header and its origin classification (dsh
//! `SessionHeader`/`SessionOrigin`, `packages/core/session/src/types.ts`).
//!
//! Split from `event.rs` so the event envelope module stays within the
//! production size threshold; `event.rs` re-exports both types so existing
//! `fr_wire::event::SessionHeader` paths keep resolving.

#![forbid(unsafe_code)]

use crate::ids::SessionId;
use serde::{Deserialize, Serialize};

/// Canonical session-owner metadata header (logical `SessionHeader`); kept
/// outside the event log. The physical header line (delegationDepth always
/// present) is a persistence-layer shape.
///
/// Deserialization admits version 4 only: the field is always 4 today, and
/// a header carrying any other version is a foreign format the reader must
/// refuse rather than construct (the persistence layer's
/// `refuse_foreign_format_version` covers the physical path, this covers
/// every non-persisted entry face — foundation.md item 14, same admission
/// shape as the seq newtypes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHeader {
    /// Logical format version (`SESSION_FORMAT_VERSION`, always 4 today).
    pub version: u64,
    /// The session's id, mirroring the session's single durable copy.
    pub id: SessionId,
    /// Non-negative safe-integer Unix epoch milliseconds at creation.
    pub created_at: i64,
    /// Absolute working directory the session was created in, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The session this one was forked from (seed lineage), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session: Option<SessionId>,
    /// Whether this session contains a fork-inherited event prefix.
    pub is_seeded: bool,
    /// Coarse product classification for a subagent child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Delegation depth: absent (zero) at top level, parent depth + 1 for a
    /// subagent child; persisted so a recursion budget survives restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_depth: Option<u64>,
    /// Id of the agent preset this session's agent was composed from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_preset: Option<String>,
}

impl<'de> Deserialize<'de> for SessionHeader {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RawHeader {
            version: u64,
            id: SessionId,
            created_at: i64,
            #[serde(default)]
            cwd: Option<String>,
            #[serde(default)]
            parent_session: Option<SessionId>,
            is_seeded: bool,
            #[serde(default)]
            origin: Option<Origin>,
            #[serde(default)]
            delegation_depth: Option<u64>,
            #[serde(default)]
            agent_preset: Option<String>,
        }
        const CURRENT_FORMAT_VERSION: u64 = 4;
        let raw = RawHeader::deserialize(deserializer)?;
        if raw.version != CURRENT_FORMAT_VERSION {
            return Err(serde::de::Error::custom(format!(
                "unsupported session format version {} (this build reads version {CURRENT_FORMAT_VERSION})",
                raw.version
            )));
        }
        Ok(Self {
            version: raw.version,
            id: raw.id,
            created_at: raw.created_at,
            cwd: raw.cwd,
            parent_session: raw.parent_session,
            is_seeded: raw.is_seeded,
            origin: raw.origin,
            delegation_depth: raw.delegation_depth,
            agent_preset: raw.agent_preset,
        })
    }
}

/// Coarse product classification of a session's creation origin (dsh
/// `SessionOrigin`, `packages/core/session/src/types.ts:155`).
///
/// Only [`Origin::Subagent`] classifies a subagent child; `side` (a side
/// conversation `/side` forks) and `rewind` (a child that takes its source's
/// place after a retracted message) are presentation metadata and list like
/// ordinary Sessions. Presence of `parentSession` alone never classifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    /// Created as a subagent child.
    #[serde(rename = "subagent")]
    Subagent,
    /// A side conversation forked from its source.
    #[serde(rename = "side")]
    Side,
    /// A child that takes its source's place after a retracted message.
    #[serde(rename = "rewind")]
    Rewind,
}

impl Origin {
    /// The wire spelling of this origin (the dsh `SessionOrigin` literal).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Subagent => "subagent",
            Self::Side => "side",
            Self::Rewind => "rewind",
        }
    }

    /// The origin a header `origin` string denotes; `None` for any other
    /// value, which the header codecs refuse rather than guess.
    #[must_use]
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "subagent" => Some(Self::Subagent),
            "side" => Some(Self::Side),
            "rewind" => Some(Self::Rewind),
            _ => None,
        }
    }

    /// Whether this origin classifies the session as a subagent child.
    #[must_use]
    pub const fn is_subagent(self) -> bool {
        matches!(self, Self::Subagent)
    }
}

#[cfg(test)]
mod tests;
