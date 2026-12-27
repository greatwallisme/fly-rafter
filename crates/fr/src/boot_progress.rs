//! The boot join's progress face: the snapshot, the observer, the TUI's
//! single-line status renderer, and the guard that finishes the observer.
//!
//! A snapshot is a point-in-time view of the live tree; the observer is
//! what the TUI's status line implements. The host reports a snapshot on
//! a fixed cadence while the join waits (the 2026-12-27 startup finding:
//! a starved boot used to show a blank terminal for the whole 30 s join).
//! The observer owns its surface; the host only times the reports and
//! `finish`es the observer exactly once however the boot ends — the
//! join's own runner finishes it when the join ends (success or fatal),
//! and [`FinishOnDrop`] finishes it on every other exit: a stage failing
//! closed before the join, or a shutdown signal dropping the boot future
//! mid-join.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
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

    /// The boot released the observer: the join ended (success or
    /// fatal), a stage failed closed before it, or a shutdown signal
    /// cancelled the boot mid-join. Called exactly once per boot that
    /// carries an observer ([`FinishOnDrop`] covers the exits the join's
    /// own runner cannot).
    fn finish(&self);
}

/// The shared observer handle the boot chain accepts (`None` = silent).
pub type BootProgressHandle = Arc<dyn BootProgress>;

/// Guarantees [`BootProgress::finish`] on every exit path of a boot that
/// carries an observer.
///
/// The boot chain arms the guard before its first fallible stage and
/// drops it with its own future. A join that runs disarms the guard once
/// its runner has finished the observer itself; every other exit — an
/// early `?`, or the shutdown race dropping the boot future (the TUI's
/// status line must not outlive a Ctrl-C) — finishes the observer from
/// `Drop`, so the surface is released exactly once however the boot ends.
pub struct FinishOnDrop(Option<BootProgressHandle>);

impl FinishOnDrop {
    /// Arms the guard for `progress` (keeping a handle clone alive).
    #[must_use]
    pub fn arm(progress: &BootProgressHandle) -> Self {
        Self(Some(Arc::clone(progress)))
    }

    /// Releases the guard without finishing: the join's runner has
    /// finished the observer itself.
    pub fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for FinishOnDrop {
    fn drop(&mut self) {
        if let Some(progress) = self.0.take() {
            progress.finish();
        }
    }
}

impl std::fmt::Debug for FinishOnDrop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FinishOnDrop")
            .field("armed", &self.0.is_some())
            .finish()
    }
}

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

/// The terminal columns one character occupies on the widest
/// configuration the status line must survive: every non-ASCII character
/// counts as two. The separators `·` and the truncation `…` are
/// East-Asian Ambiguous — one column on a Western terminal, two on a
/// CJK-configured one — and a line sized by code points wraps on the
/// latter, leaving the wrapped row behind when the line is erased.
const fn columns(character: char) -> usize {
    if character.is_ascii() { 1 } else { 2 }
}

/// The display width of `text` under the conservative [`columns`] rule.
fn display_width(text: &str) -> usize {
    text.chars().map(columns).sum()
}

/// `text` cut to at most `budget` display columns (never mid-character).
fn truncate_columns(text: &str, budget: usize) -> String {
    let mut kept = String::new();
    let mut used = 0;
    for character in text.chars() {
        let width = columns(character);
        if used + width > budget {
            break;
        }
        used += width;
        kept.push(character);
    }
    kept
}

/// The single-line boot status, refreshed in place and cleared at finish.
///
/// One line while the boot join waits (never one line per report), cleared
/// when the join ends. The line lands on the sink the caller preserved (the
/// TUI's original terminal descriptor), so plugin diagnostics redirected
/// onto fd 2 never interleave with it. A fast boot writes nothing at all.
/// A failed write is not mistaken for a displayed line: it leaves no
/// cached text (the next report writes again) and is named once on the
/// diagnostic sink (fd 2, the TUI diagnostics log during the boot).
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
    /// Whether a write failure already reached the diagnostic sink.
    write_failure_reported: AtomicBool,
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
            write_failure_reported: AtomicBool::new(false),
        }
    }

    /// Whether a terminal write failed and was named on the diagnostic
    /// sink (the status face is degraded; the operator can tell).
    #[must_use]
    pub fn write_failure_reported(&self) -> bool {
        self.write_failure_reported.load(Ordering::SeqCst)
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

    /// Writes `bytes` to the sink; on a failed write or flush, names the
    /// failure on the diagnostic sink once and answers `false`.
    fn emit(&self, sink: &mut W, bytes: &[u8]) -> bool {
        let written = sink.write_all(bytes).and_then(|()| sink.flush());
        if let Err(error) = written {
            if !self.write_failure_reported.swap(true, Ordering::SeqCst) {
                let _ = writeln!(std::io::stderr(), "fr: boot status write failed: {error}");
            }
            return false;
        }
        true
    }

    /// Writes one line to the sink, truncated to the column count so a
    /// long composition never wraps (a wrapped line would survive the
    /// carriage-return refresh); an unchanged line writes nothing, and a
    /// failed write is not cached as displayed.
    fn write_line(&self, line: &str) {
        // One column of slack for the cursor, one for the ellipsis.
        let mut text = line.to_owned();
        if display_width(&text) + 1 > self.width {
            text = format!("{}…", truncate_columns(&text, self.width - 2));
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
        if self.emit(&mut sink, &bytes) {
            *last = text;
        } else {
            // Nothing (or a partial line) reached the terminal: the next
            // report must write again instead of treating this text as
            // displayed.
            last.clear();
        }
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
        if self.emit(&mut sink, ERASE_LINE.as_bytes()) {
            last.clear();
        }
    }
}
