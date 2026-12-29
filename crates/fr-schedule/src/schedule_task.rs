// Rust guideline compliant 2026-12-29
//! The stored Host task model, its strict v1/v2/v3 decode, and the
//! durable row encoding (dsh `storage.ts`).

use std::fmt::Write as _;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::domain::{ScheduleLogError, ScheduleRecord, canonical_instant, decode_instant};
use super::occurrences::{
    DeliveryHistory, DeliveryReceipt, DeliveryRecord, decode_schedule_record,
};

/// One workspace projection the Schedule target resolution reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceInfo {
    /// The stable workspace id.
    pub workspace_id: String,
    /// The canonical main directory path.
    pub path: String,
    /// The accounted session ids.
    pub session_ids: Vec<String>,
}

/// Where the Session of a creating target starts, and which Workspace it
/// belongs to (dsh `ScheduleDestination`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleDestination {
    /// The Session starts in the main directory of this Workspace's
    /// environment and belongs to the Workspace.
    Workspace {
        /// The Workspace; a delivery fails while no Workspace has this id.
        workspace_id: String,
    },
    /// The Session starts in this directory and belongs to no Workspace.
    Directory {
        /// The directory.
        cwd: String,
    },
    /// The Session starts in the Host project directory.
    Default,
}

/// Creation values of a `new_once` or `new` target as the store holds
/// them (dsh `ScheduleStoredCreate`).
///
/// Version 3 writes `destination`; an older row keeps `cwd`, which still
/// names the Workspace registered at that directory until adoption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleStoredCreate {
    /// A current row with an explicit destination.
    Destination {
        /// Where the created Session starts.
        destination: ScheduleDestination,
        /// Agent preset of the created Session.
        agent_preset: Option<String>,
    },
    /// A version 1 or 2 row (or a default creation with no destination).
    Legacy {
        /// Directory written before version 3.
        cwd: Option<String>,
        /// Agent preset of the created Session.
        agent_preset: Option<String>,
    },
}

impl ScheduleStoredCreate {
    /// The directory of a creation value written before version 3 (dsh
    /// `legacyDirectoryOf`).
    #[must_use]
    pub fn legacy_directory(&self) -> Option<&str> {
        match self {
            Self::Destination { .. } => None,
            Self::Legacy { cwd, .. } => cwd.as_deref(),
        }
    }

    /// Where a stored creation value starts its Session (dsh
    /// `destinationOf`).
    #[must_use]
    pub fn destination(&self) -> ScheduleDestination {
        match self {
            Self::Destination { destination, .. } => destination.clone(),
            Self::Legacy { cwd, .. } => cwd.as_ref().map_or(ScheduleDestination::Default, |cwd| {
                ScheduleDestination::Directory { cwd: cwd.clone() }
            }),
        }
    }

    /// The Agent preset of a created Session.
    #[must_use]
    pub fn agent_preset(&self) -> Option<&str> {
        match self {
            Self::Destination { agent_preset, .. } | Self::Legacy { agent_preset, .. } => {
                agent_preset.as_deref()
            }
        }
    }

    /// The management API's public creation spec (dsh `createSpecOf`).
    #[must_use]
    pub fn public_spec(&self) -> Value {
        let mut object = serde_json::Map::new();
        match self.destination() {
            ScheduleDestination::Workspace { workspace_id } => {
                object.insert("workspaceId".to_owned(), json!(workspace_id));
            }
            ScheduleDestination::Directory { cwd } => {
                object.insert("cwd".to_owned(), json!(cwd));
            }
            ScheduleDestination::Default => {}
        }
        if let Some(preset) = self.agent_preset() {
            object.insert("agentPreset".to_owned(), json!(preset));
        }
        Value::Object(object)
    }
}

/// Stored delivery destination (dsh `ScheduleStoredTarget`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleStoredTarget {
    /// Every occurrence goes to one existing Session.
    Session {
        /// Session that receives each delivery.
        session_id: String,
    },
    /// The first delivery creates one Session; later deliveries go to it.
    NewOnce {
        /// Reserved at creation; the first delivery creates it.
        session_id: String,
        /// Values used to create the reserved Session.
        create: ScheduleStoredCreate,
    },
    /// Every delivery creates a fresh Session.
    New {
        /// Values used to create each Session.
        create: ScheduleStoredCreate,
    },
}

impl ScheduleStoredTarget {
    /// The Session id the target names or reserves (dsh target.sessionId).
    #[must_use]
    pub const fn session_id(&self) -> Option<&str> {
        match self {
            Self::Session { session_id } | Self::NewOnce { session_id, .. } => {
                Some(session_id.as_str())
            }
            Self::New { .. } => None,
        }
    }

    /// The management API's public target value (dsh `publicTarget`).
    #[must_use]
    pub fn public_value(&self) -> Value {
        match self {
            Self::Session { session_id } => {
                json!({ "kind": "session", "sessionId": session_id })
            }
            Self::NewOnce { session_id, create } => json!({
                "kind": "new_once",
                "sessionId": session_id,
                "create": create.public_spec(),
            }),
            Self::New { create } => json!({
                "kind": "new",
                "create": create.public_spec(),
            }),
        }
    }
}

/// Stable reservation for a task without a saved destination (dsh
/// `defaultSessionId`).
#[must_use]
pub fn default_session_id(id: &str) -> String {
    let digest = Sha256::digest(id.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("session-schedule-{hex}")
}

/// The allowed stored task keys (dsh `scheduleTaskSchema`).
const TASK_KEYS: [&str; 10] = [
    "record",
    "sessionId",
    "target",
    "involvedSessionIds",
    "status",
    "createdAt",
    "updatedAt",
    "lastDelivery",
    "deliveryHistory",
    "pendingDelivery",
];

/// One validated stored task (dsh `ScheduleTask`).
#[derive(Debug, Clone)]
pub struct ScheduleTask {
    /// The authoritative timing record.
    pub record: ScheduleRecord,
    /// Destination of the next delivery.
    pub target: ScheduleStoredTarget,
    /// Sessions told about later changes while live.
    pub involved_session_ids: Vec<String>,
    /// `active`, `paused`, or `ended`.
    pub status: String,
    /// Canonical UTC creation time, when known.
    pub created_at: Option<String>,
    /// Canonical UTC time of the latest stored change.
    pub updated_at: Option<String>,
    /// Most recent durably acknowledged delivery.
    pub last_delivery: Option<DeliveryReceipt>,
    /// Retained saved deliveries.
    pub delivery_history: DeliveryHistory,
    /// Reserved Session identity of a per-delivery target.
    pub pending_delivery: Option<String>,
}

impl ScheduleTask {
    /// The durable row form (dsh current v3 shape; no top-level
    /// `sessionId`).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("record".to_owned(), self.record.to_value());
        object.insert("target".to_owned(), stored_target_value(&self.target));
        object.insert(
            "involvedSessionIds".to_owned(),
            json!(self.involved_session_ids),
        );
        object.insert("status".to_owned(), json!(self.status));
        if let Some(created_at) = &self.created_at {
            object.insert("createdAt".to_owned(), json!(created_at));
        }
        if let Some(updated_at) = &self.updated_at {
            object.insert("updatedAt".to_owned(), json!(updated_at));
        }
        if let Some(receipt) = &self.last_delivery {
            object.insert("lastDelivery".to_owned(), receipt.to_value());
        }
        object.insert(
            "deliveryHistory".to_owned(),
            self.delivery_history.to_value(),
        );
        if let Some(pending) = &self.pending_delivery {
            object.insert(
                "pendingDelivery".to_owned(),
                json!({ "targetSessionId": pending }),
            );
        }
        Value::Object(object)
    }

    /// Decodes one stored row (dsh `scheduleTaskSchema`): version 1/2
    /// defaults, target normalization, receipt destination fallback, and
    /// the last-delivery refinement.
    ///
    /// # Errors
    ///
    /// Malformed stored data (the open refuses).
    #[expect(
        clippy::too_many_lines,
        reason = "the decode mirrors the dsh schema transform one refinement per block"
    )]
    pub fn from_value(value: &Value) -> Result<Self, ScheduleLogError> {
        let object = value
            .as_object()
            .ok_or_else(|| ScheduleLogError("task must be an object".to_owned()))?;
        if let Some(extra) = object.keys().find(|key| !TASK_KEYS.contains(&key.as_str())) {
            return Err(ScheduleLogError(format!(
                "task carries an unexpected key {extra}"
            )));
        }
        let Some(record_value) = object.get("record") else {
            return Err(ScheduleLogError("task requires a record".to_owned()));
        };
        let record = decode_schedule_record(record_value)?;

        let (saved_target, saved_target_explicit_session) = match object.get("target") {
            None | Some(Value::Null) => (None, false),
            Some(target) => {
                let (target, explicit) = decode_stored_target(target)?;
                (Some(target), explicit)
            }
        };
        let binding = if saved_target.is_none() {
            match object.get("sessionId") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                Some(_) => {
                    return Err(ScheduleLogError(
                        "A missing target requires a valid stored Session binding".to_owned(),
                    ));
                }
            }
        } else {
            None
        };
        let target = match saved_target {
            Some(ScheduleStoredTarget::NewOnce { session_id, create }) => {
                ScheduleStoredTarget::NewOnce {
                    session_id: if session_id.is_empty() {
                        default_session_id(record.id())
                    } else {
                        session_id
                    },
                    create,
                }
            }
            Some(other) => other,
            None => binding.map_or_else(
                || ScheduleStoredTarget::NewOnce {
                    session_id: default_session_id(record.id()),
                    create: ScheduleStoredCreate::Destination {
                        destination: ScheduleDestination::Default,
                        agent_preset: None,
                    },
                },
                |session_id| ScheduleStoredTarget::Session { session_id },
            ),
        };
        let has_receipt_target = match object.get("target") {
            None | Some(Value::Null) => {
                matches!(object.get("sessionId"), Some(Value::String(text)) if !text.is_empty())
            }
            Some(_) => {
                !matches!(target, ScheduleStoredTarget::New { .. }) && saved_target_explicit_session
            }
        };
        let fallback_target = if has_receipt_target {
            target.session_id()
        } else {
            None
        };
        let last_delivery = match object.get("lastDelivery") {
            None | Some(Value::Null) => None,
            Some(receipt) => Some(DeliveryReceipt::from_value(receipt, fallback_target)?),
        };
        let delivery_history = match object.get("deliveryHistory") {
            None | Some(Value::Null) => DeliveryHistory {
                records: last_delivery
                    .clone()
                    .map(|receipt| DeliveryRecord {
                        receipt,
                        prompt: None,
                    })
                    .into_iter()
                    .collect(),
                earlier_records_unavailable: true,
                earlier_records_pruned: false,
            },
            Some(history) => DeliveryHistory::from_value(history, fallback_target)?,
        };
        if let Some(latest) = delivery_history.records.last() {
            if last_delivery.as_ref() != Some(&latest.receipt) {
                return Err(ScheduleLogError(
                    "Last delivery must match the latest saved delivery receipt".to_owned(),
                ));
            }
        } else if last_delivery.is_some() {
            return Err(ScheduleLogError(
                "Last delivery must match the latest saved delivery receipt".to_owned(),
            ));
        }
        let status = match object.get("status") {
            None | Some(Value::Null) => "active".to_owned(),
            Some(Value::String(text)) => match text.as_str() {
                "active" => "active".to_owned(),
                "paused" => "paused".to_owned(),
                "ended" | "inactive" => "ended".to_owned(),
                _ => {
                    return Err(ScheduleLogError(
                        "status must be active, paused, ended, or inactive".to_owned(),
                    ));
                }
            },
            Some(_) => {
                return Err(ScheduleLogError(
                    "status must be active, paused, ended, or inactive".to_owned(),
                ));
            }
        };
        let involved_session_ids = match object.get("involvedSessionIds") {
            None | Some(Value::Null) => match &target {
                ScheduleStoredTarget::New { .. } => Vec::new(),
                _ => target.session_id().map(str::to_owned).into_iter().collect(),
            },
            Some(Value::Array(entries)) => {
                let mut ids = Vec::with_capacity(entries.len());
                for entry in entries {
                    let Some(text) = entry.as_str().filter(|text| !text.is_empty()) else {
                        return Err(ScheduleLogError(
                            "involvedSessionIds must be non-empty strings".to_owned(),
                        ));
                    };
                    ids.push(text.to_owned());
                }
                ids
            }
            Some(_) => {
                return Err(ScheduleLogError(
                    "involvedSessionIds must be an array".to_owned(),
                ));
            }
        };
        let created_at = decode_optional_instant(object.get("createdAt"))?;
        let updated_at = decode_optional_instant(object.get("updatedAt"))?;
        let pending_delivery = match object.get("pendingDelivery") {
            None | Some(Value::Null) => None,
            Some(pending) => {
                let pending = pending.as_object().ok_or_else(|| {
                    ScheduleLogError("pendingDelivery must be an object".to_owned())
                })?;
                if pending.len() != 1 {
                    return Err(ScheduleLogError(
                        "pendingDelivery must contain exactly targetSessionId".to_owned(),
                    ));
                }
                let Some(target_session_id) = pending
                    .get("targetSessionId")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                else {
                    return Err(ScheduleLogError(
                        "pendingDelivery targetSessionId must be a non-empty string".to_owned(),
                    ));
                };
                Some(target_session_id.to_owned())
            }
        };
        Ok(Self {
            record,
            target,
            involved_session_ids,
            status,
            created_at,
            updated_at,
            last_delivery,
            delivery_history,
            pending_delivery,
        })
    }
}

/// Decodes one optional canonical instant field.
fn decode_optional_instant(value: Option<&Value>) -> Result<Option<String>, ScheduleLogError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let epoch = decode_instant(text)?;
            Ok(Some(canonical_instant(epoch)))
        }
        Some(_) => Err(ScheduleLogError(
            "timestamp fields must be canonical four-digit-year UTC instants".to_owned(),
        )),
    }
}

/// Decodes one stored target (dsh `targetSchema`).
fn decode_stored_target(value: &Value) -> Result<(ScheduleStoredTarget, bool), ScheduleLogError> {
    let object = value
        .as_object()
        .ok_or_else(|| ScheduleLogError("target must be an object".to_owned()))?;
    let kind = object.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "session" => {
            let session_id = required_target_session(object, &["kind", "sessionId"])?;
            Ok((
                ScheduleStoredTarget::Session {
                    session_id: session_id.unwrap_or_default(),
                },
                true,
            ))
        }
        "new_once" => {
            if let Some(extra) = object
                .keys()
                .find(|key| !matches!(key.as_str(), "kind" | "sessionId" | "create"))
            {
                return Err(ScheduleLogError(format!(
                    "new_once target carries an unexpected key {extra}"
                )));
            }
            let explicit = match object.get("sessionId") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                Some(_) => {
                    return Err(ScheduleLogError(
                        "target sessionId must be a non-empty string".to_owned(),
                    ));
                }
            };
            let create = decode_create(object.get("create"))?;
            let has_explicit = explicit.is_some();
            Ok((
                ScheduleStoredTarget::NewOnce {
                    session_id: explicit.unwrap_or_default(),
                    create,
                },
                has_explicit,
            ))
        }
        "new" => {
            if let Some(extra) = object
                .keys()
                .find(|key| !matches!(key.as_str(), "kind" | "create"))
            {
                return Err(ScheduleLogError(format!(
                    "new target carries an unexpected key {extra}"
                )));
            }
            Ok((
                ScheduleStoredTarget::New {
                    create: decode_create(object.get("create"))?,
                },
                false,
            ))
        }
        _ => Err(ScheduleLogError(
            "target kind must be session, new_once, or new".to_owned(),
        )),
    }
}

/// Reads a session target's required `sessionId` (strict keys).
fn required_target_session(
    object: &serde_json::Map<String, Value>,
    expected: &[&str],
) -> Result<Option<String>, ScheduleLogError> {
    if object.len() != expected.len() || expected.iter().any(|key| !object.contains_key(*key)) {
        return Err(ScheduleLogError(
            "session target must contain exactly kind and sessionId".to_owned(),
        ));
    }
    let Some(session_id) = object
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    else {
        return Err(ScheduleLogError(
            "target sessionId must be a non-empty string".to_owned(),
        ));
    };
    Ok(Some(session_id.to_owned()))
}

/// Decodes one stored creation value (dsh `createSpecSchema`).
fn decode_create(value: Option<&Value>) -> Result<ScheduleStoredCreate, ScheduleLogError> {
    let Some(value) = value else {
        return Ok(ScheduleStoredCreate::Legacy {
            cwd: None,
            agent_preset: None,
        });
    };
    if value.is_null() {
        return Ok(ScheduleStoredCreate::Legacy {
            cwd: None,
            agent_preset: None,
        });
    }
    let object = value
        .as_object()
        .ok_or_else(|| ScheduleLogError("target create must be an object".to_owned()))?;
    let agent_preset = match object.get("agentPreset") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(_) => {
            return Err(ScheduleLogError(
                "target create agentPreset must be a non-empty string".to_owned(),
            ));
        }
    };
    if let Some(destination) = object.get("destination") {
        if let Some(extra) = object
            .keys()
            .find(|key| !matches!(key.as_str(), "destination" | "agentPreset"))
        {
            return Err(ScheduleLogError(format!(
                "target create carries an unexpected key {extra}"
            )));
        }
        let destination = decode_destination(destination)?;
        return Ok(ScheduleStoredCreate::Destination {
            destination,
            agent_preset,
        });
    }
    if let Some(extra) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "cwd" | "agentPreset"))
    {
        return Err(ScheduleLogError(format!(
            "target create carries an unexpected key {extra}"
        )));
    }
    let cwd = match object.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(_) => {
            return Err(ScheduleLogError(
                "target create cwd must be a non-empty string".to_owned(),
            ));
        }
    };
    Ok(ScheduleStoredCreate::Legacy { cwd, agent_preset })
}

/// Decodes one stored destination (dsh `destinationSchema`).
fn decode_destination(value: &Value) -> Result<ScheduleDestination, ScheduleLogError> {
    let object = value
        .as_object()
        .ok_or_else(|| ScheduleLogError("destination must be an object".to_owned()))?;
    match object.get("kind").and_then(Value::as_str).unwrap_or("") {
        "workspace" => {
            let Some(workspace_id) = object
                .get("workspaceId")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            else {
                return Err(ScheduleLogError(
                    "destination workspaceId must be a non-empty string".to_owned(),
                ));
            };
            if object.len() != 2 {
                return Err(ScheduleLogError(
                    "workspace destination must contain exactly kind and workspaceId".to_owned(),
                ));
            }
            Ok(ScheduleDestination::Workspace {
                workspace_id: workspace_id.to_owned(),
            })
        }
        "directory" => {
            let Some(cwd) = object
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            else {
                return Err(ScheduleLogError(
                    "destination cwd must be a non-empty string".to_owned(),
                ));
            };
            if object.len() != 2 {
                return Err(ScheduleLogError(
                    "directory destination must contain exactly kind and cwd".to_owned(),
                ));
            }
            Ok(ScheduleDestination::Directory {
                cwd: cwd.to_owned(),
            })
        }
        "default" => {
            if object.len() != 1 {
                return Err(ScheduleLogError(
                    "default destination must contain exactly kind".to_owned(),
                ));
            }
            Ok(ScheduleDestination::Default)
        }
        _ => Err(ScheduleLogError(
            "destination kind must be workspace, directory, or default".to_owned(),
        )),
    }
}

/// The durable target value (dsh `ScheduleStoredTarget` shape).
#[must_use]
pub fn stored_target_value(target: &ScheduleStoredTarget) -> Value {
    let create_value = |create: &ScheduleStoredCreate| -> Value {
        let mut object = serde_json::Map::new();
        match create {
            ScheduleStoredCreate::Destination {
                destination,
                agent_preset,
            } => {
                let destination_value = match destination {
                    ScheduleDestination::Workspace { workspace_id } => {
                        json!({ "kind": "workspace", "workspaceId": workspace_id })
                    }
                    ScheduleDestination::Directory { cwd } => {
                        json!({ "kind": "directory", "cwd": cwd })
                    }
                    ScheduleDestination::Default => json!({ "kind": "default" }),
                };
                object.insert("destination".to_owned(), destination_value);
                if let Some(preset) = agent_preset {
                    object.insert("agentPreset".to_owned(), json!(preset));
                }
            }
            ScheduleStoredCreate::Legacy { cwd, agent_preset } => {
                if let Some(cwd) = cwd {
                    object.insert("cwd".to_owned(), json!(cwd));
                }
                if let Some(preset) = agent_preset {
                    object.insert("agentPreset".to_owned(), json!(preset));
                }
            }
        }
        Value::Object(object)
    };
    match target {
        ScheduleStoredTarget::Session { session_id } => {
            json!({ "kind": "session", "sessionId": session_id })
        }
        ScheduleStoredTarget::NewOnce { session_id, create } => json!({
            "kind": "new_once",
            "sessionId": session_id,
            "create": create_value(create),
        }),
        ScheduleStoredTarget::New { create } => json!({
            "kind": "new",
            "create": create_value(create),
        }),
    }
}
