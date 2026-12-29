use super::{
    CommittedSection, RenderedSection, SectionAdmissions, apply, assemble_system_admission,
    assert_distinct_sections,
};
use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject, TrueOnly};
use fr_wire::event::{SessionEvent, SessionEventData, SystemMessageData};
use fr_wire::ids::{MessageId, SessionSeq};
use fr_wire::message::{
    KnownMessage, KnownMessageSource, Message, MessageSource, SystemPromptSectionState,
    SystemPromptSectionStatus,
};

fn active(name: &str, order: i64, text: &str) -> RenderedSection {
    RenderedSection::Active {
        name: name.to_owned(),
        order,
        text: text.to_owned(),
        replacement: None,
        complete: false,
    }
}

fn next_id() -> MessageId {
    MessageId::new("m1")
}

fn system_event(seq: u64, message: Message) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1,
        data: SessionEventData::SystemMessage(SystemMessageData {
            turn: 1,
            step: 1,
            message,
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn system_message(sections: Vec<SystemPromptSectionState>, reset: bool) -> Message {
    Message::Known(Box::new(KnownMessage::System {
        id: MessageId::new("sys"),
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: "body".to_owned(),
        })],
        source: MessageSource::Known(KnownMessageSource::SystemPrompt {
            complete: None,
            reset: reset.then_some(TrueOnly),
            sections: Some(sections),
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }))
}

#[test]
fn first_admission_appends_the_rendered_sections() {
    let state = SectionAdmissions::default();
    let admission =
        assemble_system_admission(&state, &[active("a", 1, "A"), active("b", 2, "B")], next_id);
    let super::SystemAdmission::Append { messages } = admission else {
        panic!("expected append");
    };
    assert_eq!(messages.len(), 1);
    let Message::Known(known) = &messages[0] else {
        panic!("known message");
    };
    assert_eq!(known.content().len(), 2);
    let MessageSource::Known(KnownMessageSource::SystemPrompt { sections, .. }) = known.source()
    else {
        panic!("system-prompt source");
    };
    let sections = sections.as_ref().expect("sections");
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].name, "a");
    assert_eq!(sections[1].name, "b");
}

#[test]
fn unchanged_sections_produce_no_writes() {
    let state = SectionAdmissions {
        sections: vec![CommittedSection {
            name: "a".to_owned(),
            order: 1,
            text: "A".to_owned(),
        }],
        complete: false,
        needs_rebuild: false,
    };
    let admission = assemble_system_admission(&state, &[active("a", 1, "A")], next_id);
    assert_eq!(
        admission,
        super::SystemAdmission::Append {
            messages: Vec::new()
        }
    );
}

#[test]
fn changed_text_carries_the_default_replacement_notice() {
    let state = SectionAdmissions {
        sections: vec![CommittedSection {
            name: "a".to_owned(),
            order: 1,
            text: "old".to_owned(),
        }],
        complete: false,
        needs_rebuild: false,
    };
    let admission = assemble_system_admission(&state, &[active("a", 1, "new")], next_id);
    let super::SystemAdmission::Append { messages } = admission else {
        panic!("expected append");
    };
    let Message::Known(known) = &messages[0] else {
        panic!("known message");
    };
    let texts: Vec<&str> = known
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Known(KnownContentBlock::Text { text }) => Some(text.as_str()),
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

#[test]
fn compaction_marks_needs_rebuild_and_rebuild_clears_it() {
    let state = SectionAdmissions {
        sections: vec![CommittedSection {
            name: "a".to_owned(),
            order: 1,
            text: "A".to_owned(),
        }],
        complete: false,
        needs_rebuild: false,
    };
    let compaction = SessionEvent {
        seq: SessionSeq::new(1).expect("seq"),
        time: 1,
        data: SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "compaction/summary".to_owned(),
            data: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    };
    let compacted = apply(&state, &compaction);
    assert!(compacted.needs_rebuild);
    let admission = assemble_system_admission(&compacted, &[active("a", 1, "A")], next_id);
    let super::SystemAdmission::Rebuild { message } = admission else {
        panic!("expected rebuild");
    };
    let Message::Known(known) = &message else {
        panic!("known message");
    };
    let MessageSource::Known(KnownMessageSource::SystemPrompt { reset, .. }) = known.source()
    else {
        panic!("system-prompt source");
    };
    assert!(reset.is_some());
    let event = system_event(2, message);
    let rebuilt = apply(&compacted, &event);
    assert!(!rebuilt.needs_rebuild);
    assert_eq!(rebuilt.sections.len(), 1);
    assert_eq!(rebuilt.sections[0].text, "A");
}

#[test]
fn sectionless_system_message_requires_rebuild() {
    let state = SectionAdmissions {
        sections: vec![CommittedSection {
            name: "a".to_owned(),
            order: 1,
            text: "A".to_owned(),
        }],
        complete: false,
        needs_rebuild: false,
    };
    let message = Message::Known(Box::new(KnownMessage::System {
        id: MessageId::new("sys"),
        content: Vec::new(),
        source: MessageSource::Known(KnownMessageSource::SystemPrompt {
            complete: None,
            reset: None,
            sections: None,
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }));
    let next = apply(&state, &system_event(1, message));
    assert_eq!(next.sections, Vec::new());
    assert!(next.needs_rebuild);
}

#[test]
fn retired_section_removes_the_committed_name() {
    let state = SectionAdmissions {
        sections: vec![CommittedSection {
            name: "a".to_owned(),
            order: 1,
            text: "A".to_owned(),
        }],
        complete: false,
        needs_rebuild: false,
    };
    let message = system_message(
        vec![SystemPromptSectionState {
            name: "a".to_owned(),
            notice_index: None,
            status: SystemPromptSectionStatus::Retired {
                order: None,
                content_index: None,
            },
        }],
        false,
    );
    let next = apply(&state, &system_event(1, message));
    assert_eq!(next.sections, Vec::new());
}

#[test]
fn distinct_sections_reject_empty_and_duplicate_names() {
    assert_eq!(assert_distinct_sections(&[active("a", 1, "A")]), Ok(()));
    assert_eq!(
        assert_distinct_sections(&[active("", 1, "A")]).unwrap_err(),
        "assembled prompt section name must be nonempty"
    );
    assert_eq!(
        assert_distinct_sections(&[active("a", 1, "A"), active("a", 2, "B")]).unwrap_err(),
        "duplicate assembled prompt section \"a\""
    );
}
