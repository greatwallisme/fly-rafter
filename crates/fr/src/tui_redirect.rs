//! Early terminal ownership for the TUI entry.
//!
//! The TUI owns the terminal from the start of the boot chain, not only once
//! the entry plugin runs: foreign writers during plugin activation — the
//! compaction spill sweep and MCP stdio child processes that inherit stderr —
//! must land in the per-boot diagnostics log instead of interleaving with
//! the alternate screen. The host captures the original stderr descriptor
//! before any plugin or child exists, redirects descriptor 2 onto the log,
//! and hands the render descriptor number and log path to the TUI plugin
//! through the process environment.

use std::path::{Path, PathBuf};

/// The environment variable carrying the original-stderr descriptor number.
pub const RENDER_FD_ENV: &str = "FR_TUI_RENDER_FD";
/// The environment variable carrying the diagnostics log path.
pub const DIAGNOSTICS_LOG_ENV: &str = "FR_TUI_DIAGNOSTICS_LOG";

/// One early capture: the render descriptor and the log path.
#[derive(Debug)]
pub struct TuiCapture {
    /// A dup of the original stderr descriptor (owned by the host until the
    /// entry returns); the TUI plugin dups it through the environment.
    #[cfg(unix)]
    original: Option<std::fs::File>,
    /// The per-boot diagnostics log descriptor 2 now points at.
    path: PathBuf,
}

impl TuiCapture {
    /// The diagnostics log path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The raw descriptor number of the preserved original stderr.
    #[must_use]
    pub fn render_fd(&self) -> Option<i32> {
        #[cfg(unix)]
        {
            self.original.as_ref().map(std::os::fd::AsRawFd::as_raw_fd)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Restores descriptor 2 onto the original stderr (idempotent).
    ///
    /// The host calls this when boot returns so a fatal report and any
    /// post-entry console output still reach the invoking shell.
    #[expect(
        unsafe_code,
        reason = "restoring terminal ownership needs dup2 on the process stderr descriptor"
    )]
    pub fn restore(&mut self) {
        #[cfg(unix)]
        if let Some(file) = self.original.take() {
            use std::os::fd::AsRawFd as _;
            // SAFETY: `file` is an owned dup of the original stderr and the
            // target is descriptor 2; both descriptors stay open for the
            // duration of the call.
            let _ = unsafe { libc::dup2(file.as_raw_fd(), 2) };
        }
    }
}

impl Drop for TuiCapture {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Captures the original stderr and redirects descriptor 2 onto a fresh
/// TUI diagnostics log under `<home>/logs/`.
///
/// # Errors
///
/// Returns the OS error when the log directory, log file, descriptor dup, or
/// descriptor redirect fails. The caller treats the capture as best-effort
/// and falls back to the TUI plugin's own late redirect.
#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "terminal ownership needs dup/dup2/fcntl on the process stderr descriptor"
)]
pub fn capture(home: &Path) -> std::io::Result<TuiCapture> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};

    let log_dir = home.join("logs");
    let mut dir_builder = std::fs::DirBuilder::new();
    dir_builder.mode(0o700);
    dir_builder.recursive(true).create(&log_dir)?;
    let stamp = fr::diagnostics::iso_timestamp().replace(':', "-");
    let path = log_dir.join(format!("tui-{stamp}-{}.log", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    options.mode(0o600);
    let file = options.open(&path)?;
    // SAFETY: F_DUPFD_CLOEXEC clones descriptor 2 into a fresh descriptor at
    // least 3 with close-on-exec set; no other thread exists at this boot
    // point.
    let render_fd = unsafe { libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3) };
    if render_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the fcntl above returned a fresh owned descriptor.
    let original = unsafe { std::fs::File::from_raw_fd(render_fd) };
    // SAFETY: `file` is an open diagnostics log owned by this call and the
    // target is the process stderr descriptor.
    if unsafe { libc::dup2(file.as_raw_fd(), 2) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(TuiCapture {
        original: Some(original),
        path,
    })
}

/// The non-unix twin: the early capture needs the unix descriptor face, so
/// the caller keeps the TUI plugin's late redirect behavior.
///
/// # Errors
///
/// Always returns a platform-unsupported error.
#[cfg(not(unix))]
pub fn capture(_home: &Path) -> std::io::Result<TuiCapture> {
    Err(std::io::Error::other(
        "early TUI stderr capture needs the unix face",
    ))
}
