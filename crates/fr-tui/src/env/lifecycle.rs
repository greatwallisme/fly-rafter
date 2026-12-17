// Ported from shadow-tui (Apache-2.0): crates/shadow-tui/src/env/lifecycle.rs.
// Fly Rafter M2 port (2026-11-09); terminal mode commands target stderr per PRD 18.2.
//! Terminal lifecycle management: raw mode, alternate screen, bracketed paste.
//!
//! [`TerminalGuard`] is an RAII guard: whichever way the process exits — normal
//! shutdown, `SIGHUP`, `SIGTERM`, or a panic — `Drop` restores the terminal to
//! its prior state so raw mode and the alternate screen never leak.

use std::fmt::Debug;
use std::io;

use crossterm::event::{
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};

use crate::error::TuiError;

/// Controls the low-level terminal modes required by the TUI.
///
/// The trait exists so tests can substitute a recording mock; the production
/// implementation is [`CrosstermControl`].
pub trait TerminalControl: Debug {
    /// Enables crossterm raw mode.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the terminal cannot switch to raw mode.
    fn enable_raw_mode(&mut self) -> io::Result<()>;
    /// Restores the terminal to its previous cooked mode.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when cooked mode cannot be restored.
    fn disable_raw_mode(&mut self) -> io::Result<()>;
    /// Enters the alternate screen.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the alternate screen cannot be entered.
    fn enter_alternate_screen(&mut self) -> io::Result<()>;
    /// Leaves the alternate screen.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the alternate screen cannot be left.
    fn leave_alternate_screen(&mut self) -> io::Result<()>;
    /// Enables bracketed paste.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when bracketed paste cannot be enabled.
    fn enable_bracketed_paste(&mut self) -> io::Result<()>;
    /// Disables bracketed paste.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when bracketed paste cannot be disabled.
    fn disable_bracketed_paste(&mut self) -> io::Result<()>;
    /// Enables the enhanced keyboard protocol (kitty / CSI u, contract 130):
    /// precise key events — disambiguated escapes, event types, alternate
    /// key names — on supporting terminals.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the protocol cannot be enabled.
    fn enable_keyboard_enhancement(&mut self) -> io::Result<()>;
    /// Restores the legacy (standard) key encoding.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the protocol cannot be disabled.
    fn disable_keyboard_enhancement(&mut self) -> io::Result<()>;

    /// Enables mouse capture: the terminal reports wheel / click events
    /// instead of scrolling its own (alternate-screen-empty) scrollback.
    /// Contract 195: the wheel drives the timeline scroll.
    ///
    /// # Errors
    ///
    /// Returns the terminal I/O failure when capture cannot be enabled.
    fn enable_mouse_capture(&mut self) -> io::Result<()>;

    /// Disables mouse capture (the restore twin of
    /// [`TerminalControl::enable_mouse_capture`]).
    ///
    /// # Errors
    ///
    /// Returns the terminal I/O failure when capture cannot be disabled.
    fn disable_mouse_capture(&mut self) -> io::Result<()>;
}

/// The production [`TerminalControl`] backed by crossterm.
///
/// Every terminal sequence rides the captured render handle — a dup of
/// the original stderr taken before the diagnostics redirect — so mode
/// negotiation and frame bytes always reach the tty while foreign stderr
/// writers land in the diagnostics log.
#[derive(Debug)]
pub struct CrosstermControl {
    render: std::fs::File,
}

impl CrosstermControl {
    /// Wraps the captured render handle (the pre-redirect stderr dup).
    #[must_use]
    pub const fn new(render: std::fs::File) -> Self {
        Self { render }
    }
}

impl TerminalControl for CrosstermControl {
    fn enable_raw_mode(&mut self) -> io::Result<()> {
        crossterm::terminal::enable_raw_mode()
    }

    fn disable_raw_mode(&mut self) -> io::Result<()> {
        crossterm::terminal::disable_raw_mode()
    }

    fn enter_alternate_screen(&mut self) -> io::Result<()> {
        crossterm::execute!(&mut self.render, crossterm::terminal::EnterAlternateScreen)
    }

    fn leave_alternate_screen(&mut self) -> io::Result<()> {
        crossterm::execute!(&mut self.render, crossterm::terminal::LeaveAlternateScreen)
    }

    fn enable_bracketed_paste(&mut self) -> io::Result<()> {
        crossterm::execute!(&mut self.render, crossterm::event::EnableBracketedPaste)
    }

    fn disable_bracketed_paste(&mut self) -> io::Result<()> {
        crossterm::execute!(&mut self.render, crossterm::event::DisableBracketedPaste)
    }

    fn enable_keyboard_enhancement(&mut self) -> io::Result<()> {
        crossterm::execute!(
            &mut self.render,
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
                    | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
            )
        )
    }

    fn disable_keyboard_enhancement(&mut self) -> io::Result<()> {
        crossterm::execute!(&mut self.render, PopKeyboardEnhancementFlags)
    }

    fn enable_mouse_capture(&mut self) -> io::Result<()> {
        crossterm::execute!(&mut self.render, crossterm::event::EnableMouseCapture)
    }

    fn disable_mouse_capture(&mut self) -> io::Result<()> {
        crossterm::execute!(&mut self.render, crossterm::event::DisableMouseCapture)
    }
}

/// RAII ownership of the terminal's interactive modes.
///
/// Constructing a guard enters raw mode (and, when negotiated, the alternate
/// screen and bracketed paste). Dropping the guard — on any exit path —
/// restores the terminal; [`TerminalGuard::restore`] may also be called
/// explicitly and is idempotent.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one boolean per negotiated terminal mode (raw / alternate screen / bracketed paste / enhanced keyboard, contract 011/130): the parallel enable–restore symmetry reads clearer than a bitfield"
)]
pub struct TerminalGuard<C: TerminalControl> {
    control: C,
    raw: bool,
    alt_screen: bool,
    bracketed: bool,
    keyboard_enhancement: bool,
    mouse_capture: bool,
}

impl<C: TerminalControl> TerminalGuard<C> {
    /// Enters the negotiated terminal modes.
    ///
    /// # Errors
    ///
    /// Returns an error when raw mode, the alternate screen, bracketed
    /// paste or the enhanced keyboard protocol cannot be enabled. Modes
    /// already enabled before the failure are rolled back before returning.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "one boolean per negotiated terminal mode (contract 011/130/195): the parallel enable list reads clearer than a modes struct, same rationale as the field list above"
    )]
    pub fn enter(
        control: C,
        use_alt_screen: bool,
        use_bracketed_paste: bool,
        use_keyboard_enhancement: bool,
        use_mouse_capture: bool,
    ) -> Result<Self, TuiError> {
        let mut guard = Self {
            control,
            raw: false,
            alt_screen: false,
            bracketed: false,
            keyboard_enhancement: false,
            mouse_capture: false,
        };
        guard.enable_all(
            use_alt_screen,
            use_bracketed_paste,
            use_keyboard_enhancement,
            use_mouse_capture,
        )?;
        Ok(guard)
    }

    /// Restores every enabled mode. Idempotent; safe to call multiple times.
    ///
    /// # Errors
    ///
    /// Returns an error when restoring any mode fails; remaining modes are
    /// still restored before the error is returned.
    pub fn restore(&mut self) -> Result<(), TuiError> {
        let mut failure = None;
        if self.keyboard_enhancement {
            if let Err(error) = self.control.disable_keyboard_enhancement() {
                failure = Some(error);
            }
            self.keyboard_enhancement = false;
        }
        if self.bracketed {
            if let Err(error) = self.control.disable_bracketed_paste() {
                failure = Some(error);
            }
            self.bracketed = false;
        }
        if self.mouse_capture {
            if let Err(error) = self.control.disable_mouse_capture() {
                failure = Some(error);
            }
            self.mouse_capture = false;
        }
        if self.alt_screen {
            if let Err(error) = self.control.leave_alternate_screen() {
                failure.get_or_insert(error);
            }
            self.alt_screen = false;
        }
        if self.raw {
            if let Err(error) = self.control.disable_raw_mode() {
                failure.get_or_insert(error);
            }
            self.raw = false;
        }
        failure.map_or(Ok(()), |error| Err(TuiError::Io(error)))
    }

    /// Enters or leaves the alternate screen while keeping guard state equal
    /// to the real terminal state (runtime `/tui-mode` switches).
    ///
    /// # Errors
    ///
    /// Returns an I/O error from the terminal control.
    pub fn set_alternate_screen(&mut self, enable: bool) -> Result<(), TuiError> {
        if self.alt_screen == enable {
            return Ok(());
        }
        if enable {
            self.control
                .enter_alternate_screen()
                .map_err(TuiError::Io)?;
            self.alt_screen = true;
        } else {
            self.control
                .leave_alternate_screen()
                .map_err(TuiError::Io)?;
            self.alt_screen = false;
        }
        Ok(())
    }

    /// Enables or disables mouse capture while keeping guard state equal to
    /// the real terminal state.
    ///
    /// # Errors
    ///
    /// Returns an I/O error from the terminal control.
    pub fn set_mouse_capture(&mut self, enable: bool) -> Result<(), TuiError> {
        if self.mouse_capture == enable {
            return Ok(());
        }
        if enable {
            self.control.enable_mouse_capture().map_err(TuiError::Io)?;
            self.mouse_capture = true;
        } else {
            self.control.disable_mouse_capture().map_err(TuiError::Io)?;
            self.mouse_capture = false;
        }
        Ok(())
    }

    /// Whether raw mode is currently active on the terminal.
    #[must_use]
    pub const fn raw_mode_active(&self) -> bool {
        self.raw
    }

    /// Whether the alternate screen is currently active.
    #[must_use]
    pub const fn alternate_screen_active(&self) -> bool {
        self.alt_screen
    }

    /// Whether bracketed paste is currently active.
    #[must_use]
    pub const fn bracketed_paste_active(&self) -> bool {
        self.bracketed
    }

    /// Whether the enhanced keyboard protocol is currently active.
    #[must_use]
    pub const fn keyboard_enhancement_active(&self) -> bool {
        self.keyboard_enhancement
    }

    /// Borrows the underlying control (used by tests to inspect recorded calls).
    #[must_use]
    pub const fn control(&self) -> &C {
        &self.control
    }

    /// Enables the enhanced keyboard protocol on an already-entered guard
    /// (contract 132): the startup probe now runs in raw mode, so the
    /// negotiation result arrives after [`TerminalGuard::enter`] — the CLI
    /// enters without enhancement, probes, then applies the result here.
    /// A failure keeps the standard key events with the remaining modes
    /// intact (degradation, not a crash).
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the protocol cannot be enabled; the guard
    /// stays otherwise intact.
    pub fn enable_keyboard_enhancement(&mut self) -> Result<(), TuiError> {
        self.control
            .enable_keyboard_enhancement()
            .map_err(TuiError::Io)?;
        self.keyboard_enhancement = true;
        Ok(())
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "one boolean per negotiated terminal mode (contract 011/130/195), mirroring enter()"
    )]
    fn enable_all(
        &mut self,
        use_alt_screen: bool,
        use_bracketed_paste: bool,
        use_keyboard_enhancement: bool,
        use_mouse_capture: bool,
    ) -> Result<(), TuiError> {
        self.control.enable_raw_mode().map_err(TuiError::Io)?;
        self.raw = true;
        if use_alt_screen {
            self.control
                .enter_alternate_screen()
                .map_err(TuiError::Io)?;
            self.alt_screen = true;
        }
        if use_bracketed_paste {
            self.control
                .enable_bracketed_paste()
                .map_err(TuiError::Io)?;
            self.bracketed = true;
        }
        if use_keyboard_enhancement {
            self.control
                .enable_keyboard_enhancement()
                .map_err(TuiError::Io)?;
            self.keyboard_enhancement = true;
        }
        if use_mouse_capture {
            self.control.enable_mouse_capture().map_err(TuiError::Io)?;
            self.mouse_capture = true;
        }
        Ok(())
    }
}

impl<C: TerminalControl> Drop for TerminalGuard<C> {
    fn drop(&mut self) {
        // Best effort: the terminal must never be left in a modified state,
        // including when the process is unwinding from a panic.
        let _ = self.restore();
    }
}
