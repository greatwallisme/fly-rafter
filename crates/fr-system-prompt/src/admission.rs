// Rust guideline compliant 2026-10-28
//! System admissions built from captured contributions and committed state
//! (dsh `system-prompt/src/admission.ts` and `projection.ts`, verbatim
//! semantics).
//!
//! The `systemSections` projection folds the Session log into the committed
//! section state (`sections`, `complete`, `needsRebuild`); the admission
//! compares one assembly's rendered sections with that state and returns the
//! `system/message` writes that bring the Session up to date (append deltas
//! or one rebuild after compaction).

use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject, TrueOnly};
use fr_wire::event::{SessionEvent, SessionEventData};
use fr_wire::ids::MessageId;
use fr_wire::message::{
    KnownMessage, KnownMessageSource, Message, MessageSource, SystemPromptSectionState,
    SystemPromptSectionStatus,
};
use serde::{Deserialize, Serialize};

/// The projection key of the committed section state (dsh `systemSections`).
pub const PROJECTION_KEY: &str = "systemSections";

/// The projection state version (dsh `sectionAdmissionsDefinition`).
pub const STATE_VERSION: u32 = 4;

/// The event type that marks a compaction summary.
const COMPACTION_SUMMARY: &str = "compaction/summary";

/// Effective instructions contributed by one source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommittedSection {
    /// The contributing source's name.
    pub name: String,
    /// The source's placement order.
    pub order: i64,
    /// The committed section text.
    pub text: String,
}

/// Committed system instructions recovered from the Session log.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionAdmissions {
    /// The effective committed sections.
    pub sections: Vec<CommittedSection>,
    /// Whether the committed prompt is a complete replacement.
    pub complete: bool,
    /// Whether a compaction or a sectionless system message still requires a
    /// full reset.
    pub needs_rebuild: bool,
}

/// Captured instruction text, distinct from a source's retirement notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderedSection {
    /// A live contribution.
    Active {
        /// The contributing source's name.
        name: String,
        /// The source's placement order.
        order: i64,
        /// The interpolated, trimmed section text.
        text: String,
        /// Optional trimmed replacement notice.
        replacement: Option<String>,
        /// Whether this contribution is the complete system prompt.
        complete: bool,
    },
    /// A disposed source's retirement notice.
    Retired {
        /// The retired source's name.
        name: String,
        /// The last disposed definition's placement order.
        order: i64,
        /// The trimmed retirement notice.
        notice: String,
        /// Whether the retired definition was complete.
        complete: bool,
    },
}

impl RenderedSection {
    /// The contributing source's name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Active { name, .. } | Self::Retired { name, .. } => name,
        }
    }

    /// The source's placement order.
    #[must_use]
    pub const fn order(&self) -> i64 {
        match self {
            Self::Active { order, .. } | Self::Retired { order, .. } => *order,
        }
    }

    /// Whether this contribution is the complete system prompt.
    #[must_use]
    pub const fn complete(&self) -> bool {
        match self {
            Self::Active { complete, .. } | Self::Retired { complete, .. } => *complete,
        }
    }
}

/// Operation that brings committed state to the captured contributions.
#[derive(Debug, Clone, PartialEq)]
pub enum SystemAdmission {
    /// Append the messages in order.
    Append {
        /// The messages to append (possibly empty).
        messages: Vec<Message>,
    },
    /// Replace the head and clear later system nodes.
    Rebuild {
        /// The rebuilt head message.
        message: Message,
    },
}

#[derive(Default)]
struct MessageParts {
    content: Vec<ContentBlock>,
    sections: Vec<SystemPromptSectionState>,
}

/// Each contribution occupies one trimmed text block; adapters own separators.
fn append_text(target: &mut MessageParts, text: &str) -> u64 {
    let index = target.content.len() as u64;
    target
        .content
        .push(ContentBlock::Known(KnownContentBlock::Text {
            text: text.trim().to_owned(),
        }));
    index
}

fn append_section(target: &mut MessageParts, section: &RenderedSection, notice: Option<&str>) {
    let RenderedSection::Active {
        name, order, text, ..
    } = section
    else {
        return;
    };
    let notice_index = notice
        .filter(|notice| !notice.is_empty())
        .map(|notice| vec![append_text(target, notice)]);
    let content_index = append_text(target, text);
    target.sections.push(SystemPromptSectionState {
        name: name.clone(),
        notice_index,
        status: SystemPromptSectionStatus::Active {
            order: *order,
            content_index,
        },
    });
}

fn append_retirement(target: &mut MessageParts, section: &RenderedSection) {
    let RenderedSection::Retired { name, notice, .. } = section else {
        return;
    };
    let notice_index = vec![append_text(target, notice)];
    target.sections.push(SystemPromptSectionState {
        name: name.clone(),
        notice_index: Some(notice_index),
        status: SystemPromptSectionStatus::Retired {
            order: None,
            content_index: None,
        },
    });
}

const fn supersession(complete: bool, has_instructions: bool) -> &'static str {
    if !has_instructions {
        "From this point onward, none of the earlier system-prompt sections apply."
    } else if complete {
        "From this point onward, the following complete system prompt replaces all earlier system-prompt sections."
    } else {
        "From this point onward, the following system-prompt sections replace all earlier system-prompt sections."
    }
}

fn system_message(id: MessageId, parts: MessageParts, reset: bool, complete: bool) -> Message {
    Message::Known(Box::new(KnownMessage::System {
        id,
        content: parts.content,
        source: MessageSource::Known(KnownMessageSource::SystemPrompt {
            complete: complete.then_some(TrueOnly),
            reset: reset.then_some(TrueOnly),
            sections: Some(parts.sections),
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }))
}

/// Reject contributions that cannot be attributed to one named source.
///
/// # Errors
///
/// Returns the verbatim dsh empty-name or duplicate-name failure.
pub fn assert_distinct_sections(sections: &[RenderedSection]) -> Result<(), String> {
    let mut names = std::collections::HashSet::with_capacity(sections.len());
    for section in sections {
        let name = section.name();
        if name.is_empty() {
            return Err("assembled prompt section name must be nonempty".to_owned());
        }
        if !names.insert(name) {
            return Err(format!("duplicate assembled prompt section \"{name}\""));
        }
    }
    Ok(())
}

/// Compare captured source values with the committed state (dsh
/// `assembleSystemAdmission`).
#[must_use]
pub fn assemble_system_admission(
    state: &SectionAdmissions,
    sections: &[RenderedSection],
    next_id: impl FnOnce() -> MessageId,
) -> SystemAdmission {
    let previous: std::collections::HashMap<&str, &CommittedSection> = state
        .sections
        .iter()
        .map(|section| (section.name.as_str(), section))
        .collect();
    let eligible: Vec<&RenderedSection> = sections
        .iter()
        .filter(|section| {
            !matches!(section, RenderedSection::Retired { .. })
                || previous.contains_key(section.name())
        })
        .collect();
    let complete = sections.iter().any(RenderedSection::complete);
    if state.needs_rebuild {
        return SystemAdmission::Rebuild {
            message: rebuild_system_prompt(&previous, &eligible, complete, next_id()),
        };
    }
    if complete != state.complete {
        return SystemAdmission::Append {
            messages: vec![replace_system_prompt(state, sections, &eligible, next_id())],
        };
    }
    let mut updates: Vec<&RenderedSection> = Vec::new();
    for section in &eligible {
        let committed = previous.get(section.name());
        if let RenderedSection::Retired { .. } = section {
            updates.push(section);
            continue;
        }
        let RenderedSection::Active { text, order, .. } = section else {
            continue;
        };
        match committed {
            None => {
                if complete || !text.is_empty() {
                    updates.push(section);
                }
            }
            Some(committed) => {
                if committed.text != *text || committed.order != *order {
                    updates.push(section);
                }
            }
        }
    }
    if updates.is_empty() {
        return SystemAdmission::Append {
            messages: Vec::new(),
        };
    }
    if complete {
        return SystemAdmission::Append {
            messages: vec![replace_system_prompt(state, sections, &updates, next_id())],
        };
    }
    let mut result = MessageParts::default();
    for section in updates {
        if matches!(section, RenderedSection::Retired { .. }) {
            append_retirement(&mut result, section);
            continue;
        }
        let RenderedSection::Active {
            name,
            text,
            replacement,
            ..
        } = section
        else {
            continue;
        };
        let committed = previous.get(name.as_str());
        if committed.is_none_or(|committed| committed.text == *text) {
            // New sections and order-only updates need no replacement notice.
            append_section(&mut result, section, None);
            continue;
        }
        let default_notice = if text.is_empty() {
            format!("The earlier instructions from {name} no longer apply.")
        } else {
            format!("The following replaces the earlier instructions from {name}.")
        };
        let notice = replacement.as_deref().unwrap_or(&default_notice);
        append_section(&mut result, section, Some(notice));
    }
    SystemAdmission::Append {
        messages: vec![system_message(next_id(), result, false, false)],
    }
}

/// A whole-prompt replacement uses the full presentation for its supersession
/// notice (dsh `replaceSystemPrompt`).
fn replace_system_prompt(
    state: &SectionAdmissions,
    presentation: &[RenderedSection],
    contributions: &[&RenderedSection],
    id: MessageId,
) -> Message {
    let mut result = MessageParts::default();
    let complete = presentation.iter().any(RenderedSection::complete);
    if !state.sections.is_empty() {
        let has_instructions = presentation.iter().any(
            |section| matches!(section, RenderedSection::Active { text, .. } if !text.is_empty()),
        );
        append_text(&mut result, supersession(complete, has_instructions));
    }
    for section in contributions {
        if matches!(section, RenderedSection::Retired { .. }) {
            append_retirement(&mut result, section);
            continue;
        }
        let RenderedSection::Active { text, .. } = section else {
            continue;
        };
        if complete || !text.is_empty() {
            append_section(&mut result, section, None);
        }
    }
    system_message(id, result, true, complete)
}

/// Rebuild only effective instructions; prior notices disappear with the old
/// system nodes (dsh `rebuildSystemPrompt`).
fn rebuild_system_prompt(
    previous: &std::collections::HashMap<&str, &CommittedSection>,
    eligible: &[&RenderedSection],
    complete: bool,
    id: MessageId,
) -> Message {
    let mut result = MessageParts::default();
    for section in eligible {
        if matches!(section, RenderedSection::Retired { .. }) {
            continue;
        }
        let RenderedSection::Active { name, text, .. } = section else {
            continue;
        };
        if complete || !text.is_empty() || previous.contains_key(name.as_str()) {
            append_section(&mut result, section, None);
        }
    }
    system_message(id, result, true, complete)
}

/// The text at one content index (dsh `textAt`).
fn text_at(message: &Message, index: u64) -> String {
    let Message::Known(known) = message else {
        return String::new();
    };
    usize::try_from(index)
        .ok()
        .and_then(|index| known.content().get(index))
        .and_then(|block| match block {
            ContentBlock::Known(KnownContentBlock::Text { text }) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Folds one Session event into the committed section state (dsh
/// `sectionAdmissionsDefinition.apply`).
#[must_use]
pub fn apply(state: &SectionAdmissions, event: &SessionEvent) -> SectionAdmissions {
    if event.event_type() == COMPACTION_SUMMARY {
        return if state.needs_rebuild {
            state.clone()
        } else {
            SectionAdmissions {
                needs_rebuild: true,
                ..state.clone()
            }
        };
    }
    let SessionEventData::SystemMessage(data) = &event.data else {
        return state.clone();
    };
    let Message::Known(known) = &data.message else {
        return SectionAdmissions {
            sections: Vec::new(),
            complete: false,
            needs_rebuild: true,
        };
    };
    let KnownMessage::System { source, .. } = known.as_ref() else {
        return state.clone();
    };
    let MessageSource::Known(KnownMessageSource::SystemPrompt {
        complete,
        reset,
        sections,
        ..
    }) = source
    else {
        return state.clone();
    };
    let Some(sections) = sections else {
        // Earlier releases, format migrations, and importers write whole
        // prompts or placeholders without sections.
        return SectionAdmissions {
            sections: Vec::new(),
            complete: false,
            needs_rebuild: true,
        };
    };
    let reset = reset.is_some();
    if !reset && sections.is_empty() {
        return state.clone();
    }
    let mut map: std::collections::HashMap<String, CommittedSection> = if reset {
        std::collections::HashMap::new()
    } else {
        state
            .sections
            .iter()
            .map(|section| (section.name.clone(), section.clone()))
            .collect()
    };
    for section in sections {
        match &section.status {
            SystemPromptSectionStatus::Retired { .. } => {
                map.remove(&section.name);
            }
            SystemPromptSectionStatus::Active {
                order,
                content_index,
            } => {
                map.insert(
                    section.name.clone(),
                    CommittedSection {
                        name: section.name.clone(),
                        order: *order,
                        text: text_at(&data.message, *content_index),
                    },
                );
            }
        }
    }
    SectionAdmissions {
        sections: map.into_values().collect(),
        complete: complete.is_some(),
        needs_rebuild: if reset { false } else { state.needs_rebuild },
    }
}

#[cfg(test)]
mod tests;
