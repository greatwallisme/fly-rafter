// Rust guideline compliant 2026-11-26
//! The `timeContext` projection fold (dsh `time-context/src/index.ts`'s
//! `sessionProjections.register` body, `stateVersion: 2`).
//!
//! Three readings track the schedule and the elapsed baselines:
//! `lastMessageTime` (the latest model-visible message), `lastInjectionTime`
//! (this plugin's latest durable injection), and `lastTurnInjectionTime`
//! (the latest injection inside the open turn).
//!
//! The fold is pure: it takes the previous cell and one raw session event
//! and answers the next cell. The relay calls it for cold reads and the
//! activation folds the live `session/event` mirror with the same function,
//! so a resumed session reconstructs the identical schedule.

use serde_json::{Value, json};

use crate::domain::SOURCE_KIND;

/// The projection key (dsh `timeContext`).
pub const PROJECTION_KEY: &str = "timeContext";

/// The projection format version (dsh `stateVersion: 2`).
pub const STATE_VERSION: u64 = 2;

/// One folded cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimeContextState {
    /// Time of the latest model-visible event (user/assistant message,
    /// tool result), or `None`.
    pub last_message_ms: Option<i64>,
    /// Time of this plugin's latest durable injection, or `None`.
    pub last_injection_ms: Option<i64>,
    /// Latest injection time in the open turn, or `None` before that turn
    /// receives one.
    pub last_turn_injection_ms: Option<i64>,
}

impl TimeContextState {
    /// The empty cell (dsh `init`).
    #[must_use]
    pub const fn initial() -> Self {
        Self {
            last_message_ms: None,
            last_injection_ms: None,
            last_turn_injection_ms: None,
        }
    }

    /// The wire form the relay stores and serves (dsh `structuredClone`).
    #[must_use]
    pub fn to_value(self) -> Value {
        json!({
            "lastMessageTime": self.last_message_ms,
            "lastInjectionTime": self.last_injection_ms,
            "lastTurnInjectionTime": self.last_turn_injection_ms,
        })
    }

    /// Reads one stored cell back; a foreign or malformed shape reads as
    /// the empty cell (the relay only ever stores what [`Self::to_value`]
    /// wrote, so this is a defensive arm, not a coercion).
    #[must_use]
    pub fn from_value(value: &Value) -> Self {
        if value.is_null() {
            return Self::initial();
        }
        let read = |key: &str| value.get(key).and_then(Value::as_i64);
        Self {
            last_message_ms: read("lastMessageTime"),
            last_injection_ms: read("lastInjectionTime"),
            last_turn_injection_ms: read("lastTurnInjectionTime"),
        }
    }
}

/// Folds one raw session event into the cell (dsh `apply`).
///
/// The dsh body compares `state.lastMessageTime === event.time` before
/// rebuilding, so an event whose time matches changes nothing. That check
/// matters here too: the timestamped events this plugin folds are exactly
/// the ones a turn produces, and preserving the identity result keeps the
/// live push quiet when nothing changed.
#[must_use]
pub fn apply_event(state: TimeContextState, event: &Value) -> TimeContextState {
    let Some(event_type) = event.get("type").and_then(Value::as_str) else {
        return state;
    };
    let time = event.get("time").and_then(Value::as_i64);
    match event_type {
        // A turn boundary closes the open-turn window: the next turn's
        // first reading must not measure from the previous turn's context.
        "turn/start" | "turn/end" => {
            if state.last_turn_injection_ms.is_none() {
                state
            } else {
                TimeContextState {
                    last_turn_injection_ms: None,
                    ..state
                }
            }
        }
        "user/message" => {
            let with_message = with_message_time(state, time);
            if !is_own_injection(event) {
                return with_message;
            }
            // An own injection advances all three readings.
            TimeContextState {
                last_injection_ms: time,
                last_turn_injection_ms: time,
                ..with_message
            }
        }
        "assistant/message" | "tool/result" => with_message_time(state, time),
        _ => state,
    }
}

/// Applies the dsh `lastMessageTime === event.time` identity check.
fn with_message_time(state: TimeContextState, time: Option<i64>) -> TimeContextState {
    if state.last_message_ms == time {
        return state;
    }
    TimeContextState {
        last_message_ms: time,
        ..state
    }
}

/// Whether one event is a reading this plugin wrote (dsh
/// `event.data.source.kind === name`).
fn is_own_injection(event: &Value) -> bool {
    event
        .pointer("/data/source/kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind == SOURCE_KIND)
}

/// Folds a whole log from a seed (the relay's cold-read endpoint).
///
/// `from_seq` bounds the window the caller still needs: events at or below
/// it were already folded into the seed.
#[must_use]
pub fn fold_log(seed: Option<&Value>, from_seq: Option<i64>, events: &[Value]) -> TimeContextState {
    let mut state = seed.map_or_else(TimeContextState::initial, TimeContextState::from_value);
    for event in events {
        let seq = event.get("seq").and_then(Value::as_i64);
        if let (Some(bound), Some(seq)) = (from_seq, seq)
            && seq <= bound
        {
            continue;
        }
        state = apply_event(state, event);
    }
    state
}

#[cfg(test)]
mod tests {
    use super::{TimeContextState, apply_event, fold_log};
    use serde_json::json;

    fn message_event(event_type: &str, time: i64, source: &serde_json::Value) -> serde_json::Value {
        json!({ "type": event_type, "time": time, "data": { "source": source } })
    }

    fn user_event(time: i64) -> serde_json::Value {
        message_event("user/message", time, &json!({ "kind": "user" }))
    }

    fn reading_event(time: i64) -> serde_json::Value {
        message_event(
            "user/message",
            time,
            &json!({ "kind": "time-context", "form": "snapshot", "sections": [] }),
        )
    }

    #[test]
    fn the_empty_cell_matches_the_dsh_init() {
        assert_eq!(
            TimeContextState::initial().to_value(),
            json!({
                "lastMessageTime": null,
                "lastInjectionTime": null,
                "lastTurnInjectionTime": null,
            })
        );
    }

    #[test]
    fn a_user_message_advances_only_the_message_time() {
        let state = apply_event(TimeContextState::initial(), &user_event(1_000));
        assert_eq!(state.last_message_ms, Some(1_000));
        assert_eq!(state.last_injection_ms, None);
        assert_eq!(state.last_turn_injection_ms, None);
    }

    #[test]
    fn an_own_reading_advances_all_three() {
        let state = apply_event(TimeContextState::initial(), &reading_event(2_000));
        assert_eq!(
            state,
            TimeContextState {
                last_message_ms: Some(2_000),
                last_injection_ms: Some(2_000),
                last_turn_injection_ms: Some(2_000),
            }
        );
    }

    #[test]
    fn assistant_and_tool_events_advance_the_message_time() {
        for event_type in ["assistant/message", "tool/result"] {
            let state = apply_event(
                TimeContextState::initial(),
                &message_event(event_type, 3_000, &json!({ "kind": "model" })),
            );
            assert_eq!(state.last_message_ms, Some(3_000), "{event_type}");
            assert_eq!(state.last_injection_ms, None, "{event_type}");
        }
    }

    #[test]
    fn an_event_repeating_the_message_time_changes_nothing() {
        let seeded = TimeContextState {
            last_message_ms: Some(1_000),
            last_injection_ms: None,
            last_turn_injection_ms: None,
        };
        let folded = apply_event(seeded, &user_event(1_000));
        assert_eq!(folded, seeded);
    }

    #[test]
    fn a_turn_boundary_clears_the_open_turn_window() {
        let seeded = TimeContextState {
            last_message_ms: Some(2_000),
            last_injection_ms: Some(2_000),
            last_turn_injection_ms: Some(2_000),
        };
        for event_type in ["turn/start", "turn/end"] {
            let folded = apply_event(seeded, &json!({ "type": event_type, "time": 3_000 }));
            assert_eq!(folded.last_turn_injection_ms, None, "{event_type}");
            // The persistent readings survive.
            assert_eq!(folded.last_injection_ms, Some(2_000), "{event_type}");
            assert_eq!(folded.last_message_ms, Some(2_000), "{event_type}");
        }
    }

    #[test]
    fn a_turn_boundary_with_no_open_window_is_an_identity() {
        let seeded = TimeContextState {
            last_message_ms: Some(1_000),
            last_injection_ms: Some(1_000),
            last_turn_injection_ms: None,
        };
        let folded = apply_event(seeded, &json!({ "type": "turn/end", "time": 9_000 }));
        assert_eq!(folded, seeded);
    }

    #[test]
    fn an_unrelated_event_is_an_identity() {
        let seeded = TimeContextState {
            last_message_ms: Some(1_000),
            last_injection_ms: Some(1_000),
            last_turn_injection_ms: Some(1_000),
        };
        let folded = apply_event(seeded, &json!({ "type": "step/start", "time": 5_000 }));
        assert_eq!(folded, seeded);
    }

    #[test]
    fn a_cold_read_honours_the_seed_and_the_window_bound() {
        let events = [
            json!({ "seq": 0, "type": "user/message", "time": 100, "data": { "source": { "kind": "user" } } }),
            json!({ "seq": 1, "type": "user/message", "time": 200, "data": { "source": { "kind": "user" } } }),
        ];
        // The bound is inclusive: a caller that already folded through
        // seq 0 asks from `fromSeq: 0` and folds only the tail.
        let state = fold_log(
            Some(&TimeContextState::initial().to_value()),
            Some(0),
            &events,
        );
        assert_eq!(state.last_message_ms, Some(200));
        // A bound past every event folds nothing (the caller is current).
        let state = fold_log(
            Some(&TimeContextState::initial().to_value()),
            Some(1),
            &events,
        );
        assert_eq!(state.last_message_ms, None);
        // A seed carrying prior state survives the tail fold.
        let seeded = TimeContextState {
            last_message_ms: Some(50),
            last_injection_ms: Some(60),
            last_turn_injection_ms: None,
        };
        let state = fold_log(Some(&seeded.to_value()), Some(0), &events);
        assert_eq!(state.last_message_ms, Some(200));
        assert_eq!(state.last_injection_ms, Some(60));
    }
}
