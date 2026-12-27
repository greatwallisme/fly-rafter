//! The boot join's progress face: a point-in-time snapshot of the live
//! tree, the observer the TUI's single-line status implements, and that
//! status renderer itself.
//!
//! The host reports a snapshot on a fixed cadence while the join waits
//! (the 2026-12-27 startup finding: a starved boot used to show a blank
//! terminal for the whole 30 s join). The observer owns its surface; the
//! host only times the reports and `finish`es the observer once the join
//! ends, on the success and the fatal path alike.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dougong::FiberState;

/// One slot's state in a [`BootSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootSlot {
    /// The composition row id.
    pub name: String,
    /// The fiber state at snapshot time.
    pub state: FiberState,
    /// Whether the row is required (agent-loop or the entry row).
    pub required: bool,
}

impl BootSlot {
    /// Whether the slot has not reached `Active` yet.
    #[must_use]
    pub fn pending(&self) -> bool {
        self.state != FiberState::Active
    }
}

/// A point-in-time view of the live tree during the boot join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootSnapshot {
    /// Time since the boot join started (the loader already applied).
    pub elapsed: Duration,
    /// Every live slot, sorted by row id.
    pub slots: Vec<BootSlot>,
}

impl BootSnapshot {
    /// The slots that have not reached `Active` yet, in row-id order.
    pub fn pending(&self) -> impl Iterator<Item = &BootSlot> {
        self.slots.iter().filter(|slot| slot.pending())
    }
}

/// Observes the boot join while it runs.
pub trait BootProgress: Send + Sync {
    /// Reports one snapshot; called on a fixed cadence while the join
    /// waits and never after [`finish`](Self::finish).
    fn report(&self, snapshot: &BootSnapshot);

    /// The join ended (success or fatal): the observer releases its
    /// surface. Called exactly once per boot.
    fn finish(&self);
}

/// The shared observer handle the boot chain accepts (`None` = silent).
pub type BootProgressHandle = Arc<dyn BootProgress>;

/// How long a boot may take before the status line appears.
///
/// A healthy boot (~1 s) never flickers the terminal; a starved one (the
/// 2026-12-27 finding: 30 s of blank screen before the fatal) shows its
/// progress.
pub const BOOT_STATUS_GRACE: Duration = Duration::from_millis(1500);

/// How many still-loading row names the status line names at most.
const STATUS_NAMED_ROWS: usize = 3;

/// Erase the whole current line (EC 2) after a carriage return.
const ERASE_LINE: &str = "\r\x1b[2K";

/// The single-line boot status, refreshed in place and cleared at finish.
///
/// One line while the boot join waits (never one line per report), cleared
/// when the join ends. The line lands on the sink the caller preserved (the
/// TUI's original terminal descriptor), so plugin diagnostics redirected
/// onto fd 2 never interleave with it. A fast boot writes nothing at all.
#[derive(Debug)]
pub struct TerminalStatus<W: Write> {
    /// The terminal sink (`Write` needs `&mut`).
    sink: Mutex<W>,
    /// The terminal column count the line is truncated to.
    width: usize,
    /// When the boot started (the grace and the elapsed clock).
    started: Instant,
    /// The last line written (empty = nothing on the terminal yet).
    last: Mutex<String>,
}

impl<W: Write> TerminalStatus<W> {
    /// Derives the status writer over `sink`, truncating to `width`
    /// columns; the grace clock starts now.
    pub fn new(sink: W, width: usize) -> Self {
        Self::with_started(sink, width, Instant::now())
    }

    /// [`TerminalStatus::new`] with an explicit grace-clock origin (the
    /// tests pin the grace without sleeping through it).
    #[must_use]
    pub fn with_started(sink: W, width: usize, started: Instant) -> Self {
        Self {
            sink: Mutex::new(sink),
            width: width.max(4),
            started,
            last: Mutex::new(String::new()),
        }
    }

    /// The one-line rendering of a snapshot: the elapsed seconds, the
    /// required rows still converging, and the count (plus a few names) of
    /// the other rows still loading. Parked non-required rows are routine
    /// (PRD 6.3) and stay off the line.
    #[must_use]
    pub fn render(&self, snapshot: &BootSnapshot) -> String {
        let elapsed = self.started.elapsed().as_secs();
        let mut parts = vec![format!("fr: starting ({elapsed}s)")];
        let required: Vec<String> = snapshot
            .slots
            .iter()
            .filter(|slot| slot.required && slot.pending())
            .map(|slot| format!("{} {:?}", slot.name, slot.state))
            .collect();
        if !required.is_empty() {
            parts.push(format!("waiting for {}", required.join(", ")));
        }
        let loading: Vec<&str> = snapshot
            .slots
            .iter()
            .filter(|slot| !slot.required && slot.state == FiberState::Loading)
            .map(|slot| slot.name.as_str())
            .collect();
        if !loading.is_empty() {
            let count = if loading.len() == 1 {
                "1 plugin still starting".to_owned()
            } else {
                format!("{} plugins still starting", loading.len())
            };
            let named = loading
                .iter()
                .take(STATUS_NAMED_ROWS)
                .copied()
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("{count} ({named})"));
        }
        parts.join(" · ")
    }

    /// Writes one line to the sink, truncated to the column count so a
    /// long composition never wraps (a wrapped line would survive the
    /// carriage-return refresh); an unchanged line writes nothing.
    fn write_line(&self, line: &str) {
        let mut text = line.to_owned();
        if text.chars().count() + 1 > self.width {
            text = format!("{}…", text.chars().take(self.width - 2).collect::<String>());
        }
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *last == text {
            return;
        }
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(ERASE_LINE.as_bytes());
        bytes.extend_from_slice(text.as_bytes());
        let _ = sink.write_all(&bytes);
        let _ = sink.flush();
        drop(sink);
        *last = text;
    }
}

impl<W: Write + Send + Sync> BootProgress for TerminalStatus<W> {
    fn report(&self, snapshot: &BootSnapshot) {
        if self.started.elapsed() < BOOT_STATUS_GRACE {
            return;
        }
        self.write_line(&self.render(snapshot));
    }

    fn finish(&self) {
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_empty() {
            return;
        }
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = sink.write_all(ERASE_LINE.as_bytes());
        let _ = sink.flush();
        drop(sink);
        last.clear();
    }
}
