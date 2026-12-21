use super::{
    Arc, Args, Ask, AtomicBool, BoundedQueue, BusEvent, ColorMode, ExitOutput, HostLink, Palette,
    Receiver, TerminalGuard, Theme, UiEvent, env,
};

/// The complete input context for one TUI UI-loop run.
///
/// The loop threads entry facts, the event channels, the terminal/guard
/// ownership, and render settings; grouping them here keeps the loop
/// signature to one parameter and makes each event-source handler take
/// only the state it owns.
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
    pub(super) terminal:
        &'a mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::fs::File>>,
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
    pub(super) autocomplete_max_visible: u16,
    pub(super) terminal_scrollback: usize,
    pub(super) startup_warning: Option<String>,
    pub(super) interaction_timeout_ms: u64,
}
