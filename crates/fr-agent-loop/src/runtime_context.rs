// Rust guideline compliant 2026-10-27
//! Durable projection state for the two loop-owned surface messages the
//! system-prompt plugin forms.
//!
//! Those two messages are the system prompt (surface node 0 and any
//! in-history replacement) and the dynamic runtime-context snapshot.
//! Mirrors dsh `agent-loop/src/runtime-context.ts`: neither projection owns
//! its commit — they decide what should reach the surface and hand the
//! driver uncommitted messages with their surface intents. The
//! `runtime-context` message-source kind rides fr-wire's merge-extensible
//! `Other` fallback (dsh declares it into the source map at compile time);
//! fr-session admission accepts any source on the user role.

use std::collections::HashSet;

use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject};
use fr_wire::event::{SessionEvent, SessionEventData, SurfaceOp};
use fr_wire::ids::{MessageId, SessionSeq};
use fr_wire::message::{
    ContextSnapshotSection, KnownMessage, KnownMessageSource, Message, MessageSource,
};
use serde::{Deserialize, Serialize};

/// The message-source kind owning runtime-context snapshots.
pub const SOURCE_KIND: &str = "runtime-context";

/// The snapshot text that supersedes earlier runtime-context snapshots.
pub const CLEARED_MARKER: &str =
    "Current runtime context: none. Earlier runtime-context snapshots no longer apply.";

/// How one system-prompt decision reaches the surface (dsh
/// `SurfaceIntent<'system/message'>` over fr-wire primitives): an append of
/// a new system node, or a replacement of one surviving system node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPromptIntent {
    /// How the event joins the surface.
    pub surface_op: SurfaceOp,
    /// Earlier source-event seqs the replacement cites; absent on appends.
    pub source_event_seqs: Option<Vec<SessionSeq>>,
}

/// One uncommitted system-prompt surface operation for request admission or
/// reconciliation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemPromptCommit {
    /// Rendered prompt or empty content: an empty head records no prompt;
    /// empty tails are dormant.
    pub message: Message,
    /// Append for a new system node, otherwise a replacement of one
    /// surviving node.
    pub intent: SystemPromptIntent,
}

/// One surviving `system/message` surface node (dsh `SystemSurfaceNode`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPromptNode {
    /// The surface event's sequence number.
    pub seq: SessionSeq,
    /// Whether the logged content array has no blocks (a node with empty
    /// text blocks is not empty).
    pub is_empty: bool,
}

/// The surviving system nodes plus whether the whole surface is empty
/// (the first-commitment head reservation reads both).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemNodesView {
    /// The surviving `system/message` nodes in surface order.
    pub nodes: Vec<SystemPromptNode>,
    /// Whether the session surface has no nodes at all.
    pub surface_empty: bool,
}

/// The last retained runtime-context snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedSnapshot {
    /// The surface event holding the snapshot.
    pub seq: SessionSeq,
    /// The snapshot text; `None` when the message carries no single text
    /// block (never equal to any rendered snapshot).
    pub text: Option<String>,
}

/// `retained` tri-state (dsh `undefined | null | {seq, text}`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Retention {
    /// No snapshot ever existed.
    Never,
    /// None is retained (an owned snapshot exists but left the surface, or
    /// never reached it).
    Cleared,
    /// The snapshot currently on the surface.
    Held(RetainedSnapshot),
}

/// The exact single text block of a message, or `None` for any other
/// content shape (dsh `textOf`).
fn text_of(message: &Message) -> Option<String> {
    let Message::Known(known) = message else {
        return None;
    };
    let content = known.content();
    if content.len() != 1 {
        return None;
    }
    match &content[0] {
        ContentBlock::Known(KnownContentBlock::Text { text }) => Some(text.clone()),
        _ => None,
    }
}

/// Whether a message is owned by the runtime-context projection (dsh
/// `isOwned`): the source kind rides the merge-extensible fallback.
fn is_owned(message: &Message) -> bool {
    let Message::Known(known) = message else {
        return false;
    };
    match known.source() {
        MessageSource::Other(object) => {
            object.get("kind").and_then(serde_json::Value::as_str) == Some(SOURCE_KIND)
        }
        MessageSource::Known(_) => false,
    }
}

/// Whether an event replaced a surface range (dsh
/// `isReplacementSurfaceEvent`: a surface event whose op is not append).
const fn is_replacement_surface_event(event: &SessionEvent) -> bool {
    matches!(event.surface_op, Some(SurfaceOp::Replace(_)))
}

/// Builds one identified system message (dsh `createSystemMessage`).
///
/// Empty text records "no system prompt" as empty content; the source is
/// always the system-prompt kind. Identity is injected rather than
/// generated — the id seam matches the fr-session clock seam.
#[must_use]
pub fn create_system_message(id: MessageId, text: &str) -> Message {
    let content = if text.is_empty() {
        Vec::new()
    } else {
        vec![ContentBlock::Known(KnownContentBlock::Text {
            text: text.to_owned(),
        })]
    };
    Message::Known(Box::new(KnownMessage::System {
        id,
        content,
        source: MessageSource::Known(fr_wire::message::KnownMessageSource::SystemPrompt {
            complete: None,
            reset: None,
            sections: None,
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }))
}

/// Builds one identified runtime-context snapshot user message (dsh
/// `createUserMessage` with the runtime-context source): a cleared snapshot
/// carries no contributions left to attribute, so its source drops the
/// `form`/`sections` fields.
fn create_snapshot_message(
    id: MessageId,
    snapshot: &str,
    sections: &[ContextSnapshotSection],
) -> Message {
    let mut source = RawObject::new();
    source.insert("kind".to_owned(), serde_json::json!(SOURCE_KIND));
    if !sections.is_empty() {
        source.insert("form".to_owned(), serde_json::json!("snapshot"));
        source.insert(
            "sections".to_owned(),
            serde_json::to_value(sections).expect("section wire shape serializes"),
        );
    }
    Message::Known(Box::new(KnownMessage::User {
        id,
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: snapshot.to_owned(),
        })],
        source: MessageSource::Other(source),
        extra: RawObject::new(),
    }))
}

/// Collects the surviving `system/message` nodes in surface order (dsh
/// `systemNodes`): the caller resolves each surface seq to its event; a
/// non-system event at a resolved position contributes nothing.
#[must_use]
pub fn system_prompt_nodes<'a, I>(surface: I) -> Vec<SystemPromptNode>
where
    I: IntoIterator<Item = (SessionSeq, &'a SessionEvent)>,
{
    surface
        .into_iter()
        .filter_map(|(seq, event)| {
            let SessionEventData::SystemMessage(data) = &event.data else {
                return None;
            };
            let is_empty = match &data.message {
                Message::Known(known) => known.content().is_empty(),
                Message::Other(_) => false,
            };
            Some(SystemPromptNode { seq, is_empty })
        })
        .collect()
}

/// Builds one empty system message carrying empty section admissions (dsh
/// `createMessage({role:'system', content:[], source:{kind:'system-prompt', sections:[]}})`).
fn empty_system_message(id: MessageId) -> Message {
    Message::Known(Box::new(KnownMessage::System {
        id,
        content: Vec::new(),
        source: MessageSource::Known(KnownMessageSource::SystemPrompt {
            complete: None,
            reset: None,
            sections: Some(Vec::new()),
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }))
}

/// The `system/message` writes that bring a Session's committed sections to
/// one assembly's rendered sections (dsh `PromptAssembly.systemUpdates`).
///
/// A retry writes only the rebuild an intervening compaction requires; the
/// first commitment reserves a system head even without instructions; a
/// rebuild clears later non-empty system nodes and replaces the head last.
#[must_use]
pub fn system_updates(
    state: &fr_system_prompt::admission::SectionAdmissions,
    sections: &[fr_system_prompt::admission::RenderedSection],
    retry: bool,
    view: &SystemNodesView,
    mut next_id: impl FnMut() -> MessageId,
) -> Vec<SystemPromptCommit> {
    use fr_system_prompt::admission::{SystemAdmission, assemble_system_admission};
    if retry && !state.needs_rebuild {
        return Vec::new();
    }
    match assemble_system_admission(state, sections, &mut next_id) {
        SystemAdmission::Append { messages } => {
            let messages = if messages.is_empty() && view.surface_empty {
                vec![empty_system_message(next_id())]
            } else {
                messages
            };
            messages
                .into_iter()
                .map(|message| SystemPromptCommit {
                    message,
                    intent: SystemPromptIntent {
                        surface_op: SurfaceOp::Append(fr_wire::event::AppendOp),
                        source_event_seqs: None,
                    },
                })
                .collect()
        }
        SystemAdmission::Rebuild { message } => {
            let mut updates = Vec::new();
            for node in view.nodes.iter().skip(1) {
                if node.is_empty {
                    continue;
                }
                updates.push(SystemPromptCommit {
                    message: empty_system_message(next_id()),
                    intent: SystemPromptIntent {
                        surface_op: SurfaceOp::Replace(fr_wire::event::ReplaceOp {
                            op: fr_wire::event::ReplaceTag,
                            start_seq: node.seq,
                            end_seq: node.seq,
                        }),
                        source_event_seqs: Some(vec![node.seq]),
                    },
                });
            }
            let intent = view.nodes.first().map_or(
                SystemPromptIntent {
                    surface_op: SurfaceOp::Append(fr_wire::event::AppendOp),
                    source_event_seqs: None,
                },
                |head| SystemPromptIntent {
                    surface_op: SurfaceOp::Replace(fr_wire::event::ReplaceOp {
                        op: fr_wire::event::ReplaceTag,
                        start_seq: head.seq,
                        end_seq: head.seq,
                    }),
                    source_event_seqs: Some(vec![head.seq]),
                },
            );
            updates.push(SystemPromptCommit { message, intent });
            updates
        }
    }
}

/// Tracks the last retained runtime-context snapshot without owning its
/// commit (dsh `RuntimeContextProjection`): restored once from the event
/// log, then driven by authoritative session events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeContextProjection {
    retained: Retention,
}

impl RuntimeContextProjection {
    /// Restores the projection state once from the event log, newest first
    /// (dsh constructor scan): the newest owned `user/message` on the
    /// surface is retained; an owned message that left the surface (or
    /// never reached it) clears retention; no owned message at all leaves
    /// the "never" state.
    #[must_use]
    pub fn restore<'a, I>(events_newest_first: I, surface: &HashSet<SessionSeq>) -> Self
    where
        I: IntoIterator<Item = &'a SessionEvent>,
    {
        let mut retained = Retention::Never;
        for event in events_newest_first {
            let SessionEventData::UserMessage(message) = &event.data else {
                continue;
            };
            if !is_owned(message) {
                continue;
            }
            if matches!(retained, Retention::Never) {
                retained = Retention::Cleared;
            }
            if surface.contains(&event.seq) {
                retained = Retention::Held(RetainedSnapshot {
                    seq: event.seq,
                    text: text_of(message),
                });
                break;
            }
        }
        Self { retained }
    }

    /// Follows one authoritative session event (dsh `session/event`
    /// listener): an owned user message becomes the retained snapshot; a
    /// replacement citing the retained snapshot's seq clears retention.
    pub fn observe(&mut self, event: &SessionEvent) {
        if let SessionEventData::UserMessage(message) = &event.data
            && is_owned(message)
        {
            self.retained = Retention::Held(RetainedSnapshot {
                seq: event.seq,
                text: text_of(message),
            });
            return;
        }
        if let Retention::Held(retained) = &self.retained {
            let cited = event
                .source_event_seqs
                .as_ref()
                .is_some_and(|seqs| seqs.contains(&retained.seq));
            if is_replacement_surface_event(event) && cited {
                self.retained = Retention::Cleared;
            }
        }
    }

    /// Creates an uncommitted snapshot only when the retained value differs
    /// (dsh `project`): nothing existed and nothing is current stays
    /// silent; an emptied context renders the cleared marker; an unchanged
    /// snapshot is not re-proposed.
    ///
    /// `next_id` supplies the message's stable identity.
    #[must_use]
    pub fn project(
        &self,
        current: &str,
        sections: &[ContextSnapshotSection],
        next_id: impl FnOnce() -> MessageId,
    ) -> Option<Message> {
        if matches!(self.retained, Retention::Never) && current.is_empty() {
            return None;
        }
        let snapshot = if current.is_empty() {
            CLEARED_MARKER
        } else {
            current
        };
        if let Retention::Held(retained) = &self.retained
            && retained.text.as_deref() == Some(snapshot)
        {
            return None;
        }
        Some(create_snapshot_message(next_id(), snapshot, sections))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CLEARED_MARKER, RetainedSnapshot, RuntimeContextProjection, SOURCE_KIND, SystemPromptNode,
        system_prompt_nodes,
    };
    use fr_wire::content::RawObject;
    use fr_wire::event::{
        AppendOp, ReplaceOp, ReplaceTag, SessionEvent, SessionEventData, SurfaceOp,
        SystemMessageData,
    };
    use fr_wire::ids::{MessageId, SessionSeq};
    use fr_wire::message::{
        ContextSnapshotSection, KnownMessage, KnownMessageSource, Message, MessageSource,
    };
    use serde_json::json;
    use std::collections::HashSet;

    fn id(n: u64) -> MessageId {
        MessageId::new(format!("m-{n}"))
    }

    fn session_seq(n: u64) -> SessionSeq {
        SessionSeq::new(n).expect("fixture seq values sit far below the safe-integer cap")
    }

    fn ids() -> impl FnMut() -> MessageId {
        let mut next = 0;
        move || {
            next += 1;
            id(next)
        }
    }

    fn node(seq: u64, is_empty: bool) -> SystemPromptNode {
        SystemPromptNode {
            seq: session_seq(seq),
            is_empty,
        }
    }

    fn owned_user_message(seq_event: u64, text: &str) -> SessionEvent {
        let mut source = RawObject::new();
        source.insert("kind".to_owned(), json!(SOURCE_KIND));
        SessionEvent {
            seq: session_seq(seq_event),
            time: 0,
            data: SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
                id: id(seq_event),
                content: vec![fr_wire::content::ContentBlock::Known(
                    fr_wire::content::KnownContentBlock::Text {
                        text: text.to_owned(),
                    },
                )],
                source: MessageSource::Other(source),
                extra: RawObject::new(),
            }))),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn plain_user_message() -> Message {
        Message::Known(Box::new(KnownMessage::User {
            id: id(99),
            content: vec![],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }))
    }

    fn sections(names: &[&str]) -> Vec<ContextSnapshotSection> {
        names
            .iter()
            .map(|name| ContextSnapshotSection {
                name: (*name).to_owned(),
                text: format!("text of {name}"),
            })
            .collect()
    }

    fn active(name: &str, order: i64, text: &str) -> fr_system_prompt::admission::RenderedSection {
        fr_system_prompt::admission::RenderedSection::Active {
            name: name.to_owned(),
            order,
            text: text.to_owned(),
            replacement: None,
            complete: false,
        }
    }

    fn committed(
        name: &str,
        order: i64,
        text: &str,
    ) -> fr_system_prompt::admission::CommittedSection {
        fr_system_prompt::admission::CommittedSection {
            name: name.to_owned(),
            order,
            text: text.to_owned(),
        }
    }

    fn view(nodes: Vec<SystemPromptNode>) -> super::SystemNodesView {
        super::SystemNodesView {
            surface_empty: nodes.is_empty(),
            nodes,
        }
    }

    /// The first commitment reserves an empty system head even without
    /// instructions (dsh `systemUpdates`).
    #[test]
    fn first_commitment_reserves_an_empty_head() {
        let state = fr_system_prompt::admission::SectionAdmissions::default();
        let commits = super::system_updates(&state, &[], false, &view(Vec::new()), ids());
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].intent.surface_op, SurfaceOp::Append(AppendOp));
        let Message::Known(known) = &commits[0].message else {
            panic!("commit messages keep their known shape");
        };
        assert_eq!(known.content(), [] as [fr_wire::content::ContentBlock; 0]);
        // A non-empty surface without instructions writes nothing.
        let commits = super::system_updates(
            &state,
            &[],
            false,
            &super::SystemNodesView {
                surface_empty: false,
                nodes: Vec::new(),
            },
            ids(),
        );
        assert_eq!(commits, Vec::new());
    }

    /// Unchanged committed sections produce no writes; a changed section
    /// appends a delta with the default replacement notice.
    #[test]
    fn changed_sections_append_a_delta() {
        let state = fr_system_prompt::admission::SectionAdmissions {
            sections: vec![committed("a", 1, "old")],
            complete: false,
            needs_rebuild: false,
        };
        let commits = super::system_updates(
            &state,
            &[active("a", 1, "old")],
            false,
            &view(vec![node(1, false)]),
            ids(),
        );
        assert_eq!(commits, Vec::new());
        let commits = super::system_updates(
            &state,
            &[active("a", 1, "new")],
            false,
            &view(vec![node(1, false)]),
            ids(),
        );
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].intent.surface_op, SurfaceOp::Append(AppendOp));
        let Message::Known(known) = &commits[0].message else {
            panic!("commit messages keep their known shape");
        };
        let texts: Vec<&str> = known
            .content()
            .iter()
            .filter_map(|block| match block {
                fr_wire::content::ContentBlock::Known(
                    fr_wire::content::KnownContentBlock::Text { text },
                ) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                "The following replaces the earlier instructions from a.",
                "new"
            ]
        );
    }

    /// A retry writes only the rebuild an intervening compaction requires:
    /// later non-empty system nodes are emptied, then the head is replaced.
    #[test]
    fn retry_writes_only_a_pending_rebuild() {
        let state = fr_system_prompt::admission::SectionAdmissions {
            sections: vec![committed("a", 1, "A")],
            complete: false,
            needs_rebuild: true,
        };
        let nodes = view(vec![node(1, false), node(2, false), node(3, true)]);
        let commits = super::system_updates(&state, &[active("a", 1, "A")], true, &nodes, ids());
        assert_eq!(commits.len(), 2, "tail emptied, head replaced");
        assert_eq!(
            commits[0].intent.source_event_seqs,
            Some(vec![session_seq(2)])
        );
        assert_eq!(
            commits[0].intent.surface_op,
            SurfaceOp::Replace(ReplaceOp {
                op: ReplaceTag,
                start_seq: session_seq(2),
                end_seq: session_seq(2),
            })
        );
        assert_eq!(
            commits[1].intent.source_event_seqs,
            Some(vec![session_seq(1)])
        );
        let Message::Known(known) = &commits[1].message else {
            panic!("commit messages keep their known shape");
        };
        let MessageSource::Known(KnownMessageSource::SystemPrompt { reset, .. }) = known.source()
        else {
            panic!("system-prompt source");
        };
        assert!(reset.is_some(), "the rebuilt head carries reset");
        // Without a pending rebuild a retry writes nothing.
        let settled = fr_system_prompt::admission::SectionAdmissions {
            needs_rebuild: false,
            ..state
        };
        assert_eq!(
            super::system_updates(&settled, &[active("a", 1, "A")], true, &nodes, ids()),
            Vec::new()
        );
    }

    /// The node collection reads the content-array emptiness (dsh
    /// `SystemSurfaceNode.isEmpty`) and skips non-system events.
    #[test]
    fn system_nodes_read_content_emptiness() {
        let system_event = |seq: u64, content: Vec<fr_wire::content::ContentBlock>| SessionEvent {
            seq: session_seq(seq),
            time: 0,
            data: SessionEventData::SystemMessage(SystemMessageData {
                turn: 1,
                step: 1,
                message: Message::Known(Box::new(KnownMessage::System {
                    id: id(seq),
                    content,
                    source: MessageSource::Known(KnownMessageSource::SystemPrompt {
                        complete: None,
                        reset: None,
                        sections: None,
                        extra: RawObject::new(),
                    }),
                    extra: RawObject::new(),
                })),
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        };
        let text_block = |text: &str| {
            fr_wire::content::ContentBlock::Known(fr_wire::content::KnownContentBlock::Text {
                text: text.to_owned(),
            })
        };
        let user_event = SessionEvent {
            seq: session_seq(0),
            time: 0,
            data: SessionEventData::UserMessage(plain_user_message()),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        };
        let nodes = system_prompt_nodes([
            (session_seq(0), &user_event),
            (session_seq(1), &system_event(1, vec![text_block("head")])),
            (session_seq(2), &system_event(2, vec![])),
            (
                session_seq(3),
                &system_event(3, vec![text_block("a"), text_block("b")]),
            ),
        ]);
        assert_eq!(nodes, vec![node(1, false), node(2, true), node(3, false)]);
    }

    /// Covers the restore scan: newest first, an owned snapshot off the
    /// surface clears retention, a surface hit retains and stops, and no
    /// owned message at all leaves the "never" state that silences an empty
    /// current context.
    #[test]
    fn restore_scans_newest_first() {
        let mut surface = HashSet::new();
        surface.insert(session_seq(4));
        let events = [
            owned_user_message(2, "older"),
            owned_user_message(4, "newest"),
        ];
        let projection = RuntimeContextProjection::restore(events.iter().rev(), &surface);
        let message = projection
            .project("changed", &sections(&["cwd"]), || id(1))
            .expect("a changed snapshot is proposed");
        assert_eq!(
            message,
            snapshot_message_of(id(1), "changed", &sections(&["cwd"]))
        );

        // The retained snapshot matches: no proposal.
        let projection = RuntimeContextProjection::restore(events.iter().rev(), &surface);
        assert!(projection.project("newest", &[], || id(2)).is_none());

        // Newest owned message left the surface: retention clears.
        let empty_surface = HashSet::new();
        let projection = RuntimeContextProjection::restore(events.iter().rev(), &empty_surface);
        let message = projection
            .project("", &[], || id(3))
            .expect("a cleared marker is proposed");
        assert_eq!(message, snapshot_message_of(id(3), CLEARED_MARKER, &[]));

        // Never retained plus empty current: silent.
        let projection =
            RuntimeContextProjection::restore(std::iter::empty::<&SessionEvent>(), &empty_surface);
        assert!(projection.project("", &[], || id(4)).is_none());
    }

    fn snapshot_message_of(
        id: MessageId,
        text: &str,
        sections: &[ContextSnapshotSection],
    ) -> Message {
        let mut source = RawObject::new();
        source.insert("kind".to_owned(), json!(SOURCE_KIND));
        if !sections.is_empty() {
            source.insert("form".to_owned(), json!("snapshot"));
            source.insert(
                "sections".to_owned(),
                serde_json::to_value(sections).expect("section wire shape serializes"),
            );
        }
        Message::Known(Box::new(KnownMessage::User {
            id,
            content: vec![fr_wire::content::ContentBlock::Known(
                fr_wire::content::KnownContentBlock::Text {
                    text: text.to_owned(),
                },
            )],
            source: MessageSource::Other(source),
            extra: RawObject::new(),
        }))
    }

    /// Covers the event follow: an owned user message updates retention; a
    /// non-owned replacement citing the retained seq clears it; a
    /// replacement citing other seqs or a plain append leaves it alone.
    #[test]
    fn observe_follows_events() {
        use super::Retention;
        let replacement = |seq: u64, cited: u64| SessionEvent {
            seq: session_seq(seq),
            time: 0,
            data: SessionEventData::UserMessage(plain_user_message()),
            ignorable: None,
            surface_op: Some(SurfaceOp::Replace(ReplaceOp {
                op: ReplaceTag,
                start_seq: session_seq(cited),
                end_seq: session_seq(cited),
            })),
            source_event_seqs: Some(vec![session_seq(cited)]),
        };
        let mut projection = RuntimeContextProjection::restore(std::iter::empty(), &HashSet::new());
        let owned = owned_user_message(7, "ctx");
        projection.observe(&owned);
        assert_eq!(
            projection.retained,
            Retention::Held(RetainedSnapshot {
                seq: session_seq(7),
                text: Some("ctx".to_owned()),
            })
        );

        let citing = replacement(8, 7);
        projection.observe(&citing);
        assert_eq!(projection.retained, Retention::Cleared);

        // Re-retained, then a replacement citing another seq changes nothing.
        let owned = owned_user_message(9, "ctx2");
        projection.observe(&owned);
        let other = replacement(10, 3);
        projection.observe(&other);
        assert_eq!(
            projection.retained,
            Retention::Held(RetainedSnapshot {
                seq: session_seq(9),
                text: Some("ctx2".to_owned()),
            })
        );

        // A plain user message does not disturb retention.
        let plain = SessionEvent {
            seq: session_seq(11),
            time: 0,
            data: SessionEventData::UserMessage(plain_user_message()),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        };
        projection.observe(&plain);
        assert_eq!(
            projection.retained,
            Retention::Held(RetainedSnapshot {
                seq: session_seq(9),
                text: Some("ctx2".to_owned()),
            })
        );
    }
}
