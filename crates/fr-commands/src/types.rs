// Rust guideline compliant 2026-11-09
//! The command vocabulary: parsed lines, results, definitions, and the
//! host seam the handlers call services through.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One parsed command line (dsh `ParsedCommand`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCommand {
    /// The command name without the leading slash.
    pub name: String,
    /// The exact remainder after the name, separator whitespace and
    /// trailing whitespace included (never normalized).
    pub raw_input: String,
}

/// The settled result kind (dsh's closed `success | error` union).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResultKind {
    /// The handler completed its work.
    Success,
    /// The handler settled with a rendered failure.
    Error,
}

impl ResultKind {
    /// The wire word (`success`/`error`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
        }
    }
}

/// One command result (dsh `CommandResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    /// The settlement kind.
    pub kind: ResultKind,
    /// The rendered text, when the command produced one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The authoritative domain event a successful row combines with
    /// (the `/compact` summary seq).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_event_seq: Option<u64>,
}

impl CommandResult {
    /// A success with rendered text.
    #[must_use]
    pub fn success(text: impl Into<String>) -> Self {
        Self {
            kind: ResultKind::Success,
            text: Some(text.into()),
            source_event_seq: None,
        }
    }

    /// A success the transcript renders without text.
    #[must_use]
    pub const fn silent() -> Self {
        Self {
            kind: ResultKind::Success,
            text: None,
            source_event_seq: None,
        }
    }

    /// A rendered failure (the expected-error result, not a throw).
    #[must_use]
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            kind: ResultKind::Error,
            text: Some(text.into()),
            source_event_seq: None,
        }
    }

    /// Attaches the authoritative event reference.
    #[must_use]
    pub const fn with_source_event_seq(mut self, seq: u64) -> Self {
        self.source_event_seq = Some(seq);
        self
    }
}

/// The host seam: durable appends, synchronous service calls, and
/// fire-and-forget kernel events.
pub trait CommandHost: std::fmt::Debug + Send + Sync {
    /// Appends one standalone log-only event.
    ///
    /// # Errors
    ///
    /// The persistence refusal text.
    fn append(&self, session: &str, event_type: &str, data: Value) -> Result<(), String>;

    /// Performs one synchronous cross-plugin call.
    ///
    /// # Errors
    ///
    /// The transport failure text (a failed-status body for a domain
    /// refusal).
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String>;

    /// Publishes one kernel event (payload-free names ignore the value).
    fn emit(&self, event: &str, payload: &Value);

    /// The calling plugin activation id, when the host exposes it.
    fn caller_activation(&self) -> Option<u64> {
        None
    }

    /// Whether one owner activation is still alive (`None` = unknown).
    fn activation_alive(&self, _activation: u64) -> Option<bool> {
        None
    }
}

/// One handler invocation (frozen for the handler's lifetime).
pub struct Invocation<'a> {
    /// The minted lifecycle id.
    pub command_id: &'a str,
    /// The calling session identity.
    pub agent: &'a str,
    /// The exact remainder after the command name.
    pub raw_input: &'a str,
    /// The submitted attachment blocks (empty for a plain line).
    pub attachments: &'a [Value],
    /// The host seam.
    pub host: &'a dyn CommandHost,
}

impl std::fmt::Debug for Invocation<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invocation")
            .field("command_id", &self.command_id)
            .field("agent", &self.agent)
            .field("raw_input", &self.raw_input)
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

/// One command handler.
pub type Handler = dyn Fn(&Invocation<'_>) -> Result<CommandResult, String> + Send + Sync;

/// One registered command definition (the handler stays host-side; the
/// descriptor strips it).
pub struct CommandDefinition {
    /// The stable plugin-owned identity, when supplied.
    pub definition_id: Option<String>,
    /// The command name (already validated).
    pub name: String,
    /// The one-line description.
    pub description: String,
    /// The optional input hint.
    pub hint: Option<String>,
    /// Whether the command accepts attachment blocks.
    pub attachments: bool,
    /// Whether `command/run` records the raw input as `args`.
    pub record_input: bool,
    /// The handler.
    pub handler: Arc<Handler>,
}

impl std::fmt::Debug for CommandDefinition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandDefinition")
            .field("definition_id", &self.definition_id)
            .field("name", &self.name)
            .field("attachments", &self.attachments)
            .field("record_input", &self.record_input)
            .finish_non_exhaustive()
    }
}

/// One settled execution (the service reply's pair).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandExecution {
    /// The lifecycle id shared by the run/done pair.
    pub command_id: String,
    /// The settled result.
    pub result: CommandResult,
}

/// One listed descriptor (the discovery face; no handler/recordInput).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Descriptor {
    /// The command name.
    pub name: String,
    /// The one-line description.
    pub description: String,
    /// The optional input hint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// The stable plugin-owned definition identity (the dsh
    /// `CommandDescriptor.definitionId`; absent for anonymous/dynamic
    /// definitions).
    #[serde(
        default,
        rename = "definitionId",
        skip_serializing_if = "Option::is_none"
    )]
    pub definition_id: Option<String>,
}
