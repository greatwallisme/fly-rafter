// Rust guideline compliant 2026-01-02
//! The `get_section_order` service method (dsh `getSectionOrder`).

use serde::{Deserialize, Serialize};

use crate::registry::SystemPromptRegistry;
use crate::service::{ServiceError, decode, encode};

/// Method selector: resolve one centrally allocated section placement
/// (`{name}` → `{order}`; dsh `getSectionOrder`).
pub const METHOD_GET_SECTION_ORDER: u32 = 11;

/// The `get_section_order` request payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSectionOrderRequest {
    /// The stable placement name (dsh `PromptSectionOrderName`).
    pub name: String,
}

/// Resolves one generated section placement by name.
///
/// # Errors
///
/// Returns a service error for malformed requests or unknown placement names.
pub fn get_section_order(payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
    let request: GetSectionOrderRequest = decode(payload)?;
    let order = SystemPromptRegistry::get_section_order(&request.name).ok_or_else(|| {
        ServiceError(format!("unknown prompt section placement {}", request.name))
    })?;
    encode(&serde_json::json!({ "order": order }))
}
