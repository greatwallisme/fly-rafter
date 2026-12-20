use super::RunOutcome;
use crate::json_stream::JsonProjection;
use crate::json_stream::JsonSink;
use crate::reasoning::ReasoningStream;
use fr_wire::event::SessionEvent;
use fr_wire::event::TurnEndReason;
use std::io::Write as _;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

/// The per-run output sinks over one borrowed stdout face.
pub(super) struct Sinks<'a, O: JsonSink> {
    /// The `--json` projection (`None` in default mode).
    pub(super) projection: Option<JsonProjection<&'a mut O>>,
    /// The default-mode reasoning projection (`None` in `--json` mode).
    pub(super) reasoning: Option<ReasoningStream>,
}

/// The process stdout face (the runner is the sole stdout writer). A write
/// failure is sticky: the first failure (a closed consumer pipe — EPIPE —
/// being the common case) is remembered, and the exit mapping escalates to
/// a non-zero code, so a `--json` consumer that goes away mid-stream
/// cannot silently cost exit 0 with the final frame lost (foundation.md
/// item 11; dsh exposes the equivalent through Node's stream error).
#[derive(Clone)]
pub(super) struct StdoutSink {
    pub(super) failed: &'static AtomicBool,
}

impl JsonSink for StdoutSink {
    fn write(&mut self, chunk: &str) {
        let mut out = std::io::stdout().lock();
        let result = out.write_all(chunk.as_bytes()).and_then(|()| out.flush());
        if result.is_err() {
            self.failed.store(true, Ordering::Release);
        }
    }
}

/// The process stderr face. A write failure is deliberately not tracked:
/// the diagnostic channel is the only place such a failure could be
/// reported, so a sticky flag here would be state no reader can act on
/// (stderr loss must never escalate the exit code, and the caller that
/// would print the escalation has nowhere to print it).
#[derive(Clone, Default)]
pub(super) struct StderrSink;

impl JsonSink for StderrSink {
    fn write(&mut self, chunk: &str) {
        let mut out = std::io::stderr().lock();
        let _ = out.write_all(chunk.as_bytes()).and_then(|()| out.flush());
    }
}

/// The process-facing output pair (the dsh `HeadlessIo` twin). The real
/// runner uses the stdio faces; tests substitute captures.
#[derive(Debug)]
pub struct Faces<O: JsonSink, E: JsonSink> {
    /// The stdout face (the answer or the event stream).
    pub out: O,
    /// The stderr face (reasoning, usage text, failure lines).
    pub err: E,
}

/// Aggregates the last assistant text and turn outcome over one run's
/// slice of the durable log (the dsh `summarize`; a hole in the slice is
/// a loud error, not a silent skip).
///
/// # Errors
///
/// Fails when the log read leaves a gap inside the run's slice (the dsh
/// `headless summary cannot read seq` refusal).
pub(super) fn summarize(
    events: &[SessionEvent],
    first_seq: u64,
    total: u64,
) -> Result<RunOutcome, String> {
    let mut started = false;
    let mut text = String::new();
    let mut reason: Option<TurnEndReason> = None;
    let mut selected = 0_u64;
    for event in events.iter().filter(|event| event.seq.get() >= first_seq) {
        selected += 1;
        if matches!(&event.data, fr_wire::event::SessionEventData::TurnStart(_)) {
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        if let fr_wire::event::SessionEventData::AssistantMessage(message) = &event.data
            && let fr_wire::Message::Known(message) = &message.message
            && let fr_wire::KnownMessage::Assistant { content, .. } = message.as_ref()
        {
            let joined = content
                .iter()
                .filter_map(|block| match block {
                    fr_wire::ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                        text, ..
                    }) => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>();
            if !joined.is_empty() {
                text = joined;
            }
        }
        if let fr_wire::event::SessionEventData::TurnEnd(turn_end) = &event.data {
            reason = Some(turn_end.reason.clone());
        }
    }
    // The dsh reader walks `firstSeq..length` by offset and throws on a
    // hole; the equivalent integrity check over the seq-filtered slice.
    let expected = total.saturating_sub(first_seq);
    if selected != expected {
        return Err(format!(
            "headless summary cannot read the run slice: {selected} events read below captured length {total} from {first_seq}"
        ));
    }
    Ok(RunOutcome { text, reason })
}
