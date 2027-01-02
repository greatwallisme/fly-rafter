// Rust guideline compliant 2026-12-31
//! Browser-terminal domain unit pins: the dsh title limit (UTF-16 code
//! units) and the teardown sweep of every session's domain.

use super::*;

#[test]
fn terminal_title_limit_counts_utf16_code_units() {
    let cjk = "终".repeat(60);
    assert!(terminal_title_allowed(&cjk), "60 CJK characters fit");
    assert!(terminal_title_allowed(&"a".repeat(120)));
    assert!(!terminal_title_allowed(&"a".repeat(121)));
    assert!(!terminal_title_allowed("   "));
    let emoji = "😀".repeat(60);
    assert!(
        terminal_title_allowed(&emoji),
        "60 astral characters are 120 UTF-16 units"
    );
    assert!(!terminal_title_allowed(&"😀".repeat(61)));
}

#[test]
fn dispose_all_drains_every_owner_and_stream() {
    let browser = BrowserTerminals::new();
    {
        let mut owners = crate::recover(&browser.owners);
        owners.insert(
            "s1".to_owned(),
            OwnedSession {
                terminals: HashMap::new(),
                closed_ids: HashSet::new(),
            },
        );
        owners.insert(
            "s2".to_owned(),
            OwnedSession {
                terminals: HashMap::new(),
                closed_ids: HashSet::new(),
            },
        );
    }
    {
        let mut streams = crate::recover(&browser.streams);
        streams.insert(
            "term-retain-x".to_owned(),
            StreamGeneration {
                session_id: "s1".to_owned(),
                terminal_id: "t1".to_owned(),
                input_sequence: None,
                pending_input: Vec::new(),
                pending_input_bytes: 0,
                finished: false,
                queued: None,
                raw_projection: false,
                observed_raw: 0,
                observed_plain: String::new(),
            },
        );
    }
    browser.dispose_all();
    assert!(crate::recover(&browser.owners).is_empty());
    assert!(crate::recover(&browser.streams).is_empty());
    // Repeated teardown sweeps stay harmless.
    browser.dispose_all();
    assert!(crate::recover(&browser.owners).is_empty());
}

#[test]
fn watch_stream_opens_with_the_roster_and_closes_on_dispose() {
    let browser = BrowserTerminals::new();
    let opened = browser.watch_open("s1");
    let stream_id = opened["streamId"]
        .as_str()
        .expect("watch stream id")
        .to_owned();
    assert!(stream_id.starts_with("term-watch-"));
    assert_eq!(opened["open"], json!([]));
    // The opening roster is seeded: the first poll reports no change.
    let (frames, cursor, closed) = browser.watch_poll(&stream_id, 1).expect("poll");
    assert_eq!(frames, Vec::<Value>::new());
    assert_eq!(cursor, 1);
    assert!(!closed);
    // Disposal marks every live watch generation closed; the next poll
    // answers the clean closure and drops the generation.
    browser.dispose_all();
    let (frames, _cursor, closed) = browser.watch_poll(&stream_id, 1).expect("poll");
    assert_eq!(frames, Vec::<Value>::new());
    assert!(closed);
    assert!(
        browser
            .watch_poll(&stream_id, 1)
            .expect_err("closed generation removed")
            .contains("is not open")
    );
}

#[test]
fn watch_poll_emits_a_fresh_whole_roster_when_the_snapshot_moved() {
    let browser = BrowserTerminals::new();
    let opened = browser.watch_open("s1");
    let stream_id = opened["streamId"]
        .as_str()
        .expect("watch stream id")
        .to_owned();
    // Make the seeded snapshot stale: the next poll observes a different
    // roster and emits it as one whole-array frame.
    crate::recover(&browser.watch_streams)
        .get_mut(&stream_id)
        .expect("generation")
        .last = vec![json!({ "id": "gone" })];
    let (frames, cursor, closed) = browser.watch_poll(&stream_id, 1).expect("poll");
    assert_eq!(frames, vec![json!([])]);
    assert_eq!(cursor, 2);
    assert!(!closed);
    // The emitted roster became the new baseline: an immediate re-poll
    // is silent and keeps the cursor.
    let (frames, cursor, closed) = browser.watch_poll(&stream_id, 2).expect("poll");
    assert_eq!(frames, Vec::<Value>::new());
    assert_eq!(cursor, 2);
    assert!(!closed);
}
