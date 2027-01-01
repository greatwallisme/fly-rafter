// Rust guideline compliant 2026-11-09
//! The command executor (the dsh `execute()` lifecycle): parse, resolve,
//! admit attachments, append `command/run`, run the handler, append
//! `command/done`, and acknowledge the submitting client.
//!
//! Admission misses (a parse miss or an unknown name) return `None` and
//! write nothing. A thrown handler settles as `kind: "error"` first and
//! then propagates. The lifecycle pair never opens a turn.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use fr_wire::services::commands::{CommandEndpoint, RegisterRequest};
use serde_json::{Value, json};

use crate::parse::parse_command;
use crate::registry::{Registry, duplicate_global, duplicate_scoped};
use crate::types::{
    CommandExecution, CommandHost, CommandResult, Descriptor, Invocation, ParsedCommand,
};

/// The admitted command attachments or the already-settled refusal.
enum Admitted {
    /// Durable image blocks in submission order.
    Blocks(Vec<Value>),
    /// The execution settled as an error before the handler ran.
    Settled(CommandExecution),
}

/// Extracts the `attachmentError.message` an attachments-store failure
/// carries (the dsh `AttachmentError` branch).
fn attachment_error_message(error: &str) -> Option<String> {
    let inner = fr_wire::outbound::error_message(error);
    let parsed: Value = serde_json::from_str(&inner).ok()?;
    parsed
        .pointer("/attachmentError/message")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The executor over one registry and one per-process instance token.
#[derive(Debug)]
pub struct Executor {
    registry: Registry,
    instance_token: String,
    next_seq: AtomicU64,
    has_attachment_store: bool,
    dynamic: Mutex<DynamicRegistry>,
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
            dynamic: Mutex::new(DynamicRegistry::default()),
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
        if let Some(definition) = self.registry.find(agent, &parsed.name) {
            return self.execute_definition(host, agent, &parsed, &definition, attachments);
        }
        if let Some(command) = self.dynamic_command(host, agent, &parsed.name) {
            return self.execute_dynamic(host, agent, &parsed, &command, attachments);
        }
        Ok(None)
    }

    /// Admits the submitted command attachments into durable blocks (the
    /// dsh `admitCommandAttachments` / executor admission step): the
    /// declaration and store presence settle as error results first, then
    /// each encoded image block is validated and published in order
    /// through the attachment store; an `AttachmentError` settles as the
    /// command error result, while any other transport/storage failure
    /// settles the error and propagates (the dsh `settleThrown` arm).
    #[expect(
        clippy::too_many_arguments,
        reason = "the admission carries the request frame identity, the command name/flags, and the raw attachments in one flow"
    )]
    fn admit_attachments(
        &self,
        host: &dyn CommandHost,
        agent: &str,
        command_id: &str,
        name: &str,
        accepts: bool,
        attachments: &[Value],
        dynamic: bool,
    ) -> Result<Admitted, String> {
        if attachments.is_empty() {
            return Ok(Admitted::Blocks(Vec::new()));
        }
        let refusal = if !accepts {
            Some(format!("/{name} does not accept attachments"))
        } else if !self.has_attachment_store {
            Some(format!(
                "/{name}: attachments are unavailable because no attachment store is composed"
            ))
        } else {
            None
        };
        if let Some(text) = refusal {
            let execution = if dynamic {
                Self::settle_dynamic(host, agent, command_id, CommandResult::error(text))
            } else {
                Self::settle(host, agent, command_id, CommandResult::error(text))
            }?;
            return Ok(Admitted::Settled(execution));
        }
        let mut images = Vec::with_capacity(attachments.len());
        for attachment in attachments {
            let Some(object) = attachment.as_object() else {
                return Self::settle_thrown(
                    host,
                    agent,
                    command_id,
                    dynamic,
                    format!(
                        "/{name}: attachment must be an encoded image block with data, mediaType and optional name"
                    ),
                );
            };
            let valid = object.get("type").and_then(Value::as_str) == Some("image")
                && object.get("data").is_some_and(Value::is_string)
                && object.get("mediaType").is_some_and(Value::is_string)
                && object.get("name").is_none_or(Value::is_string);
            if !valid {
                return Self::settle_thrown(
                    host,
                    agent,
                    command_id,
                    dynamic,
                    format!(
                        "/{name}: attachment must be an encoded image block with data, mediaType and optional name"
                    ),
                );
            }
            let mut image = json!({
                "data": object.get("data"),
                "mediaType": object.get("mediaType"),
            });
            if let Some(name) = object.get("name") {
                image["name"] = name.clone();
            }
            images.push(image);
        }
        let payload = serde_json::to_vec(&json!({ "images": images }))
            .map_err(|error| format!("attachment admission payload encode failed: {error}"))?;
        match host.require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_SAVE_IMAGES,
            &payload,
        ) {
            Ok(reply) => {
                let refs = serde_json::from_slice::<Value>(&reply)
                    .ok()
                    .and_then(|value| value.get("refs").and_then(Value::as_array).cloned());
                let Some(refs) = refs.filter(|refs| refs.len() == attachments.len()) else {
                    return Self::settle_thrown(
                        host,
                        agent,
                        command_id,
                        dynamic,
                        format!("/{name}: unable to persist the command image batch"),
                    );
                };
                let blocks = refs
                    .into_iter()
                    .map(|reference| json!({ "type": "image", "attachment": reference }))
                    .collect();
                Ok(Admitted::Blocks(blocks))
            }
            Err(error) => {
                if let Some(message) = attachment_error_message(&error) {
                    let execution = if dynamic {
                        Self::settle_dynamic(host, agent, command_id, CommandResult::error(message))
                    } else {
                        Self::settle(host, agent, command_id, CommandResult::error(message))
                    }?;
                    return Ok(Admitted::Settled(execution));
                }
                Self::settle_thrown(host, agent, command_id, dynamic, error)
            }
        }
    }

    /// Appends the contained error settlement and propagates the failure
    /// (the dsh `settleThrown` arm).
    fn settle_thrown<T>(
        host: &dyn CommandHost,
        agent: &str,
        command_id: &str,
        dynamic: bool,
        error: String,
    ) -> Result<T, String> {
        let settlement = if dynamic {
            Self::settle_dynamic(host, agent, command_id, CommandResult::error(error.clone()))
        } else {
            Self::settle(host, agent, command_id, CommandResult::error(error.clone()))
        };
        if let Err(append_error) = settlement {
            let mut err = std::io::stderr().lock();
            let _ = std::io::Write::write_fmt(
                &mut err,
                format_args!(
                    "fr: commands: command/done settlement append failed for {command_id}: {append_error}\n"
                ),
            );
        }
        Err(error)
    }

    /// Executes one statically registered definition.
    fn execute_definition(
        &self,
        host: &dyn CommandHost,
        agent: &str,
        parsed: &ParsedCommand,
        definition: &std::sync::Arc<crate::types::CommandDefinition>,
        attachments: &[Value],
    ) -> Result<Option<CommandExecution>, String> {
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
        let attachments = match self.admit_attachments(
            host,
            agent,
            &command_id,
            &definition.name,
            definition.attachments,
            attachments,
            false,
        )? {
            Admitted::Blocks(blocks) => blocks,
            Admitted::Settled(execution) => return Ok(Some(execution)),
        };
        let invocation = Invocation {
            command_id: &command_id,
            agent,
            raw_input: &parsed.raw_input,
            attachments: &attachments,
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

    /// Registers one endpoint-backed dynamic command.
    ///
    /// # Errors
    ///
    /// The validation, duplicate, or scope refusal text.
    pub fn register_dynamic(
        &self,
        host: &dyn CommandHost,
        request: &RegisterRequest,
    ) -> Result<u64, String> {
        let mut dynamic = self
            .dynamic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        dynamic.prune(host);
        if !crate::registry::name_is_valid(&request.name) {
            return Err(format!(
                "command name \"{}\" must match {}",
                request.name,
                crate::registry::COMMAND_NAME_PATTERN
            ));
        }
        if request.description.trim().is_empty() {
            return Err(format!(
                "command \"{}\" description must not be empty",
                request.name
            ));
        }
        if request
            .hint
            .as_ref()
            .is_some_and(|hint| hint.trim().is_empty())
        {
            return Err(format!(
                "command \"{}\" input hint must not be empty",
                request.name
            ));
        }
        if request.endpoint.service.trim().is_empty() {
            return Err(format!(
                "command \"{}\" dynamic endpoint requires a service name",
                request.name
            ));
        }
        let scope = request.agent.as_deref().filter(|agent| !agent.is_empty());
        if request.agent.as_deref().is_some_and(str::is_empty) {
            return Err("dynamic command agent scope must not be empty".to_owned());
        }
        if scope.is_none() {
            if self.registry.contains_global(&request.name) || dynamic.contains(None, &request.name)
            {
                return Err(duplicate_global(&request.name));
            }
        } else if let Some(agent) = scope {
            if self.registry.contains_scoped(agent, &request.name)
                || dynamic.contains(Some(agent), &request.name)
            {
                return Err(duplicate_scoped(&request.name));
            }
            if self.registry.contains_global(&request.name) {
                return Err(duplicate_global(&request.name));
            }
        }
        let token = dynamic.next_token.saturating_add(1);
        dynamic.next_token = token;
        dynamic.entries.insert(
            token,
            DynamicCommand {
                owner: host.caller_activation(),
                agent: scope.map(str::to_owned),
                name: request.name.clone(),
                description: request.description.clone(),
                hint: request.hint.clone(),
                endpoint: request.endpoint.clone(),
                record_input: request.record_input.unwrap_or(true),
                attachments: request.attachments.unwrap_or(false),
            },
        );
        drop(dynamic);
        Ok(token)
    }

    /// Removes one dynamic command by token.
    pub fn unregister_dynamic(&self, token: u64) -> bool {
        self.dynamic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .remove(&token)
            .is_some()
    }

    /// Lists effective command descriptors (static + dynamic). Static
    /// definitions and scoped definitions take precedence over same-named
    /// dynamic or global ones, matching [`Self::execute`].
    #[must_use]
    pub fn list_commands(&self, host: &dyn CommandHost, agent: &str) -> Vec<Descriptor> {
        let mut merged: BTreeMap<String, Descriptor> = BTreeMap::new();
        {
            let mut dynamic = self
                .dynamic
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            dynamic.prune(host);
            for descriptor in dynamic.descriptors(agent) {
                merged.insert(descriptor.name.clone(), descriptor);
            }
        }
        for descriptor in self.registry.list(agent) {
            merged.insert(descriptor.name.clone(), descriptor);
        }
        merged.into_values().collect()
    }

    fn dynamic_command(
        &self,
        host: &dyn CommandHost,
        agent: &str,
        name: &str,
    ) -> Option<DynamicCommand> {
        let mut dynamic = self
            .dynamic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        dynamic.prune(host);
        dynamic
            .find_scoped(agent, name)
            .or_else(|| dynamic.find_global(name))
            .cloned()
    }

    fn execute_dynamic(
        &self,
        host: &dyn CommandHost,
        agent: &str,
        parsed: &ParsedCommand,
        command: &DynamicCommand,
        attachments: &[Value],
    ) -> Result<Option<CommandExecution>, String> {
        let command_id = self.mint_command_id();
        let mut run = json!({
            "commandId": command_id,
            "name": command.name,
            "source": { "kind": "user" },
        });
        if command.record_input {
            run["args"] = json!(parsed.raw_input);
        }
        host.append(agent, "command/run", run)?;
        let admitted = match self.admit_attachments(
            host,
            agent,
            &command_id,
            &command.name,
            command.attachments,
            attachments,
            true,
        )? {
            Admitted::Blocks(blocks) => blocks,
            Admitted::Settled(execution) => return Ok(Some(execution)),
        };
        let mut payload = json!({
            "agent": agent,
            "name": command.name,
            "rawInput": parsed.raw_input,
        });
        if !admitted.is_empty() {
            payload["attachments"] = json!(admitted);
        }
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("dynamic command payload encode failed: {error}"))?;
        let result = match host.require(&command.endpoint.service, command.endpoint.method, &bytes)
        {
            Ok(reply) => match serde_json::from_slice::<CommandResult>(&reply) {
                Ok(result) => result,
                Err(error) => CommandResult::error(format!(
                    "/{}: dynamic command reply decode failed: {error}",
                    command.name
                )),
            },
            Err(error) => CommandResult::error(format!(
                "/{}: dynamic command failed: {error}",
                command.name
            )),
        };
        let execution = Self::settle_dynamic(host, agent, &command_id, result)?;
        host.emit(
            fr_wire::services::events::EVENT_COMMAND_EXECUTED,
            &json!({
                "sessionId": agent,
                "name": command.name,
                "result": execution.result,
            }),
        );
        Ok(Some(execution))
    }

    fn settle_dynamic(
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

#[derive(Debug, Clone)]
struct DynamicCommand {
    owner: Option<u64>,
    agent: Option<String>,
    name: String,
    description: String,
    hint: Option<String>,
    endpoint: CommandEndpoint,
    record_input: bool,
    attachments: bool,
}

#[derive(Debug, Default)]
struct DynamicRegistry {
    next_token: u64,
    entries: BTreeMap<u64, DynamicCommand>,
}

impl DynamicRegistry {
    fn prune(&mut self, host: &dyn CommandHost) {
        self.entries.retain(|_, command| {
            command
                .owner
                .is_none_or(|id| host.activation_alive(id) != Some(false))
        });
    }

    fn contains(&self, agent: Option<&str>, name: &str) -> bool {
        self.entries
            .values()
            .any(|command| command.agent.as_deref() == agent && command.name == name)
    }

    fn find_scoped(&self, agent: &str, name: &str) -> Option<&DynamicCommand> {
        self.entries
            .values()
            .find(|command| command.agent.as_deref() == Some(agent) && command.name == name)
    }

    fn find_global(&self, name: &str) -> Option<&DynamicCommand> {
        self.entries
            .values()
            .find(|command| command.agent.is_none() && command.name == name)
    }

    fn descriptors(&self, agent: &str) -> Vec<Descriptor> {
        let mut merged: BTreeMap<String, Descriptor> = BTreeMap::new();
        for command in self
            .entries
            .values()
            .filter(|command| command.agent.is_none())
        {
            merged.insert(
                command.name.clone(),
                Descriptor {
                    name: command.name.clone(),
                    description: command.description.clone(),
                    hint: command.hint.clone(),
                    definition_id: None,
                },
            );
        }
        for command in self
            .entries
            .values()
            .filter(|command| command.agent.as_deref() == Some(agent))
        {
            merged.insert(
                command.name.clone(),
                Descriptor {
                    name: command.name.clone(),
                    description: command.description.clone(),
                    hint: command.hint.clone(),
                    definition_id: None,
                },
            );
        }
        merged.into_values().collect()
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
        calls: Mutex<Vec<(String, u32, Value)>>,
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

        fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
            if service == fr_wire::services::attachments::SERVICE_NAME
                && method == fr_wire::services::attachments::METHOD_SAVE_IMAGES
            {
                let request: Value = serde_json::from_slice(payload).expect("images payload");
                let count = request["images"].as_array().map_or(0, Vec::len);
                self.calls
                    .lock()
                    .expect("calls lock")
                    .push((service.to_owned(), method, request));
                let refs: Vec<Value> = (0..count)
                    .map(|index| json!({ "id": format!("r{index}"), "mediaType": "image/png" }))
                    .collect();
                return Ok(serde_json::to_vec(&json!({ "refs": refs })).expect("refs encode"));
            }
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
    fn command_images_are_admitted_into_durable_blocks_before_the_handler() {
        let mut executor = Executor::new(true);
        let observed = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&observed);
        let mut open = definition("vision", move |invocation| {
            seen.lock()
                .expect("observed lock")
                .clone_from(&invocation.attachments.to_vec());
            Ok(CommandResult::success("ok"))
        });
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
                "/vision inspect",
                &[
                    json!({ "type": "image", "data": "AA", "mediaType": "image/png", "name": "a.png" }),
                    json!({ "type": "image", "data": "BB", "mediaType": "image/jpeg" }),
                ],
            )
            .expect("executes")
            .expect("matched");
        assert_eq!(execution.result.kind.as_str(), "success");
        let payloads = {
            let calls = host.calls.lock().expect("calls lock");
            assert_eq!(calls.len(), 1, "one batch save call: {calls:?}");
            assert_eq!(calls[0].0, "attachments");
            calls[0].2.clone()
        };
        assert_eq!(
            payloads,
            json!({
                "images": [
                    { "data": "AA", "mediaType": "image/png", "name": "a.png" },
                    { "data": "BB", "mediaType": "image/jpeg" }
                ]
            })
        );
        assert_eq!(
            observed.lock().expect("observed lock").as_slice(),
            &[
                json!({ "type": "image", "attachment": { "id": "r0", "mediaType": "image/png" } }),
                json!({ "type": "image", "attachment": { "id": "r1", "mediaType": "image/png" } }),
            ]
        );
    }

    #[test]
    fn attachment_store_errors_settle_as_command_results() {
        #[derive(Debug)]
        struct RejectingHost(FakeHost);
        impl CommandHost for RejectingHost {
            fn append(&self, session: &str, event_type: &str, data: Value) -> Result<(), String> {
                self.0.append(session, event_type, data)
            }
            fn require(
                &self,
                _service: &str,
                _method: u32,
                _payload: &[u8],
            ) -> Result<Vec<u8>, String> {
                Err(
                    "require attachments.5 failed with host status -2: {\"error\":\"{\\\"attachmentError\\\":{\\\"message\\\":\\\"image bytes are not a valid png\\\",\\\"code\\\":\\\"INVALID_IMAGE\\\"}}\"}"
                        .to_owned(),
                )
            }
            fn emit(&self, event: &str, payload: &Value) {
                self.0.emit(event, payload);
            }
        }
        let mut executor = Executor::new(true);
        let mut open = definition("vision", |_| Ok(CommandResult::success("never")));
        open.attachments = true;
        executor
            .registry_mut()
            .register_global(open)
            .expect("register");
        let host = RejectingHost(FakeHost::default());
        let execution = executor
            .execute(
                &host,
                "s",
                "/vision inspect",
                &[json!({ "type": "image", "data": "AA", "mediaType": "image/png" })],
            )
            .expect("settles")
            .expect("matched");
        assert_eq!(execution.result.kind.as_str(), "error");
        assert_eq!(
            execution.result.text.as_deref(),
            Some("image bytes are not a valid png")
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
