//! The projections spec's serial-streak acceptance, automated (Phase 30
//! 验收铁律): the `acp_delegate` e2e is the ring-regression vehicle, and the
//! contract requires six consecutive serial green runs with zero hangs and
//! zero reentrancy quick-fails. The test locates the already-built
//! `acp_delegate` test binary next to itself and drives it serially, failing
//! loud on any non-green iteration or pump-lane panic signature.

use std::path::PathBuf;
use std::process::Command;

/// Acceptance threshold from the spec scenario (serial >= 6 consecutive green).
const STREAK_LEN: usize = 6;

/// The delegate e2e whose serial green run is the ring-regression vehicle.
const VEHICLE_PREFIX: &str = "acp_delegate-";

/// Locates the newest built `acp_delegate` test binary next to this test
/// binary. Fails loud with the build instruction when absent (the same
/// cdylib-artifact freshness doctrine as the other process-level suites).
fn vehicle_binary() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(VEHICLE_PREFIX))
                && path.extension().is_none()
        })
        .filter_map(|path| {
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect();
    candidates.sort_by_key(|(modified, _)| *modified);
    candidates.pop().map(|(_, path)| path)
}

#[test]
fn serial_streak_runs_acp_delegate_six_times_green() {
    let binary = vehicle_binary().expect(
        "acp_delegate test binary not found next to this test; run \
         `cargo test -p fr` (or `cargo build --workspace`) first",
    );
    for run in 0..STREAK_LEN {
        let output = Command::new(&binary)
            .arg("--test-threads=1")
            .output()
            .expect("streak vehicle must spawn");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "streak run {run} was not green\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        for marker in ["fr-pump-lane", "reentrancy_cycle"] {
            assert!(
                !stdout.contains(marker) && !stderr.contains(marker),
                "streak run {run} carried the {marker} failure signature\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );
        }
    }
}
