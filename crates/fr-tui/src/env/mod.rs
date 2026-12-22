// Ported from shadow-tui (Apache-2.0): crates/shadow-tui/src/env/mod.rs.
// Fly Rafter M2 port (2026-11-09); stdout terminal writes retargeted to stderr
// per PRD 18.2. See PRD 18.2 code-porting decision 16.
//! Terminal environment adaptation (contract 011).
//!
//! Decides how the harness should present itself based on the surrounding
//! process environment: TTY presence, `TERM`, `COLORTERM`, `NO_COLOR` and
//! tmux/screen nesting. Interactive output is always routed to stderr so stdout
//! stays reserved for data (JSON, pipes, SDK payloads).

use std::fmt::Debug;
use std::io::{self, IsTerminal as _};

mod capabilities;
mod keyboard;
#[cfg(test)]
mod keyboard_tests;
mod lifecycle;
mod signal;

pub use capabilities::{
    COLOR_QUERY, OSC133_IDLE, OSC133_OUTPUT_END, OSC133_OUTPUT_START, OSC133_PROMPT_END,
    OSC133_PROMPT_START, OSC133_READY, OSC133_RUNNING, PROGRAM_STATUS_QUERY, ProgramStatusState,
    TRUE_COLOR_QUERY, TerminalColors, decrqss_reply_supports_rgb, is_program_status_reply,
    osc8_link, osc8_linkify, osc133_transition, parse_color_responses, probe_terminal_colors,
    probe_truecolor_support, program_status_sequence, progress_percent_sequence, progress_sequence,
    theme_from_colors,
};
pub use keyboard::{
    TerminalProbe, csi_u_response_supported, keyboard_probe_applicable, probe_keyboard_enhancement,
    probe_terminal_protocols,
};

/// Startup warning when tmux did not acknowledge the enhanced keyboard
/// protocol (extended-keys off): Shift+Enter/Ctrl+Enter may collapse to Enter.
#[must_use]
pub const fn tmux_extended_keys_warning(
    in_tmux: bool,
    keyboard_enhanced: bool,
) -> Option<&'static str> {
    if in_tmux && !keyboard_enhanced {
        Some(
            "tmux extended-keys not detected: Shift+Enter/Ctrl+Enter may arrive as plain Enter; run `tmux set -g extended-keys on` and restart tmux.",
        )
    } else {
        None
    }
}
pub use lifecycle::{CrosstermControl, TerminalControl, TerminalGuard};
pub use signal::install_signal_loop;

/// How the harness presents itself to the surrounding environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A full-screen interactive TUI on a terminal.
    Tui,
    /// Plain-text degrade with ANSI disabled (`TERM=dumb` or unset).
    Plain,
    /// No terminal available; render nothing and keep stdout for data.
    Headless,
}

/// Negotiated color capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// No colors at all (`NO_COLOR` or a `dumb` terminal).
    None,
    /// Classic 16-color palette.
    Sixteen,
    /// 256-color palette (`TERM=xterm-256color` or a tmux/screen variant).
    TwoFiftySix,
    /// Truecolor / 24-bit color (`COLORTERM=truecolor` or `24bit`).
    TrueColor,
}

/// A snapshot of the terminal-relevant process environment.
///
/// Detection is deliberately a pure projection of observable environment
/// probes; tests construct instances directly with [`TermContext::new`].
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent environment probe (stdin TTY, interactive-target TTY, NO_COLOR, tmux, screen)"
)]
pub struct TermContext {
    /// Whether stdin is attached to a terminal.
    pub stdin_tty: bool,
    /// Whether the interactive target (stderr) is attached to a terminal.
    ///
    /// The port targets stderr per PRD 18.2; the field keeps the shadow
    /// name to keep the ported surface recognizable.
    pub stdout_tty: bool,
    /// Value of `TERM`, when set.
    pub term: Option<String>,
    /// Value of `COLORTERM`, when set.
    pub colorterm: Option<String>,
    /// Whether `NO_COLOR` is set (any value).
    pub no_color: bool,
    /// Whether running inside tmux (`TMUX` set or a tmux TERM variant).
    pub in_tmux: bool,
    /// Whether running inside GNU screen (`STY` set or a screen TERM variant).
    pub in_screen: bool,
}

impl TermContext {
    /// Detects the environment from the live process.
    #[must_use]
    pub fn detect() -> Self {
        Self::detect_with_target_tty(io::stderr().is_terminal())
    }

    /// Detects the environment using an explicit interactive-target TTY probe.
    ///
    /// The TUI redirects process stderr onto its diagnostics log; callers
    /// that preserved the original terminal handle pass that handle's
    /// `IsTerminal` result here instead of probing the redirected fd 2.
    #[must_use]
    pub fn detect_with_target_tty(stdout_tty: bool) -> Self {
        Self {
            stdin_tty: io::stdin().is_terminal(),
            stdout_tty,
            term: fr_config::process::var("TERM").ok(),
            colorterm: fr_config::process::var("COLORTERM").ok(),
            no_color: fr_config::process::var_os("NO_COLOR").is_some(),
            in_tmux: fr_config::process::var_os("TMUX").is_some(),
            in_screen: fr_config::process::var_os("STY").is_some(),
        }
    }

    /// Constructs a context from explicit environment probes (used by tests
    /// and embedders that supply their own environment).
    #[must_use]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "each bool is an independent environment probe; grouping them hides their meaning"
    )]
    pub const fn new(
        stdin_tty: bool,
        stdout_tty: bool,
        term: Option<String>,
        colorterm: Option<String>,
        no_color: bool,
        in_tmux: bool,
        in_screen: bool,
    ) -> Self {
        Self {
            stdin_tty,
            stdout_tty,
            term,
            colorterm,
            no_color,
            in_tmux,
            in_screen,
        }
    }

    /// The presentation mode implied by this environment.
    ///
    /// A non-TTY stdin (e.g. `shadow < input.txt`) degrades out of the full
    /// TUI: interactive key handling would fail, so the mode never enters raw
    /// mode / alternate screen (contract 052).
    #[must_use]
    pub fn mode(&self) -> Mode {
        if !self.stdout_tty || !self.stdin_tty {
            return Mode::Headless;
        }
        match self.term.as_deref() {
            None | Some("" | "dumb") => Mode::Plain,
            Some(_) => Mode::Tui,
        }
    }

    /// Whether a full interactive TUI is usable.
    #[must_use]
    pub fn is_interactive(&self) -> bool {
        self.mode() == Mode::Tui
    }

    /// Whether the process is nested inside tmux or GNU screen.
    #[must_use]
    pub const fn is_nested(&self) -> bool {
        self.in_tmux || self.in_screen
    }

    /// Whether to take over the alternate screen.
    ///
    /// The TUI is a fullscreen ratatui app: it always takes the alternate
    /// screen when interactive, including inside tmux/screen (the outer
    /// multiplexer snapshots the main screen and restores it on exit —
    /// rendering inline over it would leave boot-time residue in the
    /// timeline).
    #[must_use]
    pub fn use_alternate_screen(&self) -> bool {
        self.is_interactive()
    }

    /// Whether bracketed paste should be enabled.
    #[must_use]
    pub fn use_bracketed_paste(&self) -> bool {
        self.is_interactive()
    }

    /// The color capability implied by this environment.
    ///
    /// `NO_COLOR` and `TERM=dumb` both force colors off. `COLORTERM=truecolor`
    /// or `24bit` wins over everything else; `TERM` variants containing
    /// `256color` (including tmux/screen TERMs) downgrade to 256 colors.
    #[must_use]
    pub fn color_mode(&self) -> ColorMode {
        if self.no_color || self.mode() == Mode::Plain {
            return ColorMode::None;
        }
        if let Some("truecolor" | "24bit") = self.colorterm.as_deref() {
            return ColorMode::TrueColor;
        }
        let term = self.term.as_deref().unwrap_or_default();
        if term.contains("256color") || term.starts_with("tmux") || term.starts_with("screen") {
            ColorMode::TwoFiftySix
        } else {
            ColorMode::Sixteen
        }
    }

    /// Whether any color should be applied to output.
    #[must_use]
    pub fn use_color(&self) -> bool {
        self.color_mode() != ColorMode::None
    }
}
