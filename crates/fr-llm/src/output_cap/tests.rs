//! Output-cap tests (dsh `output-cap.ts`): the fitted cap follows the dsh
//! formula, the request's own cap survives when the room suffices, and an
//! absent cap or window leaves the request untouched.

use fr_wire::call_config::{FinishReason, FinishReasonKind};
use fr_wire::stream::{KnownStreamChunk, StreamChunk};

use super::{
    MARGIN_ROOM_SHARE, MARGIN_TOKENS, MIN_REQUEST_TOKENS, estimate_request_input_tokens,
    fit_output_cap, fitted_request_cap, lowered_output_cap, tag_lowered_cap,
};
use crate::adapter::{GenerateOptions, RequestMessage};

fn request(max_tokens: Option<u64>, text: &str) -> GenerateOptions {
    let mut options = GenerateOptions {
        provider: "p".to_owned(),
        model: "m".to_owned(),
        reasoning_effort: None,
        messages: Vec::new(),
        system: None,
        tools: None,
        tool_history: None,
        temperature: None,
        max_tokens,
        stop: None,
        signal: None,
        session_id: None,
        purpose: None,
    };
    if !text.is_empty() {
        options.messages.push(RequestMessage::UserInput {
            content: vec![fr_wire::content::ContentBlock::Known(
                fr_wire::content::KnownContentBlock::Text {
                    text: text.to_owned(),
                },
            )],
        });
    }
    options
}

#[test]
fn fit_output_cap_lowers_the_cap_to_the_context_room_with_the_dsh_margins() {
    assert_eq!(MARGIN_TOKENS, 32_768);
    assert_eq!(MARGIN_ROOM_SHARE, 4);
    assert_eq!(MIN_REQUEST_TOKENS, 1_024);
    // room 127000, margin 31750 -> 95250; room 28000, margin 7000 -> 21000;
    // room 500, margin 125 -> 375 floors at 1024.
    assert_eq!(fitted_request_cap(256_000, 128_000, 1_000), 95_250);
    assert_eq!(fitted_request_cap(256_000, 128_000, 100_000), 21_000);
    assert_eq!(fitted_request_cap(256_000, 128_000, 127_500), 1_024);
    // The configured cap survives when the room leaves it intact, and a
    // configured cap below the floor is never raised.
    assert_eq!(fitted_request_cap(8_192, 128_000, 1_000), 8_192);
    assert_eq!(fitted_request_cap(512, 128_000, 1_000), 512);
    // The fixed-density heuristic: "abcdefgh" is 2 tokens + 4 block + 4 role.
    assert_eq!(
        estimate_request_input_tokens(&request(None, "abcdefgh")),
        10
    );
    assert_eq!(estimate_request_input_tokens(&request(None, "")), 0);
    // The request-level fit: lowered only when the fit went below the cap.
    let lowered = lowered_output_cap(&request(Some(256_000), "abcdefgh"), Some(128_000));
    assert_eq!(lowered, Some(fitted_request_cap(256_000, 128_000, 10)));
    assert_eq!(
        lowered_output_cap(&request(Some(8_192), "abcdefgh"), Some(128_000)),
        None
    );
    // An absent cap or an unknown window leaves the request alone.
    assert_eq!(
        fit_output_cap(&request(None, "abcdefgh"), Some(128_000)),
        None
    );
    assert_eq!(
        fit_output_cap(&request(Some(256_000), "abcdefgh"), None),
        None
    );
}

#[test]
fn tag_lowered_cap_stamps_only_a_max_tokens_finish() {
    let cut = || {
        StreamChunk::Known(KnownStreamChunk::Finish {
            reason: FinishReason::Known(FinishReasonKind::MaxTokens { max_tokens: None }),
            replay_state: None,
            request_id: None,
            trace_id: None,
        })
    };
    let stamped = tag_lowered_cap(cut(), Some(21_000));
    let StreamChunk::Known(KnownStreamChunk::Finish { reason, .. }) = &stamped else {
        panic!("a finish chunk stays a finish chunk");
    };
    assert_eq!(
        *reason,
        FinishReason::Known(FinishReasonKind::MaxTokens {
            max_tokens: Some(21_000)
        })
    );
    // Without a lowered cap the chunk is untouched, and a non-max-tokens
    // finish never carries one.
    assert_eq!(tag_lowered_cap(cut(), None), cut());
    let stop = StreamChunk::Known(KnownStreamChunk::Finish {
        reason: FinishReason::Known(FinishReasonKind::Stop),
        replay_state: None,
        request_id: None,
        trace_id: None,
    });
    assert_eq!(tag_lowered_cap(stop.clone(), Some(21_000)), stop);
}
