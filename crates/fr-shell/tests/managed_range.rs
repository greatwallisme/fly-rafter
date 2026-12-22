//! The managed-range liveness pin (the historical shell review P0): a
//! subprocess that leaves a background survivor behind must keep the range
//! observable until that survivor is gone, and `terminate()` must be able to
//! reap it. The probe used to compare a negated group id against `/proc`'s
//! always-positive `pgrp`, so it always answered "empty": `wait_for_exit`
//! settled on the first poll and `terminate()` short-circuited before the
//! ladder thread ever started.

#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use fr_shell::subprocess::{
    OutputMode, SpawnSpec, StdinMode, Stdio, SubprocessCollect, linux_group_has_live_members, spawn,
};

/// The probe takes the positive POSIX group id and answers `Some(true)` for
/// a group holding a live member.
#[test]
fn the_liveness_probe_reads_the_positive_group_id() {
    // The positive POSIX group id this test process actually belongs to
    // (a test runner often shares its group with the harness, so the pid is
    // not the group id).
    let group = linux_process_group_of(std::process::id());
    assert_eq!(
        linux_group_has_live_members(group),
        Some(true),
        "the caller's own group has a live member (itself)"
    );
    // An id no live group can plausibly carry: no /proc entry matches, so
    // the probe cannot prove either outcome.
    assert_eq!(
        linux_group_has_live_members(i32::MAX - 1),
        None,
        "an unmatched group id is unobservable, never 'empty'"
    );
}

/// A direct child that exits while a background survivor holds the group:
/// the range must stay observable, and `terminate()` must reap the survivor.
#[test]
fn a_survivor_outliving_the_direct_child_keeps_the_range_observable() {
    let spec = SpawnSpec {
        // The leader forks a long-lived sleeper into the same group and
        // exits immediately.
        argv: vec![
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            "sleep 60 & exit 0".to_owned(),
        ],
        cwd: "/".to_owned(),
        stdio: Stdio {
            stdin: StdinMode::Ignore,
            stdout: OutputMode::Collect(SubprocessCollect {
                max_bytes: 4096,
                spill: None,
            }),
            stderr: OutputMode::Collect(SubprocessCollect {
                max_bytes: 4096,
                spill: None,
            }),
        },
        grace_ms: 200.0,
        env: None,
    };
    let handle = spawn(&spec, None).expect("the survivor spawn starts");

    // The direct child settles; the group still holds the survivor.
    let settled = handle.wait_for_exit(Some(Instant::now() + Duration::from_secs(5)));
    assert!(
        !settled,
        "the managed range still holds a survivor, so wait_for_exit must not answer settled"
    );

    handle.terminate();
    let reaped = handle.wait_for_exit(Some(Instant::now() + Duration::from_secs(10)));
    assert!(
        reaped,
        "terminate() must reap the survivor even though the direct child already exited"
    );
}

/// A spawned range registers itself for the process-exit force-stop and
/// leaves the registry once its range is observed gone.
///
/// The defect this pins: `terminate_for_host_exit` had no caller, so a
/// graceful teardown that outlived the shutdown grace let every managed
/// descendant orphan when the process exited.
#[test]
fn a_spawned_range_registers_and_retires_its_host_exit_target() {
    let spec = SpawnSpec {
        argv: vec!["/bin/true".to_owned()],
        cwd: "/".to_owned(),
        stdio: Stdio {
            stdin: StdinMode::Ignore,
            stdout: OutputMode::Collect(SubprocessCollect {
                max_bytes: 4096,
                spill: None,
            }),
            stderr: OutputMode::Collect(SubprocessCollect {
                max_bytes: 4096,
                spill: None,
            }),
        },
        grace_ms: 200.0,
        env: None,
    };
    let handle = spawn(&spec, None).expect("the range spawns");
    // The registry is process-wide, so the assertion names this range's own
    // group id instead of a global count.
    assert!(
        fr_shell::host_exit::contains(handle.group_pid_for_test()),
        "the spawned range is registered for the host-exit force-stop"
    );
    assert!(
        handle.wait_for_exit(Some(Instant::now() + Duration::from_secs(10))),
        "the short-lived range settles"
    );
    assert!(
        !fr_shell::host_exit::contains(handle.group_pid_for_test()),
        "a settled range leaves no host-exit registration behind"
    );
}

/// Reads `/proc/<pid>/stat` field 5 (pgrp) — always a positive group id.
fn linux_process_group_of(pid: u32) -> i32 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("own stat");
    let rest = stat.rsplit_once(')').expect("comm parens").1;
    rest.split_whitespace()
        .nth(2)
        .expect("pgrp field")
        .parse()
        .expect("pgrp integer")
}

/// A group holding only a zombie still matches the group id, but the probe
/// must answer `Some(false)`: a zombie is not an executing member (the dsh
/// `/^[ZXx]$/` exclusion). This is the branch that ends the managed range
/// once the direct child is reaped but its entry lingers.
#[test]
fn a_zombie_only_group_reads_as_empty() {
    use std::os::unix::process::CommandExt as _;
    let mut child = std::process::Command::new("/bin/true")
        .process_group(0)
        .spawn()
        .expect("the zombie spawn starts");
    let pid = child.id();
    let group = i32::try_from(pid).expect("pid fits a group id");
    // Wait for the direct child's exit WITHOUT reaping it: `try_wait` reaps,
    // so poll `/proc` for the zombie state instead and keep the handle.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let state = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .map(ToOwned::to_owned);
        if state.as_deref() == Some("Z") {
            break;
        }
        assert!(Instant::now() < deadline, "the child never became a zombie");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The group id equals the leader pid (it leads its own group).
    assert_eq!(
        linux_group_has_live_members(group),
        Some(false),
        "a zombie-only group holds no executing member"
    );
    // Reap so the suite leaves no zombie behind.
    let _ = child.wait();
}
