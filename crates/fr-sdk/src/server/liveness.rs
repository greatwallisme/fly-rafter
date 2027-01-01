//! The SDK server's liveness and startup-wait faces: the native MCP
//! settle wait, the descendant-covering `session/wait`, and the
//! `assertLiveAgent` disposal context.

use serde_json::{Value, json};

use fr_wire::services::{agent, mcp_manager, subagents};

use crate::sync;

use super::Server;

impl Server {
    /// Waits up to the configured `startup-wait-ms` for MCP first
    /// connections to settle (the dsh `awaitStartup`): one native wait in
    /// the mcpManager provider; an exhausted budget logs what is still
    /// pending and continues.
    pub(super) fn await_startup(&self) {
        let timeout_ms = self.config.startup_wait_ms;
        if timeout_ms == 0 {
            return;
        }
        let reply = self.link.require(
            mcp_manager::SERVICE_NAME,
            mcp_manager::METHOD_WHEN_SETTLED,
            &json!({ "timeoutMs": timeout_ms }),
        );
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                let mut err = std::io::stderr().lock();
                let _ = std::io::Write::write_fmt(
                    &mut err,
                    format_args!(
                        "fr: sdk: initialize MCP startup wait failed after {timeout_ms} ms; continuing: {error}\n"
                    ),
                );
                return;
            }
        };
        let pending: Vec<String> = reply
            .get("pending")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if pending.is_empty() {
            return;
        }
        let mut err = std::io::stderr().lock();
        let _ = std::io::Write::write_fmt(
            &mut err,
            format_args!(
                "fr: sdk: initialize continues after {timeout_ms} ms while MCP servers are still connecting: {}\n",
                pending.join(", ")
            ),
        );
    }

    /// Waits for an existing owned session and its managed descendants
    /// (the dsh `wait`): never creates, rethrows a live uncured failure,
    /// and exits only on the stable idle-seq recheck.
    pub(super) fn wait(&self, session_id: &str) -> Result<Value, String> {
        self.require_initialized()?;
        let record = self
            .record(session_id)
            .ok_or_else(|| format!("unknown SDK session: {session_id}"))?;
        loop {
            self.assert_live_agent(session_id)?;
            record.mirror.wait_idle();
            let (_, idle_seq) = record.mirror.observe();
            let progressing = self.children_progressing(session_id);
            self.assert_live_agent(session_id)?;
            let (idle_now, seq_now) = record.mirror.observe();
            if !progressing && idle_now && seq_now == idle_seq {
                if let Some(failure) = record.live_failure() {
                    return Err(failure.message);
                }
                return Ok(json!({}));
            }
            // A shutdown cleared this record: the loop refuses instead
            // of parking on a bridge that no longer delivers news.
            if record.is_closing() {
                return Err("SDK server is shutting down".to_owned());
            }
        }
    }

    /// The liveness probe (the dsh `assertLiveAgent`): a disposed
    /// handle refuses with the observed disposal context (runtime
    /// shutdown with its last process event, SDK server shutdown, or the
    /// loop unload instant).
    pub(super) fn assert_live_agent(&self, session_id: &str) -> Result<(), String> {
        let live = self
            .link
            .require(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                &json!({ "sessionId": session_id }),
            )
            .is_ok_and(|reply| reply.get("live").and_then(Value::as_bool) == Some(true));
        if live {
            Ok(())
        } else {
            Err(format!(
                "session agent was disposed outside the server: {session_id}; {}",
                self.disposal_context(session_id)
            ))
        }
    }

    /// The dsh `disposalContext` text for one dead retained Agent.
    fn disposal_context(&self, session_id: &str) -> String {
        if !self.link.activation_alive() {
            let event = {
                let state = sync::lock(&self.state);
                state.last_process_event.clone()
            };
            return match event {
                Some(event) => format!(
                    "the runtime is shutting down; last process event before teardown: {} at {}",
                    event.description,
                    crate::instant::iso_utc(event.at)
                ),
                None => {
                    "the runtime is shutting down; no process event was observed before teardown"
                        .to_owned()
                }
            };
        }
        if self.is_shutting_down() {
            return "the SDK server is shutting down".to_owned();
        }
        let at = self
            .record(session_id)
            .and_then(|record| record.disposed_at());
        at.map_or_else(
            || "the agent loop was unloaded while the runtime keeps running".to_owned(),
            |at| {
                format!(
                    "the agent loop was unloaded at {} while the runtime keeps running",
                    crate::instant::iso_utc(at)
                )
            },
        )
    }

    /// The descendant probe (the dsh `subagents?.waitForChildren`
    /// projection over the non-blocking wire join probe); an absent or
    /// refusing service reads no children.
    pub(super) fn children_progressing(&self, session_id: &str) -> bool {
        self.link
            .require(
                subagents::SERVICE_NAME,
                subagents::METHOD_WAIT_FOR_CHILDREN,
                &json!({ "sessionId": session_id }),
            )
            .is_ok_and(|reply| {
                reply
                    .get("progressing")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
    }
}
