//! The SDK answerer activation (the dsh approval/user-question HTTP-RPC
//! bridge endpoint face, split out of `fr-sdk` so the waiting endpoint
//! call does not hold the server activation's instance lock).
//!
//! The plugin provides `sdk-answerer`, registers its endpoint methods with
//! the approval and user-questions providers, and forwards each ask
//! through the non-blocking begin/poll/cancel handshake on `sdk-startup`.
//! While a client decision is pending this activation's own call waits and
//! polls the tool's abort state; the SDK server stays free to deliver
//! session events, notifications, and concurrent client requests.

pub mod logic;
pub mod seam;
pub mod shell;
pub mod wire;

#[cfg(test)]
mod tests;
