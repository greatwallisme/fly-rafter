//! The M1 assistant-stream dispatch benchmark (REQ-FR-AGENT-LOOP-5, PRD 22).
//!
//! The companion floor test in `agent_events` proves the batching contract;
//! this harness records the M1 assistant-stream dispatch throughput baseline.
//! The measured path is the production one: the in-process listener
//! registry plus the batched wire mirror, with every frame delivered.

use std::sync::Arc;

use criterion::{Criterion, Throughput};
use fr_agent_loop::agent_events::{AgentEvents, AssistantStreamPayload};
use fr_agent_loop::assistant_stream::AssistantStreamFrame;
use fr_agent_loop::outbound::Outbound;
use fr_wire::StreamChunk;
use fr_wire::ids::LlmAttemptId;
use fr_wire::stream::KnownStreamChunk;
use fr_wire::vtable::inert_host_exports;

/// Frames dispatched per measured iteration (matches the floor test).
const CHUNKS: u64 = 100_000;

/// Builds the production dispatch face over the host vtable fixture.
fn events() -> AgentEvents {
    let mut events = AgentEvents::new(
        Outbound::new(inert_host_exports()),
        Arc::new(|_warning: &str| {}),
    );
    events.on_assistant_stream(Box::new(|_payload| Ok(())));
    events
}

/// One text-delta frame; the payload is reused across dispatches.
fn payload() -> AssistantStreamPayload {
    AssistantStreamPayload {
        session_id: "s1".to_owned(),
        frame: AssistantStreamFrame::Chunk {
            attempt_id: LlmAttemptId::new("s1:1"),
            revision: 1,
            index: 0,
            time: 1_700_000_000_000,
            chunk: Box::new(StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "x".to_owned(),
            })),
        },
    }
}

/// Measures the listener-plus-mirror dispatch rate.
fn stream_dispatch(criterion: &mut Criterion) {
    let payload = payload();
    let mut group = criterion.benchmark_group("assistant_stream");
    group.throughput(Throughput::Elements(CHUNKS));
    group.bench_function("dispatch_100k", |bencher| {
        let events = events();
        bencher.iter(|| {
            for _ in 0..CHUNKS {
                events.emit_assistant_stream(&payload);
            }
            events.flush_stream_mirror();
        });
    });
    group.finish();
}

/// The criterion entry point.
fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    stream_dispatch(&mut criterion);
    criterion.final_summary();
}
