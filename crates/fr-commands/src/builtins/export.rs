// Rust guideline compliant 2026-11-26
//! `/export`: the Web-only Session-log download request (dsh
//! `session-log-export/src/index.ts:79-83` verbatim).
//!
//! The command only *requests* the download: dsh registers it on the
//! host and the browser half listens for `command/executed` to start
//! the ZIP fetch. fr's `commands.execute` is a unary reply carrying the
//! name-bearing line plus `{commandId, result}`, so the browser decides
//! from its own request — no extra event face exists or is needed.
//!
//! The command is web-bundle-only (dsh mounts `session-log-export` in
//! `packages/bundle/web-app/cordis.patch.yml:76` only; the TUI has no
//! such command), so `fr-commands` registers it behind its
//! `web-commands` config switch instead of unconditionally.

use crate::types::{CommandDefinition, CommandResult, Invocation};

/// The success text (dsh verbatim).
pub const REQUESTED: &str = "Session log download requested.";

/// The path refusal (dsh verbatim).
pub const PATH_REFUSED: &str = "The Web /export command does not accept a path.";

/// The `/export` command definition: no input hint, no attachments.
#[must_use]
pub fn definition() -> CommandDefinition {
    CommandDefinition {
        definition_id: Some("fr-command-export".to_owned()),
        name: "export".to_owned(),
        description: "Download this Session log as a ZIP archive".to_owned(),
        hint: None,
        attachments: false,
        record_input: true,
        handler: std::sync::Arc::new(handler),
    }
}

/// The `/export` handler: an empty remaining input asks for the
/// download; anything else is a path the command does not accept.
///
/// The `Result` is the `Handler` contract's, not this arm's: `/export`
/// touches no service and cannot fail, but the executor invokes every
/// handler through `Result<CommandResult, String>` (the throw channel the
/// other built-ins use).
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Handler type alias requires Result; this arm has no throwing path"
)]
fn handler(invocation: &Invocation<'_>) -> Result<CommandResult, String> {
    Ok(if invocation.raw_input.trim().is_empty() {
        CommandResult::success(REQUESTED)
    } else {
        CommandResult::error(PATH_REFUSED)
    })
}

#[cfg(test)]
mod tests {
    use super::{PATH_REFUSED, REQUESTED, definition};
    use crate::types::{CommandHost, CommandResult, Invocation};
    use serde_json::Value;

    /// A host that fails every call: `/export` reaches none of them.
    struct InertHost;

    impl std::fmt::Debug for InertHost {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("InertHost")
        }
    }

    impl CommandHost for InertHost {
        fn append(&self, _session: &str, _event: &str, _data: Value) -> Result<(), String> {
            Err("the export command appends nothing".to_owned())
        }

        fn require(
            &self,
            _service: &str,
            _method: u32,
            _payload: &[u8],
        ) -> Result<Vec<u8>, String> {
            Err("the export command calls no service".to_owned())
        }

        fn emit(&self, _event: &str, _payload: &Value) {}
    }

    fn run(raw_input: &str) -> CommandResult {
        let host = InertHost;
        let invocation = Invocation {
            command_id: "cmd-test-1",
            agent: "s1",
            raw_input,
            attachments: &[],
            host: &host,
        };
        (definition().handler)(&invocation).expect("the handler never fails")
    }

    /// An empty remainder asks for the download (dsh `REQUESTS`).
    #[test]
    fn an_empty_input_requests_the_download() {
        let result = run("");
        assert_eq!(result.kind, crate::types::ResultKind::Success);
        assert_eq!(result.text.as_deref(), Some(REQUESTED));
    }

    /// Whitespace-only input is still empty (dsh `rawInput.trim()`).
    #[test]
    fn whitespace_only_input_requests_the_download() {
        assert_eq!(run("   \t").text.as_deref(), Some(REQUESTED));
    }

    /// A path argument is refused with the fixed text (dsh verbatim).
    #[test]
    fn a_path_argument_is_refused() {
        let result = run(" some/path");
        assert_eq!(result.kind, crate::types::ResultKind::Error);
        assert_eq!(result.text.as_deref(), Some(PATH_REFUSED));
    }

    /// The definition carries the dsh description and accepts neither a
    /// hint nor attachments.
    #[test]
    fn the_definition_matches_the_dsh_shape() {
        let definition = definition();
        assert_eq!(definition.name, "export");
        assert_eq!(
            definition.definition_id.as_deref(),
            Some("fr-command-export")
        );
        assert_eq!(
            definition.description,
            "Download this Session log as a ZIP archive"
        );
        assert!(definition.hint.is_none());
        assert!(!definition.attachments);
        assert!(definition.record_input);
    }
}
