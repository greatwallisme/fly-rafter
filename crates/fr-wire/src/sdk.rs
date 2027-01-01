//! SDK entry wire vocabulary shared by the `fr-sdk` server and the
//! independent `fr-sdk-answerer` activation.
//!
//! The answerer endpoint methods keep the registration identity the
//! approval/user-questions providers address (`sdk-answerer` method 10/11);
//! the startup service carries the non-blocking begin/poll/cancel handshake
//! that lets the answerer wait without holding the server activation's
//! instance lock.

/// The SDK startup service (provided by `fr-sdk`).
pub const STARTUP_SERVICE: &str = "sdk-startup";
/// The SDK answerer endpoint service (provided by the answerer activation).
pub const ANSWERER_SERVICE: &str = "sdk-answerer";
/// Answerer method: one approval asker call.
pub const ANSWERER_METHOD_APPROVAL: u32 = 10;
/// Answerer method: one user-question asker call.
pub const ANSWERER_METHOD_QUESTION: u32 = 11;
/// Startup method: begin one answerer ask (approval/question payload).
pub const STARTUP_METHOD_ANSWER_BEGIN: u32 = 4;
/// Startup method: non-blocking poll of one pending answerer request.
pub const STARTUP_METHOD_ANSWER_POLL: u32 = 5;
/// Startup method: cancel one pending answerer request.
pub const STARTUP_METHOD_ANSWER_CANCEL: u32 = 6;
/// Answer kind word: approval ask.
pub const ANSWER_KIND_APPROVAL: &str = "approval";
/// Answer kind word: user-question ask.
pub const ANSWER_KIND_QUESTION: &str = "question";
/// Cancellation cause word: the asking tool's abort signal fired.
pub const CANCEL_CAUSE_TOOL: &str = "tool";
/// Cancellation cause word: the SDK activation is shutting down.
pub const CANCEL_CAUSE_SHUTDOWN: &str = "shutdown";
/// The `BAD_ANSWER` refusal text (dsh `parseHostAnswer`, verbatim).
pub const BAD_ANSWER_MESSAGE: &str = "SDK host must answer each question id exactly once with selected labels and optional custom text";
/// The explicit dismissal message (dsh `parseHostAnswer`, verbatim).
pub const DISMISSED_MESSAGE: &str = "The user dismissed the SDK question";
/// The cancellation message for a pending host question.
pub const QUESTION_CANCELLED_MESSAGE: &str = "SDK user question was cancelled";
/// The transport/RPC failure message for a pending host question.
pub const QUESTION_PROVIDER_ERROR_MESSAGE: &str = "SDK host could not answer the user question";
