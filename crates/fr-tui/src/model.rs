// Rust guideline compliant 2026-11-09
//! The TUI projection model: `apply` folds session events, stream frames,
//! and agent status into the state the renderer reads (the dsh
//! "event -> model -> render" data flow, rewritten for Fly Rafter).
//!
//! The fold is total by construction: malformed or out-of-order payloads
//! degrade into a notice instead of panicking.

mod state;
pub use state::{
    Block, ChangeMarker, ContextCard, InfoPanel, Level, Model, Notice, PlanPreview, QueueMode,
    QueuedPrompt, RetryStatus, SecretPrompt, StreamBuffer, TOAST_DURATION_MS, TaskNotification,
    TodoRow, ToolCard, ToolStatus,
};
pub(crate) use state::{
    BlockHit, EditAction, FrameGeometry, InputSnapshot, JumpDirection, QuestionHit, QuestionHitRow,
    scroll_delta,
};
use state::{event_epoch_ms, retry_delay_ms};
mod timeline;
use timeline::{assistant_visible_reasoning, assistant_visible_text, truncate_activity};
mod jobs;
pub use jobs::{JobOutputPreview, JobRow};
pub(crate) use timeline::{
    CellRect, StreamCache, StreamKey, TimelineCache, TimelineCacheEntry, direct_user_prompt,
};
pub use timeline::{
    FilePreview, PreviewSearch, format_task_notification_lines, message_text, user_prompt_text,
};
mod completion;
pub use completion::{COMPLETION_DEBOUNCE_MS, CompletionKind, CompletionQuery};
mod pickers;
pub use pickers::{
    ApprovalDialog, QuestionDialog, QuestionOptionView, QuestionOtherEdit, QuestionView,
    RenamePrompt, Selection, SelectionPoint,
};
mod settings;
pub use settings::{SettingEntry, SettingsOverlay, THEME_CHOICES};
mod workflow;
pub use workflow::{WorkflowDetailView, WorkflowOverlay, WorkflowRun};
mod subagents;
pub use subagents::{
    DelegationRow, SubagentDelivery, SubagentLineage, SubagentPreview, SubagentProgress,
    SubagentPrompt, SubagentRow, tool_call_id_of,
};

#[cfg(test)]
mod tests;
