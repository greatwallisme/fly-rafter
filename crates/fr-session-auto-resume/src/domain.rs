// Rust guideline compliant 2026-12-31
//! Durable state, the turn projection, and wire vocabulary of the session
//! auto-resume plugin (dsh `session-auto-resume/src/domain.ts` 1:1).
//!
//! The `session_auto_resume` storage domain declares a global `settled` flag
//! plus the `running` (one marker per ordinary Session whose latest Turn is
//! open or was cancelled by disposal) and `runs` (one settled report per Host
//! run) tables. [`TurnState`] is the host-only `sessionAutoResumeTurn`
//! projection state; [`apply_turn_event`] is its pure fold.

use serde_json::{Map, Value, json};

/// The plugin slug the config-schema registry and activation re-validation name.
pub const CONFIG_PLUGIN_NAME: &str = "fr-session-auto-resume";

/// Model-visible continuation request delivered to every resumed Session
/// (dsh `CONTINUATION_TEXT` verbatim).
pub const CONTINUATION_TEXT: &str = "The Harness was restarted while you were working in this session. The user wants you to continue the previous work. Review the conversation, check the outcome of any interrupted tool calls before repeating them, and continue from where you stopped. Subagents that were running were interrupted too and will not reply on their own; continue them or delegate again if you still need their results.";

/// Code a resumed item carries when Session persistence did not acknowledge
/// its continuation message (dsh `UNFLUSHED_CODE`).
pub const UNFLUSHED_CODE: &str = "SESSION_AUTO_RESUME_UNFLUSHED";

/// The durable domain name (dsh `defineDomain({name:'session_auto_resume'})`).
pub const DOMAIN_NAME: &str = "session_auto_resume";
/// The durable domain version.
pub const DOMAIN_VERSION: u32 = 1;
/// The running-marker table name.
pub const RUNNING_TABLE: &str = "running";
/// The run-report table name.
pub const RUNS_TABLE: &str = "runs";

/// The durable `running` marker of one Session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunningMarker {
    /// The Session's latest title when the marker was written or last changed.
    pub title: Option<String>,
    /// Keeps a Session an `ask` policy listed undecided across restarts.
    pub awaiting_decision: bool,
}

impl RunningMarker {
    /// The wire value (exact keys; absent title/flag are omitted).
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        if let Some(title) = &self.title {
            map.insert("title".to_owned(), Value::String(title.clone()));
        }
        if self.awaiting_decision {
            map.insert("awaitingDecision".to_owned(), Value::Bool(true));
        }
        Value::Object(map)
    }

    /// Decodes one stored marker strictly (dsh zod `.strict()`).
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "running marker is not an object".to_owned())?;
        let mut marker = Self::default();
        for (key, field) in object {
            match key.as_str() {
                "title" => {
                    marker.title = Some(
                        field
                            .as_str()
                            .ok_or_else(|| "running marker title must be a string".to_owned())?
                            .to_owned(),
                    );
                }
                "awaitingDecision" => {
                    if field.as_bool() != Some(true) {
                        return Err("running marker awaitingDecision must be true".to_owned());
                    }
                    marker.awaiting_decision = true;
                }
                other => {
                    return Err(format!("running marker carries unknown key \"{other}\""));
                }
            }
        }
        Ok(marker)
    }
}

/// The two terminal statuses a run report stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportStatus {
    /// The Session was restored and continued.
    Resumed,
    /// The restoration ended with a failure.
    Failed,
}

impl ReportStatus {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resumed => "resumed",
            Self::Failed => "failed",
        }
    }
}

/// One settled candidate kept in a run report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportItem {
    /// The restored Session.
    pub session_id: String,
    /// The Session's title when its marker was last written.
    pub title: Option<String>,
    /// How the restoration ended.
    pub status: ReportStatus,
    /// English diagnostic of a failure or an unacknowledged continuation.
    pub error: Option<String>,
    /// The browser-localized error code, when the item carries one.
    pub error_code: Option<String>,
}

impl ReportItem {
    /// The wire value (exact keys).
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert(
            "sessionId".to_owned(),
            Value::String(self.session_id.clone()),
        );
        if let Some(title) = &self.title {
            map.insert("title".to_owned(), Value::String(title.clone()));
        }
        map.insert(
            "status".to_owned(),
            Value::String(self.status.as_str().to_owned()),
        );
        if let Some(error) = &self.error {
            map.insert("error".to_owned(), Value::String(error.clone()));
        }
        if let Some(code) = &self.error_code {
            map.insert("errorCode".to_owned(), Value::String(code.clone()));
        }
        Value::Object(map)
    }

    /// Decodes one stored report item strictly.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "run report item is not an object".to_owned())?;
        let session_id = object
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "run report item carries no sessionId".to_owned())?
            .to_owned();
        let status = match object.get("status").and_then(Value::as_str) {
            Some("resumed") => ReportStatus::Resumed,
            Some("failed") => ReportStatus::Failed,
            _ => return Err("run report item status must be resumed or failed".to_owned()),
        };
        let mut item = Self {
            session_id,
            title: None,
            status,
            error: None,
            error_code: None,
        };
        for (key, field) in object {
            match key.as_str() {
                "sessionId" | "status" => {}
                "title" => {
                    item.title = Some(
                        field
                            .as_str()
                            .ok_or_else(|| "run report item title must be a string".to_owned())?
                            .to_owned(),
                    );
                }
                "error" => {
                    item.error = Some(
                        field
                            .as_str()
                            .ok_or_else(|| "run report item error must be a string".to_owned())?
                            .to_owned(),
                    );
                }
                "errorCode" => {
                    item.error_code = Some(
                        field
                            .as_str()
                            .ok_or_else(|| "run report item errorCode must be a string".to_owned())?
                            .to_owned(),
                    );
                }
                other => {
                    return Err(format!("run report item carries unknown key \"{other}\""));
                }
            }
        }
        Ok(item)
    }
}

/// One Host run's settled outcomes, kept until the user closes the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// Epoch milliseconds when that Host run started.
    pub started_at: i64,
    /// The run's resumed and failed Sessions.
    pub items: Vec<ReportItem>,
}

impl RunReport {
    /// The wire value (`{startedAt, items}`).
    pub fn to_value(&self) -> Value {
        json!({
            "startedAt": self.started_at,
            "items": self.items.iter().map(ReportItem::to_value).collect::<Vec<_>>(),
        })
    }

    /// Decodes one stored report strictly.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "run report is not an object".to_owned())?;
        for key in object.keys() {
            if key != "startedAt" && key != "items" {
                return Err(format!("run report carries unknown key \"{key}\""));
            }
        }
        let started_at = object
            .get("startedAt")
            .and_then(Value::as_i64)
            .ok_or_else(|| "run report startedAt must be an integer".to_owned())?;
        let items = object
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| "run report carries no items array".to_owned())?;
        let items = items
            .iter()
            .map(ReportItem::from_value)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { started_at, items })
    }
}

/// What startup does with an interrupted Session (dsh
/// `SessionAutoResumePolicy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Restore the Session and send the continuation message.
    Resume,
    /// List it in the recovery card until the user decides.
    Ask,
    /// Forget it at startup.
    Off,
}

impl Policy {
    /// Parses one policy spelling.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "resume" => Some(Self::Resume),
            "ask" => Some(Self::Ask),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Startup policies and restoration limits (dsh `Config`; kebab-case keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Policy after a previous Host process that settled.
    pub policy: Policy,
    /// Policy after a previous Host process that stopped before settling.
    pub unsettled_policy: Policy,
    /// Milliseconds after startup or the latest restoration start before the
    /// process counts as settled.
    pub settle_ms: u64,
    /// Most Sessions restored at the same time.
    pub concurrency: usize,
    /// Most undecided Sessions the recovery card lists one by one.
    pub selection_limit: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            policy: Policy::Resume,
            unsettled_policy: Policy::Ask,
            settle_ms: 60_000,
            concurrency: 2,
            selection_limit: 10,
        }
    }
}

impl Config {
    /// Resolves the declared row config (kebab-case keys) over the defaults.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let mut config = Self::default();
        let Some(object) = value.as_object() else {
            if value.is_null() {
                return Ok(config);
            }
            return Err("fr-session-auto-resume config must be an object".to_owned());
        };
        for (key, field) in object {
            match key.as_str() {
                "policy" => {
                    config.policy = parse_policy_field(field, "policy")?;
                }
                "unsettled-policy" => {
                    config.unsettled_policy = parse_policy_field(field, "unsettled-policy")?;
                }
                "settle-ms" => {
                    config.settle_ms = parse_natural_field(field, "settle-ms", 0)?;
                }
                "concurrency" => {
                    let parsed = parse_natural_field(field, "concurrency", 1)?;
                    config.concurrency = usize::try_from(parsed).map_err(|error| {
                        format!("concurrency must fit this platform's pointer width: {error}")
                    })?;
                }
                "selection-limit" => {
                    let parsed = parse_natural_field(field, "selection-limit", 0)?;
                    config.selection_limit = usize::try_from(parsed).map_err(|error| {
                        format!("selection-limit must fit this platform's pointer width: {error}")
                    })?;
                }
                other => {
                    return Err(format!(
                        "fr-session-auto-resume config carries unknown key \"{other}\""
                    ));
                }
            }
        }
        Ok(config)
    }
}

fn parse_policy_field(value: &Value, field: &str) -> Result<Policy, String> {
    let text = value
        .as_str()
        .ok_or_else(|| format!("{field} must be resume, ask, or off"))?;
    Policy::parse(text).ok_or_else(|| format!("{field} must be resume, ask, or off"))
}

fn parse_natural_field(value: &Value, field: &str, min: u64) -> Result<u64, String> {
    value
        .as_u64()
        .filter(|number| *number >= min)
        .ok_or_else(|| format!("{field} must be an integer >= {min}"))
}

/// Where a Session's latest Turn stands (dsh `TurnState.latestTurn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatestTurn {
    /// The log holds no Turn.
    None,
    /// The latest Turn opened and never ended.
    Open,
    /// The latest Turn ended `interrupted` or was cancelled by disposal.
    Interrupted,
    /// The latest Turn ended any other way.
    Ended,
}

impl LatestTurn {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Open => "open",
            Self::Interrupted => "interrupted",
            Self::Ended => "ended",
        }
    }

    /// Parses one wire spelling.
    fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::None),
            "open" => Some(Self::Open),
            "interrupted" => Some(Self::Interrupted),
            "ended" => Some(Self::Ended),
            _ => None,
        }
    }
}

/// Host-only projected state of one Session (dsh `TurnState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnState {
    /// Where the latest Turn stands.
    pub latest_turn: LatestTurn,
    /// The latest logged title.
    pub title: Option<String>,
}

impl TurnState {
    /// The initial state (no Turn, no title).
    pub const fn none() -> Self {
        Self {
            latest_turn: LatestTurn::None,
            title: None,
        }
    }

    /// The wire state (`{latestTurn, title}`; the title stays present as
    /// `null`, matching the dsh schema).
    pub fn to_value(&self) -> Value {
        json!({
            "latestTurn": self.latest_turn.as_str(),
            "title": self.title.clone().map_or(Value::Null, Value::String),
        })
    }

    /// Decodes a stored projection state (the fold `seed`).
    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        if object.len() != 2 {
            return None;
        }
        let latest_turn = LatestTurn::parse(object.get("latestTurn")?.as_str()?)?;
        let title = match object.get("title")? {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            _ => return None,
        };
        Some(Self { latest_turn, title })
    }
}

/// Applies one durable event to the turn projection state (dsh `turnProjection.apply`).
pub fn apply_turn_event(state: TurnState, event: &Value) -> TurnState {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind == "session/title" {
        let Some(title) = event.pointer("/data/title").and_then(Value::as_str) else {
            return state;
        };
        if state.title.as_deref() == Some(title) {
            return state;
        }
        return TurnState {
            latest_turn: state.latest_turn,
            title: Some(title.to_owned()),
        };
    }
    let latest_turn = match kind {
        "turn/start" => Some(LatestTurn::Open),
        "turn/end" => {
            let reason = event.pointer("/data/reason/kind").and_then(Value::as_str);
            let disposed = event
                .pointer("/data/reason/reason/kind")
                .and_then(Value::as_str)
                == Some("disposed");
            if reason == Some("interrupted") || (reason == Some("aborted") && disposed) {
                Some(LatestTurn::Interrupted)
            } else {
                Some(LatestTurn::Ended)
            }
        }
        _ => None,
    };
    match latest_turn {
        Some(next) if next != state.latest_turn => TurnState {
            latest_turn: next,
            title: state.title,
        },
        _ => state,
    }
}

/// Decides whether the previous Host process stopped a Session's latest Turn
/// (dsh `wasInterrupted`).
pub const fn was_interrupted(state: &TurnState) -> bool {
    matches!(
        state.latest_turn,
        LatestTurn::Open | LatestTurn::Interrupted
    )
}

/// Folds one event slice onto a seed state.
pub fn fold_turn_events(seed: TurnState, events: &[Value]) -> TurnState {
    events.iter().fold(seed, apply_turn_event)
}

/// The event types the turn-state fold reads (the filtered log read).
pub const TURN_STATE_EVENT_TYPES: &[&str] = &["turn/start", "turn/end", "session/title"];
