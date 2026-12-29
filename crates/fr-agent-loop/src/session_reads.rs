//! The production [`SessionReads`] face over the `session-persistence`
//! service (the wire reads the driver's restore folds consume).
//!
//! The fold ownership stays with the session service: `restore` re-reads
//! the log slice (reply events plus the fr-additive ordered surface list),
//! `request_header`/`tool_history`/`surface_generation`/`derive_messages`
//! ride their dedicated service arms, and `request_context`/
//! `system_prompt_nodes` ride the dedicated folded arms
//! (`METHOD_REQUEST_CONTEXT`/`METHOD_SYSTEM_NODES`) so a per-step assembly
//! never pulls the whole log (the driver.rs:103 contract; bug.md R1).

use fr_wire::call_config::ToolHistory;
use fr_wire::event::RequestContextData;
use fr_wire::ids::SessionSeq;
use fr_wire::message::Message;
use fr_wire::services::session_persistence as wire;

use crate::driver::{RestoreView, SessionReads};
use crate::outbound::Outbound;
use crate::runtime_context::system_prompt_nodes;
use crate::session_client::SessionClientError;
use fr_wire::event::EpochHeader;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionHeader;

/// Reads one session through the `session-persistence` service.
#[derive(Debug)]
pub struct SessionReadsClient {
    outbound: Outbound,
    session_id: String,
}

impl SessionReadsClient {
    /// Builds the read face over the activation's outbound seam.
    #[must_use]
    pub fn new(outbound: Outbound, session_id: &str) -> Self {
        Self {
            outbound,
            session_id: session_id.to_owned(),
        }
    }

    /// Performs one service read, mapping failures to the client error.
    fn read(
        &self,
        method: u32,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, SessionClientError> {
        let body = serde_json::to_vec(payload)
            .map_err(|error| SessionClientError::Reply(error.to_string()))?;
        let reply = self
            .outbound
            .require(wire::SERVICE_NAME, method, &body)
            .map_err(SessionClientError::Transport)?;
        serde_json::from_slice(&reply).map_err(|error| SessionClientError::Reply(error.to_string()))
    }

    /// Performs one service read and decodes the reply directly into a typed
    /// wrapper (no intermediate `Value` tree or per-field clone).
    fn read_typed<T: serde::de::DeserializeOwned>(
        &self,
        method: u32,
        payload: &serde_json::Value,
    ) -> Result<T, SessionClientError> {
        let body = serde_json::to_vec(payload)
            .map_err(|error| SessionClientError::Reply(error.to_string()))?;
        let reply = self
            .outbound
            .require(wire::SERVICE_NAME, method, &body)
            .map_err(SessionClientError::Transport)?;
        serde_json::from_slice(&reply).map_err(|error| SessionClientError::Reply(error.to_string()))
    }

    /// One fresh log slice: the events plus the ordered surface seqs.
    ///
    /// The log is read in bounded windows so a large session's restore never
    /// crosses the host's 16 MiB ABI reply ceiling (the 2026-12-28 huge-session
    /// resume fix). The probe reads the total without serializing the
    /// transcript; each window halves on a ceiling refusal and grows back
    /// toward the default after a successful read. The surface list is the
    /// full ordered seq list carried by every window; the first window's copy
    /// is kept.
    fn read_log(&self) -> Result<(Vec<SessionEvent>, Vec<SessionSeq>), SessionClientError> {
        #[derive(serde::Deserialize)]
        struct TotalReply {
            total: u64,
        }
        #[derive(serde::Deserialize)]
        struct LogReply {
            events: Vec<SessionEvent>,
            surface: Vec<u64>,
        }
        const DEFAULT_CHUNK: u64 = 256;
        let probe: TotalReply = self.read_typed(
            wire::METHOD_SESSION_READ,
            &serde_json::json!({
                "id": self.session_id,
                "includeEvents": false,
                "includeSurface": false,
            }),
        )?;
        let total = probe.total;
        let mut events = Vec::with_capacity(usize::try_from(total).unwrap_or(0));
        let mut surface: Option<Vec<u64>> = None;
        let mut from = 0_u64;
        let mut chunk = DEFAULT_CHUNK;
        while from < total {
            let to = from.saturating_add(chunk).min(total);
            let payload = serde_json::json!({
                "id": self.session_id,
                "from": from,
                "to": to,
            });
            match self.read_typed::<LogReply>(wire::METHOD_SESSION_READ, &payload) {
                Ok(reply) => {
                    events.extend(reply.events);
                    if surface.is_none() {
                        surface = Some(reply.surface);
                    }
                    from = to;
                    if chunk < DEFAULT_CHUNK {
                        chunk = (chunk.saturating_mul(2)).min(DEFAULT_CHUNK);
                    }
                }
                Err(SessionClientError::Transport(error)) => {
                    let detail = String::from_utf8_lossy(&error.detail);
                    if chunk > 1 && fr_wire::session_read::is_reply_ceiling(&detail) {
                        chunk = (chunk / 2).max(1);
                    } else {
                        return Err(SessionClientError::Transport(error));
                    }
                }
                Err(error) => return Err(error),
            }
        }
        let surface = surface
            .unwrap_or_default()
            .into_iter()
            .map(SessionSeq::new)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| SessionClientError::Reply(format!("surface seq: {error}")))?;
        Ok((events, surface))
    }

    /// The session header as the read arm carries it (the resume
    /// assembly's cwd source — the dsh `resumeWith` meta comes from
    /// `handle.header()`).
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal.
    pub fn session_header(&self) -> Result<SessionHeader, SessionClientError> {
        #[derive(serde::Deserialize)]
        struct HeaderReply {
            header: SessionHeader,
        }
        let reply: HeaderReply = self.read_typed(
            wire::METHOD_SESSION_READ,
            &serde_json::json!({
                "id": self.session_id,
                "includeEvents": false,
                "includeSurface": false,
            }),
        )?;
        Ok(reply.header)
    }
}

impl SessionReads for SessionReadsClient {
    fn restore(&mut self) -> Result<RestoreView, SessionClientError> {
        let (events, surface) = self.read_log()?;
        Ok(RestoreView {
            events,
            surface: surface.into_iter().collect(),
        })
    }

    fn request_header(&mut self) -> Result<Option<EpochHeader>, SessionClientError> {
        #[derive(serde::Deserialize)]
        struct Reply {
            header: Option<EpochHeader>,
        }
        let reply: Reply = self.read_typed(
            wire::METHOD_REQUEST_HEADER,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        Ok(reply.header)
    }

    fn request_context(&mut self) -> Result<Option<RequestContextData>, SessionClientError> {
        // The dedicated arm returns the folded last context, never the whole
        // log (bug.md R1: a full-log pull per request assembly).
        #[derive(serde::Deserialize)]
        struct Reply {
            context: Option<RequestContextData>,
        }
        let reply: Reply = self.read_typed(
            wire::METHOD_REQUEST_CONTEXT,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        Ok(reply.context)
    }

    fn derive_messages(&mut self) -> Result<Vec<Message>, SessionClientError> {
        #[derive(serde::Deserialize)]
        struct Reply {
            messages: Vec<Message>,
        }
        let reply: Reply = self.read_typed(
            wire::METHOD_DERIVE_MESSAGES,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        Ok(reply.messages)
    }

    fn tool_history(&mut self) -> Result<ToolHistory, SessionClientError> {
        #[derive(serde::Deserialize)]
        struct Reply {
            history: ToolHistory,
        }
        let reply: Reply = self.read_typed(
            wire::METHOD_TOOL_HISTORY,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        Ok(reply.history)
    }

    fn surface_generation(&mut self) -> Result<u64, SessionClientError> {
        let reply = self.read(
            wire::METHOD_SURFACE_GENERATION,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        reply
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| SessionClientError::Reply("missing generation".to_owned()))
    }

    fn system_prompt_nodes(
        &mut self,
    ) -> Result<crate::runtime_context::SystemNodesView, SessionClientError> {
        // The dedicated arm returns only the surviving system/message nodes,
        // not the whole log or the transcript (bug.md R1). They arrive in
        // surface order, so the fold reads them directly.
        #[derive(serde::Deserialize)]
        struct Reply {
            events: Vec<SessionEvent>,
            #[serde(default)]
            surface_empty: bool,
        }
        let reply: Reply = self.read_typed(
            wire::METHOD_SYSTEM_NODES,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        let pairs = reply.events.iter().map(|event| (event.seq, event));
        Ok(crate::runtime_context::SystemNodesView {
            nodes: system_prompt_nodes(pairs),
            surface_empty: reply.surface_empty,
        })
    }

    fn system_sections(
        &mut self,
    ) -> Result<fr_system_prompt::admission::SectionAdmissions, SessionClientError> {
        #[derive(serde::Deserialize)]
        struct Reply {
            #[serde(default)]
            state: Option<fr_system_prompt::admission::SectionAdmissions>,
        }
        let body = serde_json::to_vec(&serde_json::json!({
            "id": self.session_id,
            "key": fr_system_prompt::admission::PROJECTION_KEY,
        }))
        .map_err(|error| SessionClientError::Reply(error.to_string()))?;
        let reply = self
            .outbound
            .require(
                fr_wire::services::session_projections::SERVICE_NAME,
                fr_wire::services::session_projections::METHOD_STATE_OF,
                &body,
            )
            .map_err(SessionClientError::Transport)?;
        let decoded: Reply = serde_json::from_slice(&reply)
            .map_err(|error| SessionClientError::Reply(error.to_string()))?;
        Ok(decoded.state.unwrap_or_default())
    }
}

#[cfg(test)]
mod session_reads_tests;
