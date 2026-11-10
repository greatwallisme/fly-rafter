//! The handler failure category: caller-correctable invalid parameters
//! versus internal failures (the dsh `RequestError` split).

use fr_wire::acp::RpcError;

/// One ACP handler failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpError {
    /// Whether the bridge reports invalid params or an internal failure.
    pub invalid: bool,
    /// The protocol-facing detail (no binary payloads).
    pub message: String,
}

impl AcpError {
    /// One invalid-params failure.
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            invalid: true,
            message: message.into(),
        }
    }

    /// One internal failure.
    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            invalid: false,
            message: message.into(),
        }
    }

    /// The wire error object this failure answers with.
    #[must_use]
    pub fn rpc(&self) -> RpcError {
        if self.invalid {
            RpcError::invalid_params(&self.message)
        } else {
            RpcError::internal_error(&self.message)
        }
    }
}

impl From<AcpError> for RpcError {
    fn from(error: AcpError) -> Self {
        error.rpc()
    }
}
