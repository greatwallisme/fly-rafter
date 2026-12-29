// Rust guideline compliant 2026-12-29
//! Saved delivery receipts, retention, and identity-based pagination
//! (dsh `delivery-history.ts` + the `ScheduleDeliveryReceipt` shape).

use serde_json::{Value, json};

use super::domain::{ScheduleLogError, decode_instant};
use super::occurrences::instant_ms;

/// Milliseconds in one day, the unit the retention window is stated in.
const DAY_MS: i64 = 86_400_000;

/// One durable delivery acknowledgment (dsh `ScheduleDeliveryReceipt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryReceipt {
    /// Canonical UTC target of the delivered occurrence.
    pub scheduled_at: String,
    /// Canonical UTC time sampled after persistence acknowledged.
    pub delivered_at: String,
    /// Identity of the delivered message (shared by a recurring batch).
    pub message_id: String,
    /// Session that durably accepted the delivered message.
    pub target_session_id: String,
}

impl DeliveryReceipt {
    /// The wire form (dsh receipt key order).
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "scheduledAt": self.scheduled_at,
            "deliveredAt": self.delivered_at,
            "messageId": self.message_id,
            "targetSessionId": self.target_session_id,
        })
    }

    /// Decodes one stored receipt, applying the reusable destination when
    /// a legacy row omitted `targetSessionId` (dsh `scheduleTaskSchema`
    /// receipt normalization).
    ///
    /// # Errors
    ///
    /// A malformed receipt or an omitted destination without a reusable
    /// fallback.
    pub fn from_value(
        value: &Value,
        fallback_target: Option<&str>,
    ) -> Result<Self, ScheduleLogError> {
        let object = value
            .as_object()
            .ok_or_else(|| ScheduleLogError("delivery receipt must be an object".to_owned()))?;
        for key in ["scheduledAt", "deliveredAt", "messageId"] {
            if !object.contains_key(key) {
                return Err(ScheduleLogError(
                    "delivery receipt must contain scheduledAt, deliveredAt, and messageId plus optional targetSessionId".to_owned(),
                ));
            }
        }
        if let Some(extra) = object.keys().find(|key| {
            !matches!(
                key.as_str(),
                "scheduledAt" | "deliveredAt" | "messageId" | "targetSessionId"
            )
        }) {
            return Err(ScheduleLogError(format!(
                "delivery receipt carries an unexpected key {extra}"
            )));
        }
        for key in ["scheduledAt", "deliveredAt"] {
            let instant = value.get(key).and_then(Value::as_str).unwrap_or("");
            decode_instant(instant)
                .map_err(|error| ScheduleLogError(format!("{key}: {}", error.0)))?;
        }
        let message_id = value.get("messageId").and_then(Value::as_str).unwrap_or("");
        if message_id.is_empty() || message_id.trim() != message_id {
            return Err(ScheduleLogError(
                "messageId must be a non-empty string without surrounding whitespace".to_owned(),
            ));
        }
        let explicit = match value.get("targetSessionId") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(_) => {
                return Err(ScheduleLogError(
                    "targetSessionId must be a non-empty string".to_owned(),
                ));
            }
        };
        let target_session_id = explicit
            .or_else(|| fallback_target.map(str::to_owned))
            .ok_or_else(|| {
                ScheduleLogError(
                    "A saved delivery without an existing destination must name its target Session"
                        .to_owned(),
                )
            })?;
        Ok(Self {
            scheduled_at: value
                .get("scheduledAt")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            delivered_at: value
                .get("deliveredAt")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            message_id: message_id.to_owned(),
            target_session_id,
        })
    }
}

/// One retained delivery with its immutable sent prompt (dsh
/// `ScheduleDeliveryRecord`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRecord {
    /// The receipt fields.
    pub receipt: DeliveryReceipt,
    /// Prompt sent for this occurrence (unavailable for legacy
    /// receipts).
    pub prompt: Option<String>,
}

impl DeliveryRecord {
    /// The wire form (receipt keys first, then the optional prompt).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("scheduledAt".to_owned(), json!(self.receipt.scheduled_at));
        object.insert("deliveredAt".to_owned(), json!(self.receipt.delivered_at));
        object.insert("messageId".to_owned(), json!(self.receipt.message_id));
        object.insert(
            "targetSessionId".to_owned(),
            json!(self.receipt.target_session_id),
        );
        if let Some(prompt) = &self.prompt {
            object.insert("prompt".to_owned(), json!(prompt));
        }
        Value::Object(object)
    }

    /// Decodes one stored delivery record (dsh history record schema).
    ///
    /// # Errors
    ///
    /// The stored-shape refusal.
    pub fn from_value(
        value: &Value,
        fallback_target: Option<&str>,
    ) -> Result<Self, ScheduleLogError> {
        let prompt = match value.get("prompt") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => {
                return Err(ScheduleLogError(
                    "delivery record prompt must be a string".to_owned(),
                ));
            }
        };
        let mut receipt_value = value.clone();
        if let Some(object) = receipt_value.as_object_mut() {
            object.remove("prompt");
        }
        let receipt = DeliveryReceipt::from_value(&receipt_value, fallback_target)?;
        Ok(Self { receipt, prompt })
    }
}

/// The retained history shape one stored task carries (dsh
/// `deliveryHistory`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryHistory {
    /// Oldest-first retained deliveries.
    pub records: Vec<DeliveryRecord>,
    /// Whether records before the earliest retained one may exist.
    pub earlier_records_unavailable: bool,
    /// True only after an append removed saved records.
    pub earlier_records_pruned: bool,
}

impl DeliveryHistory {
    /// The empty current history (dsh new-task default).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            records: Vec::new(),
            earlier_records_unavailable: false,
            earlier_records_pruned: false,
        }
    }

    /// The wire form (dsh construction order).
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "records": self.records.iter().map(DeliveryRecord::to_value).collect::<Vec<_>>(),
            "earlierRecordsUnavailable": self.earlier_records_unavailable,
            "earlierRecordsPruned": self.earlier_records_pruned,
        })
    }

    /// Decodes one stored history (dsh `deliveryHistorySchema`).
    ///
    /// # Errors
    ///
    /// A malformed shape or duplicate message identities.
    pub fn from_value(
        value: &Value,
        fallback_target: Option<&str>,
    ) -> Result<Self, ScheduleLogError> {
        let object = value
            .as_object()
            .ok_or_else(|| ScheduleLogError("deliveryHistory must be an object".to_owned()))?;
        if let Some(extra) = object.keys().find(|key| {
            !matches!(
                key.as_str(),
                "records" | "earlierRecordsUnavailable" | "earlierRecordsPruned"
            )
        }) {
            return Err(ScheduleLogError(format!(
                "deliveryHistory carries an unexpected key {extra}"
            )));
        }
        let Some(records) = object.get("records").and_then(Value::as_array) else {
            return Err(ScheduleLogError(
                "deliveryHistory records must be an array".to_owned(),
            ));
        };
        let Some(earlier_records_unavailable) = object
            .get("earlierRecordsUnavailable")
            .and_then(Value::as_bool)
        else {
            return Err(ScheduleLogError(
                "deliveryHistory earlierRecordsUnavailable must be a boolean".to_owned(),
            ));
        };
        let earlier_records_pruned = object
            .get("earlierRecordsPruned")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut decoded = Vec::with_capacity(records.len());
        for record in records {
            decoded.push(DeliveryRecord::from_value(record, fallback_target)?);
        }
        for (index, record) in decoded.iter().enumerate() {
            if decoded
                .iter()
                .skip(index + 1)
                .any(|other| other.receipt.message_id == record.receipt.message_id)
            {
                return Err(ScheduleLogError(
                    "Delivery history message identities must be unique within a task".to_owned(),
                ));
            }
        }
        Ok(Self {
            records: decoded,
            earlier_records_unavailable,
            earlier_records_pruned,
        })
    }
}

/// Prepares one real inbox acknowledgment for the same task write as its
/// status and target (dsh `appendDelivery`; prunes to the configured
/// window and record cap on the only write path).
#[must_use]
pub fn append_delivery(
    task_prompt: &str,
    history: &DeliveryHistory,
    receipt: DeliveryReceipt,
    bounds: (i64, i64),
) -> (DeliveryReceipt, DeliveryHistory) {
    let mut appended = history.records.clone();
    appended.push(DeliveryRecord {
        receipt: receipt.clone(),
        prompt: Some(task_prompt.to_owned()),
    });
    let floor = instant_ms(&receipt.delivered_at) - bounds.0 * DAY_MS;
    let mut retained: Vec<DeliveryRecord> = appended
        .iter()
        .filter(|record| instant_ms(&record.receipt.delivered_at) >= floor)
        .cloned()
        .collect();
    #[expect(
        clippy::cast_sign_loss,
        reason = "the retention cap is a validated positive config bound"
    )]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the retention cap is a validated positive config bound"
    )]
    let cap = bounds.1 as usize;
    if retained.len() > cap {
        retained = retained.split_off(retained.len() - cap);
    }
    let pruned = retained.len() != appended.len();
    (
        receipt,
        DeliveryHistory {
            earlier_records_unavailable: history.earlier_records_unavailable || pruned,
            earlier_records_pruned: history.earlier_records_pruned || pruned,
            records: retained,
        },
    )
}

/// Reads one task's newest-first history page in append order (dsh
/// `deliveryHistoryPage`).
#[must_use]
pub fn delivery_history_page(
    history: &DeliveryHistory,
    id: &str,
    limit: usize,
    before: Option<&str>,
    retention: (i64, i64),
) -> Value {
    let end = match before {
        None => history.records.len(),
        Some(cursor) => match history
            .records
            .iter()
            .position(|record| record.receipt.message_id == cursor)
        {
            Some(position) => position,
            None => return json!({ "id": id, "code": "delivery_cursor_not_found" }),
        },
    };
    let start = end.saturating_sub(limit);
    let records: Vec<Value> = history.records[start..end]
        .iter()
        .rev()
        .map(DeliveryRecord::to_value)
        .collect();
    let mut result = serde_json::Map::new();
    result.insert("id".to_owned(), json!(id));
    result.insert("records".to_owned(), Value::Array(records.clone()));
    result.insert(
        "earlierRecordsUnavailable".to_owned(),
        json!(history.earlier_records_unavailable),
    );
    result.insert(
        "earlierRecordsPruned".to_owned(),
        json!(history.earlier_records_pruned),
    );
    result.insert(
        "retention".to_owned(),
        json!({ "days": retention.0, "records": retention.1 }),
    );
    if start > 0
        && let Some(oldest) = records.last().and_then(|record| {
            record
                .get("messageId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    {
        result.insert("nextBefore".to_owned(), json!(oldest));
    }
    Value::Object(result)
}
