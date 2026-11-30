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

    /// One fresh log slice: the events plus the ordered surface seqs.
    fn read_log(&self) -> Result<(Vec<SessionEvent>, Vec<SessionSeq>), SessionClientError> {
        let mut reply = self.read(
            wire::METHOD_SESSION_READ,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        // Take the arrays out of the reply and deserialize in place: the
        // previous clone kept the whole reply tree alive alongside the
        // typed events for the duration of the restore fold.
        let events_value = reply
            .as_object_mut()
            .and_then(|object| object.remove("events"))
            .unwrap_or(serde_json::Value::Null);
        let events: Vec<SessionEvent> = serde_json::from_value(events_value)
            .map_err(|error| SessionClientError::Reply(format!("log events decode: {error}")))?;
        let surface_value = reply
            .as_object_mut()
            .and_then(|object| object.remove("surface"))
            .unwrap_or(serde_json::Value::Null);
        let seqs: Vec<u64> = serde_json::from_value(surface_value)
            .map_err(|error| SessionClientError::Reply(format!("log surface decode: {error}")))?;
        let surface = seqs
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
        let reply = self.read(
            wire::METHOD_SESSION_READ,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        serde_json::from_value(
            reply
                .get("header")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        )
        .map_err(|error| SessionClientError::Reply(format!("session header decode: {error}")))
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
        let reply = self.read(
            wire::METHOD_REQUEST_HEADER,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        serde_json::from_value(
            reply
                .get("header")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        )
        .map_err(|error| SessionClientError::Reply(error.to_string()))
    }

    fn request_context(&mut self) -> Result<Option<RequestContextData>, SessionClientError> {
        // The dedicated arm returns the folded last context, never the whole
        // log (bug.md R1: a full-log pull per request assembly).
        let reply = self.read(
            wire::METHOD_REQUEST_CONTEXT,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        match reply.get("context") {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(value) => serde_json::from_value(value.clone())
                .map(Some)
                .map_err(|error| SessionClientError::Reply(error.to_string())),
        }
    }

    fn derive_messages(&mut self) -> Result<Vec<Message>, SessionClientError> {
        let reply = self.read(
            wire::METHOD_DERIVE_MESSAGES,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        serde_json::from_value(
            reply
                .get("messages")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        )
        .map_err(|error| SessionClientError::Reply(error.to_string()))
    }

    fn tool_history(&mut self) -> Result<ToolHistory, SessionClientError> {
        let reply = self.read(
            wire::METHOD_TOOL_HISTORY,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        serde_json::from_value(
            reply
                .get("history")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        )
        .map_err(|error| SessionClientError::Reply(error.to_string()))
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
    ) -> Result<Vec<crate::runtime_context::SystemPromptNode>, SessionClientError> {
        // The dedicated arm returns only the surviving system/message nodes,
        // not the whole log or the transcript (bug.md R1). They arrive in
        // surface order, so the fold reads them directly.
        let reply = self.read(
            wire::METHOD_SYSTEM_NODES,
            &serde_json::json!({ "id": self.session_id }),
        )?;
        let events_value = reply
            .get("events")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let events: Vec<SessionEvent> = serde_json::from_value(events_value)
            .map_err(|error| SessionClientError::Reply(format!("system nodes decode: {error}")))?;
        let pairs = events.iter().map(|event| (event.seq, event));
        Ok(system_prompt_nodes(pairs))
    }
}
