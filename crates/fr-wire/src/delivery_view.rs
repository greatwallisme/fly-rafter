// Rust guideline compliant 2026-11-26
//! The projection client-view crop (the dsh `wire.view` delivery edge).
//!
//! The registry and the change events carry each unit's INTERNAL fold state
//! (the `ProjectionCheckpoint` contract, `val: structuredClone(cell.state)`),
//! while every browser delivery edge — `session.projections`, the
//! `session.control` baseline and the projection replacement frames —
//! applies this crop (`viewCell`) before leaving.
//!
//! Known wire keys: `plan` crops to the `{active, pending}` pair (the
//! plan-mode unit's view function), `goal` narrows to the unit's `current`
//! projection or null (`view: state => state.current`). Whole-value units
//! (`todos`: `state => state`; `userQuestions`: `state => state.questions`)
//! and unknown keys pass through verbatim.

use serde_json::{Value, json};

/// Applies one projection key's client view to a host-fold-shaped value.
#[must_use]
pub fn client_view_of(key: &str, value: &Value) -> Value {
    match key {
        "plan" => {
            let active = value
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let wanted = value
                .get("wanted")
                .and_then(Value::as_bool)
                .or_else(|| value.pointer("/running/wanted").and_then(Value::as_bool));
            let pending = wanted.is_some_and(|wanted| wanted != active);
            json!({ "active": active, "pending": pending })
        }
        "goal" => value.get("current").cloned().unwrap_or(Value::Null),
        _ => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::client_view_of;
    use serde_json::json;

    #[test]
    fn the_plan_crop_carries_exactly_active_and_pending() {
        let host = json!({
            "active": true, "wanted": false, "running": null,
            "activeAtLastHeader": true,
        });
        let view = client_view_of("plan", &host);
        assert_eq!(view, json!({ "active": true, "pending": true }));
        let committed = json!({
            "active": false, "wanted": null, "running": null,
            "activeAtLastHeader": false,
        });
        assert_eq!(
            client_view_of("plan", &committed),
            json!({ "active": false, "pending": false })
        );
    }

    #[test]
    fn the_goal_crop_narrows_to_current_and_whole_units_pass_through() {
        let host = json!({
            "current": { "goal": { "id": "g", "revision": 1 }, "roundsStarted": 0 },
            "seenGoalIds": ["g"], "failure": null,
        });
        let view = client_view_of("goal", &host);
        assert_eq!(view["goal"]["id"], json!("g"));
        assert!(view.get("seenGoalIds").is_none(), "host keys stay behind");
        assert_eq!(
            client_view_of("goal", &json!({ "current": null })),
            json!(null)
        );
        let todos = json!([{ "content": "a" }]);
        assert_eq!(client_view_of("todos", &todos), todos);
        assert_eq!(client_view_of("never-seen", &json!(true)), json!(true));
    }
}
