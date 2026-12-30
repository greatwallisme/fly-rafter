// Rust guideline compliant 2026-12-30
//! Connection disposal: the bounded close barrier, the cleanup result,
//! and the tool detachment shared by dispose, give-up, and rollback.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{CloseResult, Connection, ConnectionStatus, LiveGeneration};

impl Connection {
    /// Stops reconnection, closes the live generation, detaches the
    /// tools, withdraws the hub announcement, and joins the thread (the
    /// dsh `dispose` semantics, close barrier included). The join is
    /// bounded by the configured `close-timeout-ms` (default
    /// [`super::GENERATION_CLOSE_TIMEOUT_MS`]): a supervisor parked in a
    /// handshake or `tools/list` must never wedge host teardown, so an
    /// expired barrier detaches the thread, reports the dsh
    /// incomplete-disposal line, and records the unconfirmed closure.
    /// Returns the cleanup result and publishes the `closed` status.
    pub fn dispose(self: &Arc<Self>) -> CloseResult {
        if let ConnectionStatus::Closed { result } = self.status() {
            return result;
        }
        {
            let mut control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            control.stopping = true;
        }
        self.wakeup.notify_all();
        let generation = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
            .take();
        if let Some(generation) = &generation {
            generation.transport.close();
        }
        let mut cleanup_error: Option<String> = None;
        let mut close_confirmed = true;
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            if self.await_supervisor() {
                let () = thread.join().unwrap_or(());
            } else {
                close_confirmed = false;
                cleanup_error = Some("MCP cleanup did not settle".to_owned());
                crate::diagnostics::line(format!(
                    "fr: mcp-client({}): transport closure could not be confirmed during disposal — server shutdown may be incomplete",
                    self.config.server_name()
                ));
            }
        }
        if let Some(generation) = &generation
            && let Some(error) = self.unregister_generation_tools(generation)
        {
            cleanup_error.get_or_insert(error);
        }
        self.withdraw_hub();
        let () = self
            .seams
            .unregister_section(self.config.server_name(), self.scope.as_deref())
            .unwrap_or(());
        let result = CloseResult {
            close_confirmed,
            cleanup_error,
        };
        self.set_status(&ConnectionStatus::Closed {
            result: result.clone(),
        });
        result
    }

    /// The startup-budget timeout text (dsh `startup timed out`).
    pub(super) fn startup_timed_out(&self) -> String {
        format!(
            "mcp-client({}): startup timed out",
            self.config.server_name()
        )
    }

    /// Waits up to the configured close barrier for the supervisor thread
    /// to reach its end; answers whether it did.
    fn await_supervisor(&self) -> bool {
        let deadline = Instant::now() + Duration::from_millis(self.config.close_timeout_ms());
        loop {
            {
                let control = self
                    .control
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if control.done {
                    return true;
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            // The waited guard unlocks immediately; the predicate is
            // re-checked under a fresh lock on the next iteration.
            let control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            drop(
                self.wakeup
                    .wait_timeout(control, deadline - now)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
    }

    /// Withdraws every tool the generation still owns (the dispose,
    /// give-up, and rollback arms share this); answers the first cleanup
    /// failure text when a registration refused to detach.
    pub(super) fn unregister_generation_tools(
        &self,
        generation: &LiveGeneration,
    ) -> Option<String> {
        let tools = generation
            .tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut cleanup_error = None;
        for tool in tools.iter() {
            if let Err(reason) = self.seams.unregister_tool(&tool.registration_id) {
                cleanup_error.get_or_insert_with(|| format!("tool cleanup: {reason}"));
            }
        }
        drop(tools);
        cleanup_error
    }
}
