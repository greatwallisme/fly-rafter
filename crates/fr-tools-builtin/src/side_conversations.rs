// Rust guideline compliant 2026-11-29
//! The `sideConversations` projection (dsh `client-ui-sidechat` host half):
//! the side conversations a session forked, folded from its own
//! `plugin:client-ui-sidechat/forked` records in first-use order.

use serde_json::Value;

/// The projection key (dsh `sideConversationsProjection.key`).
pub const PROJECTION_KEY: &str = "sideConversations";
/// The projection state version (dsh `stateVersion: 1`).
pub const STATE_VERSION: u64 = 1;
/// The plugin record type a source session keeps per used side conversation
/// (dsh `FORKED_RECORD`).
pub const FORKED_RECORD: &str = "plugin:client-ui-sidechat/forked";

/// The fold state (dsh `SideConversationsState`): the session the records
/// must name as their source, and the side conversation ids found.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct State {
    /// The session the records must name as their source (dsh `self`).
    #[serde(rename = "self", default)]
    pub self_id: String,
    /// The side conversation ids in first-use order.
    #[serde(default)]
    pub ids: Vec<String>,
}

impl State {
    /// The init state for one session (dsh `init: header => ({self: header.id, ids: []})`).
    #[must_use]
    pub fn new(self_id: &str) -> Self {
        Self {
            self_id: self_id.to_owned(),
            ids: Vec::new(),
        }
    }

    /// Folds one event: only a valid forked record naming this session as its
    /// source counts, a duplicate child id is ignored (dsh `apply`).
    pub fn apply(&mut self, event: &Value) -> bool {
        if event.get("type").and_then(Value::as_str) != Some(FORKED_RECORD) {
            return false;
        }
        if event.get("ignorable").and_then(Value::as_bool) != Some(true) {
            return false;
        }
        let Some(data) = event.get("data").filter(|data| data.is_object()) else {
            return false;
        };
        let source = data.get("sourceId").and_then(Value::as_str);
        let child = data.get("childId").and_then(Value::as_str);
        let created = data.get("childCreatedAt").and_then(Value::as_i64);
        let Some(child) = child else {
            return false;
        };
        if source != Some(self.self_id.as_str())
            || created.is_none()
            || child.is_empty()
            || self.ids.iter().any(|seen| seen == child)
        {
            return false;
        }
        self.ids.push(child.to_owned());
        true
    }

    /// The wire view: the ids in first-use order (dsh `view: state => [...state.ids]`).
    #[must_use]
    pub fn view(&self) -> Value {
        serde_json::to_value(&self.ids).unwrap_or(Value::Null)
    }
}

#[cfg(test)]
mod tests;
