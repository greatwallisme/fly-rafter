// Rust guideline compliant 2026-12-30
//! The combined outer-output ledger (dsh `output-ledger.ts` 1:1).
//!
//! One run's ordered text and image output shares a single byte cap with
//! the completion value or failure diagnostic. Overflow truncates the
//! output prefix and marks `outputTruncated`; execution continues.

use serde_json::{Value, json};

use crate::json_text::{
    json_string_bytes_up_to, json_value_bytes_up_to, truncate_json_string_bytes,
};

/// One ordered program output entry (dsh `PtcOutput`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputEntry {
    /// Captured text (concatenate adjacent entries without separators).
    Text(String),
    /// An inspected image attachment reference.
    Image(Value),
}

impl OutputEntry {
    /// The wire JSON spelling (`{type:'text',text}` / `{type:'image',attachment}`).
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self {
            Self::Text(text) => json!({ "type": "text", "text": text }),
            Self::Image(attachment) => json!({ "type": "image", "attachment": attachment }),
        }
    }
}

/// One settled run's outcome vocabulary (dsh `PtcRunFailure.kind`,
/// restricted here to the ledger-reachable classes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerFailureKind {
    /// The program threw or failed to parse/transform.
    Exception,
    /// The completion value was not lossless JSON.
    InvalidOutput,
    /// The completion value exceeded the configured cap.
    OutputLimit,
    /// The program sent invalid or over-budget control traffic.
    Protocol,
    /// Required confinement could not be established.
    SandboxUnavailable,
    /// The execution substrate died without settling.
    WorkerExit,
    /// The wall-clock budget expired.
    Timeout,
    /// The caller cancelled the run.
    Abort,
}

impl LedgerFailureKind {
    /// The wire spelling (the dsh kebab-case failure kind).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Exception => "exception",
            Self::InvalidOutput => "invalid-output",
            Self::OutputLimit => "output-limit",
            Self::Protocol => "protocol",
            Self::SandboxUnavailable => "sandbox-unavailable",
            Self::WorkerExit => "worker-exit",
            Self::Timeout => "timeout",
            Self::Abort => "abort",
        }
    }
}

/// Why one run failed, as the ledger settles it (dsh `PtcRunFailure`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerFailure {
    /// The failure class.
    pub kind: LedgerFailureKind,
    /// Human-readable detail, suitable for feeding back to a model.
    pub message: String,
}

/// The outcome of one settled run (dsh `PtcRunResult` minus the
/// sandbox facts, which the runtime adds around the ledger output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerOutcome {
    /// The retained ordered output (a fitting prefix on overflow).
    pub output: Vec<OutputEntry>,
    /// Whether output or the terminal diagnostic was truncated.
    pub output_truncated: bool,
    /// The program's completion value measure, when one crossed.
    pub value_bytes: Option<u64>,
    /// Present exactly when the run failed.
    pub error: Option<LedgerFailure>,
}

/// One run's combined outer-output ledger; binding values never enter
/// it (dsh `OutputLedger`).
#[derive(Debug)]
pub struct OutputLedger {
    max_bytes: u64,
    bytes: u64,
    entries: u64,
    truncated: bool,
}

impl OutputLedger {
    /// Opens one ledger under the combined cap.
    #[must_use]
    pub const fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            // JSON serialization of the empty output array: []
            bytes: 2,
            entries: 0,
            truncated: false,
        }
    }

    /// Whether the ledger has overflowed and now drops further output.
    #[must_use]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Marks the ledger truncated (the host's `outputLimit` notification or
    /// a `discardOutput` request).
    pub const fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    /// Admits one ordered output entry, or truncates it against the cap.
    #[must_use]
    pub fn admit(&mut self, entry: &OutputEntry, sink: &mut Vec<OutputEntry>) -> bool {
        if self.truncated {
            return false;
        }
        let separator_bytes = u64::from(self.entries > 0);
        let available = self.max_bytes.saturating_sub(self.bytes + separator_bytes);
        let bytes = match entry {
            OutputEntry::Text(text) => json_string_bytes_up_to(text, available),
            OutputEntry::Image(_attachment) => json_value_bytes_up_to(&entry.to_json(), available),
        };
        let Some(bytes) = bytes else {
            self.truncated = true;
            if let OutputEntry::Text(text) = entry {
                let prefix = truncate_json_string_bytes(text, available);
                if !prefix.is_empty()
                    && let Some(prefix_bytes) = json_string_bytes_up_to(&prefix, available)
                {
                    self.bytes += prefix_bytes + separator_bytes;
                    self.entries += 1;
                    sink.push(OutputEntry::Text(prefix));
                }
            }
            return false;
        };
        self.bytes += bytes + separator_bytes;
        self.entries += 1;
        sink.push(entry.clone());
        true
    }

    /// Convenience for one text chunk.
    #[must_use]
    pub fn admit_text(&mut self, text: &str, sink: &mut Vec<OutputEntry>) -> bool {
        self.admit(&OutputEntry::Text(text.to_owned()), sink)
    }

    /// The bytes charged so far (the two-byte empty-array floor plus
    /// every admitted entry with its separator).
    #[must_use]
    pub const fn charged_bytes(&self) -> u64 {
        self.bytes
    }

    /// Finalizes a successful absent-or-measured completion against the
    /// combined cap (dsh `success`). Completion takes priority over output.
    #[must_use]
    pub fn success(&self, output: &[OutputEntry], value_bytes: Option<u64>) -> LedgerOutcome {
        if let Some(measure) = value_bytes
            && measure > self.max_bytes.saturating_sub(2)
        {
            return self.failure(
                output,
                LedgerFailure {
                    kind: LedgerFailureKind::OutputLimit,
                    message: format!("completion value exceeded {} bytes", self.max_bytes),
                },
            );
        }
        self.retain(output, value_bytes.unwrap_or(0))
    }

    /// Finalizes a failure diagnostic, truncating it while preserving its
    /// kind and keeping an ordered output prefix.
    #[must_use]
    pub fn failure(&self, output: &[OutputEntry], mut error: LedgerFailure) -> LedgerOutcome {
        let budget = self.max_bytes.saturating_sub(2);
        let message = truncate_json_string_bytes(&error.message, budget);
        let message_truncated = message != error.message;
        error.message = message;
        let message_bytes = json_string_bytes_up_to(&error.message, budget).unwrap_or(0);
        let mut outcome = self.retain(output, message_bytes);
        outcome.output_truncated |= message_truncated;
        outcome.error = Some(error);
        outcome
    }

    /// Keep an ordered output prefix after reserving bytes for the terminal
    /// completion or diagnostic.
    fn retain(&self, output: &[OutputEntry], terminal_bytes: u64) -> LedgerOutcome {
        let mut truncated = self.truncated || terminal_bytes >= self.max_bytes;
        let retained = if terminal_bytes >= self.max_bytes {
            Vec::new()
        } else {
            let mut ledger = Self::new(self.max_bytes - terminal_bytes);
            let mut kept = Vec::new();
            for entry in output {
                if !ledger.admit(entry, &mut kept) {
                    break;
                }
            }
            truncated |= ledger.truncated;
            kept
        };
        LedgerOutcome {
            output: retained,
            output_truncated: truncated,
            value_bytes: None,
            error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(outcome: &LedgerOutcome) -> Vec<String> {
        outcome
            .output
            .iter()
            .filter_map(|entry| match entry {
                OutputEntry::Text(text) => Some(text.clone()),
                OutputEntry::Image(_) => None,
            })
            .collect()
    }

    #[test]
    fn admits_within_budget() {
        let mut ledger = OutputLedger::new(64);
        let mut output = Vec::new();
        assert!(ledger.admit_text("alpha", &mut output));
        assert!(ledger.admit_text("beta", &mut output));
        assert_eq!(
            texts(&LedgerOutcome {
                output,
                output_truncated: false,
                value_bytes: None,
                error: None,
            }),
            vec!["alpha", "beta"]
        );
        assert_eq!(ledger.charged_bytes(), 2 + 7 + 1 + 6);
    }

    #[test]
    fn overflow_truncates_the_prefix_and_marks_truncated() {
        let mut ledger = OutputLedger::new(20);
        let mut output = Vec::new();
        assert!(ledger.admit_text("aaaa", &mut output));
        assert!(!ledger.admit_text("bbbbbbbbbbbb", &mut output));
        assert!(ledger.is_truncated());
        assert!(!ledger.admit_text("later", &mut output));
        let outcome = ledger.success(&output, None);
        assert!(outcome.output_truncated);
        assert!(outcome.error.is_none());
        assert_eq!(texts(&outcome), vec!["aaaa", "bbbbbbbbb"]);
    }

    #[test]
    fn completion_priority_reserves_terminal_bytes() {
        let mut ledger = OutputLedger::new(24);
        let mut output = Vec::new();
        assert!(ledger.admit_text("aaaa", &mut output));
        let outcome = ledger.success(&output, Some(17));
        assert!(outcome.output_truncated);
        assert!(outcome.error.is_none());
    }

    #[test]
    fn oversized_completion_is_output_limit() {
        let ledger = OutputLedger::new(10);
        let outcome = ledger.success(&[], Some(32));
        let error = outcome.error.expect("limit outcome");
        assert_eq!(error.kind, LedgerFailureKind::OutputLimit);
        assert!(outcome.output_truncated);
    }

    #[test]
    fn failure_truncates_the_diagnostic_preserving_kind() {
        let ledger = OutputLedger::new(20);
        let outcome = ledger.failure(
            &[],
            LedgerFailure {
                kind: LedgerFailureKind::Exception,
                message: "x".repeat(64),
            },
        );
        let error = outcome.error.expect("failure");
        assert_eq!(error.kind, LedgerFailureKind::Exception);
        assert!(outcome.output_truncated);
        assert!(error.message.len() < 64);
    }
}
