//! Pure translation between the harness turn lifecycle and the ACP
//! terminal-reason vocabulary (dsh `acp/src/codec.ts` 1:1).

use fr_wire::acp::StopReason;
use fr_wire::event::{TurnEndReason, TurnEndReasonKind};

/// Maps one committed `turn/end` reason onto the closest legal ACP stop
/// reason.
#[must_use]
pub const fn turn_end_to_stop_reason(reason: &TurnEndReason) -> StopReason {
    match reason {
        TurnEndReason::Known(TurnEndReasonKind::MaxTokens) => StopReason::MaxTokens,
        TurnEndReason::Known(TurnEndReasonKind::Interrupted) => StopReason::Cancelled,
        // Every other known reason (completed, hook-aborted, blocked,
        // error, fork boundary) and every merge-extensible unknown
        // reason is ordinary quiescence: `cancelled` is reserved for
        // explicit client cancellation and disposal, settled out of band.
        _ => StopReason::EndTurn,
    }
}

#[cfg(test)]
mod tests {
    use super::turn_end_to_stop_reason;
    use fr_wire::acp::StopReason;
    use fr_wire::event::{CancelCause, TurnEndReason, TurnEndReasonKind};

    #[test]
    fn known_reasons_map_to_the_dsh_stop_words() {
        for (reason, expected) in [
            (TurnEndReasonKind::Completed, StopReason::EndTurn),
            (TurnEndReasonKind::MaxTokens, StopReason::MaxTokens),
            (
                TurnEndReasonKind::Aborted {
                    reason: CancelCause::User,
                },
                StopReason::EndTurn,
            ),
            (TurnEndReasonKind::Interrupted, StopReason::Cancelled),
            (TurnEndReasonKind::Blocked, StopReason::EndTurn),
            (TurnEndReasonKind::Forked, StopReason::EndTurn),
        ] {
            assert_eq!(
                turn_end_to_stop_reason(&TurnEndReason::Known(reason.clone())),
                expected,
                "reason {reason:?}"
            );
        }
        assert_eq!(
            turn_end_to_stop_reason(&TurnEndReason::Other(serde_json::Map::new())),
            StopReason::EndTurn
        );
    }
}
