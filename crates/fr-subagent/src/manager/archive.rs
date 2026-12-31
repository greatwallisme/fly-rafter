// Rust guideline compliant 2026-12-31
//! Workspace archive admission for the subagent family (dsh
//! `subagent/src/archive-admission.ts` 1:1): running descendants report,
//! stop cancellation and managed disposal, and the archived-ancestor
//! pre-step gate.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::Manager;
use crate::domain::SubagentError;

impl Manager {
    /// The verified creation ancestry of one session: resident activation
    /// ancestry when an activation owns it, else the durable header chain
    /// (only `origin == "subagent"` links, visited-set guarded, stopping
    /// after an offline parent's id is added).
    fn ancestors_of(&self, session_id: &str) -> Vec<String> {
        let resident = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(activation) = resident.get(session_id) {
            return activation.ancestry.clone();
        }
        drop(resident);
        let mut ancestors = Vec::new();
        let mut visited = BTreeSet::new();
        visited.insert(session_id.to_owned());
        let Ok(mut header) = self.seams.session_header(session_id) else {
            return ancestors;
        };
        for _ in 0..64 {
            if header.get("origin").and_then(Value::as_str) != Some("subagent") {
                break;
            }
            let Some(parent) = header.get("parentSession").and_then(Value::as_str) else {
                break;
            };
            if !visited.insert(parent.to_owned()) {
                break;
            }
            ancestors.push(parent.to_owned());
            if !self.seams.agent_live(parent).unwrap_or(false) {
                break;
            }
            let Ok(next) = self.seams.session_header(parent) else {
                break;
            };
            header = next;
        }
        ancestors
    }

    /// The projected label of one running child, only when its latest
    /// identity belongs to its own log (not a fork-inherited prefix).
    fn child_label(&self, child_id: &str) -> Option<String> {
        let state = self
            .seams
            .projection_state(child_id, "subagent")
            .ok()
            .flatten()?;
        let label = state.get("label").and_then(Value::as_str)?.to_owned();
        let seq = state.get("seq").and_then(Value::as_u64)?;
        let inherited = self
            .seams
            .session_inherited_event_count(child_id)
            .unwrap_or(0);
        (seq >= inherited).then_some(label)
    }

    /// The live running descendants of one session, with their own labels.
    fn running_descendants(&self, session_id: &str) -> Vec<(String, Option<String>)> {
        let live = self.seams.agent_list().unwrap_or_default();
        let mut descendants = Vec::new();
        for id in live {
            if self.seams.agent_status(&id).unwrap_or("idle") != "running" {
                continue;
            }
            if self
                .ancestors_of(&id)
                .iter()
                .any(|ancestor| ancestor == session_id)
            {
                let label = self.child_label(&id);
                descendants.push((id, label));
            }
        }
        descendants
    }

    /// The subagent family's activity entries for one session.
    #[must_use]
    pub fn archive_activity(&self, session_id: &str) -> Vec<Value> {
        let items: Vec<Value> = self
            .running_descendants(session_id)
            .into_iter()
            .map(|(id, label)| {
                label.map_or_else(
                    || json!({ "id": id }),
                    |label| json!({ "id": id, "label": label }),
                )
            })
            .collect();
        if items.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "kind": "subagent", "items": items })]
        }
    }

    /// Whether a step of `session_id` sits beneath an archived ancestor.
    #[must_use]
    pub fn archive_pre_step_rejects(&self, session_id: &str) -> bool {
        let archived = self.seams.archived_session_ids();
        if archived.is_empty() {
            return false;
        }
        self.ancestors_of(session_id)
            .iter()
            .any(|ancestor| archived.contains(ancestor))
    }

    /// Stops the given sessions' descendants: unmanaged running
    /// descendants are cancelled as their parent, then every managed
    /// activation of the stopped sessions (or beneath them) is disposed
    /// child-first.
    ///
    /// # Errors
    ///
    /// Aggregates disposal failures as `DRAIN_FAILED`.
    pub fn archive_stop(&self, session_ids: &[String]) -> Result<(), SubagentError> {
        let mut unmanaged: Vec<String> = Vec::new();
        for session_id in session_ids {
            for (child, _label) in self.running_descendants(session_id) {
                let resident = self
                    .resident
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains_key(&child);
                if !resident && !unmanaged.contains(&child) {
                    unmanaged.push(child);
                }
            }
        }
        for child in unmanaged {
            if let Err(error) = self
                .seams
                .agent_cancel(&child, &json!({ "kind": "parent" }), false)
            {
                eprintln!(
                    "fr-subagent: cancelling \"{child}\" for a stopped Session failed: {error}"
                );
            }
        }
        self.dispose_stopped(session_ids)
    }

    fn dispose_stopped(&self, session_ids: &[String]) -> Result<(), SubagentError> {
        let stopped: BTreeSet<&str> = session_ids.iter().map(String::as_str).collect();
        let mut victims: Vec<(usize, String)> = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident
                .iter()
                .filter(|(child_id, activation)| {
                    stopped.contains(child_id.as_str())
                        || activation
                            .ancestry
                            .iter()
                            .any(|ancestor| stopped.contains(ancestor.as_str()))
                })
                .map(|(child_id, activation)| (activation.ancestry.len(), child_id.clone()))
                .collect()
        };
        victims.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let mut failures = Vec::new();
        for (_, child_id) in victims {
            if let Err(error) = self.dispose_activation(&child_id) {
                failures.push(format!("{}: {}", child_id, error.message));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(SubagentError::new("DRAIN_FAILED", failures.join("; ")))
        }
    }
}
