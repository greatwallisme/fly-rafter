// Rust guideline compliant 2026-12-30
//! Tests for the `session_send_message` body.
use std::cell::RefCell;
use std::collections::BTreeSet;

use serde_json::json;

use super::*;

#[derive(Default)]
struct FakeBackend {
    archived: RefCell<BTreeSet<String>>,
    archived_on_resolve: RefCell<Option<String>>,
    resolve: RefCell<Option<Result<(), ResolveFailure>>>,
    resolved: RefCell<Vec<String>>,
    steered: RefCell<Vec<(String, Value)>>,
    steer_failure: RefCell<Option<String>>,
    aborted: bool,
}

impl ControlBackend for FakeBackend {
    fn resolve_agent(&self, session_id: &str) -> Result<(), ResolveFailure> {
        self.resolved.borrow_mut().push(session_id.to_owned());
        if let Some(id) = self.archived_on_resolve.borrow().as_ref() {
            self.archived.borrow_mut().insert(id.clone());
        }
        self.resolve.borrow().clone().unwrap_or(Ok(()))
    }

    fn archived_session_ids(&self) -> Result<Vec<String>, String> {
        Ok(self.archived.borrow().iter().cloned().collect())
    }

    fn steer(&self, session_id: &str, message: &Value) -> Result<(), String> {
        if let Some(failure) = self.steer_failure.borrow().as_ref() {
            return Err(failure.clone());
        }
        self.steered
            .borrow_mut()
            .push((session_id.to_owned(), message.clone()));
        Ok(())
    }

    fn aborted(&self, _token: Option<u64>) -> bool {
        self.aborted
    }
}

#[test]
fn delivers_to_another_session_under_the_real_sender() {
    let backend = FakeBackend::default();
    let result = execute(
        &backend,
        &json!({ "session_id": "recipient", "message": "  Please review.\nKeep the context.  ", "sender": "forged" }),
        Some("sender"),
        None,
    )
    .expect("delivered");
    let message_id = result["message_id"]
        .as_str()
        .expect("message id")
        .to_owned();
    assert_ne!(message_id, "");
    assert_eq!(backend.resolved.borrow().as_slice(), ["recipient"]);
    let steered = backend.steered.borrow();
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0].0, "recipient");
    let message = &steered[0].1;
    assert_eq!(message["role"], json!("user"));
    assert_eq!(message["id"], json!(message_id));
    assert_eq!(
        message["source"],
        json!({ "kind": "agent-message", "form": "relay", "senderSessionId": "sender" })
    );
    assert_eq!(
        message["content"],
        json!([
            { "type": "text", "text": "Session sender sent a message: " },
            { "type": "text", "text": "  Please review.\nKeep the context.  " },
        ])
    );
}

#[test]
fn rejects_blank_messages_before_activation() {
    for message in ["", " ", "\t\n"] {
        let backend = FakeBackend::default();
        let error = execute(
            &backend,
            &json!({ "session_id": "recipient", "message": message }),
            Some("sender"),
            None,
        )
        .expect_err("blank");
        assert_eq!(error.name, "ToolArgsError");
        assert_eq!(error.code.as_deref(), Some("INVALID_ARGS"));
        assert!(backend.resolved.borrow().is_empty());
    }
}

#[test]
fn requires_a_calling_agent_and_refuses_self() {
    let backend = FakeBackend::default();
    let missing = execute(
        &backend,
        &json!({ "session_id": "recipient", "message": "Hello" }),
        None,
        None,
    )
    .expect_err("no caller");
    assert_eq!(missing.name, "ToolContextUnavailableError");
    assert_eq!(missing.code.as_deref(), Some("TOOL_CONTEXT_UNAVAILABLE"));
    let own = execute(
        &backend,
        &json!({ "session_id": "sender", "message": "Hello" }),
        Some("sender"),
        None,
    )
    .expect_err("self");
    assert_eq!(own.name, "SessionMessageError");
    assert_eq!(own.code.as_deref(), Some(CODE_SELF));
    assert!(backend.resolved.borrow().is_empty());
}

#[test]
fn rejects_archived_targets_before_and_after_resolution() {
    let backend = FakeBackend::default();
    backend.archived.borrow_mut().insert("recipient".to_owned());
    let error = execute(
        &backend,
        &json!({ "session_id": "recipient", "message": "Hello" }),
        Some("sender"),
        None,
    )
    .expect_err("archived");
    assert_eq!(error.code.as_deref(), Some(CODE_ARCHIVED));
    assert!(backend.resolved.borrow().is_empty());

    let backend = FakeBackend {
        archived_on_resolve: RefCell::new(Some("recipient".to_owned())),
        ..FakeBackend::default()
    };
    let error = execute(
        &backend,
        &json!({ "session_id": "recipient", "message": "Hello" }),
        Some("sender"),
        None,
    )
    .expect_err("archived during resolve");
    assert_eq!(error.code.as_deref(), Some(CODE_ARCHIVED));
    assert!(backend.steered.borrow().is_empty());
}

#[test]
fn reports_subagent_targets_and_keeps_controller_failures() {
    let backend = FakeBackend::default();
    *backend.resolve.borrow_mut() = Some(Err(ResolveFailure::SubagentOwned));
    let error = execute(
        &backend,
        &json!({ "session_id": "child", "message": "Hello" }),
        Some("sender"),
        None,
    )
    .expect_err("subagent");
    assert_eq!(error.name, "SessionMessageError");
    assert_eq!(error.code.as_deref(), Some(CODE_SUBAGENT_OWNED));
    assert_eq!(
        error.message,
        "session \"child\" is not available to session_send_message"
    );

    let backend = FakeBackend::default();
    *backend.resolve.borrow_mut() = Some(Err(ResolveFailure::NotFound(
        "session \"missing\" not found".to_owned(),
    )));
    let error = execute(
        &backend,
        &json!({ "session_id": "missing", "message": "Hello" }),
        Some("sender"),
        None,
    )
    .expect_err("missing");
    assert_eq!(error.code.as_deref(), Some("session/not-found"));
}

#[test]
fn stops_at_abort_and_reports_an_inbox_write_failure() {
    let backend = FakeBackend {
        aborted: true,
        ..FakeBackend::default()
    };
    let error = execute(
        &backend,
        &json!({ "session_id": "recipient", "message": "Hello" }),
        Some("sender"),
        Some(7),
    )
    .expect_err("aborted");
    assert_eq!(error.name, "AbortError");
    assert_eq!(error.code.as_deref(), Some("ABORTED"));
    assert!(backend.steered.borrow().is_empty());

    let backend = FakeBackend::default();
    *backend.steer_failure.borrow_mut() = Some("inbox write failed".to_owned());
    let error = execute(
        &backend,
        &json!({ "session_id": "recipient", "message": "Hello" }),
        Some("sender"),
        None,
    )
    .expect_err("write failed");
    assert_eq!(error.message, "inbox write failed");
}
