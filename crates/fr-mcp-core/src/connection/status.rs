// Rust guideline compliant 2026-12-30
//! The connection's published runtime status and status-change listener
//! (dsh `McpConnectionStatus` subset fr supports: no credential templates
//! or OAuth, so no waiting-credentials/waiting-authorization states).

use std::sync::Arc;

use super::Connection;

/// The connection's published runtime status (the dsh `McpConnectionStatus`
/// subset fr supports: no credential templates or OAuth, so no
/// waiting-credentials/waiting-authorization states).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionStatus {
    /// A connection attempt is in flight.
    Connecting {
        /// Consecutive failed attempts before this one; 0 on the first.
        attempt: u64,
    },
    /// Connected with the current tool generation registered.
    Connected {
        /// Registered tools in the live generation.
        tool_count: usize,
        /// Epoch milliseconds when connect plus initial tool sync completed.
        #[serde(rename = "connectedAt")]
        connected_at_ms: i64,
    },
    /// Waiting out the backoff delay before the next reconnect attempt.
    Reconnecting {
        /// Consecutive failed attempts in the current outage.
        attempt: u64,
        /// Attempt budget per outage from the resolved reconnect policy.
        max_attempts: u64,
        /// Epoch milliseconds when the next attempt fires.
        next_retry_at_ms: i64,
        /// Most recent connection failure, as diagnostic text.
        last_error: String,
    },
    /// The supervisor stopped automatic attempts.
    Failed {
        /// `gave-up` or `reconnect-disabled`.
        reason: &'static str,
        /// Most recent connection failure, when one was observed.
        last_error: Option<String>,
    },
    /// The connection was disposed.
    Closed {
        /// The latest generation's cleanup result (dsh `McpCloseResult`).
        result: CloseResult,
    },
}

/// One generation's cleanup result (dsh `McpCloseResult`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseResult {
    /// Whether the transport closure settled inside the close budget.
    pub close_confirmed: bool,
    /// Cleanup failure diagnostics, when any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup_error: Option<String>,
}

impl CloseResult {
    /// A confirmed closure without cleanup failures.
    #[must_use]
    pub const fn confirmed() -> Self {
        Self {
            close_confirmed: true,
            cleanup_error: None,
        }
    }
}

impl Default for CloseResult {
    fn default() -> Self {
        Self::confirmed()
    }
}

/// The wall clock in Unix epoch milliseconds.
pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// The status-change listener a manager installs.
pub type StatusListener = Arc<dyn Fn(&ConnectionStatus) + Send + Sync>;

impl Connection {
    /// The connection's current runtime status.
    #[must_use]
    pub fn status(&self) -> ConnectionStatus {
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Installs the status-change listener (the manager's event bridge).
    pub fn set_status_listener(&self, listener: StatusListener) {
        *self
            .status_listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(listener);
    }

    /// Whether the supervisor was asked to stop.
    fn is_stopping(&self) -> bool {
        self.control
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stopping
    }

    /// Publishes the supervisor's terminal status when its loop ends: a
    /// parked terminal failure keeps `failed`; a stop leaves the closure
    /// publication to `dispose` (which carries the close result); any
    /// other end closes the connection.
    pub(super) fn settle_terminal_status(&self) {
        let stopping = self.is_stopping();
        let failed = matches!(self.status(), ConnectionStatus::Failed { .. });
        if !stopping && !failed {
            self.set_status(&ConnectionStatus::Closed {
                result: CloseResult::confirmed(),
            });
        }
    }

    /// Publishes one status change and notifies the listener.
    pub(super) fn set_status(&self, status: &ConnectionStatus) {
        let changed = {
            let mut current = self
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *current == *status {
                false
            } else {
                *current = status.clone();
                true
            }
        };
        if changed {
            let listener = self
                .status_listener
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(listener) = listener {
                listener(status);
            }
        }
    }
}
