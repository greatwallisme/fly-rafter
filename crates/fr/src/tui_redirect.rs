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
//!
//! The preserved descriptor also carries the boot's single-line status
//! (the 2026-12-27 startup finding): a join that outlives its grace
//! refreshes one line in place there instead of leaving the terminal
//! blank, and clears it before the entry takes over.

use std::path::{Path, PathBuf};

use fr::boot_progress::TerminalStatus;

/// The environment variable carrying the original-stderr descriptor number.
pub const RENDER_FD_ENV: &str = "FR_TUI_RENDER_FD";
/// The environment variable carrying the diagnostics log path.
pub const DIAGNOSTICS_LOG_ENV: &str = "FR_TUI_DIAGNOSTICS_LOG";

/// The terminal column count assumed when the size cannot be read.
const DEFAULT_TERMINAL_WIDTH: usize = 80;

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

    /// The single-line boot status writer over the preserved terminal.
    ///
    /// # Errors
    ///
    /// The preserved descriptor is absent (a capture without a render
    /// face, or one already restored) or its clone failed (a descriptor
    /// limit); the reason names which, so the caller can log it — a
    /// silently missing status line is the blank terminal this feature
    /// exists to fix.
    pub fn boot_status(&self) -> Result<TerminalStatus<std::fs::File>, String> {
        #[cfg(unix)]
        {
            let file = self
                .original
                .as_ref()
                .ok_or_else(|| "the original stderr descriptor was not preserved".to_owned())?;
            let sink = file.try_clone().map_err(|error| {
                format!("cannot clone the preserved terminal descriptor: {error}")
            })?;
            Ok(TerminalStatus::new(sink, terminal_width(file)))
        }
        #[cfg(not(unix))]
        {
            Err("the boot status needs the unix terminal descriptor face".to_owned())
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

/// The terminal column count of `file`, or [`DEFAULT_TERMINAL_WIDTH`] when
/// the size cannot be read (a pipe, a non-unix platform).
#[cfg(unix)]
fn terminal_width(file: &std::fs::File) -> usize {
    use std::os::fd::AsRawFd as _;
    #[expect(
        unsafe_code,
        reason = "reading the terminal width needs the TIOCGWINSZ ioctl"
    )]
    let columns = {
        let mut winsize = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: `winsize` is a live, writable C struct for the call and
        // `TIOCGWINSZ` only writes into it; the descriptor is open.
        let read = unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCGWINSZ, &mut winsize) };
        if read == 0 {
            usize::from(winsize.ws_col)
        } else {
            0
        }
    };
    if columns > 0 {
        columns
    } else {
        DEFAULT_TERMINAL_WIDTH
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
