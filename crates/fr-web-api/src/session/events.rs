//! The `session/events` history face (dsh `SessionHistoryController.events`,
//! the method that replaced the deprecated `session/page` alias).

use super::{
    HistoryFace, RpcResult, Services, TurnWindow, bad_request, cursor_of_total, history_page,
    internal, probe_window, session_id_of_address, session_is_live, session_not_found,
    validate_address, validate_history_window,
};
use serde_json::{Value, json};

/// Reads one session's message-aligned backwards history page (dsh
/// `SessionHistoryController.events` → `SessionEventsPage`): the same page
/// `session/page` answered plus `cursor`, the supplied `throughSeq` or the
/// observed log end.
pub(super) fn events(services: &dyn Services, args: &Value) -> RpcResult {
    let Some(session_id) = session_id_of_address(args.get("address")) else {
        return bad_request("address must carry sessionId or childSessionId");
    };
    let through_seq = args.get("throughSeq").and_then(Value::as_i64);
    let before_seq = args.get("beforeSeq").and_then(Value::as_i64);
    let max_messages = args.get("maxMessages").and_then(Value::as_u64);
    if args
        .get("throughSeq")
        .is_some_and(|value| value.as_i64().is_none_or(|through| through < -1))
    {
        return bad_request("throughSeq must be an integer greater than or equal to -1");
    }
    if args
        .get("beforeSeq")
        .is_some_and(|value| value.as_i64().is_none_or(|before| before < 0))
    {
        return bad_request("beforeSeq must be a non-negative safe integer");
    }
    if let Err(failure) = validate_history_window(args) {
        return failure;
    }
    let max_messages = usize::try_from(max_messages.unwrap_or(50)).unwrap_or(50);
    let turn_window = TurnWindow::from_args(args);
    // Both faces read bounded windows (the WEB-01 repair): a full-log read
    // reply crosses the host's ABI reply ceiling, and the host's grow-retry
    // protocol re-executes the whole decode per attempt, locking every
    // other API call for minutes on a large session. A live session's
    // windows read the in-memory `SESSION_READ` face (its persisted
    // artifact lags the live cut); a stored session's windows read the
    // cached cold log's paged face.
    let face = match session_is_live(services, &session_id) {
        Ok(true) => HistoryFace::Live,
        Ok(false) => HistoryFace::Stored,
        Err(error) => {
            return internal(format!("session events liveness probe failed: {error}"));
        }
    };
    let (face, probe) = match probe_window(services, face, &session_id) {
        Ok(Some((face, probe))) => (face, probe),
        // Absence: the stored face's legacy empty object, or a session
        // disposed between the liveness probe and this read.
        Ok(None) => return session_not_found(&session_id),
        Err(error) => return internal(format!("session events read failed: {error}")),
    };
    // The address gate is shared with `follow` (dsh `page` -> `sourceFor` ->
    // `validateAddress`): a plain address on a child is `session/agent-busy`,
    // and a subagent address must belong to the named parent with a matching
    // mode. Without this, the two read faces would disagree about who may
    // read a child.
    if let Err(failure) = validate_address(
        services,
        args.get("address"),
        &probe.header,
        probe.inherited_event_count,
        &session_id,
    ) {
        return failure;
    }
    let cursor = cursor_of_total(probe.total);
    // An omitted `throughSeq` selects the observed log end (dsh
    // `SessionPageRequest.throughSeq`); `-1` stays the empty-prefix cut.
    let through = through_seq.unwrap_or(cursor);
    if through > cursor {
        return bad_request(format!(
            "session events through seq {through} is past cursor {cursor}"
        ));
    }
    let page = match history_page(
        services,
        face,
        &session_id,
        &probe,
        through,
        before_seq,
        max_messages,
        turn_window,
    ) {
        Ok(page) => page,
        Err(error) => return internal(format!("session events read failed: {error}")),
    };
    // The page cursor is the supplied `throughSeq`, else the observed log
    // end (dsh `SessionEventsPage.cursor`).
    let cursor = through_seq.unwrap_or(cursor);
    RpcResult::value(json!({
        "records": page.records,
        "cursor": cursor,
        "hasMore": page.has_more,
    }))
}
