// Rust guideline compliant 2026-11-20
//! Generated-catalog drift verification: the subagent tool catalog and
//! the `subagent:delegation` runtime-context constant are script-extracted
//! from the dsh sources (PRD 22), so this `--check` pass fails by design
//! when `FR_DSH_SOURCE` is absent or the sources and the artifacts differ.

use std::process::Command;

fn dsh_source() -> String {
    fr_config::process::var("FR_DSH_SOURCE")
        .expect("set FR_DSH_SOURCE to the deepseek-harness checkout (catalog constants verify against the sources)")
}

#[test]
fn generated_subagent_catalog_matches_the_dsh_sources() {
    let status = Command::new("python3")
        .arg("../../scripts/source/sync-from-dsh.py")
        .arg("tool-catalog")
        .arg("--check")
        .env("FR_DSH_SOURCE", dsh_source())
        .status()
        .expect("python3 is available to run scripts/source/sync-from-dsh.py tool-catalog");
    assert!(
        status.success(),
        "sync-from-dsh.py tool-catalog --check reported drift: rerun scripts/source/sync-from-dsh.py tool-catalog"
    );
}
