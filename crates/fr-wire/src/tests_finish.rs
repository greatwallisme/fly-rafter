//! Finish-chunk and failure identifier tests (dsh
//! `2026-12-21-response-identifiers`, `2026-12-23-max-tokens-lowered-cap`).

use serde_json::json;

use crate::call_config::{Failure, FinishReason, FinishReasonKind};
use crate::ids::{ProviderRequestId, ProviderTraceId};
use crate::stream::{KnownStreamChunk, StreamChunk};

#[test]
fn finish_chunk_and_failure_carry_optional_response_identifiers() {
    let with_ids = StreamChunk::Known(KnownStreamChunk::Finish {
        reason: FinishReason::Known(FinishReasonKind::Stop),
        replay_state: None,
        request_id: Some(ProviderRequestId("req-7".to_owned())),
        trace_id: Some(ProviderTraceId("trace-9".to_owned())),
    });
    let json = serde_json::to_value(&with_ids).expect("serialize finish");
    assert_eq!(json["type"], json!("finish"));
    assert_eq!(json["requestId"], json!("req-7"));
    assert_eq!(json["traceId"], json!("trace-9"));
    let back: StreamChunk = serde_json::from_value(json).expect("deserialize finish");
    assert_eq!(back, with_ids);

    // Either identifier can appear without the other.
    let trace_only = StreamChunk::Known(KnownStreamChunk::Finish {
        reason: FinishReason::Known(FinishReasonKind::Stop),
        replay_state: None,
        request_id: None,
        trace_id: Some(ProviderTraceId("trace-only".to_owned())),
    });
    let json = serde_json::to_value(&trace_only).expect("serialize finish");
    assert!(json.get("requestId").is_none());
    assert_eq!(
        serde_json::from_value::<StreamChunk>(json).expect("deserialize finish"),
        trace_only
    );

    // Without identifiers the keys are absent and the bytes are the
    // pre-change shape, so every stored record stays byte-identical.
    let plain = StreamChunk::Known(KnownStreamChunk::Finish {
        reason: FinishReason::Known(FinishReasonKind::Stop),
        replay_state: None,
        request_id: None,
        trace_id: None,
    });
    assert_eq!(
        serde_json::to_string(&plain).expect("serialize finish"),
        r#"{"type":"finish","reason":{"kind":"stop"}}"#
    );

    // `LlmFailure` carries `traceId` beside the existing `requestId`.
    let failure = Failure {
        message: "boom".to_owned(),
        code: "UNKNOWN".to_owned(),
        status: None,
        provider_retry_after_ms: None,
        request_id: None,
        trace_id: Some(ProviderTraceId("trace-1".to_owned())),
        offload_images: None,
    };
    let json = serde_json::to_value(&failure).expect("serialize failure");
    assert_eq!(json["traceId"], json!("trace-1"));
    assert!(json.get("requestId").is_none());
    let back: Failure = serde_json::from_value(json).expect("deserialize failure");
    assert_eq!(back, failure);
    let legacy: Failure = serde_json::from_value(json!({"message": "boom", "code": "UNKNOWN"}))
        .expect("deserialize legacy failure");
    assert_eq!(legacy.trace_id, None);
}

#[test]
fn max_tokens_reason_carries_the_lowered_cap_only_when_present() {
    let lowered = FinishReason::Known(FinishReasonKind::MaxTokens {
        max_tokens: Some(8192),
    });
    assert_eq!(
        serde_json::to_value(&lowered).expect("serialize reason"),
        json!({"kind": "max-tokens", "maxTokens": 8192})
    );
    let plain = FinishReason::Known(FinishReasonKind::MaxTokens { max_tokens: None });
    assert_eq!(
        serde_json::to_value(&plain).expect("serialize reason"),
        json!({"kind": "max-tokens"})
    );
    let back: FinishReason =
        serde_json::from_value(json!({"kind": "max-tokens", "maxTokens": 4096}))
            .expect("deserialize reason");
    assert_eq!(
        back,
        FinishReason::Known(FinishReasonKind::MaxTokens {
            max_tokens: Some(4096)
        })
    );
}
