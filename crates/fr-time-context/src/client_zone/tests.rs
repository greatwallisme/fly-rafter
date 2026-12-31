use super::{canonical_client_time_zone, process_client_time_zone};
use crate::outbound::Outbound;
use crate::plugin_shell::{ShellState, resolve_config};
use fr_wire::services::time_context;
use serde_json::{Value, json};

#[test]
fn canonical_zone_matches_dsh_and_rejects_invalid_names() {
    assert_eq!(canonical_client_time_zone("UTC").as_deref(), Some("UTC"));
    assert_eq!(
        canonical_client_time_zone("Etc/UTC").as_deref(),
        Some("UTC")
    );
    assert_eq!(
        canonical_client_time_zone("Asia/Shanghai").as_deref(),
        Some("Asia/Shanghai")
    );
    assert_eq!(
        canonical_client_time_zone("US/Eastern").as_deref(),
        Some("America/New_York")
    );
    for bad in [
        "",
        " UTC",
        "UTC ",
        "CST",
        "+08:00",
        "Not/A_Real_Zone",
        "utc",
        "GMT",
        "Asia/",
        "/Shanghai",
        "Asia//Shanghai",
    ] {
        assert_eq!(
            canonical_client_time_zone(bad),
            None,
            "expected rejection for {bad:?}"
        );
    }
    // The process zone is either a canonical served name or absent;
    // it never invents an unserviceable spelling.
    if let Some(process) = process_client_time_zone() {
        assert_eq!(canonical_client_time_zone(&process), Some(process));
    }

    // The service arms carry the same policy over the wire.
    let row = resolve_config(&json!({})).expect("the default row resolves");
    let state = ShellState::new(row, Outbound::new(fr_wire::vtable::inert_host_exports()));
    let reply: Value = serde_json::from_slice(
        &state
            .serve(
                time_context::METHOD_CANONICALIZE_ZONE,
                br#"{"value":"US/Eastern"}"#,
            )
            .expect("canonicalize reply"),
    )
    .expect("canonicalize JSON");
    assert_eq!(reply["zone"], json!("America/New_York"));
    let reply: Value = serde_json::from_slice(
        &state
            .serve(
                time_context::METHOD_CANONICALIZE_ZONE,
                br#"{"value":"CST"}"#,
            )
            .expect("rejection reply"),
    )
    .expect("rejection JSON");
    assert!(reply.get("zone").is_none(), "{reply}");
    let reply: Value = serde_json::from_slice(
        &state
            .serve(time_context::METHOD_PROCESS_ZONE, b"")
            .expect("process reply"),
    )
    .expect("process JSON");
    if let Some(zone) = reply.get("zone").and_then(Value::as_str) {
        assert_eq!(canonical_client_time_zone(zone).as_deref(), Some(zone));
    }
    assert!(
        state
            .serve(time_context::METHOD_CANONICALIZE_ZONE, br#"{"value":7}"#)
            .is_err(),
        "a non-string value refuses"
    );
}
