// Rust guideline compliant 2026-10-29
//! The filesystem observation gate (dsh `fs-observation-policy` port).
//!
//! The PRD 434 ruling places the observation policy in the fs tool
//! domain, so this is an in-crate module rather than a separate
//! plugin: the `fs/write-intent` and `fs/edit-intent` waterfalls are
//! dispatched by the tool bodies themselves (same crate, no
//! cross-plugin dispatch — the Q101′A dylib limitation) and the
//! `fs/observed` recorder is a synchronous direct call.
//!
//! The observed-file state keys first by the owner (the agent session
//! id; a call with no owner reads freely but cannot satisfy the
//! write/edit prior-observation policy), then by the opaque target
//! key. An entry's presence is the prior-observation record; its
//! discriminant keeps confirmed absence distinct from an unseen
//! target.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::fs_types::FsError;
use crate::fs_types::FsErrorCode;
use crate::fs_types::FsObservation;
use crate::fs_types::FsTarget;
use crate::fs_types::FsWriteIntent;

/// The observed-state owner (the dsh `FsObservationActor.agent.session`
/// identity, carried as the session id string).
type Owner = String;

/// Per-owner observed-file state and the three `fs/*` decisions over
/// it (the dsh `ObservedStateGate`).
///
/// The gate is enabled only when the deployment selects the
/// `fs-observation-policy` row (`fr-tools-builtin` config key
/// `fs-observation-policy`, default off — the shipped dsh bundles leave
/// the row disabled). While disabled every decision is unconditional
/// and observation recording is a no-op.
#[derive(Debug)]
pub struct ObservedStateGate {
    enabled: bool,
    observed: Mutex<HashMap<Owner, HashMap<String, FsObservation>>>,
}

impl Default for ObservedStateGate {
    fn default() -> Self {
        Self::new(false)
    }
}

impl ObservedStateGate {
    /// Creates the gate with the deployment's policy switch (one
    /// instance per activation; the teardown drops all state).
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            observed: Mutex::new(HashMap::new()),
        }
    }

    /// Whether the observation policy is active.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Drop all recorded state (the dsh disposal/HMR-safety arm).
    ///
    /// # Panics
    ///
    /// Poisoned lock (a panicking recorder held the mutex) — the
    /// recorder bodies cannot panic, so this is unreachable in
    /// practice.
    pub fn clear(&self) {
        self.observed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Decide the write intent: unseen or confirmed absent ⇒
    /// `createIfAbsent`; confirmed present ⇒ `replaceIfVersion` at the
    /// observed version (the dsh `writeIntent`). `None` when the
    /// policy is disabled (an unconditional write).
    #[must_use]
    pub fn write_intent(&self, target: &FsTarget, actor: Option<&str>) -> Option<FsWriteIntent> {
        if !self.enabled {
            return None;
        }
        let Some(owner) = actor else {
            return Some(FsWriteIntent::CreateIfAbsent);
        };
        let prior = self.get(owner, &target.target_key);
        Some(match prior {
            Some(FsObservation::Present { version }) => FsWriteIntent::ReplaceIfVersion { version },
            _ => FsWriteIntent::CreateIfAbsent,
        })
    }

    /// Decide the edit version guard: unseen rejects with
    /// `FS_NOT_OBSERVED`, confirmed absence rejects with
    /// `FS_NOT_FOUND`, and presence supplies the observed version as
    /// the CAS basis (the dsh `editIntent`). `None` when the policy is
    /// disabled.
    ///
    /// # Errors
    ///
    /// The two prior-observation refusals with their verbatim texts.
    pub fn edit_intent(
        &self,
        target: &FsTarget,
        actor: Option<&str>,
    ) -> Result<Option<String>, FsError> {
        self.require_present(target, actor, "edit")
    }

    /// Decide the delete version guard (the dsh `deleteIntent`): the
    /// same authoritative presence requirement as editing. `None` when
    /// the policy is disabled.
    ///
    /// # Errors
    ///
    /// The two prior-observation refusals with their verbatim texts.
    pub fn delete_intent(
        &self,
        target: &FsTarget,
        actor: Option<&str>,
    ) -> Result<Option<String>, FsError> {
        self.require_present(target, actor, "delete")
    }

    fn require_present(
        &self,
        target: &FsTarget,
        actor: Option<&str>,
        verb: &str,
    ) -> Result<Option<String>, FsError> {
        if !self.enabled {
            return Ok(None);
        }
        let Some(owner) = actor else {
            return Err(FsError::new(
                FsErrorCode::NotObserved,
                format!("{verb} requires reading \"{}\" first", target.display_path),
            ));
        };
        match self.get(owner, &target.target_key) {
            None => Err(FsError::new(
                FsErrorCode::NotObserved,
                format!("{verb} requires reading \"{}\" first", target.display_path),
            )),
            Some(FsObservation::Absent) => Err(FsError::new(
                FsErrorCode::NotFound,
                format!("cannot {verb} \"{}\": not found", target.display_path),
            )),
            Some(FsObservation::Present { version }) => Ok(Some(version)),
        }
    }

    /// Record an authoritative present or absent observation for this
    /// owner and target (the dsh `observe`; a no-owner call records
    /// nothing useful, mirroring the source). A no-op while the policy
    /// is disabled.
    ///
    /// # Panics
    ///
    /// Poisoned lock (a panicking recorder held the mutex) — the
    /// recorder bodies cannot panic, so this is unreachable in
    /// practice.
    pub fn observe(&self, target: &FsTarget, observation: FsObservation, actor: Option<&str>) {
        if !self.enabled {
            return;
        }
        let Some(owner) = actor else {
            return;
        };
        self.observed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(owner.to_owned())
            .or_default()
            .insert(target.target_key.clone(), observation);
    }

    fn get(&self, owner: &str, target_key: &str) -> Option<FsObservation> {
        self.observed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(owner)
            .and_then(|by_target| by_target.get(target_key))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(key: &str) -> FsTarget {
        FsTarget {
            target_key: key.to_owned(),
            display_path: format!("/{key}"),
        }
    }

    #[test]
    fn disabled_gate_keeps_every_decision_unconditional() {
        let gate = ObservedStateGate::new(false);
        assert!(!gate.is_enabled());
        assert_eq!(gate.write_intent(&target("a"), Some("s1")), None);
        assert!(
            gate.edit_intent(&target("a"), Some("s1"))
                .expect("the disabled gate never refuses")
                .is_none()
        );
        assert!(
            gate.delete_intent(&target("a"), None)
                .expect("the disabled gate never refuses")
                .is_none()
        );
        gate.observe(
            &target("a"),
            FsObservation::Present {
                version: "v1".into(),
            },
            Some("s1"),
        );
        assert_eq!(gate.write_intent(&target("a"), Some("s1")), None);
    }

    #[test]
    fn write_intent_defaults_to_create_when_unseen() {
        let gate = ObservedStateGate::new(true);
        assert_eq!(
            gate.write_intent(&target("a"), Some("s1")),
            Some(FsWriteIntent::CreateIfAbsent)
        );
        assert_eq!(
            gate.write_intent(&target("a"), None),
            Some(FsWriteIntent::CreateIfAbsent)
        );
    }

    #[test]
    fn present_observation_guards_replace() {
        let gate = ObservedStateGate::new(true);
        gate.observe(
            &target("a"),
            FsObservation::Present {
                version: "v1".into(),
            },
            Some("s1"),
        );
        assert_eq!(
            gate.write_intent(&target("a"), Some("s1")),
            Some(FsWriteIntent::ReplaceIfVersion {
                version: "v1".into()
            })
        );
    }

    #[test]
    fn edit_requires_prior_read() {
        let gate = ObservedStateGate::new(true);
        let error = gate.edit_intent(&target("a"), Some("s1")).unwrap_err();
        assert_eq!(error.code, FsErrorCode::NotObserved);
        assert_eq!(error.message, "edit requires reading \"/a\" first");
        let error = gate.edit_intent(&target("a"), None).unwrap_err();
        assert_eq!(error.code, FsErrorCode::NotObserved);
    }

    #[test]
    fn delete_requires_prior_read() {
        let gate = ObservedStateGate::new(true);
        let error = gate.delete_intent(&target("a"), Some("s1")).unwrap_err();
        assert_eq!(error.code, FsErrorCode::NotObserved);
        assert_eq!(error.message, "delete requires reading \"/a\" first");
        gate.observe(&target("a"), FsObservation::Absent, Some("s1"));
        let error = gate.delete_intent(&target("a"), Some("s1")).unwrap_err();
        assert_eq!(error.code, FsErrorCode::NotFound);
        assert_eq!(error.message, "cannot delete \"/a\": not found");
    }

    #[test]
    fn absent_observation_rejects_edit_not_found() {
        let gate = ObservedStateGate::new(true);
        gate.observe(&target("a"), FsObservation::Absent, Some("s1"));
        let error = gate.edit_intent(&target("a"), Some("s1")).unwrap_err();
        assert_eq!(error.code, FsErrorCode::NotFound);
        assert_eq!(error.message, "cannot edit \"/a\": not found");
    }

    #[test]
    fn observation_is_owner_scoped_and_clearable() {
        let gate = ObservedStateGate::new(true);
        gate.observe(
            &target("a"),
            FsObservation::Present {
                version: "v1".into(),
            },
            Some("s1"),
        );
        assert_eq!(
            gate.write_intent(&target("a"), Some("s2")),
            Some(FsWriteIntent::CreateIfAbsent)
        );
        gate.clear();
        assert_eq!(
            gate.write_intent(&target("a"), Some("s1")),
            Some(FsWriteIntent::CreateIfAbsent)
        );
    }
}
