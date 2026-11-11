//! First-human-message model provider for the session-title service (dsh
//! `@deepseek-ai/dsh-session-title-first-prompt-llm` parity,
//! REQ-FR-SESSION-24).
//!
//! The provider registers with the session-title service at activation
//! (`automatic: 'first-prompt'`), frames the first human message as JSON,
//! selects the route's least supported reasoning effort, and accepts only
//! natural-stop text output. The five-line system prompt is
//! script-extracted from the dsh source (PRD 22).

#[cfg(feature = "plugin-export")]
pub mod plugin_shell;
pub mod prompt;
pub mod provider;

pub use provider::{
    ProviderConfig, frame_messages, resolve_provider_config, select_reasoning_effort,
    system_prompt_for, title_from_output, title_from_response,
};
