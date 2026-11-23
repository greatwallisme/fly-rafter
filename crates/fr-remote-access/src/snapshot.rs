// Rust guideline compliant 2026-11-23
//! The index global carrying a page's opening access snapshot.
//!
//! Appendix v3 §7: the `__FR_REMOTE_ACCESS__` key the Host row writes and the
//! client mount reads (dsh `api/remote-access/src/snapshot.ts` brand-mapped).

/// The `globalThis` property an index injection row assigns to the page's
/// opening baseline (the fr brand spelling of dsh `__DSH_REMOTE_ACCESS__`).
pub const SNAPSHOT_KEY: &str = "__FR_REMOTE_ACCESS__";

/// The index injection row the Host always emits.
///
/// A `global` row carrying the owner baseline; a non-owner page's business row
/// overwrites it after every injection row (the injection-table order semantics
/// belong to the carrier).
#[must_use]
pub fn owner_baseline_row() -> serde_json::Value {
    serde_json::json!({
        "kind": "global",
        "name": SNAPSHOT_KEY,
        "value": { "type": "baseline", "owner": true },
    })
}

#[cfg(test)]
mod tests {
    use super::{SNAPSHOT_KEY, owner_baseline_row};

    #[test]
    fn the_snapshot_key_is_the_fr_brand_spelling() {
        assert_eq!(SNAPSHOT_KEY, "__FR_REMOTE_ACCESS__");
        assert!(SNAPSHOT_KEY.starts_with("__FR_"));
    }

    #[test]
    fn index_injection_emits_owner_baseline() {
        let row = owner_baseline_row();
        assert_eq!(row["kind"], "global");
        assert_eq!(row["name"], SNAPSHOT_KEY);
        assert_eq!(
            row["value"],
            serde_json::json!({"type": "baseline", "owner": true})
        );
    }
}
