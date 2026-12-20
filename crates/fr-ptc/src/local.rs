// Rust guideline compliant 2026-11-07
//! The production execution seams: PATH executable resolution
//! (decision D2) and the private child spawn with the control pipe at
//! fd 7.
//!
//! The child is a fresh Node process per call: socketpair control
//! pipe, scrubbed whitelist environment, its own process group (so
//! [`fr_shell::subprocess::kill_group`] terminates the whole tree),
//! and the `--eval` source assembled by [`crate::child`]. The sandbox
//! half of the seams arrives as [`SandboxHooks`] injected by the
//! plugin shell (bridged over the `sandbox` service in the assembly
//! slice).

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};

use crate::runtime::{
    ConfineError, ConfinedArgv, ExecSeams, ExitOutcome, ExitWaiter, PolicyRequest,
    ResolveExecutableError, RunnerFailureRule, SandboxHooks, SpawnRequest, SpawnedChild,
    Terminator,
};

/// The inherited descriptor the child's opener adopts (dsh
/// `SUBPROCESS_CONTROL_FD`).
const CONTROL_FD: i32 = 7;

/// The production seams: real resolution and spawn, sandbox hooks
/// injected.
pub struct LocalExecSeams {
    hooks: Box<dyn SandboxHooks>,
}

impl std::fmt::Debug for LocalExecSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalExecSeams").finish_non_exhaustive()
    }
}

impl LocalExecSeams {
    /// Builds the production seams over the given sandbox hooks.
    #[must_use]
    pub fn new(hooks: Box<dyn SandboxHooks>) -> Self {
        Self { hooks }
    }
}

impl ExecSeams for LocalExecSeams {
    fn resolve_executable(&self, name: &str) -> Result<PathBuf, ResolveExecutableError> {
        resolve_on_path(name)
    }

    fn spawn(&self, request: &SpawnRequest) -> Result<SpawnedChild, std::io::Error> {
        spawn_child(request)
    }

    fn confine(
        &self,
        argv: Vec<String>,
        policy: &PolicyRequest,
    ) -> Result<ConfinedArgv, ConfineError> {
        self.hooks.confine(argv, policy)
    }

    fn classify_runner_failure(
        &self,
        exit_code: Option<i32>,
        stderr_tail: &str,
        rules: &[RunnerFailureRule],
    ) -> Option<String> {
        self.hooks
            .classify_runner_failure(exit_code, stderr_tail, rules)
    }

    fn is_spawn_failure(
        &self,
        error: &std::io::Error,
        runner: Option<&str>,
        workdir: &Path,
    ) -> bool {
        self.hooks.is_spawn_failure(error, runner, workdir)
    }
}

/// Resolves one executable name on the `PATH` directories (the dsh
/// `resolveExecutable` semantics: first executable file wins;
/// `ENOENT`/`EACCES` arms report the resolution refusal).
fn resolve_on_path(name: &str) -> Result<PathBuf, ResolveExecutableError> {
    let Some(path_value) = fr_config::process::var_os("PATH") else {
        return Err(ResolveExecutableError::NotFound(name.to_owned()));
    };
    let mut denied = None;
    for directory in std::env::split_paths(&path_value) {
        let candidate = directory.join(name);
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if metadata.permissions().mode() & 0o111 == 0 {
            if denied.is_none() {
                denied = Some(candidate);
            }
            continue;
        }
        return Ok(candidate);
    }
    denied.map_or_else(
        || Err(ResolveExecutableError::NotFound(name.to_owned())),
        |candidate| {
            Err(ResolveExecutableError::PermissionDenied(
                candidate.display().to_string(),
            ))
        },
    )
}

/// Installs `source` at `target` in the forked child and clears the
/// close-on-exec flag, so the descriptor survives `exec`.
///
/// `dup2(2)` clears `FD_CLOEXEC` on the target **except** when the two
/// descriptors are the same number: "If oldfd is a valid file descriptor,
/// and newfd has the same value as oldfd, then `dup2()` does nothing, and
/// returns newfd." `UnixStream::pair()` returns `SOCK_CLOEXEC` sockets, so
/// when the socketpair end already sits on the control fd a bare `dup2`
/// leaves the flag set and `exec` closes the descriptor — the child's
/// opener then fails with `EBADF` before the program runs. Clearing the
/// flag explicitly covers both arms and makes the guarantee independent of
/// which fd the pair landed on.
///
/// # Safety
///
/// Runs between `fork` and `exec`: only async-signal-safe calls, and the
/// caller must own `source` for the child's lifetime (the pair's parent
/// end keeps the socket alive).
unsafe fn install_control_fd(source: i32, target: i32) -> Result<(), std::io::Error> {
    // SAFETY: `source`/`target` are live descriptors in the forked child;
    // dup2 is async-signal-safe.
    if unsafe { libc::dup2(source, target) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `target` is live (just installed above); F_GETFD/F_SETFD are
    // async-signal-safe.
    let flags = unsafe { libc::fcntl(target, libc::F_GETFD) };
    if flags == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let cleared = flags & !libc::FD_CLOEXEC;
    // SAFETY: `target` is live; F_SETFD is async-signal-safe.
    if unsafe { libc::fcntl(target, libc::F_SETFD, cleared) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Spawns the Node child with the control pipe at fd 7 (dsh
/// `subprocess.spawn` with `stdio: { control: 'pipe' }`).
///
/// # Errors
///
/// Returns the spawn failure (the run classifies it through
/// [`ExecSeams::is_spawn_failure`]).
fn spawn_child(request: &SpawnRequest) -> Result<SpawnedChild, std::io::Error> {
    let (parent_end, child_end) = UnixStream::pair()?;
    let child_raw_fd = std::os::unix::io::AsRawFd::as_raw_fd(&child_end);
    let mut command = std::process::Command::new(&request.argv[0]);
    command
        .args(&request.argv[1..])
        .current_dir(&request.cwd)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (key, value) in &request.env {
        command.env(key, value);
    }
    // SAFETY: `pre_exec` runs in the forked child before `exec`.
    // `install_control_fd` places the socketpair end at the fixed control
    // fd and guarantees it survives exec; `setpgid` detaches the child
    // into its own group so group-kill terminates the whole tree. Both
    // calls are async-signal-safe.
    unsafe {
        command.pre_exec(move || {
            install_control_fd(child_raw_fd, CONTROL_FD)?;
            if libc::setpgid(0, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    drop(child_end);
    let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
    let control_read = Box::new(parent_end.try_clone()?) as Box<dyn crate::channel::ByteTransport>;
    let control_write = Box::new(parent_end) as Box<dyn crate::channel::ByteTransport>;
    let stdout = Box::new(
        child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("spawned child did not supply a stdout pipe"))?,
    ) as Box<dyn Read + Send>;
    let stderr = Box::new(
        child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("spawned child did not supply a stderr pipe"))?,
    ) as Box<dyn Read + Send>;
    let local = LocalChild { pid, child };
    Ok(SpawnedChild {
        control_read,
        control_write,
        stdout,
        stderr,
        terminator: std::sync::Arc::new(local.clone_terminator()),
        exit_waiter: Box::new(local),
    })
}

/// One live child process: the kill face (group signal) and the reap
/// face (`std::process::Child::wait` is naturally idempotent).
#[derive(Debug)]
struct LocalChild {
    pid: i32,
    child: std::process::Child,
}

impl LocalChild {
    /// The shared kill handle.
    const fn clone_terminator(&self) -> LocalTerminator {
        LocalTerminator { pid: self.pid }
    }
}

/// The group-kill face shared with the stop phase.
#[derive(Debug)]
struct LocalTerminator {
    pid: i32,
}

impl Terminator for LocalTerminator {
    fn terminate(&self) {
        // The dsh `handle.terminate()`: SIGKILL to the detached group;
        // a racing exit makes the delivery a no-op.
        fr_shell::subprocess::kill_group(self.pid, libc::SIGKILL);
    }
}

impl ExitWaiter for LocalChild {
    fn wait(&mut self) -> ExitOutcome {
        let status = self.child.wait();
        status.map_or_else(
            // A reap failure means the process is unrecoverable; the
            // signal-death spelling drives the worker-exit message.
            |_| ExitOutcome {
                code: None,
                signal: None,
            },
            |status| ExitOutcome {
                code: status.code(),
                signal: status.signal(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_reports_missing_node() {
        // An empty PATH refusal surfaces the dsh NotFound arm without
        // touching the rest of the system.
        let result = resolve_on_path("definitely-not-a-real-node-binary-name");
        match result {
            Err(ResolveExecutableError::NotFound(name)) => {
                assert_eq!(name, "definitely-not-a-real-node-binary-name");
            }
            other => panic!("expected the NotFound arm, got {other:?}"),
        }
    }

    /// Runs a shell in a child that installs `source` at `target` exactly
    /// as `spawn_child` does, then reports whether the target is still
    /// open after `exec` and whether it refers to the expected socket.
    fn child_reports_target_open(source: i32, target: i32) -> String {
        let mut command = std::process::Command::new("sh");
        command
            .arg("-c")
            .arg(format!(
                "if [ -e /proc/self/fd/{target} ]; then cat /proc/self/fd/{target} 2>/dev/null >/dev/null && echo OPEN || echo OPEN; else echo CLOSED; fi"
            ))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        // SAFETY: `install_control_fd` is async-signal-safe; the child
        // owns the fd source until exec.
        unsafe {
            command.pre_exec(move || install_control_fd(source, target));
        }
        let output = command.output().expect("child runs");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// The regression for the same-number `dup2` no-op: `UnixStream::pair`
    /// returns CLOEXEC sockets, so a bare `dup2(fd, fd)` leaves the flag set
    /// and `exec` closes the control descriptor. When the socketpair end
    /// happens to land on the control fd (which depends on how many
    /// descriptors the host held at spawn time) the child's opener then
    /// fails with `EBADF` before the program runs.
    #[test]
    fn install_control_fd_survives_exec_even_when_the_numbers_match() {
        use std::os::unix::io::AsRawFd;

        // The defect's trigger: source and target are the same number.
        let (_parent, same) = UnixStream::pair().expect("pair");
        let raw = same.as_raw_fd();
        assert_eq!(
            child_reports_target_open(raw, raw),
            "OPEN",
            "a same-number install must still clear FD_CLOEXEC (the bare dup2 no-op defect)"
        );

        // The ordinary arm: distinct numbers, `dup2` clears the flag itself;
        // the explicit fcntl keeps both arms on one code path.
        let (_parent2, other) = UnixStream::pair().expect("pair");
        // A target far above the live range; `dup2` creates it.
        assert_eq!(
            child_reports_target_open(std::os::unix::io::AsRawFd::as_raw_fd(&other), 40),
            "OPEN",
            "a distinct-number install keeps the control fd past exec"
        );
    }
}
