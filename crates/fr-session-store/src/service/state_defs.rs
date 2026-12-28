//! The kernel Session state definitions the store registers on the
//! `session-data` State Map (dsh `session-store` registers its request-header,
//! request-context, and tool-history definitions there).

use std::sync::Arc;

use fr_session_data::{FnStateDefinition, SessionStateDefinition};
use fr_wire::event::{EpochHeader, RequestContextData, SessionEventData};
use serde_json::Value;

/// The `requestHeader` state: the latest canonical request header, or null
/// before the first header.
#[must_use]
pub fn request_header_definition() -> Arc<dyn SessionStateDefinition> {
    Arc::new(
        FnStateDefinition::new(
            "requestHeader",
            |_header, _inherited| Value::Null,
            |state, event| match &event.data {
                SessionEventData::RequestHeader(data) => {
                    serde_json::to_value(fr_session::canonical_header(&data.header))
                        .map_err(|error| error.to_string())
                }
                _ => Ok(state),
            },
        )
        .with_persisted(1, |value| {
            if value.is_null() {
                return Ok(Value::Null);
            }
            let header: EpochHeader =
                serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
            serde_json::to_value(header).map_err(|error| error.to_string())
        }),
    )
}

/// The `requestContext` state: the latest `request/context` payload, or null
/// before the first one.
#[must_use]
pub fn request_context_definition() -> Arc<dyn SessionStateDefinition> {
    Arc::new(
        FnStateDefinition::new(
            "requestContext",
            |_header, _inherited| Value::Null,
            |state, event| match &event.data {
                SessionEventData::RequestContext(data) => {
                    serde_json::to_value(data).map_err(|error| error.to_string())
                }
                _ => Ok(state),
            },
        )
        .with_persisted(1, |value| {
            if value.is_null() {
                return Ok(Value::Null);
            }
            let context: RequestContextData =
                serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
            serde_json::to_value(context).map_err(|error| error.to_string())
        }),
    )
}
