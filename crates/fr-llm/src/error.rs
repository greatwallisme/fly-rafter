//! Provider-neutral error taxonomy (dsh `dsh-llm/error.ts` + `index.ts`
//! `LlmError` construction validation verbatim).

use fr_wire::Failure;
use regex::Regex;
use std::sync::OnceLock;

/// Canonical code for a model request rejected because its context window
/// was exceeded.
///
/// (dsh `CONTEXT_WINDOW_EXCEEDED_CODE`.)
pub const CONTEXT_WINDOW_EXCEEDED_CODE: &str = "CONTEXT_WINDOW_EXCEEDED";

/// Canonical code for an exhausted account quota or balance.
///
/// (dsh `QUOTA_EXCEEDED_CODE`.)
pub const QUOTA_EXCEEDED_CODE: &str = "QUOTA";

/// Account-token quota replenishable through the first-party billing page.
pub const ACCOUNT_QUOTA_EXCEEDED_CODE: &str = "ACCOUNT_QUOTA";

/// Canonical code for a response that completed normally but carried no
/// content blocks at all.
///
/// Retry policy treats it as safe to repeat.
pub const EMPTY_RESPONSE_CODE: &str = "EMPTY_RESPONSE";

/// Canonical code for a credential that was supplied but cannot be used
/// (malformed rather than absent).
///
/// Deliberately outside the default retryable set: a malformed credential
/// fails identically on every attempt.
pub const INVALID_CREDENTIAL_CODE: &str = "INVALID_CREDENTIAL";

/// Canonical code for a request an image-capable route cannot send until
/// more of its images are offloaded.
///
/// The failure's `offload_images` names how many more of the oldest
/// retained occurrences must be offloaded.
pub const IMAGE_OFFLOAD_REQUIRED_CODE: &str = "IMAGE_OFFLOAD_REQUIRED";

/// Canonical code for an authentication failure (401/403 or provider
/// authentication wording).
pub const AUTH_CODE: &str = "AUTH";

/// Canonical code for a request-rate limit (429 or provider rate-limit
/// wording).
pub const RATE_LIMIT_CODE: &str = "RATE_LIMIT";

/// Canonical code for a provider-side server failure (5xx or provider
/// `api_error`/`overloaded` wording).
pub const SERVER_CODE: &str = "SERVER";

/// Canonical code for a stream that exceeded its idle deadline.
pub const TIMEOUT_CODE: &str = "TIMEOUT";

/// Canonical code for a transport-level failure (connection dropped,
/// socket error, truncated stream).
pub const TRANSPORT_CODE: &str = "TRANSPORT";

/// Canonical code for a request the caller cancelled before settlement
/// (dsh `ABORTED`).
pub const ABORTED_CODE: &str = "ABORTED";

/// Canonical code for reusing a prepared call twice or dispatching it with a
/// config that drifted from preparation.
pub const INVALID_PREPARED_CALL_CODE: &str = "INVALID_PREPARED_CALL";

/// Canonical code for a provider route whose credential reference resolves
/// to nothing (dsh `MISSING_CREDENTIAL`).
pub const MISSING_CREDENTIAL_CODE: &str = "MISSING_CREDENTIAL";

/// Canonical code for completed model-generated tool arguments that are not
/// one JSON object (dsh `INVALID_TOOL_ARGUMENTS`). A new request samples
/// fresh output, so the default retry policy retries it.
pub const INVALID_TOOL_ARGUMENTS_CODE: &str = "INVALID_TOOL_ARGUMENTS";

/// Every failure code the built-in providers and the LLM runtime raise.
///
/// (dsh `LLM_FAILURE_CODES`). `LlmError::try_new` accepts only these or an
/// unclassified provider HTTP status (`HTTP_<number>`); a failure from
/// another provider, whose code may be any string, is re-raised through
/// [`LlmError::from_failure`].
pub const LLM_FAILURE_CODES: [&str; 54] = [
    "ABORTED",
    "ACCOUNT_QUOTA",
    "ACCOUNT_SIGN_IN_REQUIRED",
    "ACCOUNT_TOKEN_INVALID",
    "AUTH",
    "CLIENT_UPGRADE_REQUIRED",
    "CONTENT_REFUSED",
    "CONTEXT_WINDOW_EXCEEDED",
    "DISCOVERY_FAILED",
    "DISCOVERY_UNSUPPORTED",
    "DUPLICATE_ADAPTER",
    "DUPLICATE_DIRECTORY",
    "DUPLICATE_DISCOVERY",
    "EMPTY_RESPONSE",
    "FILES_API",
    "IMAGE_OFFLOAD_REQUIRED",
    "INVALID_ADAPTER",
    "INVALID_CATALOG",
    "INVALID_CONFIG",
    "INVALID_CREDENTIAL",
    "INVALID_DIRECTORY",
    "INVALID_DISCOVERY",
    "INVALID_MODEL_CONTEXT",
    "INVALID_MODEL_INFO",
    "INVALID_MODEL_MAX_TOKENS",
    "INVALID_MODEL_REASONING",
    "INVALID_PREPARED_CALL",
    "INVALID_REPLAY_STATE",
    "INVALID_REQUEST",
    "INVALID_RESPONSE",
    "INVALID_TOOL_ARGUMENTS",
    "MALFORMED_RESPONSE",
    "MISSING_CREDENTIAL",
    "MODEL_SWITCH_COMPACTION_FAILED",
    "MODEL_UNSUPPORTED",
    "NO_ADAPTER",
    "NO_CREDENTIAL_STORE",
    "NO_DISCOVERY",
    "PI_AI_ERROR",
    "QUOTA",
    "RATE_LIMIT",
    "REGISTRATION_DISPOSED",
    "REQUEST_EXTENSION",
    "REQUEST_HEADERS",
    "SERVER",
    "STREAM_CLOSED",
    "TIMEOUT",
    "TRANSPORT",
    "UNKNOWN",
    "UNKNOWN_MODEL",
    "UNSTORABLE_PROVIDER_ID",
    "UNSUPPORTED_CONTENT",
    "UNSUPPORTED_OPTION",
    "UNSUPPORTED_REASONING_EFFORT",
];

/// Whether `code` is one of the built-in failure codes or an unclassified
/// provider HTTP status (`HTTP_<number>`).
#[must_use]
pub fn is_builtin_failure_code(code: &str) -> bool {
    if let Some(status) = code.strip_prefix("HTTP_") {
        return !status.is_empty() && status.bytes().all(|byte| byte.is_ascii_digit());
    }
    LLM_FAILURE_CODES.contains(&code)
}

/// Builds the `INVALID_TOOL_ARGUMENTS` failure for a completed tool call
/// whose argument problem text is `problem` (dsh `Tool call "<name>": <problem>`).
#[must_use]
pub fn invalid_tool_arguments_problem(name: &str, problem: &str) -> LlmError {
    LlmError::from_static(
        &format!("Tool call \"{name}\": {problem}"),
        INVALID_TOOL_ARGUMENTS_CODE,
    )
}

/// Builds the `INVALID_TOOL_ARGUMENTS` failure for completed tool arguments
/// that are not one JSON object (dsh `checkToolArguments`). Returns `None`
/// when the arguments are a valid object.
#[must_use]
pub fn invalid_tool_arguments(name: &str, arguments: &str) -> Option<LlmError> {
    let problem = match serde_json::from_str::<serde_json::Value>(arguments) {
        Ok(serde_json::Value::Object(_)) => return None,
        Ok(_) => "Tool arguments must be a JSON object".to_owned(),
        Err(error) if error.is_eof() => "Unexpected end of JSON input".to_owned(),
        Err(error) => format!("Invalid JSON: {error}"),
    };
    Some(invalid_tool_arguments_problem(
        name,
        &format!("{problem}\n\nReceived arguments:\n{arguments}"),
    ))
}

/// Codes the default (`normal`) retry policy retries (dsh
/// `DEFAULT_RETRYABLE_CODES` in `retry-policy.ts`).
pub const DEFAULT_RETRYABLE_CODES: [&str; 6] = [
    EMPTY_RESPONSE_CODE,
    INVALID_TOOL_ARGUMENTS_CODE,
    RATE_LIMIT_CODE,
    SERVER_CODE,
    TIMEOUT_CODE,
    TRANSPORT_CODE,
];

/// Structured context-overflow wording (dsh `STRUCTURED_CONTEXT_OVERFLOW`).
const fn structured_context_overflow() -> &'static str {
    "(?i)(?:^|[^a-z0-9])context[\\s_-](?:length|window)[\\s_-](?:exceed(?:ed|s)?|overflow(?:ed)?|limit[\\s_-]exceeded)(?:$|[^a-z0-9])"
}

/// "Maximum/max context length/window" wording.
const fn max_context_wording() -> &'static str {
    "(?i)(?-u:\\b)(?:maximum|max)(?:\\s+(?:allowed|supported))?\\s+context\\s+(?:length|window)(?-u:\\b)"
}

/// Request-size wording tying "too large" to model context (dsh
/// `TOO_LARGE_FOR_CONTEXT`).
const fn too_large_for_context() -> &'static str {
    "(?i)(?-u:\\b)(?:request|prompt|input|messages?)\\s+(?:is\\s+|are\\s+)?too\\s+(?:large|long)\\s+for\\s+(?:(?:this|the)\\s+)?(?:model(?:'s)?\\s+)?context(?:\\s+window)?(?-u:\\b)"
}

/// "Too long/large for this/the model" wording.
const fn too_long_for_model() -> &'static str {
    "(?i)(?-u:\\b)(?:input|prompt|request)\\s+(?:is\\s+)?too\\s+(?:long|large)\\s+for\\s+(?:this|the)\\s+model(?-u:\\b)"
}

/// "Exceeds" wording safe only when its object is the model context (dsh
/// `EXCEEDS_MODEL_CONTEXT`).
const fn exceeds_model_context() -> &'static str {
    "(?i)(?-u:\\b)(?:input|prompt|request|messages?)(?-u:\\b).{0,40}(?-u:\\b)(?:exceed(?:s|ed)?|overflows?|is\\s+larger\\s+than)(?-u:\\b).{0,40}(?-u:\\b)(?:the\\s+)?(?:model(?:'s)?\\s+)?context(?:\\s+(?:length|window))?(?-u:\\b)"
}

/// The five context-overflow patterns, compiled once.
fn context_patterns() -> &'static [Regex; 5] {
    static PATTERNS: OnceLock<[Regex; 5]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            Regex::new(structured_context_overflow()).expect("static pattern"),
            Regex::new(max_context_wording()).expect("static pattern"),
            Regex::new(too_large_for_context()).expect("static pattern"),
            Regex::new(too_long_for_model()).expect("static pattern"),
            Regex::new(exceeds_model_context()).expect("static pattern"),
        ]
    })
}

/// Recognize the context-overflow wording used by OpenAI-compatible
/// providers and library adapters.
///
/// Adapters pass all available provider code, type, and message text so both
/// thrown and in-band delivery styles share one classifier (dsh
/// `isContextWindowExceededError`).
#[must_use]
pub fn is_context_window_exceeded_error(detail: &str) -> bool {
    context_patterns()
        .iter()
        .any(|pattern| pattern.is_match(detail))
}

/// The five terminal-quota patterns, compiled once (dsh
/// `isQuotaExceededError`).
fn quota_patterns() -> &'static [Regex; 5] {
    static PATTERNS: OnceLock<[Regex; 5]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            Regex::new("(?i)(?-u:\\b)insufficient[\\s_-]+(?:quota|balance|credits?)(?-u:\\b)").expect("static pattern"),
            Regex::new("(?i)(?-u:\\b)(?:quota|usage[\\s_-]+limit)[\\s_-]+(?:exceeded|exhausted|reached)(?-u:\\b)").expect("static pattern"),
            Regex::new("(?i)(?-u:\\b)exceed(?:ed|s)?[\\s_-]+(?:(?:your|the)[\\s_-]+)?(?:current[\\s_-]+)?quota(?-u:\\b)").expect("static pattern"),
            Regex::new("(?i)(?-u:\\b)(?:balance|credits?)[\\s_-]+(?:exhausted|depleted)(?-u:\\b)").expect("static pattern"),
            Regex::new("(?i)(?-u:\\b)out[\\s_-]+of[\\s_-]+(?:credits?|budget)(?-u:\\b)").expect("static pattern"),
        ]
    })
}

/// Recognize provider wording that identifies an exhausted account quota
/// rather than a transient request-rate limit: terminal quota, balance,
/// credit, budget, or usage-limit wording only.
#[must_use]
pub fn is_quota_exceeded_error(detail: &str) -> bool {
    quota_patterns()
        .iter()
        .any(|pattern| pattern.is_match(detail))
}

/// Why [`LlmError::try_new`] rejected an input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstructionRejection {
    /// The human-readable summary was empty.
    EmptyMessage,
    /// The machine-routing code was empty.
    EmptyCode,
    /// The machine-routing code is not a built-in failure code
    /// (dsh `new LlmError` takes only `BuiltinLlmFailureCode`).
    NonBuiltinCode(String),
    /// The HTTP status was outside `100..=599`.
    StatusOutOfRange(i64),
    /// The provider retry hint was zero or negative.
    NonPositiveRetryAfter,
    /// The provider request id was empty.
    EmptyRequestId,
    /// The provider trace id was empty.
    EmptyTraceId,
}

impl std::fmt::Display for ConstructionRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyMessage => write!(f, "LlmError message must be a non-empty string"),
            Self::EmptyCode => write!(f, "LlmError code must be a non-empty string"),
            Self::NonBuiltinCode(code) => {
                write!(f, "LlmError code {code:?} is not a built-in failure code")
            }
            Self::StatusOutOfRange(status) => {
                write!(
                    f,
                    "LlmError status must be an integer from 100 through 599, got {status}"
                )
            }
            Self::NonPositiveRetryAfter => {
                write!(
                    f,
                    "LlmError providerRetryAfterMs must be a positive finite number"
                )
            }
            Self::EmptyRequestId => write!(f, "LlmError requestId must be a non-empty string"),
            Self::EmptyTraceId => write!(f, "LlmError traceId must be a non-empty string"),
        }
    }
}

impl std::error::Error for ConstructionRejection {}

/// A provider-neutral model-request failure with a stable machine-routable
/// code (dsh `LlmError`): route on `code`, never by parsing the message.
///
/// Construction validates exactly the five facts dsh validates (dsh
/// `index.ts:96-131`).
///
/// `offload_images` pairing with [`IMAGE_OFFLOAD_REQUIRED_CODE`] is a
/// type-documentation constraint, and its positive-integer check belongs to
/// the adapter-failure snapshot path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmError {
    /// The boxed failure facts: the wire struct carries two optional
    /// provider identifiers (dsh `2026-12-21-response-identifiers`), and the
    /// error that travels through every `Result<_, LlmError>` stays small.
    failure: Box<Failure>,
}

impl LlmError {
    /// Build a validated failure.
    ///
    /// # Errors
    /// [`ConstructionRejection`] when the message or code is empty, the
    /// status is outside `100..=599`, the retry hint is not positive, or the
    /// request id is empty.
    pub fn try_new(
        message: &str,
        code: &str,
        status: Option<u16>,
        provider_retry_after_ms: Option<u64>,
        request_id: Option<&str>,
        offload_images: Option<u64>,
    ) -> Result<Self, ConstructionRejection> {
        if message.is_empty() {
            return Err(ConstructionRejection::EmptyMessage);
        }
        if code.is_empty() {
            return Err(ConstructionRejection::EmptyCode);
        }
        if !is_builtin_failure_code(code) {
            return Err(ConstructionRejection::NonBuiltinCode(code.to_owned()));
        }
        Self::build(
            message,
            code,
            status,
            provider_retry_after_ms,
            request_id,
            None,
            offload_images,
        )
    }

    /// Builds a failure for a static built-in code and message without
    /// runtime validation; callers pass non-empty literals or validated facts.
    #[must_use]
    pub fn from_static(message: &str, code: &str) -> Self {
        Self {
            failure: Box::new(Failure {
                message: message.to_owned(),
                code: code.to_owned(),
                status: None,
                provider_retry_after_ms: None,
                request_id: None,
                trace_id: None,
                offload_images: None,
            }),
        }
    }

    /// Re-raises an observed failure with its own code, which any provider
    /// may have chosen (dsh `LlmError.fromFailure`). The field invariants are
    /// validated; the code is not restricted to the built-in set.
    ///
    /// # Errors
    ///
    /// [`ConstructionRejection`] when a field violates the constructor
    /// invariants (empty message or code, status out of range, zero retry
    /// hint, empty provider identifiers).
    pub fn from_failure(failure: &Failure) -> Result<Self, ConstructionRejection> {
        Self::build(
            &failure.message,
            &failure.code,
            failure.status,
            failure.provider_retry_after_ms,
            failure
                .request_id
                .as_ref()
                .map(fr_wire::ProviderRequestId::as_str),
            failure
                .trace_id
                .as_ref()
                .map(fr_wire::ProviderTraceId::as_str),
            failure.offload_images,
        )
    }

    fn build(
        message: &str,
        code: &str,
        status: Option<u16>,
        provider_retry_after_ms: Option<u64>,
        request_id: Option<&str>,
        trace_id: Option<&str>,
        offload_images: Option<u64>,
    ) -> Result<Self, ConstructionRejection> {
        if message.is_empty() {
            return Err(ConstructionRejection::EmptyMessage);
        }
        if code.is_empty() {
            return Err(ConstructionRejection::EmptyCode);
        }
        if let Some(status) = status {
            let wide = i64::from(status);
            if !(100..=599).contains(&wide) {
                return Err(ConstructionRejection::StatusOutOfRange(wide));
            }
        }
        // `provider_retry_after_ms` is `u64`: negative and non-finite values
        // are unrepresentable at the type level, mirroring dsh's positive
        // finite validation.
        if provider_retry_after_ms == Some(0) {
            return Err(ConstructionRejection::NonPositiveRetryAfter);
        }
        if request_id.is_some_and(str::is_empty) {
            return Err(ConstructionRejection::EmptyRequestId);
        }
        if trace_id.is_some_and(str::is_empty) {
            return Err(ConstructionRejection::EmptyTraceId);
        }
        Ok(Self {
            failure: Box::new(Failure {
                message: message.to_owned(),
                code: code.to_owned(),
                status,
                provider_retry_after_ms,
                request_id: request_id.map(fr_wire::ProviderRequestId::new),
                offload_images,
                trace_id: trace_id.map(fr_wire::ProviderTraceId::new),
            }),
        })
    }

    /// The serializable failure facts.
    #[must_use]
    pub fn failure(&self) -> &Failure {
        &self.failure
    }

    /// Attach the provider trace identifier (dsh `2026-12-21-response-identifiers`:
    /// `traceId` beside `requestId` on `LlmError`; either may appear without
    /// the other). Like `requestId`, a present value must be non-empty.
    ///
    /// # Errors
    ///
    /// [`ConstructionRejection::EmptyTraceId`] for an empty value.
    pub fn with_trace_id(mut self, trace_id: Option<&str>) -> Result<Self, ConstructionRejection> {
        if trace_id.is_some_and(str::is_empty) {
            return Err(ConstructionRejection::EmptyTraceId);
        }
        self.failure.trace_id = trace_id.map(fr_wire::ProviderTraceId::new);
        Ok(self)
    }

    /// The stable machine-routable code.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.failure.code
    }

    /// The human-readable failure summary.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.failure.message
    }
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.failure.message)
    }
}

impl std::error::Error for LlmError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llm_error_construction_validates_fields() {
        // Empty message / empty code.
        assert!(matches!(
            LlmError::try_new("", "AUTH", None, None, None, None),
            Err(ConstructionRejection::EmptyMessage)
        ));
        assert!(matches!(
            LlmError::try_new("m", "", None, None, None, None),
            Err(ConstructionRejection::EmptyCode)
        ));
        // Status bounds.
        assert!(matches!(
            LlmError::try_new("m", "AUTH", Some(99), None, None, None),
            Err(ConstructionRejection::StatusOutOfRange(99))
        ));
        assert!(matches!(
            LlmError::try_new("m", "AUTH", Some(600), None, None, None),
            Err(ConstructionRejection::StatusOutOfRange(600))
        ));
        // Retry hint: negative and non-finite values are unrepresentable at
        // the u64 type level (type-level rejection mirrors dsh's positive
        // finite validation); zero is the representable non-positive value.
        assert!(matches!(
            LlmError::try_new("m", "AUTH", None, Some(0), None, None),
            Err(ConstructionRejection::NonPositiveRetryAfter)
        ));
        // Empty request id.
        assert!(matches!(
            LlmError::try_new("m", "AUTH", None, None, Some(""), None),
            Err(ConstructionRejection::EmptyRequestId)
        ));
        // A legal construction retains every field.
        let error = LlmError::try_new(
            "boom",
            IMAGE_OFFLOAD_REQUIRED_CODE,
            Some(429),
            Some(1_500),
            Some("req-1"),
            Some(3),
        )
        .expect("legal construction");
        assert_eq!(error.code(), IMAGE_OFFLOAD_REQUIRED_CODE);
        assert_eq!(error.failure().provider_retry_after_ms, Some(1_500));
        assert_eq!(error.failure().offload_images, Some(3));
    }

    #[test]
    fn builtin_codes_only_for_the_constructor_and_any_code_for_from_failure() {
        assert!(matches!(
            LlmError::try_new("m", "CUSTOM_PROVIDER_CODE", None, None, None, None),
            Err(ConstructionRejection::NonBuiltinCode(code)) if code == "CUSTOM_PROVIDER_CODE"
        ));
        LlmError::try_new("m", "INVALID_TOOL_ARGUMENTS", None, None, None, None)
            .expect("builtin code");
        LlmError::try_new("m", "HTTP_418", None, None, None, None).expect("HTTP status code");
        LlmError::try_new("m", "HTTP_x", None, None, None, None).expect_err("bad HTTP code");
        let failure = Failure {
            message: "provider failed".to_owned(),
            code: "CUSTOM_PROVIDER_CODE".to_owned(),
            status: Some(503),
            provider_retry_after_ms: None,
            request_id: None,
            trace_id: None,
            offload_images: None,
        };
        let error = LlmError::from_failure(&failure).expect("any code re-raises");
        assert_eq!(error.code(), "CUSTOM_PROVIDER_CODE");
        assert_eq!(error.failure().status, Some(503));
    }

    #[test]
    fn invalid_tool_arguments_message_matches_dsh() {
        let non_object = invalid_tool_arguments("read", "[]").expect("non-object rejects");
        assert_eq!(non_object.code(), "INVALID_TOOL_ARGUMENTS");
        assert_eq!(
            non_object.message(),
            "Tool call \"read\": Tool arguments must be a JSON object\n\nReceived arguments:\n[]"
        );
        let truncated =
            invalid_tool_arguments("read", "{\"tasks\": [").expect("invalid JSON rejects");
        assert!(truncated.message().starts_with("Tool call \"read\": "));
        assert!(truncated.message().contains("JSON"));
        assert!(
            truncated
                .message()
                .ends_with("\n\nReceived arguments:\n{\"tasks\": [")
        );
        assert!(invalid_tool_arguments("read", "{\"a\":1}").is_none());
    }

    #[test]
    fn context_window_and_quota_wording_detected() {
        // Context-overflow families (one per pattern).
        assert!(is_context_window_exceeded_error("context_length_exceeded"));
        assert!(is_context_window_exceeded_error(
            "This model's maximum context length is 8192 tokens"
        ));
        assert!(is_context_window_exceeded_error(
            "prompt is too large for context window"
        ));
        assert!(is_context_window_exceeded_error(
            "input is too long for this model"
        ));
        assert!(is_context_window_exceeded_error(
            "your request exceeded the model context window"
        ));
        assert!(!is_context_window_exceeded_error(
            "request timeout while reading body"
        ));
        // Terminal quota families (one per pattern).
        assert!(is_quota_exceeded_error("Insufficient Balance"));
        assert!(is_quota_exceeded_error("quota exceeded for this project"));
        assert!(is_quota_exceeded_error("You exceeded your current quota"));
        assert!(is_quota_exceeded_error("credits exhausted"));
        assert!(is_quota_exceeded_error("You are out of budget"));
        assert!(!is_quota_exceeded_error(
            "rate limit exceeded, retry after 5s"
        ));
    }
}
