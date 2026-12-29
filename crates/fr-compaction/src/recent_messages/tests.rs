use super::*;
use fr_wire::content::RawObject;
use fr_wire::ids::MessageId;
use fr_wire::message::KnownMessageSource;

fn text(value: &str) -> ContentBlock {
    ContentBlock::Known(KnownContentBlock::Text {
        text: value.to_owned(),
    })
}

fn user(value: &str) -> Message {
    Message::Known(Box::new(KnownMessage::User {
        id: MessageId::new("u".to_owned()),
        content: vec![text(value)],
        source: MessageSource::Known(KnownMessageSource::User {
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    }))
}

fn assistant(content: Vec<ContentBlock>) -> Message {
    Message::Known(Box::new(KnownMessage::Assistant {
        id: MessageId::new("a".to_owned()),
        content,
        source: MessageSource::Other(RawObject::new()),
        extra: RawObject::new(),
    }))
}

fn tool(call_id: &str, value: &str, is_error: bool) -> Message {
    Message::Known(Box::new(KnownMessage::Tool {
        id: MessageId::new("t".to_owned()),
        content: vec![text(value)],
        source: MessageSource::Other(RawObject::new()),
        tool_call_id: ToolCallId::new(call_id.to_owned()),
        is_error: Some(is_error),
        extra: RawObject::new(),
    }))
}

fn call(id: &str, name: &str, arguments: &str) -> ContentBlock {
    ContentBlock::Known(KnownContentBlock::ToolCall {
        id: ToolCallId::new(id.to_owned()),
        name: name.to_owned(),
        arguments: arguments.to_owned(),
    })
}

fn price(message: &Message) -> u64 {
    match message {
        Message::Known(known) => known
            .content()
            .iter()
            .map(|block| match block {
                ContentBlock::Known(KnownContentBlock::Text { text }) => {
                    u64::try_from(text.chars().count()).unwrap_or(u64::MAX)
                }
                _ => 0,
            })
            .sum(),
        Message::Other(_) => 0,
    }
}

fn limits() -> ToolResultLimits {
    ToolResultLimits {
        threshold_chars: 20,
        head_chars: 5,
        tail_chars: 5,
    }
}

fn no_file(_: &FileAttachmentRef) -> String {
    "[file]".to_owned()
}

#[test]
fn records_newest_messages_within_budget_in_conversation_order() {
    let messages = vec![user("one"), user("two"), user("three")];
    let recorded =
        recent_messages(&messages, 100, &price, &no_file, limits(), false).expect("recorded");
    assert_eq!(recorded, "[User] one\n\n[User] two\n\n[User] three");
    let bounded =
        recent_messages(&messages, 20, &price, &no_file, limits(), false).expect("bounded");
    assert_eq!(bounded, "[User] three");
}

#[test]
fn pairs_tool_calls_with_results_and_skips_failed_calls() {
    let messages = vec![
        user("go"),
        assistant(vec![
            text("calling"),
            call("c1", "read", "{\"path\":\"a\"}"),
            call("c2", "bash", "{\"command\":\"false\"}"),
        ]),
        tool("c1", "ok", false),
        tool("c2", "boom", true),
    ];
    let recorded =
        recent_messages(&messages, 1_000, &price, &no_file, limits(), false).expect("recorded");
    assert!(recorded.contains("[Tool call] read({\"path\":\"a\"})"));
    assert!(recorded.contains("[Tool result] ok"));
    assert!(!recorded.contains("bash"));
    let with_failed =
        recent_messages(&messages, 1_000, &price, &no_file, limits(), true).expect("recorded");
    assert!(with_failed.contains("[Tool call] bash({\"command\":\"false\"})"));
    assert!(with_failed.contains("[Tool error] boom"));
}

#[test]
fn cuts_long_tool_arguments_and_results_in_the_middle() {
    let long = "abcdefghijklmnopqrstuvwxyz";
    let messages = vec![
        assistant(vec![call("c1", "read", long)]),
        tool("c1", long, false),
    ];
    let recorded =
        recent_messages(&messages, 1_000, &price, &no_file, limits(), false).expect("recorded");
    assert!(
        recorded.contains("abcde\n[... 16 characters omitted ...]\nvwxyz"),
        "{recorded}"
    );
}

#[test]
fn omits_non_dialogue_sources_and_empty_messages() {
    let messages = vec![
        Message::Known(Box::new(KnownMessage::User {
            id: MessageId::new("u".to_owned()),
            content: vec![text("notice")],
            source: MessageSource::Other({
                let mut raw = RawObject::new();
                raw.insert("kind".to_owned(), serde_json::json!("model-selection"));
                raw
            }),
            extra: RawObject::new(),
        })),
        user("real"),
    ];
    let recorded =
        recent_messages(&messages, 1_000, &price, &no_file, limits(), false).expect("recorded");
    assert_eq!(recorded, "[User] real");
}
