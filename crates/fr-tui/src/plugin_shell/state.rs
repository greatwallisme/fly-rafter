use super::{
    EXIT_WINDOW_MS, FRAME, HostLink, MAX_FRAME_SPACING, allowlist_hit, current_epoch_ms,
    read_git_branch, resolve_command_card, run_ui, writeln_stderr,
};
use crate::bus::BoundedQueue;
use crate::bus::Pop;
use crate::complete::CompletionItem;
use crate::keys::ApprovalChoice;
use crate::keys::KeyAction;
use crate::keys::handle_key;
use crate::model::ApprovalDialog;
use crate::model::CompletionKind;
use crate::model::CompletionQuery;
use crate::model::Level;
use crate::model::Model;
use crate::model::QuestionDialog;
use crate::model::QuestionView;
use crate::theme::Theme;
use fr_wire::event::SessionEventData;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::channel;

/// The `session-projection-cache` face (owner crate of the same name; the
/// cached-snapshot read is the listing's zero-I/O title source).
pub(super) const PROJECTION_CACHE_SERVICE: &str = "session-projection-cache";

/// The cached-snapshot selector (the owner's `METHOD_CACHED_SNAPSHOT`).
pub(super) const PROJECTION_CACHE_CACHED_SNAPSHOT: u32 = 0;

pub(super) fn frame_spacing(draw_cost: Duration) -> Duration {
    FRAME
        .max(draw_cost.saturating_mul(15))
        .min(MAX_FRAME_SPACING)
}

/// One decoded bus event pushed by `on_event`.
#[expect(
    clippy::large_enum_variant,
    reason = "the bus carries one full session event per delivery; boxing every variant would add an allocation to the hot path"
)]
#[derive(Debug)]
pub enum BusEvent {
    /// One `agent/status` flip.
    Status {
        /// The session id.
        session_id: String,
        /// `running` / `idle`.
        status: String,
    },
    /// One `agent/error` failure.
    Error {
        /// The session id.
        session_id: String,
        /// The rendered failure message.
        message: String,
    },
    /// One assistant-stream batch.
    Frames {
        /// The session whose driver emitted the batch.
        session_id: String,
        /// The attempt frames, in emission order.
        frames: Box<Vec<fr_agent_loop::assistant_stream::AssistantStreamFrame>>,
    },
    /// One session event.
    SessionEvent {
        /// The session id.
        session_id: String,
        /// The full event.
        event: fr_wire::event::SessionEvent,
    },
    /// The command registry changed.
    CommandsChanged,
    /// One command settled for the submitting client.
    CommandExecuted {
        /// The session id.
        session_id: String,
        /// The command name.
        name: String,
        /// The settled result.
        result: Value,
    },
    /// One child run started (the `subagent/start` lifecycle edge).
    SubagentStart(Value),
    /// One child run finished (the `subagent/end` lifecycle edge).
    SubagentEnd(Value),
    /// The schedule store changed.
    ScheduleChanged,
    /// One process-local goal activation edge.
    GoalActivation {
        /// The session the edge belongs to.
        session_id: String,
        /// The raw activation payload.
        payload: Value,
    },
    /// One kernel workflow lifecycle event.
    Workflow {
        /// The kernel event type name.
        type_name: &'static str,
        /// The event payload.
        payload: Value,
    },
    /// The IDE selection cache changed.
    IdeChanged,
}

/// Extracts the workflow run identity from one kernel workflow event payload.
pub(super) fn workflow_event_run_id<'a>(type_name: &str, payload: &'a Value) -> Option<&'a str> {
    if type_name == "workflow/start" {
        payload.get("id").and_then(Value::as_str)
    } else {
        payload.pointer("/info/id").and_then(Value::as_str)
    }
}

/// One ask delivered to the UI thread.
#[derive(Debug)]
pub struct Ask {
    /// The ask kind.
    pub kind: AskKind,
    /// The reply lane back to the parked serve arm.
    pub reply: std::sync::mpsc::Sender<Value>,
}

/// The ask payloads.
#[derive(Debug)]
pub enum AskKind {
    /// One approval ask.
    Approval {
        /// The calling session.
        agent: String,
        /// The tool about to run.
        tool: String,
        /// The permission kind.
        kind: String,
        /// The invoking call id, when present.
        call_id: Option<String>,
        /// The evaluated command/operation text (the ask DTO's additive
        /// subject; the prompt text and the allowlist key).
        subject: Option<String>,
        /// The optional reason.
        reason: Option<String>,
    },
    /// One question ask.
    Question {
        /// The calling session, when supplied.
        agent: Option<String>,
        /// The card call id, when supplied.
        call_id: Option<String>,
        /// The questions.
        questions: Vec<QuestionView>,
    },
}

/// What the TUI prints after restoring the terminal on exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ExitOutput {
    /// Nothing (the default: exiting returns to a clean shell).
    #[default]
    None,
    /// The final conversation transcript.
    Transcript,
    /// A `fr tui --session-id ...` resume hint.
    ResumeHint,
}

/// The shell state.
pub struct ShellState {
    pub(super) link: HostLink,
    pub(super) facts: Mutex<Option<Value>>,
    /// The reasoning-display gate resolved from the activation config
    /// (`show-reasoning`, default true; read once by `adopt`).
    pub(super) show_reasoning: Mutex<bool>,
    pub(super) theme: Mutex<Theme>,
    pub(super) alternate_screen: Mutex<bool>,
    pub(super) exit_output: Mutex<ExitOutput>,
    pub(super) editor_padding_x: Mutex<u16>,
    pub(super) output_pad: Mutex<u16>,
    pub(super) show_hardware_cursor: Mutex<bool>,
    pub(super) terminal_scrollback: Mutex<usize>,
    pub(super) autocomplete_max_visible: Mutex<u16>,
    pub(super) keybindings: Mutex<crate::keymap::Bindings>,
    pub(super) bus: Arc<BoundedQueue<BusEvent>>,
    pub(super) ask_tx: Sender<Ask>,
    pub(super) ask_rx: Mutex<Option<Receiver<Ask>>>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) ui: Mutex<Option<std::thread::JoinHandle<()>>>,
    pub(super) answerer_tokens: Mutex<Vec<(String, u64)>>,
    /// The answerer wait ceiling (`INTERACTION_MAX_WAIT` by default; the
    /// tests inject a short budget instead of sleeping out the real one).
    pub(super) interaction_wait_budget: Mutex<Duration>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    pub(super) fn new(link: HostLink) -> Self {
        let (ask_tx, ask_rx) = channel(ASK_CAPACITY);
        Self {
            link,
            facts: Mutex::new(None),
            show_reasoning: Mutex::new(true),
            theme: Mutex::new(Theme::default()),
            alternate_screen: Mutex::new(true),
            exit_output: Mutex::new(ExitOutput::None),
            editor_padding_x: Mutex::new(0),
            output_pad: Mutex::new(1),
            show_hardware_cursor: Mutex::new(false),
            terminal_scrollback: Mutex::new(4000),
            autocomplete_max_visible: Mutex::new(5),
            keybindings: Mutex::new(crate::keymap::Bindings::new()),
            bus: Arc::new(BoundedQueue::new(BUS_CAPACITY)),
            ask_tx,
            ask_rx: Mutex::new(Some(ask_rx)),
            stop: Arc::new(AtomicBool::new(false)),
            ui: Mutex::new(None),
            answerer_tokens: Mutex::new(Vec::new()),
            interaction_wait_budget: Mutex::new(INTERACTION_MAX_WAIT),
        }
    }

    /// Reads the answerer wait ceiling (a poisoned lock falls back to the
    /// production default: fail closed rather than wait unbounded).
    pub(super) fn interaction_budget(&self) -> Duration {
        self.interaction_wait_budget
            .lock()
            .map_or(INTERACTION_MAX_WAIT, |slot| *slot)
    }

    /// Stores the answerer wait ceiling (a poisoned lock writes through
    /// with the same `into_inner` recovery the read side uses: the slot
    /// must stay writable — a silently dropped store would leave the
    /// production ceiling live while the caller believes it injected a
    /// shorter one).
    #[cfg(test)]
    pub(super) fn set_interaction_budget(&self, budget: Duration) {
        let mut slot = self.interaction_wait_budget.lock().unwrap_or_else(|error| {
            eprintln!(
                "fr: tui: the interaction-budget slot lock was poisoned; \
                     recovering with the guarded slot"
            );
            error.into_inner()
        });
        *slot = budget;
    }

    /// Stores the facts and spawns the UI thread exactly once.
    pub(super) fn adopt(&self, facts: Value) {
        if let Ok(mut slot) = self.facts.lock() {
            *slot = Some(facts.clone());
        }
        let Ok(mut ui) = self.ui.lock() else {
            return;
        };
        if ui.is_some() {
            return;
        }
        let ask_rx = self.ask_rx.lock().ok().and_then(|mut slot| slot.take());
        let Some(ask_rx) = ask_rx else {
            return;
        };
        let bus = Arc::clone(&self.bus);
        let link = self.link;
        let stop = Arc::clone(&self.stop);
        let show_reasoning = self.show_reasoning.lock().map_or(true, |slot| *slot);
        let theme = self
            .theme
            .lock()
            .map_or_else(|_| Theme::default(), |slot| *slot);
        let alternate_screen = self.alternate_screen.lock().map_or(true, |slot| *slot);
        let exit_output = self
            .exit_output
            .lock()
            .map_or(ExitOutput::None, |slot| *slot);
        let editor_padding_x = self.editor_padding_x.lock().map_or(0, |slot| *slot);
        let output_pad = self.output_pad.lock().map_or(1, |slot| *slot);
        let show_hardware_cursor = self.show_hardware_cursor.lock().is_ok_and(|slot| *slot);
        let autocomplete_max_visible = self.autocomplete_max_visible.lock().map_or(5, |slot| *slot);
        let terminal_scrollback = self.terminal_scrollback.lock().map_or(4000, |slot| *slot);
        let keybindings = self
            .keybindings
            .lock()
            .map_or_else(|_| crate::keymap::Bindings::new(), |slot| slot.clone());
        let interaction_timeout_ms =
            u64::try_from(self.interaction_budget().as_millis()).unwrap_or(600_000);
        let spawned = std::thread::Builder::new()
            .name("fr-tui:ui".to_owned())
            .spawn(move || {
                run_ui(
                    link,
                    &facts,
                    &bus,
                    ask_rx,
                    &stop,
                    show_reasoning,
                    theme,
                    alternate_screen,
                    exit_output,
                    editor_padding_x,
                    output_pad,
                    show_hardware_cursor,
                    autocomplete_max_visible,
                    terminal_scrollback,
                    keybindings,
                    interaction_timeout_ms,
                );
            });
        match spawned {
            Ok(handle) => *ui = Some(handle),
            Err(error) => {
                // A thread-spawn failure is exhaustion-level; surface it and
                // request the process exit (the plugin's only console face).
                let _ = writeln_stderr(&format!("fr: tui: UI thread spawn failed: {error}"));
                let _ = self
                    .link
                    .emit("tui/exit", json!({ "code": 1 }).to_string().as_bytes());
            }
        }
    }
}

// Host response from a `std::io::Write`-based log line; the code-quality hook
// flags print macros, so the shell uses the explicit writer above.

/// The bus queue's bound: enough to ride out a slow frame without letting a
/// stalled UI thread grow memory without limit.
pub(super) const BUS_CAPACITY: usize = 256;

/// The ask lane's bound: one human dialog at a time, with room for a
/// couple of queued asks; a full lane answers the fail-closed delegate.
pub(super) const ASK_CAPACITY: usize = 8;

/// The key-poller lane's bound: a human cannot outrun this; a full lane
/// drops the newest synthetic event rather than blocking the poller.
pub(super) const KEY_CAPACITY: usize = 256;

/// The command-reply lane's bound: a click storm cannot grow it without
/// limit; a full lane drops the reply with one diagnostic.
pub(super) const COMMAND_CAPACITY: usize = 64;

/// The completion-reply lane's bound: each tick spawns at most one query,
/// and a stale result is dropped on arrival, so a handful of slots absorbs a
/// burst without letting a parked universe accumulate.
pub(super) const COMPLETION_CAPACITY: usize = 8;

/// The context-pressure reply lane's bound: one measurement runs at a time
/// and stale session replies are dropped, so a couple of slots suffice.
pub(super) const CONTEXT_PRESSURE_CAPACITY: usize = 4;

/// One bounded wait slice on the ask reply lane: short enough that a
/// teardown still feels prompt, long enough not to spin.
pub(super) const INTERACTION_WAIT_SLICE: Duration = Duration::from_millis(200);

/// The last-resort ceiling on one answerer wait: the normal path is a
/// human answering the dialog, so a deliberation longer than this is also
/// cut off (PRD 19.2 item 58 registers this as a deliberate deviation
/// from dsh's unbounded `AbortSignal` race). Reaching it — like every
/// other non-reply exit — answers the fail-closed delegate instead of
/// parking the caller's thread forever.
pub(super) const INTERACTION_MAX_WAIT: Duration = Duration::from_secs(600);

/// Merges an incoming bus event into the queue tail.
///
/// Only consecutive `agent/assistant-stream` batches for the same session
/// merge: they are display deltas that fold in order, so appending is exact.
/// Merging never crosses another event kind, because a batch after the
/// `assistant/message` settlement carries chunks the settlement already
/// dropped; keeping that boundary preserves the drop.
pub(super) fn coalesce_bus(tail: &mut BusEvent, incoming: BusEvent) -> Option<BusEvent> {
    match (tail, incoming) {
        (
            BusEvent::Frames {
                session_id: tail_session,
                frames: tail_frames,
            },
            BusEvent::Frames { session_id, frames },
        ) if *tail_session == session_id => {
            tail_frames.extend(frames.iter().cloned());
            None
        }
        (_, incoming) => Some(incoming),
    }
}

/// Whether one durable event changes the request-pressure numerator: any
/// surface mutation, a request envelope/capacity update, turn settlement,
/// or a compaction replacement claim.
pub(super) fn pressure_input_changed(data: &SessionEventData) -> bool {
    match data {
        SessionEventData::UserMessage(_)
        | SessionEventData::DeveloperMessage(_)
        | SessionEventData::SystemMessage(_)
        | SessionEventData::AssistantMessage(_)
        | SessionEventData::AssistantAttempt(_)
        | SessionEventData::ToolResult(_)
        | SessionEventData::RequestHeader(_)
        | SessionEventData::RequestContext(_)
        | SessionEventData::TurnEnd(_) => true,
        SessionEventData::Unknown(unknown) => matches!(
            unknown.type_name.as_str(),
            "compaction/summary" | "compaction/prune"
        ),
        SessionEventData::TurnStart(_)
        | SessionEventData::StepStart(_)
        | SessionEventData::StepEnd(_)
        | SessionEventData::ToolCall(_)
        | SessionEventData::SessionEndSeed(_) => false,
    }
}

/// Folds one popped bus item on the UI thread.
///
/// Returns `Ok(false)` when the queue reported closure (the loop should
/// break) and `Ok(true)` otherwise. A `Lagged` marker means the queue dropped
/// durable events, so the view resyncs from the durable log before folding
/// any further event the local copy can no longer be trusted to order.
pub(super) fn fold_bus_pop(
    link: &HostLink,
    core: &mut UiCore,
    pop: Pop<BusEvent>,
    deferred: &mut Vec<Ask>,
) -> bool {
    match pop {
        Pop::Event(event) => {
            let refresh_pressure = matches!(
                &event,
                BusEvent::SessionEvent { session_id, event }
                    if *session_id == core.model.session_id
                        && pressure_input_changed(&event.data)
            );
            let was_running = core.model.running;
            let cancel = match &event {
                BusEvent::Error { .. } => true,
                BusEvent::Status { status, .. } => was_running && status != "running",
                BusEvent::SessionEvent { event, .. } => {
                    matches!(&event.data, SessionEventData::TurnEnd(_))
                }
                BusEvent::Frames { .. }
                | BusEvent::CommandsChanged
                | BusEvent::CommandExecuted { .. }
                | BusEvent::SubagentStart(_)
                | BusEvent::SubagentEnd(_)
                | BusEvent::ScheduleChanged
                | BusEvent::GoalActivation { .. }
                | BusEvent::Workflow { .. }
                | BusEvent::IdeChanged => false,
            };
            core.apply_bus(event);
            if refresh_pressure {
                // The measurement crosses the LLM/file resolver and can park
                // on plugin instance locks held across a tool approval wait.
                // Mark it pending here and let the UI loop run the blocking
                // read on a background worker.
                core.context_pressure_pending = true;
            }
            if cancel {
                core.cancel_pending_interactions(deferred);
            }
        }
        Pop::Lagged => {
            core.resync_from_log(link);
            core.context_pressure_pending = true;
        }
        Pop::Closed => return false,
    }
    let pending = std::mem::take(deferred);
    *deferred = pending
        .into_iter()
        .filter_map(|ask| core.try_apply_ask(ask))
        .collect();
    true
}

/// One `agent/status` crossing (typed: the hot streaming lane must not
/// build a `Value` tree only to read two strings).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StatusEvent {
    pub(super) session_id: String,
    pub(super) status: String,
}

/// One `agent/assistant-stream` batch crossing (typed direct decode; avoids
/// parsing the payload into `Value` and cloning the whole frames array).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StreamBatchEvent {
    pub(super) session_id: String,
    pub(super) frames: Vec<fr_agent_loop::assistant_stream::AssistantStreamFrame>,
}

/// One `session/event` crossing (typed direct decode; the event payload can
/// be large, so the Value tree and its deep clone are pure waste).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionEventBatch {
    pub(super) session_id: String,
    pub(super) event: fr_wire::event::SessionEvent,
}

/// Decodes one bus event payload.
pub(super) fn decode_event(event: u32, payload: &[u8]) -> Option<BusEvent> {
    match event {
        1 => {
            let parsed: StatusEvent = serde_json::from_slice(payload).ok()?;
            Some(BusEvent::Status {
                session_id: parsed.session_id,
                status: parsed.status,
            })
        }
        3 => {
            let parsed: StreamBatchEvent = serde_json::from_slice(payload).ok()?;
            Some(BusEvent::Frames {
                session_id: parsed.session_id,
                frames: Box::new(parsed.frames),
            })
        }
        4 => {
            let parsed: SessionEventBatch = serde_json::from_slice(payload).ok()?;
            Some(BusEvent::SessionEvent {
                session_id: parsed.session_id,
                event: parsed.event,
            })
        }
        6 => {
            serde_json::from_slice::<serde::de::IgnoredAny>(payload).ok()?;
            Some(BusEvent::CommandsChanged)
        }
        _ => {
            let value: Value = serde_json::from_slice(payload).ok()?;
            match event {
                2 => Some(BusEvent::Error {
                    session_id: value.get("sessionId")?.as_str()?.to_owned(),
                    message: value
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("agent boundary failure")
                        .to_owned(),
                }),
                7 => Some(BusEvent::CommandExecuted {
                    session_id: value.get("sessionId")?.as_str()?.to_owned(),
                    name: value.get("name")?.as_str()?.to_owned(),
                    result: value.get("result")?.clone(),
                }),
                9 => Some(BusEvent::SubagentStart(value)),
                10 => Some(BusEvent::SubagentEnd(value)),
                11 => Some(BusEvent::ScheduleChanged),
                12 => Some(BusEvent::GoalActivation {
                    session_id: value.get("sessionId")?.as_str()?.to_owned(),
                    payload: value,
                }),
                13 => Some(BusEvent::Workflow {
                    type_name: "workflow/start",
                    payload: value,
                }),
                14 => Some(BusEvent::Workflow {
                    type_name: "workflow/phase",
                    payload: value,
                }),
                15 => Some(BusEvent::Workflow {
                    type_name: "workflow/log",
                    payload: value,
                }),
                16 => Some(BusEvent::Workflow {
                    type_name: "workflow/agent-start",
                    payload: value,
                }),
                17 => Some(BusEvent::Workflow {
                    type_name: "workflow/agent-end",
                    payload: value,
                }),
                18 => Some(BusEvent::Workflow {
                    type_name: "workflow/end",
                    payload: value,
                }),
                19 => Some(BusEvent::IdeChanged),
                _ => None,
            }
        }
    }
}

/// One key, paste, pointer gesture, or terminal resize delivered by the
/// polling thread.
#[derive(Debug)]
pub(super) enum UiEvent {
    Key(crossterm::event::KeyEvent),
    Paste(String),
    Mouse(crossterm::event::MouseEvent),
    Resize,
}

/// One command execution's reply.
#[derive(Debug)]
pub(super) struct CommandReply {
    pub(super) line: String,
    pub(super) reply: Result<Value, String>,
}

/// One completion universe computed off the UI thread.
///
/// The universe needs a synchronous `require` into the commands/skills
/// services, and that call parks on a plugin instance lock while a command
/// (e.g. `/compact`) runs inside that instance. Computing it on the loop
/// thread therefore froze the whole TUI until the command finished, so the
/// tick hands the work to `spawn_blocking` and folds the answer here.
#[derive(Debug)]
pub(super) struct CompletionReply {
    pub(super) query: CompletionQuery,
    pub(super) items: Vec<CompletionItem>,
    pub(super) diagnostic: Option<String>,
}

/// One context-pressure sample computed off the UI thread, tagged with the
/// session it measured so a reply that lands after a session switch is
/// dropped instead of splicing stale numbers into the footer.
#[derive(Debug)]
pub(super) struct ContextPressureReply {
    /// The session the measurement belongs to.
    pub(super) session: String,
    /// The resolved sample.
    pub(super) update: crate::context_pressure::ContextPressureUpdate,
}

/// Clears a single-in-flight worker flag on drop (including a worker
/// panic), so a failed computation cannot wedge every later query.
pub(super) struct InFlightGuard<F: Fn()>(pub(super) F);

impl<F: Fn()> Drop for InFlightGuard<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// The select loop's owned state: the model plus the two parked answerer
/// reply lanes and the idle-exit arm timestamp.
///
/// Every `apply_*` method is one exact source handler the loop calls; the
/// tests drive the same methods without a terminal, so the loop plumbing
/// and the tested behavior cannot drift apart.
/// Header git-branch poll cadence: 500 ms keeps an external `git checkout`
/// prompt without spawning git (the HEAD read is one bounded file read).
const GIT_BRANCH_REFRESH_MS: i64 = 500;

#[expect(
    clippy::struct_excessive_bools,
    reason = "the local UI core carries independent refresh/pending flags"
)]
pub(super) struct UiCore {
    pub(super) model: Model,
    pub(super) pending_approval: Option<std::sync::mpsc::Sender<Value>>,
    pub(super) pending_question: Option<std::sync::mpsc::Sender<Value>>,
    pub(super) last_exit_arm: Option<i64>,
    pub(super) schedule_refresh_pending: bool,
    pub(super) changes_refresh_pending: bool,
    /// A pressure-input event landed; the UI loop must hand a measurement
    /// to the background worker (never measure synchronously on this thread).
    pub(super) context_pressure_pending: bool,
    /// The IDE selection may have changed (boot, editor event, `/cd`, or
    /// session switch); the UI loop refreshes the display-only pill.
    pub(super) ide_refresh_pending: bool,
    last_git_branch_refresh_ms: i64,
}

impl UiCore {
    pub(super) fn new(
        session_id: &str,
        cwd: &str,
        model_name: Option<String>,
        provider: Option<String>,
    ) -> Self {
        let mut model = Model::new(session_id, cwd);
        model.model = model_name;
        model.provider = provider;
        Self {
            model,
            pending_approval: None,
            pending_question: None,
            last_exit_arm: None,
            schedule_refresh_pending: false,
            changes_refresh_pending: false,
            context_pressure_pending: false,
            ide_refresh_pending: true,
            last_git_branch_refresh_ms: 0,
        }
    }

    /// Refreshes the header git branch from the current working directory.
    /// Returns true when the visible branch changed so the ticker can mark
    /// the frame dirty and repaint immediately.
    pub(super) fn refresh_git_branch(&mut self) -> bool {
        let branch = read_git_branch(&self.model.cwd);
        if self.model.git_branch == branch {
            false
        } else {
            self.model.git_branch = branch;
            true
        }
    }

    /// Rebuilds the log-derived view from the durable log after the bus
    /// dropped events. Keeps the local UI state; a failed read leaves the
    /// stale view and surfaces a notice instead of aborting the session.
    pub(super) fn resync_from_log(&mut self, link: &HostLink) {
        match crate::backfill::read_session_log(link, &self.model.session_id)
            .and_then(|events| self.model.resync(&events))
        {
            Ok(()) => {
                self.model.git_branch = read_git_branch(&self.model.cwd);
                self.changes_refresh_pending = true;
            }
            Err(message) => self.model.notice(
                format!("display fell behind and could not resync: {message}"),
                Level::Warn,
            ),
        }
    }

    /// Folds one kernel/session bus event.
    pub(super) fn apply_bus(&mut self, event: BusEvent) {
        match event {
            BusEvent::Status { session_id, status } => {
                if session_id == self.model.session_id {
                    self.model.apply_status(&status);
                }
            }
            BusEvent::Error {
                session_id,
                message,
            } => {
                if session_id == self.model.session_id {
                    self.model.apply_error(message);
                }
            }
            BusEvent::Frames { session_id, frames } => {
                // A foreign session's frames never fold into this view:
                // one process hosts in-process subagent children whose
                // reasoning/text deltas would otherwise stream into the
                // parent's live buffer (the dsh per-subject filter).
                if session_id == self.model.session_id {
                    self.model.apply_frames(frames.as_slice());
                }
            }
            BusEvent::SessionEvent { session_id, event } => {
                if session_id == self.model.session_id {
                    let unknown_type = match &event.data {
                        SessionEventData::Unknown(unknown) => Some(unknown.type_name.as_str()),
                        _ => None,
                    };
                    let cwd_changed = unknown_type == Some("working-directory/change");
                    let changes_changed = unknown_type == Some("workspace/changes");
                    self.model.apply_event(&event);
                    if cwd_changed {
                        self.model.git_branch = read_git_branch(&self.model.cwd);
                        self.ide_refresh_pending = true;
                    }
                    if changes_changed {
                        self.changes_refresh_pending = true;
                    }
                } else {
                    self.model.apply_child_event(&session_id, &event);
                }
            }
            // The registry broadcast and the submitter-side ack only; the
            // result text renders once, from the durable `command/done`
            // session event (decision 28).
            BusEvent::CommandsChanged | BusEvent::CommandExecuted { .. } => {}
            BusEvent::SubagentStart(payload) => self.model.apply_subagent_start(&payload),
            BusEvent::SubagentEnd(payload) => self.model.apply_subagent_end(&payload),
            BusEvent::ScheduleChanged => {
                self.schedule_refresh_pending = true;
            }
            BusEvent::IdeChanged => {
                self.ide_refresh_pending = true;
            }
            BusEvent::GoalActivation {
                session_id,
                payload,
            } => {
                if session_id == self.model.session_id {
                    self.model.apply_goal_activation_bus(&payload);
                }
            }
            BusEvent::Workflow { type_name, payload } => {
                if let Some(id) = workflow_event_run_id(type_name, &payload)
                    && self.model.owns_workflow_run(id)
                {
                    self.model
                        .apply_workflow_event(type_name, &payload, current_epoch_ms());
                }
            }
        }
    }

    /// Parks one ask immediately (the tests' direct entry point).
    #[cfg(test)]
    pub(super) fn apply_ask(&mut self, ask: Ask) {
        let _ = self.try_apply_ask(ask);
    }

    /// Tries to apply one ask; an approval whose subject and tool card
    /// are both missing returns the ask for a later retry.
    pub(super) fn try_apply_ask(&mut self, ask: Ask) -> Option<Ask> {
        let Ask { kind, reply } = ask;
        match kind {
            AskKind::Approval {
                agent,
                tool,
                kind,
                call_id,
                subject,
                reason,
            } => {
                let _ = reason;
                let resolved = if let Some(subject) = subject {
                    // The ask DTO carries the evaluated command text: the
                    // serve arm parks the driver, so the event lane cannot
                    // deliver the tool card first.
                    Some(subject)
                } else if call_id.is_some() {
                    match resolve_command_card(&self.model, call_id.as_deref()) {
                        Some(command) => Some(command),
                        None => {
                            return Some(Ask {
                                kind: AskKind::Approval {
                                    agent,
                                    tool,
                                    kind,
                                    call_id,
                                    subject: None,
                                    reason,
                                },
                                reply,
                            });
                        }
                    }
                } else {
                    Some(tool.clone())
                };
                let command = resolved.unwrap_or_else(|| tool.clone());
                if allowlist_hit(&self.model, &command) {
                    let _ = reply.send(json!({ "answer": "allowed-once" }));
                    return None;
                }
                self.model.approval_scroll = 0;
                self.model.approval_hover = None;
                self.model.approval_opened_ms = current_epoch_ms();
                self.model.approval = Some(ApprovalDialog {
                    tool,
                    kind,
                    command,
                    selected: 0,
                    queued: 1,
                    agent,
                });
                self.pending_approval = Some(reply);
            }
            AskKind::Question {
                agent,
                call_id,
                questions,
            } => {
                let selected: Vec<Vec<bool>> = questions
                    .iter()
                    .map(|question| vec![false; question.options.len()])
                    .collect();
                self.model.question_scroll = 0;
                self.model.question_hover = None;
                self.model.question = Some(QuestionDialog {
                    selected,
                    other: vec![String::new(); questions.len()],
                    other_edit: vec![crate::model::QuestionOtherEdit::default(); questions.len()],
                    questions,
                    page: 0,
                    cursor: 0,
                    editing_other: false,
                    review_selected: 0,
                    agent: agent.unwrap_or_default(),
                    call_id,
                });
                self.pending_question = Some(reply);
            }
        }
        None
    }

    /// Routes one key and settles the modal reply lanes.
    pub(super) fn apply_key(&mut self, key: crossterm::event::KeyEvent, now_ms: i64) -> KeyAction {
        let action = handle_key(&mut self.model, key, now_ms);
        match &action {
            KeyAction::ArmExit => {
                self.model.exit_armed = true;
                self.last_exit_arm = Some(now_ms);
            }
            KeyAction::AnswerApproval(choice) => {
                if let Some(reply) = self.pending_approval.take() {
                    let answer = match choice {
                        ApprovalChoice::Rejected => "rejected",
                        ApprovalChoice::Cancelled => "cancelled",
                        ApprovalChoice::AllowedOnce | ApprovalChoice::AllowedSession => {
                            "allowed-once"
                        }
                    };
                    if reply.send(json!({ "answer": answer })).is_err() {
                        // The waiter already left (the budget fired or the
                        // teardown won): say so instead of swallowing the
                        // user's keystroke into a closed lane.
                        self.model.notice(
                            "the decision landed after the ask was voided; \
                             the tool proceeds under the fallback policy",
                            Level::Error,
                        );
                    }
                }
            }
            KeyAction::AnswerQuestion(batch) => {
                if let Some(reply) = self.pending_question.take()
                    && reply.send(batch.clone()).is_err()
                {
                    self.model.notice(
                        "the answers landed after the ask was voided; \
                         the tool proceeds under the fallback policy",
                        Level::Error,
                    );
                }
            }
            KeyAction::CancelQuestion => {
                if let Some(reply) = self.pending_question.take()
                    && reply.send(json!({ "cancelled": true })).is_err()
                {
                    self.model.notice(
                        "the cancellation landed after the ask was voided; \
                         the tool proceeds under the fallback policy",
                        Level::Error,
                    );
                }
            }
            _ => {}
        }
        action
    }

    /// Releases every parked interaction lane with the fail-closed
    /// delegate. The answerer serve arm holds the plugin instance lock while
    /// it parks, so an external `CANCEL` cannot enter the same instance;
    /// the UI thread owns the reply senders and is the only no-cycle
    /// cancellation carrier.
    pub(super) fn cancel_pending_interactions(&mut self, deferred: &mut Vec<Ask>) {
        if let Some(reply) = self.pending_approval.take() {
            let _ = reply.send(json!({ "answer": "delegate" }));
        }
        if let Some(reply) = self.pending_question.take() {
            let _ = reply.send(json!({ "delegate": true }));
        }
        self.model.approval = None;
        self.model.approval_hover = None;
        self.model.question = None;
        self.model.question_hover = None;
        deferred.clear();
    }

    /// Abandons every interaction lane bound to the session being left:
    /// queued (not-yet-applied) asks are dropped so their parked serve
    /// arms observe the closed lane and delegate, and an already-applied
    /// approval/question replies the fail-closed delegate immediately.
    pub(super) fn abandon_session_interactions(&mut self, deferred: &mut Vec<Ask>) {
        self.cancel_pending_interactions(deferred);
        self.model.secret_prompt = None;
        self.model.terminal = None;
        self.model.info_panel = None;
    }

    /// Renders one command reply.
    ///
    /// A matched command consumes the line. An unmatched one returns the
    /// line to the caller so it can be submitted as an ordinary prompt:
    /// dsh's enter decision table treats an unknown `/name` as plain text
    /// (`machine.ts:174-176`, `outcome === undefined` falls through to
    /// `detachedEffects`), which is what lets the agent-loop pre-step
    /// `/name` gesture reach a skill the commands service does not own.
    pub(super) fn apply_command_reply(&mut self, reply: CommandReply) -> Option<String> {
        match reply.reply {
            Ok(value) if value.get("matched").and_then(Value::as_bool) == Some(true) => {
                self.model.clear_input();
                self.model.push_history(reply.line);
                None
            }
            Ok(_) => Some(reply.line),
            Err(message) => {
                // The editor was cleared when Enter was pressed; an execute
                // failure restores the line so the operator can correct and
                // retry instead of retyping it.
                self.model.input = reply.line;
                self.model.caret = self.model.input.len();
                self.model.invalidate_completion();
                self.model.notice(message, crate::model::Level::Error);
                None
            }
        }
    }

    /// Folds one off-thread completion result. A result whose query no longer
    /// matches the live query (the operator kept typing, closed the menu, or
    /// submitted) is dropped, so a slow universe never splices stale rows. An
    /// empty file answer parks the menu on its stale rows (the operator is
    /// mid-word on a directory that does not exist yet); every other answer
    /// installs or closes the menu.
    pub(super) fn apply_completion_reply(&mut self, reply: CompletionReply, now_ms: i64) {
        if self.model.completion_query.as_ref() != Some(&reply.query) {
            return;
        }
        if let Some(diagnostic) = reply.diagnostic {
            // One line per query the operator asked for, so a broken skill
            // catalog is visible instead of looking like an empty catalog.
            self.model.notice(diagnostic, crate::model::Level::Warn);
        }
        if reply.items.is_empty() && reply.query.kind == CompletionKind::File {
            self.model.defer_completion(reply.query, now_ms);
        } else {
            self.model.completion_filter.clone_from(&reply.query.query);
            self.model.set_completion(reply.items);
        }
    }

    /// Advances the ticker: running clocks, the exit window, and the
    /// completion debounce.
    pub(super) fn tick(&mut self, now_ms: i64) -> bool {
        let expired = if self.model.approval.is_some()
            && self.model.approval_opened_ms > 0
            && self.model.interaction_timeout_ms > 0
            && now_ms.saturating_sub(self.model.approval_opened_ms)
                >= i64::try_from(self.model.interaction_timeout_ms).unwrap_or(i64::MAX)
        {
            // The host's answerer wait budget has fired (fail-closed
            // delegate); do not leave the card swallowing keys at 0s.
            self.pending_approval = None;
            self.model.approval = None;
            self.model.approval_opened_ms = 0;
            self.model.approval_scroll = 0;
            self.model.approval_hover = None;
            self.model.notice(
                "Approval request timed out; the tool proceeds under the fallback policy.",
                Level::Warn,
            );
            true
        } else {
            false
        };
        let blocks_changed = self.model.tick(now_ms);
        let git_branch_changed =
            if now_ms.saturating_sub(self.last_git_branch_refresh_ms) >= GIT_BRANCH_REFRESH_MS {
                self.last_git_branch_refresh_ms = now_ms;
                self.refresh_git_branch()
            } else {
                false
            };
        if self.model.exit_armed
            && self
                .last_exit_arm
                .is_some_and(|armed| now_ms - armed > EXIT_WINDOW_MS)
        {
            self.model.exit_armed = false;
            self.last_exit_arm = None;
        }
        blocks_changed || expired || git_branch_changed
    }

    /// Settles every parked ask before leaving so no tool call hangs.
    pub(super) fn settle(&mut self) {
        if let Some(reply) = self.pending_approval.take() {
            let _ = reply.send(json!({ "answer": "delegate" }));
        }
        if let Some(reply) = self.pending_question.take() {
            let _ = reply.send(json!({ "delegate": true }));
        }
    }
}

/// The `show-reasoning` gate resolved from the activation config (the
/// fr-tui rail key, PRD 19.2 item 52): absent or non-boolean values keep
/// the `true` default (the dsh `resolveTuiConfig ?? true` twin).
pub(super) fn resolve_show_reasoning(config: Option<&Value>) -> bool {
    config
        .and_then(|value| value.get("show-reasoning"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The `theme` gate resolved from the activation config (`dark`/`light`/
/// `auto`, default auto).
pub(super) fn resolve_theme(config: Option<&Value>) -> Theme {
    config
        .and_then(|value| value.get("theme"))
        .and_then(Value::as_str)
        .map_or_else(Theme::default, |value| Theme::parse(Some(value)))
}

/// Whether the TUI uses the alternate screen (default true).
pub(super) fn resolve_alternate_screen(config: Option<&Value>) -> bool {
    if let Some(mode) = config
        .and_then(|value| value.get("tui-mode"))
        .and_then(Value::as_str)
    {
        match mode {
            "regular" => return false,
            "fullscreen" => return true,
            _ => {}
        }
    }
    config
        .and_then(|value| value.get("alternate-screen"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Resolves the post-exit output mode: explicit `fullscreen-exit-output`
/// wins, the legacy `exit-transcript` flag overrides it, and an absent
/// configuration prints nothing (exiting returns to a clean shell).
pub(super) fn resolve_exit_output(config: Option<&Value>) -> ExitOutput {
    if let Some(value) = config
        .and_then(|entry| entry.get("fullscreen-exit-output"))
        .and_then(Value::as_str)
    {
        match value {
            "resume-hint" => return ExitOutput::ResumeHint,
            "transcript" => return ExitOutput::Transcript,
            _ => {}
        }
    }
    if let Some(flag) = config
        .and_then(|entry| entry.get("exit-transcript"))
        .and_then(Value::as_bool)
    {
        return if flag {
            ExitOutput::Transcript
        } else {
            ExitOutput::None
        };
    }
    ExitOutput::None
}

/// Whether the final transcript prints after the terminal is restored.
#[cfg(test)]
pub(super) fn resolve_exit_transcript(config: Option<&Value>) -> bool {
    config
        .and_then(|value| value.get("exit-transcript"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The composer horizontal padding (`editor-padding-x`, 0..=3, default 0).
pub(super) fn resolve_editor_padding_x(config: Option<&Value>) -> u16 {
    config
        .and_then(|value| value.get("editor-padding-x"))
        .and_then(Value::as_u64)
        .map_or(0, |value| u16::try_from(value.min(3)).unwrap_or(0))
}

/// The timeline horizontal padding (`output-pad`, 0 or 1, default 1).
pub(super) fn resolve_output_pad(config: Option<&Value>) -> u16 {
    config
        .and_then(|value| value.get("output-pad"))
        .and_then(Value::as_u64)
        .map_or(1, |value| u16::try_from(value.min(1)).unwrap_or(1))
}

/// Whether the TUI places the terminal hardware cursor (default false: the
/// composer/overlays draw a reverse-video block cursor, the pi default).
pub(super) fn resolve_show_hardware_cursor(config: Option<&Value>) -> bool {
    config
        .and_then(|value| value.get("show-hardware-cursor"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The completion menu's visible-row ceiling (`autocomplete-max-visible`,
/// 3..=20, default 5).
pub(super) fn resolve_autocomplete_max_visible(config: Option<&Value>) -> u16 {
    config
        .and_then(|value| value.get("autocomplete-max-visible"))
        .and_then(Value::as_u64)
        .map_or(5, |value| u16::try_from(value.clamp(3, 20)).unwrap_or(5))
}

/// The /terminal attach scrollback ceiling (`terminal-scrollback`,
/// 500..=50000, default 4000).
pub(super) fn resolve_terminal_scrollback(config: Option<&Value>) -> usize {
    config
        .and_then(|value| value.get("terminal-scrollback"))
        .and_then(Value::as_u64)
        .map_or(4000, |value| {
            usize::try_from(value.clamp(500, 50_000)).unwrap_or(4000)
        })
}
