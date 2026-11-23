// Rust guideline compliant 2026-11-23
//! The per-socket heartbeat state machine (appendix v3 §6.1; the dsh
//! `MAX_MISSED_HEARTBEATS` rule).
//!
//! The Host pings every `websocket-heartbeat-interval-ms` (default 2000). A
//! Pong, any received frame, or a downlink write that first waited in the local
//! send buffer and then completed counts as peer activity and clears the miss
//! counter. After two unanswered ticks the next tick terminates the socket (so
//! an unresponsive peer dies in about two to three intervals).
//!
//! The machine is pure: the carrier drives it from its read loop, so the rule is
//! provable without a socket.

use std::time::Duration;

/// The default ping interval (verbatim 2000ms).
pub const DEFAULT_HEARTBEAT_INTERVAL_MS: u64 = 2_000;

/// The number of missed heartbeats that precedes termination (verbatim 2).
pub const MAX_MISSED_HEARTBEATS: u8 = 2;

/// What one tick asks the carrier to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickAction {
    /// Send one Ping (the miss counter was incremented).
    Ping,
    /// Terminate the socket (two misses already accumulated).
    Terminate,
}

/// The heartbeat state.
#[derive(Debug, Clone)]
pub struct Heartbeat {
    interval: Duration,
    missed: u8,
}

impl Heartbeat {
    /// A fresh heartbeat.
    #[must_use]
    pub const fn new(interval: Duration) -> Self {
        Self {
            interval,
            missed: 0,
        }
    }

    /// The default heartbeat (2000ms).
    #[must_use]
    pub const fn default_interval() -> Self {
        Self::new(Duration::from_millis(DEFAULT_HEARTBEAT_INTERVAL_MS))
    }

    /// The ping interval the read loop arms its socket timeout with.
    #[must_use]
    pub const fn interval(&self) -> Duration {
        self.interval
    }

    /// The current miss count (diagnostics/tests).
    #[must_use]
    pub const fn missed(&self) -> u8 {
        self.missed
    }

    /// Records peer activity: a Pong, any received frame, or a downlink write
    /// that waited in the send buffer and then completed.
    pub const fn activity(&mut self) {
        self.missed = 0;
    }

    /// Folds one timer tick.
    #[must_use]
    pub const fn tick(&mut self) -> TickAction {
        if self.missed >= MAX_MISSED_HEARTBEATS {
            return TickAction::Terminate;
        }
        self.missed = self.missed.saturating_add(1);
        TickAction::Ping
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_HEARTBEAT_INTERVAL_MS, Heartbeat, MAX_MISSED_HEARTBEATS, TickAction};
    use std::time::Duration;

    #[test]
    fn two_pings_then_terminate_without_activity() {
        let mut heartbeat = Heartbeat::new(Duration::from_millis(DEFAULT_HEARTBEAT_INTERVAL_MS));
        assert_eq!(heartbeat.tick(), TickAction::Ping);
        assert_eq!(heartbeat.missed(), 1);
        assert_eq!(heartbeat.tick(), TickAction::Ping);
        assert_eq!(heartbeat.missed(), MAX_MISSED_HEARTBEATS);
        // The tick after two misses terminates.
        assert_eq!(heartbeat.tick(), TickAction::Terminate);
    }

    #[test]
    fn any_activity_clears_the_miss_counter() {
        let mut heartbeat = Heartbeat::default_interval();
        assert_eq!(heartbeat.tick(), TickAction::Ping);
        heartbeat.activity();
        assert_eq!(heartbeat.missed(), 0);
        // A cleared counter restarts the ladder rather than terminating.
        assert_eq!(heartbeat.tick(), TickAction::Ping);
    }

    #[test]
    fn the_default_interval_is_2000ms() {
        assert_eq!(DEFAULT_HEARTBEAT_INTERVAL_MS, 2_000);
        assert_eq!(
            Heartbeat::default_interval().interval(),
            Duration::from_millis(2_000)
        );
    }
}
