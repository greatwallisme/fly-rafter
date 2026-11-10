// Rust guideline compliant 2026-11-09
//! `/compact`: one manual compaction below the automatic threshold (dsh
//! `command-compact`; the texts mirror `fr-compaction`'s `command_face`
//! constants and are pinned by tests on both sides).

use serde_json::Value;

use crate::builtins::call;
use crate::types::{CommandDefinition, CommandResult, Invocation};

/// The argument refusal.
pub const USAGE: &str = "Usage: /compact (no arguments)";

/// The no-range outcome text.
pub const NO_COMPACTABLE: &str = "No compactable history yet.";

/// The classified busy text.
pub const BUSY: &str = "Compaction is unavailable because this process has an active compaction, or the agent is not idle.";

/// The classified cancelled text.
pub const CANCELLED: &str = "Compaction cancelled.";

/// The classified changed text.
pub const CHANGED: &str = "The history selected for compaction changed before it could be replaced. The attempt is recorded in the session log.";

/// The classified summary text.
pub const SUMMARY: &str =
    "Compaction could not produce a useful summary. The attempt is recorded in the session log.";

/// The classified commit text.
pub const COMMIT: &str = "Compaction did not finish cleanly; some session history may have changed. Inspect the current session state before retrying.";

/// The classified persistence text.
pub const PERSISTENCE: &str = "Compaction finished, but the session could not be saved.";

/// The `/compact` command definition (no input hint, no attachments).
#[must_use]
pub fn definition() -> CommandDefinition {
    CommandDefinition {
        definition_id: Some("fr-command-compact".to_owned()),
        name: "compact".to_owned(),
        description: "Compact older conversation history".to_owned(),
        hint: None,
        attachments: false,
        record_input: true,
        handler: std::sync::Arc::new(handler),
    }
}

/// The success text (`Compacted N history items (~M tokens).`).
#[must_use]
pub fn success_text(shadowed_count: u64, shadowed_token_count: u64) -> String {
    format!("Compacted {shadowed_count} history items (~{shadowed_token_count} tokens).")
}

/// One classified failure's presentation.
#[must_use]
pub fn expected_failure_text(code: &str) -> Option<&'static str> {
    Some(match code {
        "busy" => BUSY,
        "cancelled" => CANCELLED,
        "changed" => CHANGED,
        "summary" => SUMMARY,
        "commit" => COMMIT,
        "persistence" => PERSISTENCE,
        _ => return None,
    })
}

/// Parses the classified failure code out of a failed-status detail
/// (`{"error": "{\"manualCompactionError\": {...}}"}`).
fn manual_code(detail: &str) -> Option<String> {
    let outer: Value = serde_json::from_str(detail).ok()?;
    let inner = outer.get("error")?.as_str()?;
    let document: Value = serde_json::from_str(inner).ok()?;
    document
        .pointer("/manualCompactionError/code")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The `/compact` handler.
fn handler(invocation: &Invocation<'_>) -> Result<CommandResult, String> {
    if !invocation.raw_input.trim().is_empty() {
        return Ok(CommandResult::error(USAGE));
    }
    let reply = match call(
        invocation.host,
        fr_wire::services::compaction::SERVICE_NAME,
        fr_wire::services::compaction::METHOD_COMPACT_NOW,
        &serde_json::json!({
            "sessionId": invocation.agent,
            "sourceCommandId": invocation.command_id,
        }),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            if let Some(text) = manual_code(&error).and_then(|code| expected_failure_text(&code)) {
                return Ok(CommandResult::error(text));
            }
            return Err(error);
        }
    };
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    if result.is_null() {
        return Ok(CommandResult::success(NO_COMPACTABLE));
    }
    let count = result
        .get("shadowedSeqs")
        .and_then(Value::as_array)
        .map_or(0, |seqs| u64::try_from(seqs.len()).unwrap_or(u64::MAX));
    let tokens = result
        .get("shadowedTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut result = CommandResult::success(success_text(count, tokens));
    if let Some(seq) = reply.pointer("/result/summarySeq").and_then(Value::as_u64) {
        result = result.with_source_event_seq(seq);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{
        BUSY, CANCELLED, CHANGED, COMMIT, NO_COMPACTABLE, PERSISTENCE, SUMMARY, USAGE, definition,
        success_text,
    };
    use crate::types::{CommandHost, Invocation};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    #[test]
    fn texts_match_the_compaction_command_face() {
        assert_eq!(USAGE, "Usage: /compact (no arguments)");
        assert_eq!(NO_COMPACTABLE, "No compactable history yet.");
        assert_eq!(
            success_text(4, 240_000),
            "Compacted 4 history items (~240000 tokens)."
        );
        assert_eq!(
            BUSY,
            "Compaction is unavailable because this process has an active compaction, or the \
             agent is not idle."
        );
        assert_eq!(CANCELLED, "Compaction cancelled.");
        assert!(CHANGED.starts_with("The history selected for compaction changed"));
        assert!(SUMMARY.starts_with("Compaction could not produce a useful summary."));
        assert!(COMMIT.starts_with("Compaction did not finish cleanly;"));
        assert!(
            PERSISTENCE.starts_with("Compaction finished, but the session could not be saved.")
        );
    }

    /// Records the compact-now request payloads crossing the host seam so
    /// the wire face (camelCase keys, per the `fr-compaction` request
    /// mirror) stays pinned against the `snake_case` regression.
    #[derive(Debug, Default)]
    struct RecordingHost {
        requires: Mutex<Vec<Value>>,
    }

    impl CommandHost for RecordingHost {
        fn append(&self, _session: &str, _event_type: &str, _data: Value) -> Result<(), String> {
            Ok(())
        }

        fn require(&self, _service: &str, _method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
            self.requires
                .lock()
                .expect("requires")
                .push(serde_json::from_slice(payload).expect("compact-now payload decodes"));
            Ok(br#"{"result":null}"#.to_vec())
        }

        fn emit(&self, _event: &str, _payload: &Value) {}
    }

    #[test]
    fn compact_now_request_uses_wire_camel_case_keys() {
        let host = Arc::new(RecordingHost::default());
        let invocation = Invocation {
            command_id: "cmd-1",
            agent: "s1",
            raw_input: "",
            attachments: &[],
            host: &*host,
        };
        let handler = definition().handler;
        handler(&invocation).expect("handler succeeds");
        let requires = host.requires.lock().expect("requires").clone();
        assert_eq!(requires.len(), 1);
        assert_eq!(requires[0]["sessionId"], json!("s1"));
        assert_eq!(requires[0]["sourceCommandId"], json!("cmd-1"));
    }
}
