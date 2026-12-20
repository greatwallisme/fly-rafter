//! TUI diagnostics redirection (the terminal-ownership face).
//!
//! The alternate screen owns the terminal while the TUI runs; foreign
//! stderr writers (plugin warn sinks such as the spill sweep) must never
//! interleave with the render loop. The host captures the render handle (a
//! dup of the original stderr) and redirects the process stderr descriptor
//! onto a per-boot log file under `$FR_HOME/logs/` before any plugin or
//! child process exists, then passes the descriptor and log path through
//! the environment; a direct plugin invocation falls back to capturing at
//! takeover. The startup-diagnostics face conventions apply (dir `0o700`,
//! file `0o600`, `tui-<iso-with-dashes>-<uuid>.log`). Diagnostics warnsites
//! across the plugins keep their verbatim texts; only the destination
//! moves. A non-empty log is surfaced on exit.

#[cfg(unix)]
use std::os::fd::{AsRawFd as _, FromRawFd as _};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;

/// The environment variable carrying the host-captured render descriptor.
pub const HOST_RENDER_FD_ENV: &str = "FR_TUI_RENDER_FD";
/// The environment variable carrying the host-created diagnostics log path.
pub const HOST_DIAGNOSTICS_LOG_ENV: &str = "FR_TUI_DIAGNOSTICS_LOG";

/// The terminal ownership captured by the host before plugin activation.
#[derive(Debug)]
pub struct HostCapture {
    /// A dup of the original stderr (the render surface).
    pub handle: std::fs::File,
    /// The host-created diagnostics log path, when supplied.
    pub diagnostics: Option<PathBuf>,
}

/// Adopts the host-captured render descriptor, if the host provided one.
///
/// The returned handle is a fresh dup; the host keeps its own copy alive
/// until the entry returns. A missing or malformed variable returns `None`
/// so the shell falls back to the late capture path.
#[must_use]
pub fn adopt_host_capture() -> Option<HostCapture> {
    let raw = fr_config::process::var(HOST_RENDER_FD_ENV).ok()?;
    let fd = raw.trim().parse::<i32>().ok()?;
    #[cfg(not(unix))]
    {
        let _ = fd;
        return None;
    }
    #[cfg(unix)]
    {
        // SAFETY: the host sets the variable to a live dup of its original
        // stderr before the entry starts; `dup` clones that descriptor into
        // one fresh descriptor owned by the returned File.
        let cloned = unsafe { libc::dup(fd) };
        if cloned < 0 {
            return None;
        }
        // SAFETY: `dup` returned a fresh owned descriptor.
        let handle = unsafe { std::fs::File::from_raw_fd(cloned) };
        let diagnostics = fr_config::process::var(HOST_DIAGNOSTICS_LOG_ENV)
            .ok()
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from);
        Some(HostCapture {
            handle,
            diagnostics,
        })
    }
}

/// Dups the process stderr into one owned render handle. The call must
/// happen before [`redirect_diagnostics_to_log`] so the dup still
/// references the tty.
///
/// # Errors
///
/// Returns the OS error when `dup` fails (fd exhaustion is the realistic
/// case).
#[cfg(unix)]
pub fn dup_stderr_handle() -> std::io::Result<std::fs::File> {
    // SAFETY: `dup` clones the process stderr descriptor; the fresh fd
    // is immediately owned by the returned File.
    let fd = unsafe { libc::dup(std::io::stderr().as_raw_fd()) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `dup` handed back a fresh owned descriptor.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// The non-unix twin: the shared stderr behavior stays until a platform
/// carrier lands, so no render handle exists there.
#[cfg(not(unix))]
pub fn dup_stderr_handle() -> std::io::Result<std::fs::File> {
    Err(std::io::Error::other("tty dup needs the unix face"))
}

/// Redirects the process stderr onto a fresh TUI diagnostics log and
/// returns its path.
///
/// Best-effort: a `None` outcome (home resolution, directory creation,
/// file creation, or the descriptor redirect failed) keeps the previous
/// stderr sharing behavior.
#[must_use]
pub fn redirect_diagnostics_to_log() -> Option<PathBuf> {
    #[cfg(not(unix))]
    {
        // The redirect twin targets the dup2 face; other platforms keep
        // the shared stderr behavior until their own carrier lands.
        return None;
    }
    #[cfg(unix)]
    {
        let home = fr_config::resolve_home(None).ok()?;
        let log_dir = home.join("logs");
        let mut dir_builder = std::fs::DirBuilder::new();
        dir_builder.mode(0o700);
        dir_builder.recursive(true).create(&log_dir).ok()?;
        let path = log_dir.join(format!("tui-{}-{}.log", stamp(), uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        options.mode(0o600);
        let file = options.open(&path).ok()?;
        let redirected = redirect_stderr_to(file.as_raw_fd());
        // The duplicated descriptor keeps the log open; the local handle
        // drops either way.
        redirected.then_some(path)
    }
}

/// The descriptor redirect: process stderr (fd 2) joins the diagnostics
/// log so every writer in the process — every plugin dylib included —
/// lands in the file instead of the render surface.
#[cfg(unix)]
fn redirect_stderr_to(fd: std::os::fd::RawFd) -> bool {
    // SAFETY: `fd` is the open diagnostics log owned by this call, and the
    // target `2` is the process stderr the TUI shell replaces at takeover;
    // the render handle was captured as a dup before this call, so nothing
    // reads fd 2 for rendering afterwards.
    unsafe { libc::dup2(fd, 2) == 0 }
}

/// ISO-8601 UTC stamp with dashes (`YYYY-MM-DDTHH-MM-SS.mmmZ`), the
/// startup-diagnostics face twin (`crates/fr/src/diagnostics.rs`).
#[must_use]
fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs().cast_signed();
    let millis = now.subsec_millis();
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{h:02}-{min:02}-{s:02}.{millis:03}Z",
        h = tod / 3_600,
        min = (tod % 3_600) / 60,
        s = tod % 60
    )
}

/// The Hinnant civil-from-days algorithm (the startup-diagnostics twin):
/// epoch day number → `(year, month, day)`.
///
/// # Panics
///
/// Never: the civil algorithm bounds month to 1..=12 and day to 1..=31.
#[must_use]
pub const fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097).cast_unsigned();
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe.cast_signed() + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "civil calendar month (1..=12) and day (1..=31) always fit u32"
    )]
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::civil_from_days;

    #[test]
    fn civil_days_match_known_dates() {
        // 1970-01-01 = day 0 (the epoch anchor the inverse era term must
        // not shift) and 2026-11-10 = day 20767 (56*365 + 14 leap days +
        // the 313 days to November 10).
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_767), (2026, 11, 10));
    }
}
