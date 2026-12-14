// Rust guideline compliant 2026-12-14
//! Synchronized terminal frame updates (CSI 2026, UI-10).
//!
//! Wrapping one rendered frame between `?2026h` and `?2026l` lets terminals
//! that support the mode present the frame atomically instead of tearing a
//! slow redraw over a partial previous state. Terminals without support
//! ignore the private mode.

use std::io::{self, Write};

/// Begin a synchronized update (`CSI ? 2026 h`).
pub const BEGIN: &[u8] = b"\x1b[?2026h";
/// End a synchronized update (`CSI ? 2026 l`).
pub const END: &[u8] = b"\x1b[?2026l";

/// Runs one frame operation between the synchronized-update markers and flushes
/// both edges.
///
/// The closing marker is written even when the operation reports an error, so
/// the terminal is never left in hold mode.
///
/// # Errors
///
/// Returns the first I/O error from writing or flushing either marker.
pub fn synchronized_update<W: Write, T>(
    out: &mut W,
    operation: impl FnOnce() -> T,
) -> io::Result<T> {
    out.write_all(BEGIN)?;
    out.flush()?;
    let result = operation();
    out.write_all(END)?;
    out.flush()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{BEGIN, END, synchronized_update};

    #[test]
    fn frame_update_is_bracketed_by_the_sync_markers() {
        let mut buffer = Vec::new();
        let value = synchronized_update(&mut buffer, || 7).expect("write");
        assert_eq!(value, 7);
        assert_eq!(buffer, [BEGIN, END].concat());
    }
}
