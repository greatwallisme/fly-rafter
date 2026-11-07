// Rust guideline compliant 2026-11-07
//! The combined outer-output ledger (dsh `output-ledger.ts` 1:1).
//!
//! One run's logs, completion value and failure diagnostic share a single
//! byte cap, and overflow is an explicit failure rather than an in-band
//! substitution.
//!
//! The ledger counts the JSON serialization of the outer result: the
//! log array syntax and string escaping are part of the budget (the
//! empty logs array already costs two bytes, and every separator
//! between entries costs one). Callers measure candidate completion
//! values and failure messages with the same accounting before handing
//! them in; the ledger owns the admission decision and the fixed
//! overflow diagnostic.

use crate::json_text::{json_string_bytes_up_to, truncate_json_string_bytes};

/// One settled run's outcome vocabulary (dsh `PtcRunFailure.kind`,
/// restricted here to the ledger-reachable classes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerFailureKind {
    /// The program threw or failed to parse/transform.
    Exception,
    /// The completion value was not lossless JSON.
    InvalidOutput,
    /// The serialized outer payload exceeded the configured cap.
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
    /// The retained log entries (a fitting prefix on overflow).
    pub logs: Vec<String>,
    /// The program's completion value measure, when one crossed.
    pub value_bytes: Option<u64>,
    /// Present exactly when the run failed.
    pub error: Option<LedgerFailure>,
}

/// One run's combined outer-output ledger; binding values never enter
/// it (dsh `OutputLedger`, output-ledger.ts lines 12-66).
#[derive(Debug)]
pub struct OutputLedger {
    max_bytes: u64,
    overflow_message: Option<String>,
    bytes: u64,
    entries: u64,
}

impl OutputLedger {
    /// Opens one ledger under the combined cap (dsh constructor;
    /// `overflow_message` overrides the fixed diagnostic, the
    /// persistent-REPL "retained variables were cleared" judgment).
    #[must_use]
    pub const fn new(max_bytes: u64, overflow_message: Option<String>) -> Self {
        Self {
            max_bytes,
            overflow_message,
            // JSON serialization of the empty logs array: []
            bytes: 2,
            entries: 0,
        }
    }

    /// Admits one exact log entry, or reports that the hard cap was
    /// crossed (dsh `admit`, output-ledger.ts lines 24-32).
    #[must_use]
    pub fn admit(&mut self, text: &str, sink: &mut Vec<String>) -> bool {
        let separator_bytes = u64::from(self.entries > 0);
        let budget = self.max_bytes.saturating_sub(self.bytes + separator_bytes);
        let Some(string_bytes) = json_string_bytes_up_to(text, budget) else {
            return false;
        };
        self.bytes += string_bytes + separator_bytes;
        self.entries += 1;
        sink.push(text.to_owned());
        true
    }

    /// The bytes charged so far (the two-byte empty-array floor plus
    /// every admitted entry with its separator).
    #[must_use]
    pub const fn charged_bytes(&self) -> u64 {
        self.bytes
    }

    /// Finalizes a successful absent-or-measured completion against the
    /// combined cap (dsh `success`, output-ledger.ts lines 35-39).
    /// `value_bytes` is the caller's measure of the completion value;
    /// `None` means the program produced no value.
    #[must_use]
    pub fn success(&self, logs: Vec<String>, value_bytes: Option<u64>) -> LedgerOutcome {
        if let Some(measure) = value_bytes
            && self.max_bytes.saturating_sub(self.bytes) < measure
        {
            return self.limit(&logs);
        }
        LedgerOutcome {
            logs,
            value_bytes,
            error: None,
        }
    }

    /// Finalizes a failure diagnostic, with output-limit taking
    /// precedence when the combined bytes exceed the cap (dsh
    /// `failure`, output-ledger.ts lines 42-46).
    #[must_use]
    pub fn failure(&self, logs: Vec<String>, error: LedgerFailure) -> LedgerOutcome {
        let budget = self.max_bytes.saturating_sub(self.bytes);
        if json_string_bytes_up_to(&error.message, budget).is_none() {
            return self.limit(&logs);
        }
        LedgerOutcome {
            logs,
            value_bytes: None,
            error: Some(error),
        }
    }

    /// Builds the explicit output-limit failure while retaining a
    /// fitting prefix of the final log (dsh `limit`, output-ledger.ts
    /// lines 49-66).
    #[must_use]
    pub fn limit(&self, logs: &[String]) -> LedgerOutcome {
        let full_message = self
            .overflow_message
            .clone()
            .unwrap_or_else(|| format!("outer output exceeded {} bytes", self.max_bytes));
        // The fixed diagnostic is ASCII, so every character is one byte
        // plus the quotes (the dsh `messageBytes` accounting).
        let message_bytes = u64::try_from(full_message.len()).unwrap_or(u64::MAX) + 2;
        let retained_budget = self.max_bytes.saturating_sub(message_bytes);
        let mut retained: Vec<String> = Vec::new();
        // The empty retained log array costs the same two-byte floor.
        let mut retained_bytes = 2_u64;
        for text in logs {
            let separator_bytes = u64::from(!retained.is_empty());
            let available = retained_budget.saturating_sub(retained_bytes + separator_bytes);
            if let Some(string_bytes) = json_string_bytes_up_to(text, available) {
                retained.push(text.clone());
                retained_bytes += string_bytes + separator_bytes;
                continue;
            }
            let prefix = truncate_json_string_bytes(text, available);
            // `truncate_json_string_bytes` guarantees the prefix fits
            // the same budget; the measure is a defense-in-depth check
            // rather than a reachable rejection, so a `None` skips the
            // push instead of panicking.
            if !prefix.is_empty()
                && let Some(prefix_bytes) = json_string_bytes_up_to(&prefix, available)
            {
                retained.push(prefix);
                retained_bytes += prefix_bytes + separator_bytes;
            }
            break;
        }
        let available_message_bytes = self.max_bytes.saturating_sub(retained_bytes);
        let message = truncate_json_string_bytes(&full_message, available_message_bytes);
        LedgerOutcome {
            logs: retained,
            value_bytes: None,
            error: Some(LedgerFailure {
                kind: LedgerFailureKind::OutputLimit,
                message,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admits_within_budget() {
        let mut ledger = OutputLedger::new(64, None);
        let mut logs = Vec::new();
        // "[]" (2) + "alpha" (7) + separator (1) + "beta" (6) = 16.
        assert!(ledger.admit("alpha", &mut logs));
        assert!(ledger.admit("beta", &mut logs));
        assert_eq!(logs, vec!["alpha", "beta"]);
        assert_eq!(ledger.charged_bytes(), 2 + 7 + 1 + 6);
    }

    #[test]
    fn ledger_overflow_is_output_limit() {
        // Cap 40: the fixed diagnostic costs 32 bytes, leaving an 8-byte
        // log budget; the 10-byte entry is truncated to a 6-byte prefix
        // and the diagnostic then fits exactly.
        let mut ledger = OutputLedger::new(40, None);
        let mut logs = Vec::new();
        assert!(ledger.admit("aaaaaaaa", &mut logs));
        let outcome = ledger.limit(&logs);
        let error = outcome.error.expect("limit outcome");
        assert_eq!(error.kind, LedgerFailureKind::OutputLimit);
        assert_eq!(outcome.logs, vec!["aaaa".to_owned()]);
        assert_eq!(error.message, "outer output exceeded 40 bytes");
        // Retained array (8) plus the quoted diagnostic (32) is the cap.
        let retained_bytes = 2 + 6;
        let diagnostic_bytes = error.message.len() + 2;
        assert_eq!(retained_bytes + diagnostic_bytes, 40);
    }

    #[test]
    fn failure_over_budget_becomes_limit() {
        let ledger = OutputLedger::new(30, None);
        let long = "x".repeat(64);
        let outcome = ledger.failure(
            Vec::new(),
            LedgerFailure {
                kind: LedgerFailureKind::Exception,
                message: long,
            },
        );
        assert_eq!(
            outcome.error.map(|error| error.kind),
            Some(LedgerFailureKind::OutputLimit)
        );
    }

    #[test]
    fn success_value_over_budget_becomes_limit() {
        let mut ledger = OutputLedger::new(24, None);
        let mut logs = Vec::new();
        assert!(ledger.admit("aaaa", &mut logs));
        let outcome = ledger.success(logs, Some(32));
        assert_eq!(
            outcome.error.map(|error| error.kind),
            Some(LedgerFailureKind::OutputLimit)
        );
    }

    #[test]
    fn overflow_message_override_is_honored() {
        let full = "retained variables were cleared; outer output exceeded 48 bytes";
        let ledger = OutputLedger::new(80, Some(full.to_owned()));
        let outcome = ledger.limit(&["some log entry".to_owned()]);
        let error = outcome.error.expect("limit outcome");
        assert_eq!(error.kind, LedgerFailureKind::OutputLimit);
        // The 65-byte override diagnostic leaves a 15-byte log
        // budget, so the 16-byte entry truncates to an 11-character
        // prefix; the override text itself then fits exactly.
        assert_eq!(outcome.logs, vec!["some log en".to_owned()]);
        assert_eq!(error.message, full);
        let envelope = 2 + (outcome.logs[0].len() + 2) + (error.message.len() + 2);
        assert_eq!(envelope, 80, "envelope uses the whole cap");
    }
}
