use super::*;

#[test]
fn descriptor_provides_session_search_and_injects_persistence() {
    let descriptor: Value = serde_json::from_str(DESCRIPTOR).expect("descriptor JSON");
    assert_eq!(descriptor["name"], PLUGIN_NAME);
    assert_eq!(descriptor["provide"], json!(["session-search"]));
    assert_eq!(descriptor["inject"], json!(["session-persistence"]));
    assert_eq!(
        descriptor["listen"],
        json!({ "session/created": 1, "session/event": 2, "session/disposed": 3 })
    );
}

#[test]
fn search_streams_answer_one_frame_per_poll_and_close_on_the_done_frame() {
    let matches = SessionSearchStreamFrame::Matches { items: Vec::new() };
    let done = SessionSearchStreamFrame::Done {
        has_more: false,
        complete: true,
        progress: None,
    };
    let mut streams = SearchStreams::default();
    let (token, first, closed) = streams.open(VecDeque::from([matches.clone(), done.clone()]));
    assert!(!closed, "a matches frame leaves the done frame parked");
    assert_ne!(token, "");
    assert_eq!(first, matches);
    let next = streams.poll(&token, 1);
    assert_eq!(next.frames, vec![done.clone()]);
    assert_eq!(next.cursor, 2);
    assert!(next.closed);
    let after = streams.poll(&token, 2);
    assert_eq!(after.frames.len(), 0);
    assert!(after.closed, "a released token answers closed");

    let (empty_token, only_done, closed) = streams.open(VecDeque::from([done.clone()]));
    assert_eq!(only_done, done);
    assert!(closed);
    assert_eq!(empty_token, "");

    let (token, _, closed) = streams.open(VecDeque::from([matches.clone(), done.clone()]));
    assert!(!closed);
    streams.close(&token);
    assert!(streams.poll(&token, 1).closed, "close releases the token");

    let mut capped = SearchStreams::default();
    let mut oldest = String::new();
    for index in 0..=MAX_LIVE_SEARCH_STREAMS {
        let (token, _, _) = capped.open(VecDeque::from([matches.clone(), done.clone()]));
        if index == 0 {
            oldest = token;
        }
    }
    assert!(
        capped.poll(&oldest, 1).closed,
        "the cap evicts the oldest stream"
    );
    assert_eq!(capped.streams.len(), MAX_LIVE_SEARCH_STREAMS);
}
