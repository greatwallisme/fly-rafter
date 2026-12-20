/// Releases freed allocator pages back to the kernel (glibc).
///
/// The TUI's turn churn leaves free spans in the single arena; without an
/// explicit trim they stay resident until process exit. Called when a turn
/// settles and every 30s while idle, never on the per-frame path.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[expect(
    unsafe_code,
    reason = "glibc returns free heap pages only through malloc_trim; the call takes no pointers"
)]
pub(super) fn trim_allocator() {
    // SAFETY: `malloc_trim` is a process-wide allocator maintenance call
    // with no pointer arguments; it is thread-safe.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Non-glibc targets have no trim knob.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(super) const fn trim_allocator() {}
