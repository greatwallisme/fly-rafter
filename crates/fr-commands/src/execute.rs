// Rust guideline compliant 2026-11-09
//! The command executor (the dsh `execute()` lifecycle): parse, resolve,
//! admit attachments, append `command/run`, run the handler, append
//! `command/done`, and acknowledge the submitting client.
//!
//! Admission misses (a parse miss or an unknown name) return `None` and
//! write nothing. A thrown handler settles as `kind: "error"` first and
//! then propagates. The lifecycle pair never opens a turn.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use crate::parse::parse_command;
use crate::registry::Registry;
use crate::types::{CommandExecution, CommandHost, CommandResult, Invocation};

/// The executor over one registry and one per-process instance token.
#[derive(Debug)]
pub struct Executor {
    registry: Registry,
    instance_token: String,
    next_seq: AtomicU64,
    has_attachment_store: bool,
}

impl Executor {
    /// Builds an empty executor; the attachment-store fact is the
    /// deployment's composition (tests drive the absent arm).
    #[must_use]
    pub fn new(has_attachment_store: bool) -> Self {
        let token = uuid::Uuid::new_v4().simple().to_string();
        Self {
            registry: Registry::new(),
            instance_token: token[..8].to_owned(),
            next_seq: AtomicU64::new(0),
            has_attachment_store,
        }
    }

    /// The hosted registry.
    #[must_use]
    pub const fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The hosted registry, mutable for activation-time registration.
    pub const fn registry_mut(&mut self) -> &mut Registry {
        &mut self.registry
    }

    /// Mints one lifecycle id (`cmd-<8 hex>-<monotonic seq>`; the random
    /// token keeps ids distinct across resumed sessions).
    #[must_use]
    pub fn mint_command_id(&self) -> String {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed) + 1;
        format!("cmd-{}-{seq}", self.instance_token)
    }

    /// Parses and executes one line; answers `None` for an admission
    /// miss and `Err` for a thrown handler (after its error settlement).
    ///
    /// # Errors
    ///
    /// The `command/run` append refusal, a thrown handler's message, or
    /// the `command/done` append refusal on the success path.
    pub fn execute(
        &self,
        host: &dyn CommandHost,
        agent: &str,
        line: &str,
        attachments: &[Value],
    ) -> Result<Option<CommandExecution>, String> {
        let Some(parsed) = parse_command(line) else {
            return Ok(None);
        };
        let Some(definition) = self.registry.find(agent, &parsed.name) else {
            return Ok(None);
        };
        let command_id = self.mint_command_id();
        let mut run = json!({
            "commandId": command_id,
            "name": definition.name,
            "source": { "kind": "user" },
        });
        if definition.record_input {
            run["args"] = json!(parsed.raw_input);
        }
        host.append(agent, "command/run", run)?;
        if !attachments.is_empty() {
            let refusal = if definition.attachments {
                if self.has_attachment_store {
                    None
                } else {
                    Some(format!(
                        "/{}: attachments are unavailable because no attachment store is composed",
                        definition.name
                    ))
                }
            } else {
                Some(format!("/{} does not accept attachments", definition.name))
            };
            if let Some(text) = refusal {
                return Self::settle(host, agent, &command_id, CommandResult::error(text))
                    .map(Some);
            }
        }
        let invocation = Invocation {
            command_id: &command_id,
            agent,
            raw_input: &parsed.raw_input,
            attachments,
            host,
        };
        match (definition.handler)(&invocation) {
            Ok(result) => {
                let execution = Self::settle(host, agent, &command_id, result)?;
                host.emit(
                    fr_wire::services::events::EVENT_COMMAND_EXECUTED,
                    &json!({
                        "sessionId": agent,
                        "name": definition.name,
                        "result": execution.result,
                    }),
                );
                Ok(Some(execution))
            }
            Err(message) => {
                // The thrown handler settles first and then propagates;
                // a settlement append failure is contained (the dsh
                // `settleThrown` arm — the handler error stays
                // authoritative).
                let _ignored = host.append(
                    agent,
                    "command/done",
                    done_data(&command_id, &CommandResult::error(message.clone())),
                );
                Err(message)
            }
        }
    }

    /// Appends the settlement and pairs it with the run id.
    fn settle(
        host: &dyn CommandHost,
        agent: &str,
        command_id: &str,
        result: CommandResult,
    ) -> Result<CommandExecution, String> {
        host.append(agent, "command/done", done_data(command_id, &result))?;
        Ok(CommandExecution {
            command_id: command_id.to_owned(),
            result,
        })
    }
}

/// The `command/done` payload (the optional keys stay absent).
fn done_data(command_id: &str, result: &CommandResult) -> Value {
    let mut data = json!({
        "commandId": command_id,
        "kind": result.kind.as_str(),
    });
    if let Some(text) = &result.text {
        data["text"] = json!(text);
    }
    if let Some(seq) = result.source_event_seq {
        data["sourceEventSeq"] = json!(seq);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::Executor;
    use crate::types::{CommandDefinition, CommandHost, CommandResult};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Default)]
    struct FakeHost {
        appends: Mutex<Vec<(String, String, Value)>>,
        emits: Mutex<Vec<(String, Value)>>,
    }

    impl CommandHost for FakeHost {
        fn append(&self, session: &str, event_type: &str, data: Value) -> Result<(), String> {
            self.appends.lock().expect("appends").push((
                session.to_owned(),
                event_type.to_owned(),
                data,
            ));
            Ok(())
        }

        fn require(
            &self,
            _service: &str,
            _method: u32,
            _payload: &[u8],
        ) -> Result<Vec<u8>, String> {
            Err("no services in this test".to_owned())
        }

        fn emit(&self, event: &str, payload: &Value) {
            self.emits
                .lock()
                .expect("emits")
                .push((event.to_owned(), payload.clone()));
        }
    }

    fn definition(
        name: &str,
        handler: impl Fn(&crate::types::Invocation<'_>) -> Result<CommandResult, String>
        + Send
        + Sync
        + 'static,
    ) -> CommandDefinition {
        CommandDefinition {
            definition_id: None,
            name: name.to_owned(),
            description: "test command".to_owned(),
            hint: None,
            attachments: false,
            record_input: true,
            handler: Arc::new(handler),
        }
    }

    #[test]
    fn logs_a_paired_run_and_done_and_acknowledges_the_client() {
        let mut executor = Executor::new(true);
        executor
            .registry_mut()
            .register_global(definition("alpha", |invocation| {
                assert_eq!(invocation.raw_input, " one");
                Ok(CommandResult::success("done"))
            }))
            .expect("register");
        let host = FakeHost::default();
        let execution = executor
            .execute(&host, "s", "/alpha one", &[])
            .expect("executes")
            .expect("matched");
        let appends = host.appends.lock().expect("appends").clone();
        assert_eq!(appends.len(), 2);
        assert_eq!(appends[0].1, "command/run");
        assert_eq!(appends[0].2["name"], json!("alpha"));
        assert_eq!(appends[0].2["args"], json!(" one"));
        assert_eq!(appends[0].2["source"], json!({ "kind": "user" }));
        assert_eq!(appends[1].1, "command/done");
        assert_eq!(appends[1].2["kind"], json!("success"));
        assert_eq!(appends[1].2["text"], json!("done"));
        assert_eq!(appends[0].2["commandId"], appends[1].2["commandId"]);
        assert!(execution.command_id.starts_with("cmd-"));
        let emits = host.emits.lock().expect("emits").clone();
        assert_eq!(emits.len(), 1);
        assert_eq!(emits[0].0, "command/executed");
        assert_eq!(emits[0].1["sessionId"], json!("s"));
    }

    #[test]
    fn record_input_false_omits_args_but_delivers_the_raw_input() {
        let mut executor = Executor::new(true);
        let mut feedback = definition("feedback", |invocation| {
            assert_eq!(invocation.raw_input, " hello");
            Ok(CommandResult::success("recorded"))
        });
        feedback.record_input = false;
        executor
            .registry_mut()
            .register_global(feedback)
            .expect("register");
        let host = FakeHost::default();
        executor
            .execute(&host, "s", "/feedback hello", &[])
            .expect("executes");
        let appends = host.appends.lock().expect("appends").clone();
        assert_eq!(appends[0].2.get("args"), None);
    }

    #[test]
    fn admission_misses_write_nothing() {
        let mut executor = Executor::new(true);
        executor
            .registry_mut()
            .register_global(definition("alpha", |_| Ok(CommandResult::silent())))
            .expect("register");
        let host = FakeHost::default();
        assert!(
            executor
                .execute(&host, "s", "/unknown", &[])
                .expect("none")
                .is_none()
        );
        assert!(
            executor
                .execute(&host, "s", "/1bad", &[])
                .expect("none")
                .is_none()
        );
        assert!(host.appends.lock().expect("appends").is_empty());
        assert!(host.emits.lock().expect("emits").is_empty());
    }

    #[test]
    fn attachment_refusals_settle_after_the_run() {
        let mut executor = Executor::new(true);
        executor
            .registry_mut()
            .register_global(definition("alpha", |_| Ok(CommandResult::silent())))
            .expect("register");
        let host = FakeHost::default();
        let execution = executor
            .execute(
                &host,
                "s",
                "/alpha",
                &[json!({ "type": "text", "text": "x" })],
            )
            .expect("executes")
            .expect("matched");
        assert_eq!(
            execution.result.text.as_deref(),
            Some("/alpha does not accept attachments")
        );
        assert_eq!(execution.result.kind.as_str(), "error");

        let mut executor = Executor::new(false);
        let mut open = definition("goal", |_| Ok(CommandResult::silent()));
        open.attachments = true;
        executor
            .registry_mut()
            .register_global(open)
            .expect("register");
        let host = FakeHost::default();
        let execution = executor
            .execute(
                &host,
                "s",
                "/goal x",
                &[json!({ "type": "text", "text": "x" })],
            )
            .expect("executes")
            .expect("matched");
        assert_eq!(
            execution.result.text.as_deref(),
            Some("/goal: attachments are unavailable because no attachment store is composed")
        );
    }

    #[test]
    fn a_thrown_handler_logs_an_error_settlement_and_propagates() {
        let mut executor = Executor::new(true);
        executor
            .registry_mut()
            .register_global(definition("alpha", |_| Err("boom".to_owned())))
            .expect("register");
        let host = FakeHost::default();
        let error = executor
            .execute(&host, "s", "/alpha", &[])
            .expect_err("propagates");
        assert_eq!(error, "boom");
        let appends = host.appends.lock().expect("appends").clone();
        assert_eq!(appends[1].2["kind"], json!("error"));
        assert_eq!(appends[1].2["text"], json!("boom"));
    }
}
