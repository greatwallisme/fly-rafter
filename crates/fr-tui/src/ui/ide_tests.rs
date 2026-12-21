use super::test_support::{draw_terminal, frame_text, plain_key};
use crate::keys::KeyAction;
use crate::keys::handle_key;
use crate::model::Block;
use crate::model::Model;
use crossterm::event::KeyCode;
use fr_wire::content::ContentBlock;
use fr_wire::content::KnownContentBlock;
use fr_wire::content::RawObject;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::ids::MessageId;
use fr_wire::ids::SessionSeq;
use fr_wire::message::KnownMessage;
use fr_wire::message::KnownMessageSource;
use fr_wire::message::Message;
use fr_wire::message::MessageSource;

fn ide_context_block() -> String {
    "<ide-context>\ncurrent file: /work/a/main.rs\nselected: lines 10-15\nfn main() {}\n</ide-context>\n"
        .to_owned()
}

fn user_event_with_ide(seq: u64) -> SessionEvent {
    let content = vec![
        ContentBlock::Known(KnownContentBlock::Text {
            text: "hello".to_owned(),
        }),
        ContentBlock::Known(KnownContentBlock::Text {
            text: ide_context_block(),
        }),
    ];
    let message = Message::Known(Box::new(KnownMessage::User {
        id: MessageId::new("m1"),
        content,
        source: MessageSource::Known(KnownMessageSource::User {
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }));
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 0,
        data: SessionEventData::UserMessage(message),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

#[test]
fn ide_pill_renders_as_virtual_input_prefix() {
    let mut model = Model::new("s1", "/work");
    model.ide_pill = Some("[\u{29C9} In main.rs] ".to_owned());
    model.input = "hello".to_owned();
    model.caret = model.input.len();
    let terminal = draw_terminal(&mut model, 60, 12);
    let text = frame_text(&terminal);
    assert!(
        text.contains("[\u{29C9} In main.rs] hello"),
        "pill must render before the input: {text}"
    );
    assert_eq!(model.input, "hello", "pill never enters the buffer");
}

#[test]
fn empty_backspace_dismisses_the_ide_pill() {
    let mut model = Model::new("s1", "/work");
    model.ide_pill = Some("[\u{29C9} In main.rs] ".to_owned());
    let action = handle_key(&mut model, plain_key(KeyCode::Backspace), 0);
    assert_eq!(action, KeyAction::DismissIdePill);
    model.ide_pill = Some("[\u{29C9} In main.rs] ".to_owned());
    model.input = "x".to_owned();
    model.caret = 1;
    let action = handle_key(&mut model, plain_key(KeyCode::Backspace), 0);
    assert_eq!(action, KeyAction::None);
    assert_eq!(model.input, "");
}

#[test]
fn ide_context_is_hidden_and_digest_renders_under_the_prompt() {
    let mut model = Model::new("s1", "/work/a");
    model.apply_event(&user_event_with_ide(1));
    assert_eq!(
        model.blocks,
        vec![
            Block::User("hello".to_owned()),
            Block::IdeSummary(
                "\u{29C9} main.rs \u{7b2c} 10-15 \u{884c} \u{b7} 6 \u{884c}".to_owned()
            ),
        ]
    );
    let terminal = draw_terminal(&mut model, 80, 14);
    let text = frame_text(&terminal);
    assert!(text.contains("main.rs"), "digest visible: {text}");
    assert!(!text.contains("<ide-context>"), "context hidden: {text}");
}

#[test]
fn composer_layout_accounts_for_the_pill_width() {
    let without = crate::input_layout::layout_composer("hello", 5, 40, None);
    let with = crate::input_layout::layout_composer("hello", 5, 40, Some("[\u{29C9} In main.rs] "));
    assert!(with.layout.caret_col > without.layout.caret_col);
    assert_eq!(with.prefix_len, "[\u{29C9} In main.rs] ".len());
    assert_eq!(with.layout.caret_row, 0);
}
