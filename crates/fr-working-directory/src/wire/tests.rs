//! The `workspace-root/change` payload round-trips its optional `host` and
//! omits the key for a local-host move.

use serde_json::json;

use super::{ExecutionHost, WorkspaceRootChange};

#[test]
fn workspace_root_change_round_trips_an_optional_host() {
    let local = WorkspaceRootChange::local("/repo".to_owned());
    let encoded = serde_json::to_value(&local).expect("encode local");
    assert_eq!(encoded, json!({ "cwd": "/repo" }));
    assert!(encoded.get("host").is_none());
    let remote = WorkspaceRootChange {
        cwd: "/repo".to_owned(),
        host: Some(ExecutionHost {
            id: "host-1".to_owned(),
            cwd: "/remote/dir".to_owned(),
        }),
    };
    let encoded = serde_json::to_value(&remote).expect("encode remote");
    assert_eq!(
        encoded,
        json!({ "cwd": "/repo", "host": { "id": "host-1", "cwd": "/remote/dir" } })
    );
    let back: WorkspaceRootChange = serde_json::from_value(encoded).expect("decode remote");
    assert_eq!(back, remote);
    // A record that only carries the retired `environment` key (no `host`)
    // targets the local host (dsh 2026-12-07-workspace-root-change-host).
    let legacy: WorkspaceRootChange = serde_json::from_value(json!({
        "cwd": "/repo", "environment": { "id": "env-1", "cwd": "/x" }
    }))
    .expect("decode legacy environment");
    assert_eq!(legacy, local);
}
