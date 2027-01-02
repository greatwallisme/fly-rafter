// Rust guideline compliant 2026-11-23
//! The adapter's exported endpoint descriptor table (REQ-FR-WEB-SESSION-STREAM-1;
//! appendix v3 §6.2/§9.1 row 4; dsh's `@Remote` decorator metadata).
//!
//! The gateway validates every `/api` call against a descriptor it was handed at
//! activation (W2-a's `typertGateway#register-endpoint`): exact named args, then
//! `fr-schema`. This module is the one place that declares what the `session`
//! namespace exports, so the two can never drift — the descriptor table and the
//! [`crate::session::dispatch`] method list are checked against each other by a
//! unit test.
//!
//! The descriptors are plain JSON documents: sending them over the dylib
//! boundary costs nothing extra (the gateway decodes the same shape it stores),
//! and a new method is one row here plus one arm in the dispatcher.

use serde_json::{Value, json};

/// The one RPC namespace this slice exports.
pub const NAMESPACE: &str = "session";

/// The interaction/aux namespaces this slice exports (W2-e; the six
/// `aux_rpc` namespaces ride the same aggregate seat as the `session`
/// methods, so the gateway resolves their descriptors from one table).
pub const AUX_NAMESPACES: &[(&str, &str)] = &[
    ("commands", "list"),
    ("commands", "execute"),
    ("goals", "get"),
    ("goals", "edit"),
    ("goals", "pause"),
    ("goals", "resume"),
    ("goals", "complete"),
    ("goals", "clear"),
    ("goals", "remoteExportCreate"),
    ("userQuestions", "answer"),
    ("userQuestions", "attachWait"),
    ("permissionPresets", "catalog"),
    ("skills", "list"),
    ("fileReferences", "list"),
    ("fileUploads", "upload"),
    ("fileUploads", "limits"),
    // The settings namespace (W3-a). The gateway's exact-named-args gate is a
    // strict key set (undeclared keys refuse), so the write rows declare the
    // payload fields they accept; the engine still validates the values.
    ("settings", "describe"),
    ("settings", "update"),
    ("settings", "replace"),
    ("settings", "mutate"),
    ("settings", "openSettingsDocument"),
    // The W3-b config batch (credentials/llm/agentPresets; appendix v3
    // §11.3 rows 412-420). `select` is the one lookup:agent method — the
    // session resource reads the addressed session.
    ("credentials", "describe"),
    ("credentials", "set"),
    ("credentials", "unset"),
    ("llm", "listProviders"),
    ("llm", "listConfigurableProviders"),
    ("llm", "remoteDiscoverModels"),
    ("agentPresets", "remoteExportList"),
    ("agentPresets", "compositionInventory"),
    ("agentPresets", "readDocument"),
    ("agentPresets", "select"),
    // The dsh 0.4 `models` Remote namespace (settings-controller's
    // `ModelController`; moved out of `session`).
    ("models", "catalog"),
    ("models", "initializeDefaultModel"),
    // The dsh 0.4 session reading-status namespace (Host memory records;
    // mark is session-scoped, follow is the global baseline+changed stream).
    ("sessionStatus", "mark"),
    ("sessionStatus", "follow"),
    // The dsh 0.4 optional `sessionAutoResume` Remote namespace (the Web
    // recovery card): the whole-view watch stream and the decision unary.
    ("sessionAutoResume", "watch"),
    ("sessionAutoResume", "decide"),
    // The dsh 0.4 `mcpManager` Remote namespace: the management-surface
    // list stream plus restart and probe (the manager service owns the fleet).
    ("mcpManager", "watch"),
    ("mcpManager", "restart"),
    ("mcpManager", "probe"),
    // The W4-a roster rows (appendix v3 §11.3 rows 429-444): the
    // workspace ten-method unary set plus the follow stream, and the
    // workspaceFiles four reads plus the changes stream (the
    // watch-unsupported arm).
    ("workspace", "create"),
    ("workspace", "initializeDefault"),
    ("workspace", "rename"),
    ("workspace", "updateEnvironment"),
    ("workspace", "checkResources"),
    ("workspace", "delete"),
    ("workspace", "insertBefore"),
    ("workspace", "insertSessionBefore"),
    ("workspace", "archiveSession"),
    ("workspace", "archiveAllSessions"),
    ("workspace", "unarchiveSession"),
    ("workspace", "pinSession"),
    ("workspace", "unpinSession"),
    ("workspace", "baseline"),
    // The two stream rows (the adapter-poll tail; the W4-a ruling).
    ("workspace", "follow"),
    ("workspaceFiles", "changes"),
    ("workspaceFiles", "read"),
    ("workspaceFiles", "readBytes"),
    ("workspaceFiles", "stat"),
    ("workspaceFiles", "list"),
    ("workspaceFiles", "search"),
    // The schedule rows (the dsh 0.4 Host-wide `@Remote` faces, all
    // `global` and unary).
    ("schedule", "create"),
    ("schedule", "list"),
    ("schedule", "catalog"),
    ("schedule", "view"),
    ("schedule", "history"),
    ("schedule", "edit"),
    ("schedule", "deleteInactive"),
    ("schedule", "run"),
    ("schedule", "deliveryLimits"),
    // The W4-c terminal rows (appendix v3 §8.5 row 3): the dsh
    // `@Remote` set — seven unary (the six W4-c rows plus the 0.4
    // `handBack`) plus the three streams (`retain`/`attach`/`watch`; the
    // terminal bytes and whole-roster frames ride the adapter-poll tail).
    ("terminal", "environment"),
    ("terminal", "shells"),
    ("terminal", "list"),
    ("terminal", "create"),
    ("terminal", "rename"),
    ("terminal", "handBack"),
    ("terminal", "close"),
    ("terminal", "retain"),
    ("terminal", "attach"),
    ("terminal", "watch"),
    // The W4-c job rows (appendix v3 §8.5 row 4): the dsh three-method
    // set — the roster and observation streams plus the human kill.
    ("job", "list"),
    ("job", "follow"),
    ("job", "kill"),
    // The W5 feedback rows (appendix v3 §11.4): the message feedback
    // three-method band and the session record — all unary and global
    // (the dsh `@Remote` signatures carry no `resources`).
    ("messageFeedback", "list"),
    ("messageFeedback", "put"),
    ("messageFeedback", "delete"),
    ("sessionFeedback", "record"),
    // The W5 roster rows (appendix v3 §11.4): the subagent control
    // pair, the directory browse verbs (pick is the native-capability
    // refusal arm), the reference candidates, and the converter pair.
    ("subagents", "prompt"),
    ("subagents", "interruptByParent"),
    ("directoryPicker", "pick"),
    ("directoryPicker", "list"),
    ("directoryPicker", "createDirectory"),
    ("sessionReferenceResolver", "remoteExportCandidates"),
    ("officeKit", "render"),
    ("officeKit", "generation"),
    // The W5 plugin rows (appendix v3 §11.5): the inventory snapshot,
    // the manager 12-method band, and the registry probe dead arm.
    ("pluginInventory", "list"),
    ("pluginManager", "listVersionExemptions"),
    ("pluginManager", "setVersionExemption"),
    ("pluginManager", "listPlugins"),
    ("pluginManager", "listBundles"),
    ("pluginManager", "registries"),
    ("pluginManager", "inspect"),
    ("pluginManager", "setPluginEnabled"),
    ("pluginManager", "setBundleEnabled"),
    ("pluginManager", "installBundle"),
    ("pluginManager", "waitForInstall"),
    ("pluginManager", "cancelInstall"),
    ("pluginManager", "removeBundle"),
    ("pluginRegistryProbe", "fastest"),
    // The sidechat rows (dsh `client-ui-sidechat` host half): the fork of a
    // side conversation and the unused-archive check.
    ("sidechat", "fork"),
    ("sidechat", "archiveUnused"),
];

/// One W3-b config-batch method's parameters (`None` for a row outside
/// the batch): the adapter decodes these fields (the exact-named-args
/// gate refuses undeclared keys before the adapter ever sees the call).
fn config_batch_params(namespace: &str, method: &str) -> Option<Vec<Param>> {
    match (namespace, method) {
        ("credentials", "describe") => Some(vec![any("refs", true)]),
        ("credentials", "set") => Some(vec![text("ref", true), text("value", true)]),
        ("credentials", "unset") => Some(vec![text("ref", true)]),
        ("llm", "listProviders" | "listConfigurableProviders")
        | ("agentPresets", "remoteExportList" | "compositionInventory") => Some(Vec::new()),
        ("llm", "remoteDiscoverModels") => {
            Some(vec![text("settingsNs", true), any("request", true)])
        }
        ("agentPresets", "readDocument") => Some(vec![text("agentPreset", true)]),
        ("agentPresets", "select") => Some(vec![text("agentId", true), text("agentPreset", true)]),
        _ => None,
    }
}

/// One config-batch descriptor document (`None` outside the batch); the
/// `select` row is the one session-scoped method (the session resource
/// reader rides it).
fn config_batch_document(namespace: &str, method: &str) -> Option<Value> {
    let params = config_batch_params(namespace, method)?;
    let mut document = json!({
        "namespace": namespace,
        "method": method,
        "mode": "unary",
        "parameters": params.iter().map(param_document).collect::<Vec<_>>(),
        "cancellation": false,
    });
    if (namespace, method) == ("agentPresets", "select")
        && let Some(map) = document.as_object_mut()
    {
        map.insert(
            "resources".to_owned(),
            json!({
                "service": crate::plugin_shell::PLUGIN_NAME,
                "method": fr_wire::services::web_api::METHOD_SESSION_RESOURCE,
            }),
        );
    }
    Some(document)
}

/// One stream endpoint's live-tail subscription (the adapter's answer to a
/// `webApi#stream-open` that keeps streaming, dsh `follow`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowSubscription {
    /// The session whose durable events continue the stream.
    pub session_id: String,
    /// The first durable seq the gateway must expect (the snapshot cursor + 1;
    /// `0` for an empty log, so the first event's seq `0` matches).
    pub next_seq: i64,
    /// Whether the stream also carries process-local assistant frames.
    pub include_assistant: bool,
}

impl FollowSubscription {
    /// The wire document the gateway decodes (its own `streams::Follow`).
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "sessionId": self.session_id,
            "nextSeq": self.next_seq,
            "includeAssistant": self.include_assistant,
        })
    }
}

/// One unary parameter's wire shape: the field name, whether it is required, and
/// the `fr-schema` kind the gateway validates with.
#[derive(Debug, Clone, Copy)]
struct Param {
    wire: &'static str,
    required: bool,
    /// The `fr-schema` kind word (`string`/`integer`/`boolean`/`any`).
    kind: &'static str,
}

/// A string parameter.
const fn text(wire: &'static str, required: bool) -> Param {
    Param {
        wire,
        required,
        kind: "string",
    }
}

/// An integer parameter.
const fn integer(wire: &'static str, required: bool) -> Param {
    Param {
        wire,
        required,
        kind: "integer",
    }
}

/// A boolean parameter.
const fn boolean(wire: &'static str, required: bool) -> Param {
    Param {
        wire,
        required,
        kind: "boolean",
    }
}

/// An opaque-JSON parameter (a nested request object the adapter validates
/// itself: `address`, `turnWindow`, `content`, …).
const fn any(wire: &'static str, required: bool) -> Param {
    Param {
        wire,
        required,
        kind: "any",
    }
}

/// One exported method: its name, mode, parameters, and whether it is
/// session-scoped (declares the session-resource reader).
struct Method {
    name: &'static str,
    /// `"unary"` or `"stream"`.
    mode: &'static str,
    params: &'static [Param],
    /// Whether the method reads one addressed session (so the gateway judges a
    /// non-owner's access against that session, not `global`).
    session_scoped: bool,
}

/// Every method this slice exports, in registration order.
///
/// The unary set is W2-b's sixteen methods; `follow` is the one stream method
/// (W2-c1). `control` and `attachment` land with W2-c2. The parameter lists are
/// the wire args each adapter arm reads — a field absent here is refused by the
/// gateway's exact-named-args gate before the adapter sees it.
const METHODS: &[Method] = &[
    // -- reads -----------------------------------------------------------
    Method {
        name: "list",
        mode: "unary",
        params: &[],
        session_scoped: false,
    },
    Method {
        // dsh `SessionHistoryController.events` (replaced the deprecated
        // `session/page` alias; the reply adds `cursor`).
        name: "events",
        mode: "unary",
        params: &[
            any("address", true),
            // dsh `SessionPageRequest.throughSeq`: omitted selects the
            // observed log end.
            integer("throughSeq", false),
            integer("beforeSeq", false),
            integer("maxMessages", false),
            any("turnWindow", false),
        ],
        session_scoped: true,
    },
    Method {
        name: "projections",
        mode: "unary",
        params: &[text("sessionId", true)],
        session_scoped: true,
    },
    // -- writes ----------------------------------------------------------
    Method {
        name: "create",
        mode: "unary",
        params: &[
            text("workspaceId", false),
            text("cwd", false),
            text("sessionId", false),
            text("agentPreset", false),
        ],
        session_scoped: false,
    },
    Method {
        name: "rename",
        mode: "unary",
        params: &[text("sessionId", true), text("title", true)],
        session_scoped: true,
    },
    Method {
        name: "fork",
        mode: "unary",
        params: &[
            text("sessionId", true),
            integer("atSeq", false),
            // dsh `SessionForkRequest.allowMigration` (the `session/migration-required`
            // opt-in). The declared shape stays; the gate itself is
            // structurally unreachable in fr — the v4-only artifact has no
            // migration state to report, so the adapter never answers
            // `session/migration-required` (PRD 19.2).
            boolean("allowMigration", false),
        ],
        session_scoped: true,
    },
    Method {
        name: "prompt",
        mode: "unary",
        params: &[
            // dsh `SessionPromptRequest`: `requestId`, `sessionId`, `mode` and
            // `content` are all required.
            text("requestId", true),
            text("sessionId", true),
            text("mode", true),
            any("content", true),
            text("clientTimeZone", false),
        ],
        session_scoped: true,
    },
    Method {
        name: "cancel",
        mode: "unary",
        params: &[text("sessionId", true)],
        session_scoped: true,
    },
    Method {
        // The read face of an already-logged image (dsh `SessionAttachmentRequest`;
        // not the upload endpoint). Session-scoped: dsh registers the `session`
        // default resource field `sessionId`, so a non-owner's access is judged
        // against the addressed session — reading another session's image is then
        // denied exactly as dsh denies it.
        name: "attachment",
        mode: "unary",
        params: &[text("sessionId", true), any("attachment", true)],
        session_scoped: true,
    },
    Method {
        name: "updateQueue",
        mode: "unary",
        params: &[
            text("sessionId", true),
            text("itemId", true),
            any("action", true),
        ],
        session_scoped: true,
    },
    // -- model -----------------------------------------------------------
    Method {
        name: "selectModel",
        mode: "unary",
        params: &[
            text("sessionId", true),
            text("provider", true),
            text("model", true),
            text("reasoningEffort", false),
        ],
        session_scoped: true,
    },
    // -- desktop probes --------------------------------------------------
    Method {
        name: "canOpenWorkspacePath",
        mode: "unary",
        params: &[],
        session_scoped: false,
    },
    Method {
        name: "workspacePathApplications",
        mode: "unary",
        params: &[text("path", true)],
        session_scoped: true,
    },
    Method {
        name: "openWorkspacePath",
        mode: "unary",
        params: &[
            // dsh `SessionOpenWorkspacePathRequest`: `path` required; `action`
            // (`reveal`) and `application` optional.
            text("path", true),
            text("action", false),
            text("application", false),
        ],
        session_scoped: true,
    },
    // -- stream ----------------------------------------------------------
    Method {
        // dsh `session/searchStream` (replaced the unary `session/search`):
        // streamed ranked hits over `ctx.sessionSearch`.
        name: "searchStream",
        mode: "stream",
        params: &[
            text("query", true),
            text("archived", false),
            boolean("expanded", false),
            any("seen", false),
            boolean("continuation", false),
        ],
        session_scoped: false,
    },
    Method {
        name: "follow",
        mode: "stream",
        params: &[
            any("address", true),
            integer("maxMessages", false),
            any("turnWindow", false),
            // dsh `session-follow-activation`: omitted leaves the read
            // passive; `true` resumes a cold ordinary Agent after the
            // opening snapshot.
            boolean("activate", false),
            boolean("assistantStream", false),
        ],
        session_scoped: true,
    },
    Method {
        // Host-wide live control (no wire args; dsh `@Remote({mode:'stream'})`).
        // Not session-scoped: the frames span every visible session, each filtered
        // by the gateway against the opener's principal.
        name: "control",
        mode: "stream",
        params: &[],
        session_scoped: false,
    },
];

/// One parameter descriptor as the gateway's `register-endpoint` expects it.
fn param_document(param: &Param) -> Value {
    json!({
        "wire": param.wire,
        "required": param.required,
        "schema": { "kind": param.kind },
    })
}

/// The gateway `register-endpoint` payload for one method.
fn method_document(method: &Method) -> Value {
    let mut document = json!({
        "namespace": NAMESPACE,
        "method": method.name,
        "mode": method.mode,
        "parameters": method.params.iter().map(param_document).collect::<Vec<_>>(),
        "cancellation": method.mode == "stream",
    });
    // A session-scoped method declares the adapter's own session-resource reader,
    // so a non-owner's access decision is judged against the addressed session
    // (appendix v3 §7 resource priority).
    if method.session_scoped
        && let Some(map) = document.as_object_mut()
    {
        map.insert(
            "resources".to_owned(),
            json!({
                "service": crate::plugin_shell::PLUGIN_NAME,
                "method": fr_wire::services::web_api::METHOD_SESSION_RESOURCE,
            }),
        );
    }
    document
}

/// Every endpoint descriptor the adapter registers at activation, as the JSON
/// documents the gateway's `register-endpoint` face decodes.
#[must_use]
pub fn descriptors() -> Vec<Value> {
    METHODS
        .iter()
        .map(method_document)
        .chain(aux_descriptors())
        .collect()
}

/// One interaction/aux method's descriptor (W2-e; the wire args mirror the
/// dsh `@Remote` signatures — the `agentId`/`sessionId` lookup field and
/// the session resource).
#[expect(
    clippy::too_many_lines,
    reason = "the table mirrors the wire face one row per method; splitting it would hide the correspondence"
)]
fn aux_method_document(namespace: &str, method: &str) -> Value {
    // The settings write rows declare their payload fields (the gateway's
    // exact-named-args gate is a strict key set; an undeclared key refuses
    // before the adapter ever sees the call). `expectedRevision` is the
    // optional concurrency field on all three write forms.
    const NS: Param = text("ns", true);
    const REVISION: Param = any("expectedRevision", false);
    let settings_params: &[Param] = match method {
        "update" => &[NS, any("patch", true), REVISION],
        "replace" => &[NS, any("section", true), REVISION],
        "mutate" => &[NS, any("ops", true), REVISION],
        // describe / openSettingsDocument carry no parameters.
        _ => &[],
    };
    if namespace == "settings" {
        return json!({
            "namespace": namespace,
            "method": method,
            "mode": "unary",
            "parameters": settings_params.iter().map(param_document).collect::<Vec<_>>(),
            "cancellation": false,
        });
    }
    // The W3-b config-batch rows (credentials/llm/agentPresets): the
    // payload validation rides the adapter (the refs/ref/value grammar,
    // the settingsNs+request pair, the agentPreset identity), so the
    // descriptors carry exactly the fields the adapters decode.
    if let Some(document) = config_batch_document(namespace, method) {
        return document;
    }
    // The W4-a roster rows: the workspace ten-method set reads the
    // dsh request shapes verbatim (a missing optional field nulls in
    // the forwarder); the workspaceFiles reads carry the scope field
    // and are session-scoped (the dsh `workspaceFileScope` lookup
    // contributes the `session` resource).
    let roster: Option<(&str, Vec<Param>, bool)> = match (namespace, method) {
        ("workspace", "follow") => Some(("stream", vec![], false)),
        // The 0.4 workspaceFiles wire: the scope lookup rides
        // `workspaceFileScopeId` (the session id) and every target rides a
        // `WorkspaceLocation` (`{path, hostId?}` with an absolute path).
        ("workspaceFiles", "changes") => Some((
            "stream",
            vec![text("workspaceFileScopeId", true), any("location", true)],
            true,
        )),
        ("workspace", "create") => Some(("unary", vec![text("path", true)], false)),
        ("workspace", "rename") => Some((
            "unary",
            vec![text("workspaceId", true), text("title", true)],
            false,
        )),
        // The 0.4 environment RPCs: the dsh `EnvironmentUpdateRequest` /
        // `EnvironmentResourcesCheckRequest` both carry a `resources` list.
        ("workspace", "updateEnvironment") => Some((
            "unary",
            vec![text("environmentId", true), any("resources", true)],
            false,
        )),
        ("workspace", "checkResources") => Some(("unary", vec![any("resources", true)], false)),
        ("workspace", "delete") => Some(("unary", vec![text("workspaceId", true)], false)),
        ("workspace", "insertBefore") => Some((
            "unary",
            vec![text("workspaceId", true), text("beforeWorkspaceId", false)],
            false,
        )),
        ("workspace", "insertSessionBefore") => Some((
            "unary",
            vec![
                text("workspaceId", true),
                text("sessionId", true),
                text("beforeSessionId", false),
            ],
            false,
        )),
        // The 0.4 archive admission surface: `archiveSession` carries the
        // optional `stopActivity` flag; `archiveAllSessions` names one
        // Workspace.
        ("workspace", "archiveSession") => Some((
            "unary",
            vec![text("sessionId", true), boolean("stopActivity", false)],
            false,
        )),
        ("workspace", "archiveAllSessions") => {
            Some(("unary", vec![text("workspaceId", true)], false))
        }
        ("workspace", "unarchiveSession" | "pinSession" | "unpinSession")
        | ("workspace" | "messageFeedback", "list") => {
            Some(("unary", vec![text("sessionId", true)], false))
        }
        ("workspace", "baseline" | "initializeDefault") => Some(("unary", vec![], false)),
        ("sidechat", "fork") => Some((
            "unary",
            vec![text("sessionId", true), text("titlePrefix", false)],
            false,
        )),
        ("sidechat", "archiveUnused") => Some(("unary", vec![text("sessionId", true)], false)),
        ("workspaceFiles", "read") => Some((
            "unary",
            vec![
                text("workspaceFileScopeId", true),
                any("location", true),
                any("range", false),
            ],
            true,
        )),
        ("workspaceFiles", "readBytes") => Some((
            "unary",
            vec![
                text("workspaceFileScopeId", true),
                any("location", true),
                any("options", false),
            ],
            true,
        )),
        ("workspaceFiles", "stat" | "list") => Some((
            "unary",
            vec![text("workspaceFileScopeId", true), any("location", true)],
            true,
        )),
        // The dsh 0.4 sixth RPC: the ripgrep name/path search over one
        // authorized directory; `request` carries the query, exclusions
        // and hidden/ignore switches validated by the adapter.
        ("workspaceFiles", "search") => Some((
            "unary",
            vec![
                text("workspaceFileScopeId", true),
                any("location", true),
                any("request", true),
            ],
            true,
        )),
        // The schedule rows read the dsh 0.4 Host-wide `@Remote` request
        // shapes verbatim: `create` and `edit` carry the request fields
        // directly, `list` carries the optional page fields, and the
        // id-bearing faces carry `id` (history adds `limit`/`before`).
        ("schedule", "create") => Some((
            "unary",
            vec![
                text("title", true),
                text("prompt", true),
                any("timing", true),
                any("target", false),
            ],
            false,
        )),
        ("schedule", "list") => Some((
            "unary",
            vec![
                boolean("active", false),
                integer("limit", false),
                integer("offset", false),
            ],
            false,
        )),
        ("schedule", "view" | "run") => Some(("unary", vec![text("id", true)], false)),
        ("schedule", "history") => Some((
            "unary",
            vec![
                text("id", true),
                integer("limit", true),
                text("before", false),
            ],
            false,
        )),
        ("schedule", "edit") => Some((
            "unary",
            vec![
                text("id", true),
                text("action", true),
                any("patch", false),
                any("expectedUpdatedAt", false),
            ],
            false,
        )),
        // The W4-c terminal rows: the dsh `lookup:agent` faces carry the
        // explicit `agentId` (the goals/commands judgment); `list` and
        // `retain` read the session id directly (the schedule rows'
        // explicit-sessionId judgment). `create` carries the request
        // object; `rename` validates the title server-side.
        ("terminal", "environment" | "shells") => {
            Some(("unary", vec![text("agentId", true)], true))
        }
        ("terminal", "list") => Some(("unary", vec![text("sessionId", true)], true)),
        ("terminal", "create") => Some((
            "unary",
            vec![text("agentId", true), any("request", true)],
            true,
        )),
        ("terminal", "rename") => Some((
            "unary",
            vec![text("agentId", true), text("id", true), text("title", true)],
            true,
        )),
        ("terminal", "handBack") => Some((
            "unary",
            vec![
                text("agentId", true),
                text("id", true),
                boolean("confirmed", true),
            ],
            true,
        )),
        ("terminal", "close") => {
            Some(("unary", vec![text("agentId", true), text("id", true)], true))
        }
        ("terminal", "retain") => Some((
            "stream",
            vec![text("sessionId", true), text("id", true)],
            true,
        )),
        ("terminal", "attach") => Some((
            "stream",
            vec![
                text("agentId", true),
                text("id", true),
                text("projection", false),
            ],
            true,
        )),
        // The terminal watch roster and the job list roster share the
        // same session-scoped stream descriptor shape.
        ("terminal", "watch") | ("job", "list") => {
            Some(("stream", vec![text("sessionId", true)], true))
        }
        // The W4-c job rows: the roster/observation streams and the
        // human kill (the request fields ride verbatim).
        ("job", "follow") => Some((
            "stream",
            vec![
                text("sessionId", false),
                text("jobId", true),
                any("from", false),
            ],
            true,
        )),
        ("job", "kill") => Some((
            "unary",
            vec![text("sessionId", true), text("jobId", true)],
            true,
        )),
        // The W5 feedback rows (appendix v3 §11.4): the request shapes
        // the dsh types.ts carries verbatim — the put carries the
        // desired item fields plus the observed version token; delete
        // the observed token; the session record the optional remark.
        //
        // The put's `ifVersion` is the dsh `MessageFeedbackVersion | null`
        // (a required field whose value may be `null` for the first
        // rating), which the fr-schema vocabulary cannot express (its
        // Union has no null alternative), so the descriptor declares the
        // opaque `any` kind and the roster adapter's `version_argument`
        // gate enforces the exact `null | non-empty string` face (the same
        // adapter-validated-nested-argument judgment `address`/`content`
        // follow).
        ("messageFeedback", "put") => Some((
            "unary",
            vec![
                text("sessionId", true),
                text("messageId", true),
                text("rating", true),
                text("note", false),
                text("category", false),
                any("ifVersion", true),
            ],
            false,
        )),
        ("messageFeedback", "delete") => Some((
            "unary",
            vec![
                text("sessionId", true),
                text("messageId", true),
                text("ifVersion", true),
            ],
            false,
        )),
        ("sessionFeedback", "record") => Some((
            "unary",
            vec![
                text("sessionId", true),
                text("text", false),
                text("category", false),
            ],
            false,
        )),
        // The W5 roster rows (appendix v3 §11.4): the request shapes the
        // dsh control types / picker seam / reference candidates carry
        // verbatim.
        ("subagents", "prompt") => Some((
            "unary",
            vec![
                text("requestId", true),
                text("parentSessionId", true),
                text("childSessionId", true),
                text("mode", true),
                text("delivery", true),
                any("content", true),
                text("clientTimeZone", false),
            ],
            false,
        )),
        ("subagents", "interruptByParent") => Some((
            "unary",
            vec![
                text("childSessionId", true),
                text("parentSessionId", true),
                text("mode", true),
            ],
            false,
        )),
        ("directoryPicker", "list") => Some(("unary", vec![text("path", false)], false)),
        ("directoryPicker", "createDirectory") => {
            Some(("unary", vec![text("path", true), text("name", true)], false))
        }
        ("sessionReferenceResolver", "remoteExportCandidates") => Some((
            "unary",
            vec![text("agentId", true), text("query", false)],
            true,
        )),
        ("officeKit", "render") => Some((
            "unary",
            vec![
                any("workspaceFileScope", true),
                text("path", true),
                text("priority", true),
            ],
            true,
        )),
        // The W5 plugin rows (appendix v3 §11.5): the request shapes the
        // dsh plugin-manager @Remote signatures carry verbatim. The
        // no-argument rows fold together (the directoryPicker pick /
        // office getGeneration shapes match).
        (
            "directoryPicker" | "officeKit" | "pluginInventory" | "pluginRegistryProbe",
            "pick" | "generation" | "list" | "fastest",
        )
        | ("pluginManager", "listVersionExemptions" | "listBundles" | "registries")
        | ("schedule", "catalog" | "deleteInactive" | "deliveryLimits") => {
            Some(("unary", Vec::new(), false))
        }
        ("pluginManager", "inspect") => Some(("unary", vec![text("spec", true)], false)),
        ("pluginManager", "installBundle") => Some((
            "unary",
            vec![text("spec", true), any("options", false)],
            false,
        )),
        ("pluginManager", "waitForInstall" | "cancelInstall") => {
            Some(("unary", vec![text("requestId", true)], false))
        }
        ("pluginManager", "setPluginEnabled") => {
            Some(("unary", vec![text("id", true), any("enabled", true)], false))
        }
        ("pluginManager", "setBundleEnabled") => Some((
            "unary",
            vec![text("name", true), any("enabled", true)],
            false,
        )),
        ("pluginManager", "setVersionExemption") => Some((
            "unary",
            vec![
                text("packageVersion", true),
                text("runtimeVersion", true),
                any("enabled", true),
                any("acceptRisk", false),
            ],
            false,
        )),
        ("pluginManager", "removeBundle") => Some(("unary", vec![text("name", true)], false)),
        _ => None,
    };
    if let Some((mode, params, session_scoped)) = roster {
        let mut document = json!({
            "namespace": namespace,
            "method": method,
            "mode": mode,
            "parameters": params.iter().map(param_document).collect::<Vec<_>>(),
            "cancellation": mode == "stream",
        });
        if session_scoped && let Some(map) = document.as_object_mut() {
            map.insert(
                "resources".to_owned(),
                json!({
                    "service": crate::plugin_shell::PLUGIN_NAME,
                    "method": fr_wire::services::web_api::METHOD_SESSION_RESOURCE,
                }),
            );
        }
        return document;
    }
    let (mode, params, session_scoped) = match (namespace, method) {
        ("commands", "list") | ("goals", "get") => ("unary", vec![text("agentId", true)], true),
        // The dsh `catalog()` takes no arguments (its `agentId`-bearing
        // sibling is `permissions`, not `catalog`).
        ("permissionPresets", "catalog") => ("unary", Vec::new(), true),
        ("commands", "execute") => (
            "unary",
            vec![
                text("agentId", true),
                text("line", true),
                any("submittedAttachments", false),
            ],
            true,
        ),
        ("goals", "edit") => (
            "unary",
            vec![
                text("agentId", true),
                any("ref", true),
                any("request", true),
            ],
            true,
        ),
        ("goals", "pause" | "resume" | "complete" | "clear") => {
            ("unary", vec![text("agentId", true), any("ref", true)], true)
        }
        // The create shape shares edit's (agentId, request) reader but
        // carries no `ref`; the fileUploads row shares the identical shape.
        ("userQuestions", "answer") => (
            "unary",
            vec![
                text("agentId", true),
                text("callId", true),
                any("answer", true),
            ],
            true,
        ),
        ("userQuestions", "attachWait") => (
            "stream",
            vec![text("agentId", true), text("callId", true)],
            true,
        ),
        ("skills", "list") => ("unary", vec![text("sessionId", true)], true),
        ("fileReferences", "list") => (
            "unary",
            vec![text("agentId", true), text("query", true)],
            true,
        ),
        ("goals", "remoteExportCreate") | ("fileUploads", "upload") => (
            "unary",
            vec![text("agentId", true), any("request", true)],
            true,
        ),
        ("sessionStatus", "mark") => (
            "unary",
            vec![text("sessionId", true), any("action", true)],
            true,
        ),
        ("sessionStatus", "follow") | ("mcpManager" | "sessionAutoResume", "watch") => {
            ("stream", Vec::new(), false)
        }
        ("mcpManager", "restart" | "probe") => ("unary", vec![text("name", true)], false),
        ("sessionAutoResume", "decide") => ("unary", vec![any("decision", true)], false),
        _ => ("unary", Vec::new(), false),
    };
    let mut document = json!({
        "namespace": namespace,
        "method": method,
        "mode": mode,
        "parameters": params.iter().map(param_document).collect::<Vec<_>>(),
        "cancellation": mode == "stream",
    });
    if session_scoped && let Some(map) = document.as_object_mut() {
        map.insert(
            "resources".to_owned(),
            json!({
                "service": crate::plugin_shell::PLUGIN_NAME,
                "method": fr_wire::services::web_api::METHOD_SESSION_RESOURCE,
            }),
        );
    }
    document
}

/// Every interaction/aux descriptor (one row per `AUX_NAMESPACES` entry).
#[must_use]
pub fn aux_descriptors() -> Vec<Value> {
    AUX_NAMESPACES
        .iter()
        .map(|(namespace, method)| aux_method_document(namespace, method))
        .collect()
}

/// The exported methods as `(name, is_stream)` pairs (the table-and-dispatcher
/// drift check reads this).
#[must_use]
pub fn exported_methods() -> Vec<(&'static str, bool)> {
    METHODS
        .iter()
        .map(|method| (method.name, method.mode == "stream"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{AUX_NAMESPACES, NAMESPACE, descriptors, exported_methods};

    /// The unary methods W2-b shipped (the set a missing descriptor would make
    /// unreachable behind `gateway/invocation-unavailable`).
    const W2B_UNARY: &[&str] = &[
        "list",
        "events",
        "projections",
        "create",
        "rename",
        "fork",
        "prompt",
        "cancel",
        "updateQueue",
        "selectModel",
        "canOpenWorkspacePath",
        "workspacePathApplications",
        "openWorkspacePath",
    ];

    /// dsh `session-history-events`: the deprecated `session/page` alias is
    /// gone and `session/events` is the W2B unary history method.
    #[test]
    fn session_page_is_no_longer_a_descriptor() {
        let names: Vec<&str> = exported_methods().iter().map(|(name, _)| *name).collect();
        assert!(
            !names.contains(&"page"),
            "session/page is removed: {names:?}"
        );
        assert!(names.contains(&"events"), "session/events is exported");
        assert!(W2B_UNARY.contains(&"events"));
    }

    #[test]
    fn the_descriptor_table_covers_every_exported_method() {
        let exported = exported_methods();
        let names: Vec<&str> = exported.iter().map(|(name, _)| *name).collect();
        for unary in W2B_UNARY {
            assert!(names.contains(unary), "missing unary descriptor {unary}");
        }
        // W2-c2 adds the attachment unary and the control stream.
        assert!(
            names.contains(&"attachment"),
            "missing unary descriptor attachment"
        );
        assert!(
            names.contains(&"control"),
            "missing stream descriptor control"
        );
        assert!(
            names.contains(&"follow"),
            "missing stream descriptor follow"
        );
        assert!(
            names.contains(&"searchStream"),
            "missing stream descriptor searchStream"
        );
        assert!(
            !names.contains(&"search"),
            "the unary session/search endpoint is removed"
        );
        assert!(
            !names.contains(&"modelCatalog") && !names.contains(&"initializeDefaultModel"),
            "the 0.4 models namespace owns catalog/initializeDefaultModel, not session"
        );
        let aux: Vec<(&str, &str)> = AUX_NAMESPACES.to_vec();
        assert!(aux.contains(&("models", "catalog")));
        assert!(aux.contains(&("models", "initializeDefaultModel")));
        // Exactly three methods are streams after the searchStream move.
        let mut streams: Vec<&str> = exported
            .iter()
            .filter(|(_, is_stream)| *is_stream)
            .map(|(name, _)| *name)
            .collect();
        streams.sort_unstable();
        assert_eq!(streams, vec!["control", "follow", "searchStream"]);
    }

    #[test]
    fn every_descriptor_names_the_session_namespace_and_a_mode() {
        for document in descriptors() {
            assert!(document["namespace"].as_str().is_some());
            assert!(matches!(
                document["mode"].as_str(),
                Some("unary" | "stream")
            ));
            assert!(document["method"].as_str().is_some());
            assert!(document["parameters"].as_array().is_some());
        }
        // The `session` rows keep their namespace; the W2-e aux rows name
        // one of the six aux namespaces.
        for document in descriptors() {
            let namespace = document["namespace"].as_str().expect("namespace");
            assert!(
                namespace == NAMESPACE || AUX_NAMESPACES.iter().any(|(name, _)| *name == namespace),
                "namespace {namespace} is neither session nor an aux row"
            );
        }
    }

    #[test]
    fn stream_descriptors_carry_cancellation_every_other_kind_does_not() {
        for document in descriptors() {
            let is_stream = document["mode"] == "stream";
            assert_eq!(
                document["cancellation"].as_bool(),
                Some(is_stream),
                "cancellation follows the mode for {}",
                document["method"]
            );
        }
    }

    #[test]
    fn every_parameter_carries_a_supported_wire_kind() {
        // The gateway's `WireSchema` accepts these five kinds; a descriptor
        // that named anything else would be refused at registration.
        for document in descriptors() {
            for parameter in document["parameters"].as_array().expect("parameters") {
                let kind = parameter["schema"]["kind"].as_str().expect("kind");
                assert!(
                    matches!(kind, "string" | "integer" | "number" | "boolean" | "any"),
                    "unsupported wire kind {kind}"
                );
                assert!(parameter["wire"].as_str().is_some_and(|w| !w.is_empty()));
            }
        }
    }
}
