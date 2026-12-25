use super::ui_loop::Args;
use super::{
    Ask, BusEvent, CommandReply, CompletionReply, ContextPressureReply, ExitOutput, HostLink,
    UiCore, UiEvent, WorkerReport, WorkerRequest,
};
use crate::bus::BoundedQueue;
use crate::env;
use crate::env::ColorMode;
use crate::env::TerminalGuard;
use crate::theme::Palette;
use crate::theme::Theme;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::Sender;

/// The complete input context for one TUI UI-loop run.
///
/// The loop threads entry facts, the event channels, the terminal/guard
/// ownership, and render settings; grouping them here keeps the loop
/// signature to one parameter and makes each event-source handler take
/// only the state it owns.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent terminal capability and render flags for one UI loop run"
)]
pub(super) struct LoopContext<'a> {
    pub(super) link: HostLink,
    pub(super) args: &'a Args,
    pub(super) session_id: String,
    pub(super) cwd: String,
    pub(super) model_name: Option<String>,
    pub(super) provider: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) show_reasoning: bool,
    pub(super) boot_agent_preset: Option<String>,
    pub(super) bus: &'a BoundedQueue<BusEvent>,
    pub(super) ask_rx: &'a mut Receiver<Ask>,
    pub(super) key_rx: &'a mut Receiver<UiEvent>,
    pub(super) terminal: &'a mut ratatui::Terminal<
        ratatui::backend::CrosstermBackend<std::io::BufWriter<std::fs::File>>,
    >,
    pub(super) guard: &'a mut TerminalGuard<env::CrosstermControl>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) palette: Palette,
    pub(super) theme: Theme,
    pub(super) color: ColorMode,
    pub(super) presets: crate::details::PresetLister,
    pub(super) exit_transcript: ExitOutput,
    pub(super) keybindings: crate::keymap::Bindings,
    pub(super) alternate_screen: bool,
    pub(super) editor_padding_x: u16,
    pub(super) output_pad: u16,
    pub(super) show_hardware_cursor: bool,
    pub(super) program_status_supported: bool,
    pub(super) autocomplete_max_visible: u16,
    pub(super) terminal_scrollback: usize,
    pub(super) startup_warning: Option<String>,
    pub(super) interaction_timeout_ms: u64,
    pub(super) view_host: Arc<Mutex<crate::tui_view::TuiViewHost>>,
}

/// The state and handles one key/paste/mouse/resize event handler owns.
pub(super) struct KeyHandlerContext<'a> {
    pub(super) link: HostLink,
    pub(super) core: &'a mut UiCore,
    pub(super) terminal: &'a mut ratatui::Terminal<
        ratatui::backend::CrosstermBackend<std::io::BufWriter<std::fs::File>>,
    >,
    pub(super) guard: &'a mut TerminalGuard<env::CrosstermControl>,
    pub(super) alternate_screen: &'a mut bool,
    pub(super) palette: &'a mut Palette,
    pub(super) provider: &'a mut Option<String>,
    pub(super) model_name: &'a mut Option<String>,
    pub(super) effort: &'a mut Option<String>,
    pub(super) session_id: &'a mut String,
    pub(super) presets: &'a crate::details::PresetLister,
    pub(super) cmd_tx: &'a Sender<CommandReply>,
    pub(super) worker_tx: &'a Sender<WorkerRequest>,
    pub(super) deferred: &'a mut Vec<Ask>,
    pub(super) next_frame: &'a mut tokio::time::Instant,
    pub(super) dirty: &'a mut bool,
}

/// The state and handles one loop-owned local command effect mutates.
pub(super) struct LocalEffectContext<'a> {
    pub(super) link: HostLink,
    pub(super) core: &'a mut UiCore,
    pub(super) terminal: &'a mut ratatui::Terminal<
        ratatui::backend::CrosstermBackend<std::io::BufWriter<std::fs::File>>,
    >,
    pub(super) guard: &'a mut TerminalGuard<env::CrosstermControl>,
    pub(super) alternate_screen: &'a mut bool,
    pub(super) palette: &'a mut Palette,
    pub(super) provider: &'a mut Option<String>,
    pub(super) model_name: &'a mut Option<String>,
    pub(super) effort: &'a mut Option<String>,
    pub(super) session_id: &'a mut String,
    pub(super) worker_tx: &'a Sender<WorkerRequest>,
    pub(super) deferred: &'a mut Vec<Ask>,
    pub(super) dirty: &'a mut bool,
}

/// The lanes and cursors the post-select coalescing pass drains.
pub(super) struct CoalesceContext<'a> {
    pub(super) link: &'a HostLink,
    pub(super) core: &'a mut UiCore,
    pub(super) bus: &'a BoundedQueue<BusEvent>,
    pub(super) ask_rx: &'a mut Receiver<Ask>,
    pub(super) cmd_rx: &'a mut Receiver<CommandReply>,
    pub(super) worker_rx: &'a mut Receiver<WorkerReport>,
    pub(super) pressure_rx: &'a mut Receiver<ContextPressureReply>,
    pub(super) worker_tx: &'a Sender<WorkerRequest>,
    pub(super) session_id: &'a str,
    pub(super) deferred: &'a mut Vec<Ask>,
    pub(super) next_frame: &'a mut tokio::time::Instant,
    pub(super) worker_session: &'a mut String,
    pub(super) last_changes_seq: &'a mut Option<u64>,
    pub(super) active_follow: &'a mut Option<String>,
    pub(super) dirty: &'a mut bool,
}

/// The timers and channels one ticker tick maintains.
pub(super) struct TickContext<'a> {
    pub(super) link: HostLink,
    pub(super) core: &'a mut UiCore,
    pub(super) session_id: &'a str,
    pub(super) disabled_modules: &'a Arc<std::collections::BTreeSet<String>>,
    pub(super) completion_in_flight: &'a Arc<AtomicBool>,
    pub(super) completion_tx: &'a Sender<CompletionReply>,
    pub(super) last_subagent_refresh_error: &'a mut Option<String>,
    pub(super) last_preview_refresh: &'a mut std::time::Instant,
    pub(super) was_running: &'a mut bool,
    pub(super) last_trim: &'a mut std::time::Instant,
    pub(super) last_clock_bucket: &'a mut Option<i64>,
    pub(super) dirty: &'a mut bool,
}
