//! The M1 deriveMessages benchmark (PRD 22 frozen-request projection).
//!
//! Every LLM request is rebuilt from the session log; this harness records
//! the projection cost for the M1 deriveMessages baseline. Two paths are measured:
//! a cold projection over a 1,000-message log and the tail-growth path the
//! loop's cache makes hot (one appended message, then the projection).

use criterion::{BatchSize, Criterion, Throughput};
use fr_session::session::{Session, SurfaceIntent};
use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject};
use fr_wire::event::{AppendOp, SessionEventData, SessionHeader, SurfaceOp};
use fr_wire::ids::{MessageId, SessionId};
use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

/// Surface messages pre-built in a cold-projection fixture.
const MESSAGES: u64 = 1_000;

/// The v4 header for the benchmark session.
fn header() -> SessionHeader {
    SessionHeader {
        version: 4,
        id: SessionId::new("bench-session"),
        created_at: 1,
        cwd: None,
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
    }
}

/// One user message event with a unique id.
fn user_data(index: u64) -> SessionEventData {
    SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
        id: MessageId::new(format!("m-{index}")),
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: format!("message {index}"),
        })],
        source: MessageSource::Known(KnownMessageSource::User {
            extra: RawObject::new(),
        }),
        extra: RawObject::new(),
    })))
}

/// A tail append intent.
const fn append_intent() -> SurfaceIntent {
    SurfaceIntent {
        surface_op: SurfaceOp::Append(AppendOp),
        source_event_seqs: None,
    }
}

/// Builds a session carrying [`MESSAGES`] surface messages.
fn session_with_messages() -> Session {
    let mut session = Session::new(header());
    for index in 0..MESSAGES {
        session
            .append_surface(
                i64::try_from(index).expect("bench index fits i64"),
                user_data(index),
                append_intent(),
            )
            .expect("bench message appends");
    }
    session
}

/// Builds the fixture with a primed derived-message cache (the loop's
/// steady state: the previous request already projected every node).
fn primed_session() -> Session {
    let mut session = session_with_messages();
    drop(session.derive_messages());
    session
}

/// Measures the cold and tail-growth projections.
fn derive_messages(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("derive_messages");
    group.throughput(Throughput::Elements(MESSAGES));
    group.bench_function("cold_1k", |bencher| {
        bencher.iter_batched(
            session_with_messages,
            |mut session| session.derive_messages().len(),
            BatchSize::SmallInput,
        );
    });
    group.bench_function("tail_growth_1k", |bencher| {
        bencher.iter_batched(
            primed_session,
            |mut session| {
                session
                    .append_surface(
                        i64::try_from(MESSAGES).expect("bench index fits i64"),
                        user_data(MESSAGES),
                        append_intent(),
                    )
                    .expect("tail message appends");
                session.derive_messages().len()
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

/// The criterion entry point.
fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    derive_messages(&mut criterion);
    criterion.final_summary();
}
