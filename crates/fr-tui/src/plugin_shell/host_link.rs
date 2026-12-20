use std::time::Duration;

pub use fr_host_link::HostLink;

/// The frame budget: a burst of bus events (a token stream arrives as
/// one event per chunk) coalesces into at most one draw per budget, so
/// the terminal work tracks wall time instead of chunk count. Streaming
/// repaints ride the same 100ms cadence as the idle ticker (the shadow
/// contract 176 `MarkDirty` discipline); keystrokes, asks, and command
/// replies reset the deadline to paint immediately (`DrawNow`).
pub(super) const FRAME: Duration = Duration::from_millis(100);

/// The minimum quiet time after a frame, as a multiple of the frame's own
/// render cost. A normal frame is governed by [`FRAME`]; an expensive one
/// (a huge markdown block) yields a duty cycle of at most 1/15, capped at
/// 500ms so a long-session transcript never goes multi-second without a
/// repaint — output keeps refreshing and input feels live.
pub(super) const MAX_FRAME_SPACING: Duration = Duration::from_millis(500);
