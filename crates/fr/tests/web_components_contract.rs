// Rust guideline compliant 2026-11-25
//! The W1-e-3 core-face components contract (the REQ-FR-WEB-COMPONENTS slice
//! of the M5 web entry; appendix v3 §12 W1-e row).
//!
//! The spec verification face binds `Rust` (the 2026-11-24 user decision);
//! the TS behavior face runs behind `scripts/checks/check-web.sh`
//! (`web/tests/components/components.test.ts`). Every probe here reads the
//! `web/src/**` sources and asserts the wire shapes against the real
//! `fr-wire` tables — the `FORWARDED_EVENTS` whitelist projection, the
//! approval vocabulary (`fr-approval`'s wire words), the gateway stream
//! frame names — never a free-form string guess, and every probe is nodeless
//! (the four-gate stays a pure `cargo` face).

use std::path::Path;

use fr_wire::services::forwarded_events::{EventMode, EventProvision, FORWARDED_EVENTS};

/// The repository root (this file sits at `crates/fr/tests/`).
fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/fr is two levels below the root")
}

fn read_web(path: &str) -> String {
    // M4 split App.tsx into a composition root + app/* hooks + session/
    // timeline-view-model; source probes still address the former monolithic
    // surface, so present the same logical file in effect order.
    if path == "src/App.tsx" {
        let mut text = String::new();
        for part in [
            "src/App.tsx",
            "src/app/use-session-stream.ts",
            "src/app/use-workspace-shell.ts",
            "src/app/use-session-actions.ts",
            "src/app/use-session-drafts.ts",
            "src/app/use-session-presets.ts",
            "src/app/use-session-shortcuts.ts",
            "src/app/use-session-rows.ts",
            "src/app/use-goal-live.ts",
            "src/app/use-session-commands.ts",
            "src/app/use-approval-question-bridge.ts",
            "src/app/use-session-surface.tsx",
            "src/app/AppView.tsx",
            "src/session/timeline-view-model.ts",
        ] {
            let full = repo_root().join("web").join(part);
            text.push_str(
                &std::fs::read_to_string(&full)
                    .unwrap_or_else(|error| panic!("source read {}: {error}", full.display())),
            );
            text.push('\n');
        }
        return text;
    }
    let full = repo_root().join("web").join(path);
    std::fs::read_to_string(&full)
        .unwrap_or_else(|error| panic!("source read {}: {error}", full.display()))
}

// ---------------------------------------------------------------------------
// Rule: api-surface — the session call face composes the transport caller
// ---------------------------------------------------------------------------

/// The session api module composes `RpcCaller('/api')` calls with the dsh
/// `{args}` wire wrapper, posts the dsh prompt envelope verbatim
/// (`requestId`/`mode`/`content`/`clientTimeZone`), and raises the failure
/// triple instead of fabricating a success.
#[test]
fn the_session_api_surface_composes_the_transport_caller() {
    let rpc = read_web("src/api/rpc.ts");
    // The channel is the `/api` face and the caller composes `rpc.call`.
    assert!(
        rpc.contains("' /api'") || rpc.contains("\"/api\"") || rpc.contains("'/api'"),
        "the session api must ride the /api channel"
    );
    assert!(
        rpc.contains("rpc.call(API_CHANNEL, endpoint"),
        "every session call composes the transport RpcCaller"
    );
    // The dsh `{args}` wrapper (fr-wire `JsonRequest::args` enforces the
    // single-key object; the gateway refuses anything else).
    assert!(
        rpc.contains("{ args }"),
        "the wire payload must wrap the arguments document as {{args}}"
    );
    // The dsh prompt envelope fields (REQ-FR-WEB-COMPONENTS-3; dsh
    // `SessionPromptRequest` verbatim).
    for field in ["requestId", "mode", "content", "clientTimeZone"] {
        assert!(
            rpc.contains(field),
            "the prompt envelope must carry {field}"
        );
    }
    // The unwrapping raises the structured triple (`ApiError` carries code,
    // message, details) — no fabricated success path.
    let api_index = read_web("src/api/index.ts");
    assert!(
        api_index.contains("ApiError"),
        "the api layer must expose the structured failure error"
    );
    assert!(
        rpc.contains("result.error.code"),
        "the unwrap path must raise the backend code verbatim"
    );
    // The browser IANA zone source (the dsh canonical clientTimeZone).
    assert!(
        rpc.contains("Intl.DateTimeFormat"),
        "clientTimeZone must come from the browser IANA face"
    );
}

/// The app assembly starts the mux carrier before the ladder (the `$events`
/// generation itself opens through the mux: a carrier that starts only in an
/// `onConnected` sink deadlocks the first generation), and the prompt path
/// carries the double-submit gate.
#[test]
fn the_app_assembly_starts_the_mux_before_the_ladder() {
    let app = read_web("src/App.tsx");
    // The carrier start is unconditional in the mount effect (before any
    // ladder generation can open through it).
    assert!(
        app.contains("client.mux.start()"),
        "the app must start the mux carrier at assembly"
    );
    let mount = app
        .split("useEffect(")
        .nth(1)
        .expect("the app carries mount effects");
    let head = &mount[..mount.len().min(2400)];
    assert!(
        head.contains("mux.start()"),
        "the mux start belongs to the mount effect, before the ladder"
    );
    assert!(
        !head.contains("controller.start()"),
        "the ladder start rides its own created-gated effect, not the mount one"
    );
    // The prompt gate: an in-flight prompt blocks re-submission.
    assert!(
        app.contains("prompting") && app.contains("setPrompting(promptingRef.current > 0)"),
        "the prompt path must carry the in-flight double-submit gate"
    );
    // An answerer replacement (dispose) fails open waterfall cards closed.
    assert!(
        app.contains("failOpenWaterfalls()"),
        "the teardown must settle ghost cards to the unavailable state"
    );
    // The composer gates Enter on the IME composition state (the sample's
    // `data-composer-composing` guard).
    let composer = read_web("src/components/Composer.tsx");
    assert!(
        composer.contains("isComposing") || composer.contains("composing"),
        "the composer must guard the IME composition Enter"
    );
}

// ---------------------------------------------------------------------------
// Rule: api-surface — the timeline stream face consumes the session shapes
// ---------------------------------------------------------------------------

/// The stream api opens `session/follow` and `session/control` through the
/// mux (args-wrapped payloads), consumes the snapshot five-key opening frame
/// plus live event/assistant frames, and walks `hasMore` through
/// `session.page` — the dsh follow-first assembly.
#[test]
fn the_timeline_api_consumes_the_session_stream_shapes() {
    let stream = read_web("src/api/stream.ts");
    // The mux endpoints are the registered wire names (the gateway's
    // `parse_endpoint` accepts the slash form the descriptors register).
    assert!(
        stream.contains("'session/follow'"),
        "the follow stream must open the session/follow endpoint"
    );
    assert!(
        stream.contains("'session/control'"),
        "the control stream must open the session/control endpoint"
    );
    // The args-wrapped open payload (the gateway's stream-open gate reads
    // `payload.args` before the exact-named-args validation).
    assert!(
        stream.contains("{ args: request }") && stream.contains("{ args: {} }"),
        "stream opens must wrap the request document as {{args}}"
    );
    // The snapshot opening frame keys (dsh `SessionFollowFrame['snapshot']`).
    for key in ["header", "cursor", "records", "hasMore", "projections"] {
        assert!(
            stream.contains(key),
            "the snapshot parse must gate the {key} key"
        );
    }
    // Live frames: durable events and assistant start/chunk/end.
    assert!(
        stream.contains("'assistant-stream'"),
        "the follow face must classify assistant-stream frames"
    );
    for kind in ["start", "chunk", "end"] {
        assert!(
            stream.contains(&format!("'{kind}'")),
            "assistant frames must gate the {kind} kind"
        );
    }
    // The page walk (dsh `ui-plan/plan-resource.ts` precedent: throughSeq
    // from the snapshot cursor, beforeSeq for the earlier cut).
    assert!(
        stream.contains("page(") && stream.contains("throughSeq") && stream.contains("beforeSeq"),
        "hasMore must walk earlier pages through session.page"
    );
    // The control faces: baseline and projection replacement frames.
    assert!(
        stream.contains("'baseline'") && stream.contains("'projection'"),
        "the control face must parse the baseline and projection frames"
    );
    // A business stream never re-drives the generation: no reconnect call in
    // the stream face code (only doc comments name the word; the ladder is
    // wired exclusively in connection.ts from the $events generation source).
    let code_only = stream
        .lines()
        .filter(|line| {
            !line.trim_start().starts_with('*')
                && !line.contains("/*")
                && !line.trim_start().starts_with("//")
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !code_only.contains("reconnect"),
        "the stream face must not drive the generation ladder"
    );
}

// ---------------------------------------------------------------------------
// Rule: api-surface — the error rows render backend failures verbatim
// ---------------------------------------------------------------------------

/// The components render the backend error codes verbatim (`session/agent-busy`,
/// `gateway/internal`, `gateway/bad-request` travel to a rendered error line)
/// and never fabricate a success.
#[test]
fn error_surfaces_render_backend_failure_rows_verbatim() {
    let app = read_web("src/App.tsx");
    // The prompt busy error renders through the composer's error line (the
    // code and message both travel; the send button stays usable for a retry).
    assert!(
        app.contains("setBusyError"),
        "the prompt path must surface the busy refusal"
    );
    assert!(
        app.contains("error.code") && app.contains("error.message"),
        "error lines must carry the backend code and message verbatim"
    );
    let composer = read_web("src/components/Composer.tsx");
    assert!(
        composer.contains("busyError") && composer.contains("data-error"),
        "the composer must render the busy error line"
    );
    let list = read_web("src/components/SessionList.tsx");
    assert!(
        list.contains("searchStatus") && list.contains("error"),
        "the session list must render its read failure verbatim"
    );
    let flow = read_web("src/components/ChatFlow.tsx");
    assert!(
        flow.contains("terminal") && flow.contains("error"),
        "the timeline must render its stream terminal error verbatim"
    );
}

// ---------------------------------------------------------------------------
// Rule: api-surface — the connection state drives the frame chrome
// ---------------------------------------------------------------------------

/// The recovery ladder state disables the send button on `disconnected` and
/// restores it on `connected`; a stream terminal never re-drives the ladder
/// (the `$events` generation is the sole source).
#[test]
fn connection_state_surfaces_drive_the_frame_chrome() {
    let composer = read_web("src/components/Composer.tsx");
    assert!(
        composer.contains("'disconnected'"),
        "the composer must gate the send button on the disconnected state"
    );
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("onStateChange"),
        "the app must bind the ladder state sinks"
    );
    let connection = read_web("src/api/connection.ts");
    assert!(
        connection.contains("generationSource"),
        "the $events client must be the only generation source"
    );
    // The controller is constructed from the events source, not a stream one.
    assert!(
        connection.contains("events.generationSource"),
        "the ladder must consume the $events generation source"
    );
}

// ---------------------------------------------------------------------------
// Rule: events-registry — the whitelist projection (equality with fr-wire)
// ---------------------------------------------------------------------------

/// The frontend registry projects the fr-wire `FORWARDED_EVENTS` table: all
/// 28 names verbatim, the live emit rows subscribe, the two waterfall rows
/// route to the card answerer, and the dead/excluded names never register.
#[test]
fn the_forwarded_event_registry_projects_the_fr_wire_whitelist() {
    let registry = read_web("src/api/events.ts");
    // Every fr-wire name appears verbatim in the TS table.
    for row in FORWARDED_EVENTS {
        assert!(
            registry.contains(&format!("'{}'", row.event)),
            "the TS registry must carry the wire name '{}' verbatim",
            row.event
        );
    }
    assert_eq!(
        FORWARDED_EVENTS.len(),
        28,
        "the wire table is the 28-row dsh whitelist"
    );
    // The live/new-emit emit rows register through `subscribe`.
    let live_rows: Vec<&str> = FORWARDED_EVENTS
        .iter()
        .filter(|row| row.provision.is_forwarded_emit(row.mode))
        .map(|row| row.event)
        .collect();
    assert_eq!(
        live_rows.len(),
        13,
        "this build forwards thirteen live emit rows (5 live + 5 api-session + settings/document-updated + agent-preset/selected + llm/adapters-updated + schedule/changed)"
    );
    assert!(
        registry.contains("subscribe("),
        "the registry must subscribe the live emit rows"
    );
    for name in &live_rows {
        assert!(
            registry.contains(&format!("'{name}'")),
            "the live row {name} must be in the registration table"
        );
    }
    // The two waterfall rows route to the answerer, never an emit subscription.
    let waterfalls = FORWARDED_EVENTS
        .iter()
        .filter(|row| row.mode == EventMode::Waterfall)
        .count();
    assert_eq!(
        waterfalls, 2,
        "the dsh table carries exactly two waterfalls"
    );
    // Dead/excluded names sit in the table only as non-registering rows: the
    // registration loop skips them (the `Dead` route guard).
    assert!(
        registry.contains("EventRoute.Dead") && registry.contains("continue"),
        "the registration loop must skip dead rows"
    );
    let dead_rows: Vec<&str> = FORWARDED_EVENTS
        .iter()
        .filter(|row| !row.provision.is_forwarded_emit(row.mode) && row.mode == EventMode::Emit)
        .map(|row| row.event)
        .collect();
    for name in dead_rows {
        assert!(
            registry.contains(&format!("'{name}'")),
            "the dead name {name} stays in the name table (it must exist to be ignored)"
        );
    }
    // The five api-session rows map to the list refresh.
    assert!(
        registry.contains("api-session/added") && registry.contains("SessionList"),
        "the api-session rows must route to the session-list refresh"
    );
}

// ---------------------------------------------------------------------------
// Rule: events-registry — the question card answers shape
// ---------------------------------------------------------------------------

/// The question card replies the `{answers:[{id,selected,custom?}]}` document
/// the backend `question_reply` claims (a `result` carrying `value.answers`).
#[test]
fn the_question_card_answers_shape_matches_the_wire() {
    let card = read_web("src/components/questions/QuestionComposer.tsx");
    assert!(
        card.contains("answers"),
        "the question card must reply the answers array"
    );
    for field in ["id", "selected"] {
        assert!(card.contains(field), "each answer item must carry {field}");
    }
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("kind: 'result'") && app.contains("value: { answers }"),
        "the reply outcome must be the result shape carrying value.answers"
    );
    // The backend claim shape (the answerer reads outcome.value.answers as an
    // array; anything else delegates) — the frontend reply must be exactly it.
    let wait = read_web_restricted("crates/fr-web-answerer/src/wait.rs");
    assert!(
        wait.contains("value.answers") || wait.contains("\"answers\""),
        "the backend question_reply claims the answers array (wire anchor)"
    );
}

// ---------------------------------------------------------------------------
// Rule: sample-fidelity — the geometry anchors and the approval vocabulary
// ---------------------------------------------------------------------------

/// The component sources carry the sample-page geometry class anchors and the
/// dsh display-title chain (title absent -> cwd basename -> id), with the
/// The dsh ui-user-questions / ui-approval port anchors on the composer and the
/// approval panel (split out to keep the geometry probe within the line cap).
fn assert_waterfall_card_anchors() {
    let card = read_web("src/components/questions/QuestionComposer.tsx");
    for anchor in [
        "css.frame",
        "css.card",
        "css.options",
        "css.option",
        "css.footer",
        "css.progress",
        "css.eyebrow",
    ] {
        assert!(
            card.contains(anchor),
            "the question composer must carry the dsh anchor {anchor}"
        );
    }
    let approval = read_web("src/components/approval/ApprovalPanel.tsx");
    for anchor in [
        "css.strip",
        "css.card",
        "css.body",
        "css.headline",
        "css.actionRow",
    ] {
        assert!(
            approval.contains(anchor),
            "the approval panel must carry the dsh anchor {anchor}"
        );
    }
}

/// H6 consumes the durable todos projection, and old tool calls retain their
/// recorded list. The frame collapses to the rail below dsh's 1024 breakpoint.
#[test]
fn the_todo_panel_and_responsive_sidebar_anchor_to_live_session_state() {
    let app = read_web("src/App.tsx");
    assert!(app.contains("useProjection(selectedId, 'todos')"));
    assert!(app.contains("ref={sidebarCollapse.frameRef}"));
    assert!(app.contains("<TodoPanel todos={todosProjection ?? []}"));
    let panel = read_web("src/components/TodoPanel.tsx");
    assert!(panel.contains("if (todos.length === 0) return null"));
    assert!(panel.contains("item.status === 'in_progress'"));
    assert!(panel.contains("css.list"));
    let flow = read_web("src/components/ChatFlow.tsx");
    assert!(flow.contains("todoHistoryOf(props.timeline.events)"));
    assert!(flow.contains("hasMore: props.timeline.hasMore"));
    let history = read_web("src/components/tool/models/todo-history.ts");
    assert!(history.contains("scalarOf(data, 'subCallId')"));
    let collapse = read_web("src/components/use-sidebar-collapse.ts");
    assert!(collapse.contains("const SIDEBAR_AUTO_COLLAPSE = 1024"));
    assert!(collapse.contains("new ResizeObserver(measure)"));
    assert!(collapse.contains("if (open && viewport < SIDEBAR_AUTO_COLLAPSE)"));
}

#[test]
/// `SHOW_MORE` watermark at the sample's base of 5.
fn component_sources_carry_the_sample_geometry_anchors() {
    // Sidebar / list anchors (sample index.html verbatim class names).
    let sidebar = read_web("src/components/Sidebar.tsx");
    for class in [
        "sidebarCol",
        "sbRoot",
        "logoRow",
        "brandName",
        "newSession",
        "panelList",
        "wbRoot",
        "sectionHeader",
        "listArea",
    ] {
        assert!(
            sidebar.contains(class),
            "the sidebar must carry the sample class {class}"
        );
    }
    let list = read_web("src/components/SessionList.tsx");
    for class in [
        "sessionRow",
        "rowTitle",
        "sessionOverflowButton",
        "searchStatus",
        "groupSection",
        "projectRow",
    ] {
        assert!(
            list.contains(class),
            "the session list must carry the sample class {class}"
        );
    }
    // Timeline anchors. `turnProcess` (the sample's completed-run statistics
    // fold) is deliberately absent: this slice has no per-run duration/step
    // accounting to render and inventing the copy was a review finding.
    let flow = read_web("src/components/ChatFlow.tsx");
    for class in [
        "chatColumn",
        "flowItem",
        "flowUserRow",
        "userBubble",
        "userMeta",
        "flowItemResponse",
        "shimmer",
        "toolRoot",
    ] {
        assert!(
            flow.contains(class),
            "the chat flow must carry the sample class {class}"
        );
    }
    // Composer anchors. The seat wrapper (`composerSeat`) is the App-level
    // conversation region (dsh `ConversationContent` seat), distinct from the
    // `InputBar` stack (`composerStack`/`inputCard`/…); both halves exist.
    let composer = read_web("src/components/Composer.tsx");
    for class in [
        "composerStack",
        "inputCard",
        "inputScroll",
        "placeholder",
        "primary",
    ] {
        assert!(
            composer.contains(class),
            "the composer must carry the sample class {class}"
        );
    }
    let app_shell = read_web("src/App.tsx");
    assert!(
        app_shell.contains("composerSeat"),
        "the conversation region must carry the sample class composerSeat"
    );
    // Approval/question anchors (the dsh ui-approval / ui-user-questions port):
    // the composer carries the question-card frame/card/options/footer anchors,
    // the approval panel the warn strip + decision action row.
    assert_waterfall_card_anchors();
    // Toast anchors.
    let toasts = read_web("src/components/Toasts.tsx");
    for class in ["toastWrap", "toast"] {
        assert!(
            toasts.contains(class),
            "the toast surface must carry the sample class {class}"
        );
    }
    // The display-title chain and the watermark base.
    let presentation = read_web("src/components/presentation.ts");
    assert!(
        presentation.contains("displayTitleOf") && presentation.contains("workspaceTitleOf"),
        "the title chain must be the dsh displayTitleOf transcription"
    );
    assert!(
        presentation.contains("WATERMARK_BASE = 5"),
        "the SHOW_MORE watermark starts at the sample's base of 5"
    );
    assert!(
        presentation.contains("dotRunning") && presentation.contains("dotCompleted"),
        "the status dots map to the sample dotClass vocabulary"
    );
}

/// The assistant message body (`assistantRoot`/`assistantBody`) renders through
/// the `AssistantMarkdown` block renderer (Phase 1: `ChatFlow` delegates the
/// body to it), so those class anchors live in that owner, not in `ChatFlow`.
#[test]
fn the_assistant_body_anchors_live_in_the_markdown_renderer() {
    let assistant = read_web("src/components/AssistantMarkdown.tsx");
    for class in ["assistantRoot", "assistantBody"] {
        assert!(
            assistant.contains(class),
            "the assistant body must carry the sample class {class}"
        );
    }
}

/// The approval decision words are the dsh `ApprovalDecision` pair verbatim
/// (`allowed-once` / `rejected`), the reply outcome is the `result` shape
/// carrying `value.answer` (the backend `approval_reply` reads it), and a
/// broken/aborted chain settles the card to the unavailable presentation —
/// never a fabricated success.
#[test]
fn the_approval_vocabulary_and_outcome_shapes_match_the_wire() {
    let card = read_web("src/components/approval/ApprovalPanel.tsx");
    assert!(
        card.contains("'allowed-once'") && card.contains("'rejected'"),
        "the decision words must be the dsh ApprovalDecision pair verbatim"
    );
    // The wire `data` envelope: the timeline readers unfold `event.data`
    // before reading payload fields (fr-wire serializes type/seq/time/data).
    // Phase 2 moved the derivation out of ChatFlow into `timeline.ts`, so the
    // payload unfold lives there now.
    let timeline = read_web("src/components/timeline.ts");
    assert!(
        timeline.contains("event.data") || timeline.contains("payloadOf"),
        "the timeline readers must read the payload through the data envelope"
    );
    // The approval card reads the wire's snake_case tool field (the waterfall
    // request crosses verbatim; the naming exemption is protocol-side).
    let card = read_web("src/components/approval/ApprovalSeat.tsx");
    assert!(
        card.contains("tool_name"),
        "the approval card must read the wire key tool_name (verbatim crossing)"
    );
    // The wire anchor: fr-approval's vocabulary words.
    let approval = read_web_restricted("crates/fr-approval/src/lib.rs");
    for word in ["allowed-once", "rejected", "unavailable"] {
        assert!(
            approval.contains(word),
            "fr-approval's wire vocabulary carries {word} (the frontend words are its projection)"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule: web-gate-live — the probes never shell out
// ---------------------------------------------------------------------------

/// Every probe in this file reads repository files only: no process spawn
/// shapes, no node/npm faces (the four-gate stays nodeless).
#[test]
fn the_component_contract_probes_never_shell_out() {
    let self_source = read_web_restricted("crates/fr/tests/web_components_contract.rs");
    // The banned shapes are concatenated so this probe does not match itself.
    let banned = ["Command", "::new", "process", "npx ", "npm "];
    let command_shape = banned[0].to_owned() + banned[1];
    let process_shape = banned[2].to_owned() + "::" + banned[1];
    assert!(
        !self_source.contains(&command_shape),
        "the contract probes must never spawn a process"
    );
    assert!(
        !self_source.contains(&process_shape),
        "the contract probes must never touch the process face"
    );
    for banned_call in [banned[3], banned[4]] {
        // The banned node-runner call names are checked against every *other*
        // file this suite reads (self-match excluded: this test's own source
        // necessarily names them in this loop).
        for path in [
            "src/api/rpc.ts",
            "src/api/stream.ts",
            "src/api/events.ts",
            "src/api/connection.ts",
            "src/state/app-store.ts",
            "src/components/presentation.ts",
            "src/components/SessionList.tsx",
            "src/components/ChatFlow.tsx",
            "src/components/Composer.tsx",
            "src/components/questions/QuestionComposer.tsx",
            "src/components/approval/ApprovalPanel.tsx",
            "src/components/Toasts.tsx",
            "src/App.tsx",
        ] {
            let source = read_web(path);
            assert!(
                !source.contains(banned_call),
                "{path} must not carry a node-runner call ({banned_call})"
            );
        }
    }
    // The read faces are the two pure helpers (web/ and a restricted crates/
    // read); no other process surface exists.
    assert!(
        self_source.contains("fn read_web") && self_source.contains("fn read_web_restricted"),
        "the probes read sources through the two file-only helpers"
    );
}

/// Reads one file under `crates/` (the wire-shape anchor reads; still nodeless).
fn read_web_restricted(path: &str) -> String {
    let full = repo_root().join(path);
    std::fs::read_to_string(&full)
        .unwrap_or_else(|error| panic!("source read {}: {error}", full.display()))
}

/// The gateway event-vocabulary cross-check the registry rides: the wire
/// table's emit rows are the broadcast vocabulary (a compile-time fact this
/// probe re-states so the test file fails if the wire table shrinks).
#[test]
fn the_wire_table_shape_is_the_28_row_dsh_whitelist() {
    assert_eq!(FORWARDED_EVENTS.len(), 28);
    let emits = FORWARDED_EVENTS
        .iter()
        .filter(|row| row.mode == EventMode::Emit)
        .count();
    let waterfalls = FORWARDED_EVENTS
        .iter()
        .filter(|row| row.mode == EventMode::Waterfall)
        .count();
    assert_eq!(emits + waterfalls, 28);
    assert_eq!(waterfalls, 2);
    // The five api-session rows are all live/new-emit emit rows with a
    // session resource declared.
    assert_eq!(
        FORWARDED_EVENTS
            .iter()
            .filter(|row| row.event.starts_with("api-session/"))
            .count(),
        5
    );
    for row in FORWARDED_EVENTS
        .iter()
        .filter(|row| row.event.starts_with("api-session/"))
    {
        assert!(
            row.provision == EventProvision::NewEmit || row.provision == EventProvision::Live,
            "an api-session row must be provisioned in this build"
        );
    }
}

/// W6-g (PRD 18.5 item 3): the timeline renders the reasoning disclosure the
/// sample `thinkRow` draws. The text-only reader (`contentText`) dropped every
/// `reasoning` block, so a reasoning-only assistant message rendered an empty
/// body. The row is transcribed value for value from the sample: the five class
/// roots and the think glyph's three-path 14px artwork.
#[test]
fn the_web_components_contract_pins_the_reasoning_row_anchors() {
    let flow = read_web("src/components/ChatFlow.tsx");
    for class in [
        "reasoningRoot",
        "reasoningTitle",
        "reasoningSummary",
        "reasoningSummaryText",
        "thinkBody",
    ] {
        assert!(
            flow.contains(class),
            "the chat flow must carry the sample reasoning class {class}"
        );
    }
    // The message branch reads `reasoning` blocks (not just `text`); the first
    // non-empty line is the collapsed summary. Phase 2 moved block reading to
    // `timeline.ts` (the `blocksOf` parse); the disclosure chrome stays here.
    let timeline = read_web("src/components/timeline.ts");
    assert!(
        timeline.contains("record.type === 'reasoning'") || timeline.contains("'reasoning'"),
        "the timeline must read reasoning content blocks"
    );
    assert!(
        flow.contains("firstLineOf"),
        "the collapsed summary is the first non-empty line"
    );
    // The think glyph is the sample `thinkSvg`: a 14px box with the three
    // thinking paths (the crescent pair plus the centre dot).
    let icons = read_web("src/components/icons.tsx");
    assert!(
        icons.contains("IconThinkOutlineRegular"),
        "the reasoning row leads with the think glyph"
    );
    assert!(
        icons.contains("M7 1.8a3.6 3.6 0 0 1 3.6 3.6"),
        "the think glyph carries the sample `thinkSvg` artwork"
    );
}

// Rule: plan-goal — the W3-c plan chip, goal bar, projection store, and
// export wiring (REQ-FR-WEB-PLAN-GOAL-3/4/5; the sample geometry anchors
// and the wire facts, all nodeless source probes).
// ---------------------------------------------------------------------------

/// The plan chip and the goal bar carry the sample-page geometry class
/// anchors verbatim (sample index.html 474-490 / 614-622; the
/// plan-goal.css sheet is a byte-for-byte transcript of the sample's
/// planChip + goalDock families), and the projection store rides the dsh
/// `ProjectionValueStore` semantics (sequenced beats cached).
#[test]
fn the_web_components_contract_pins_the_plan_chip_anchors() {
    let chip = read_web("src/components/plan/PlanModeControl.tsx");
    for anchor in [
        "css.wrap",
        "css.chip",
        "css.glyph",
        "css.restGlyph",
        "css.hoverGlyph",
        "chip.label",
        "计划模式已开启，按下关闭",
        // The dsh visibility judgment: `pending ? !active : active`; an
        // absent value renders nothing (capability absent, never a guess).
        "plan.pending ? !plan.active : plan.active",
        "if (plan === undefined) return null",
    ] {
        assert!(chip.contains(anchor), "the plan chip must carry {anchor}");
    }
    // The exit rides `/plan off` over `commands.execute` (the dsh
    // `exitPlanMode` chain), the failure line stays presented.
    let exit = read_web("src/components/plan/PlanChip.tsx");
    for anchor in ["'/plan off'", "submittedAttachments: []"] {
        assert!(
            exit.contains(anchor),
            "the plan-chip exit face must carry {anchor}"
        );
    }
    // The projection-store semantics live in the TS face the chip reads.
    let store = read_web("src/state/projections.ts");
    for anchor in [
        "'sequenced'",
        "'cached'",
        "seq <= row.seq",
        // A cached write never lands over a sequenced row.
        "?.kind === 'sequenced') continue",
    ] {
        assert!(
            store.contains(anchor),
            "the projection store must carry {anchor}"
        );
    }
    // The control stream applies sequenced; the baselines/snapshots seed
    // cached (the value-source wiring in App).
    let app = read_web("src/App.tsx");
    assert!(
        app.contains(".apply(frame.key, frame.value, frame.seq)")
            && app.contains(".applyCached(frame.projections.values)"),
        "the control/follow value sources must feed the projection store"
    );
    // The dsh PlanModeControl.module.css carries the business-blue chip geometry.
    let sheet = read_web("src/components/plan/PlanModeControl.module.css");
    for rule in [".wrap {", ".chip {", "height: 28px;", "min-width: 34px;"] {
        assert!(
            sheet.contains(rule),
            "PlanModeControl.module.css must carry {rule}"
        );
    }
    // The sheet is imported by the entry.
    let main = read_web("src/main.tsx");
    assert!(
        main.contains("./styles/plan-goal.css"),
        "the entry must import the plan-goal sheet"
    );
}

/// The goal bar carries the sample `goalDock` family anchors and the dsh
/// `GoalBar` render judgment (complete/absent render nothing; armed shows
/// pause; paused or active-disarmed shows resume), the CAS ref rides the
/// projected `{id,revision}`, and the activation badge consumes the
/// `goal/activation-changed` subscription filtered by session.
#[test]
fn the_web_components_contract_pins_the_goal_bar_anchors() {
    let bar = read_web("src/components/goal/GoalBar.tsx");
    for anchor in [
        "data-goal-bar",
        "css.dock",
        "css.bar",
        "css.goalGlyph",
        "css.label",
        "css.objective",
        "css.actions",
        "css.iconBtn",
        "css.error",
        "css.editBar",
        // The dsh render judgment (the flat `GoalView` shape).
        "phase === 'complete'",
        "goal.id === clearedGoalId",
        // The dsh zh dictionary copy.
        "进行中的目标",
        "已暂停的目标",
        "受阻的目标",
        "恢复目标",
        // The reply-refresh face (the durable value follows the mutation).
        "onGoalRefreshed",
        // The CAS face over the goals.* methods.
        "goalsEdit",
        "goalsPause",
        "goalsResume",
        "goalsClear",
        // The double-CAS window guard.
        "pendingRef",
        // The edit-state reset on a new goal identity.
        "setClearedGoalId(null)",
    ] {
        assert!(bar.contains(anchor), "the goal bar must carry {anchor}");
    }
    // The activation subscription: the app filters by the selected session
    // and refreshes the badge (the dsh activation-source onActivation arm).
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("goal/activation-changed") && app.contains("setTimelineSink"),
        "the app must subscribe the activation edge through the timeline sink"
    );
    assert!(
        app.contains("goalsGet"),
        "the badge seed rides the goals.get live read"
    );
    // The dsh GoalBar.module.css carries the strip geometry.
    let sheet = read_web("src/components/goal/GoalBar.module.css");
    for rule in [".dock {", ".bar {", "height: 36px;", ".iconBtn {"] {
        assert!(sheet.contains(rule), "GoalBar.module.css must carry {rule}");
    }
}

/// The export wiring rides the W1-d exact route (`/api/session.export`
/// with the same-origin cookie), the failure presents and never downloads,
/// and the filename falls back to `session-<id>.zip`.
#[test]
fn the_web_components_contract_pins_the_export_wiring() {
    let rpc = read_web("src/api/rpc.ts");
    for anchor in [
        "/api/session.export?sessionId=",
        "encodeURIComponent",
        "credentials: 'include'",
        "session-${sessionId}.zip",
        "content-disposition",
        "UTF-8''",
    ] {
        assert!(
            rpc.contains(anchor),
            "the export helper must carry {anchor}"
        );
    }
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("downloadSessionExport") && app.contains("saveExportBlob"),
        "the export action composes the fetch and the browser save faces"
    );
    // The export surface is the `/export` slash command (dsh `label.export` =
    // 下载日志), not a composer-row chip — the command catalogue carries the
    // face and App's command dispatcher routes its token to `exportSession`.
    let catalogue = read_web("src/components/slash/catalogue.ts");
    assert!(
        catalogue.contains("下载日志"),
        "the slash catalogue carries the export command face"
    );
    assert!(
        app.contains("exportSession"),
        "the command dispatcher routes the export face to the export action"
    );
    let composer = read_web("src/components/Composer.tsx");
    assert!(
        !composer.contains("导出会话"),
        "the composer tools row carries no bare export chip (dsh has none; export is a slash command)"
    );
}

/// The W4-a workspace grouping face: the sidebar groups component and
/// the workspace api module exist with the sample geometry and the
/// follow/baseline consumption wiring; the vitest face (the workspace
/// test file) pins the same behavior facts.
#[test]
fn the_web_components_contract_pins_the_workspace_grouping_anchors() {
    // The component exists with the sample class anchors.
    let groups = read_web("src/components/WorkspaceGroups.tsx");
    for anchor in ["groupSection", "projectRow", "sessionRow", "filesBody"] {
        assert!(
            groups.contains(anchor),
            "the workspace face carries the sample anchor {anchor}"
        );
    }
    // The api module rides the /api channel with the workspace methods.
    let api = read_web("src/api/workspace.ts");
    for endpoint in [
        "workspace/create",
        "workspace/baseline",
        "workspaceFiles/read",
        "workspaceFiles/list",
    ] {
        assert!(
            api.contains(endpoint),
            "the workspace api carries {endpoint}"
        );
    }
    // The follow consumption face routes the baseline and increments.
    assert!(
        api.contains("runWorkspaceFollow") && api.contains("baseline"),
        "the follow run routes the baseline"
    );
    // The vitest face pins the same contract facts (the two faces
    // assert one contract — the W1-e-1 judgment).
    let test = read_web("tests/components/workspace.test.ts");
    assert!(
        test.contains("projectRow") && test.contains("workspace/follow")
            || test.contains("runWorkspaceFollow"),
        "the vitest face pins the grouping contract"
    );
}

/// The goal activation subscription reaches the frontend registry: the
/// events table still covers the 28 dsh names and the live rows register
/// `goal/activation-changed` (the vitest side pins the same count).
#[test]
fn the_web_components_contract_pins_the_goal_activation_subscription() {
    let events = read_web("src/api/events.ts");
    assert!(
        events.contains("'goal/activation-changed'"),
        "the events table must carry the activation edge"
    );
    // The vitest face asserts the same subscription facts (the two faces
    // assert one contract — the W1-e-1 judgment): the edge is subscribed
    // exactly once within the 12 live rows.
    let test = read_web("tests/components/plan-goal.test.ts");
    assert!(
        test.contains("goal/activation-changed") && test.contains("toHaveLength(1)"),
        "the vitest face pins the single activation-edge subscription"
    );
}

#[test]
fn the_web_components_contract_pins_the_schedule_catalog_anchors() {
    // The W4-b schedule face: the component sources carry the sample
    // geometry anchors and the shared-fixture consumption (the vitest
    // half pins the behavior; this Rust face pins the sources exist and
    // name the sample classes — the cargo-only TestVerifier judgment).
    let component = read_web("src/components/ScheduleCatalog.tsx");
    for anchor in [
        "schedTrigger",
        "schedMenu",
        "schedRowTask",
        "schedRowOverdue",
        "schedBody",
        "schedTitle",
        "schedMetadataOverdue",
        "schedDeleteButton",
        "定时任务",
    ] {
        assert!(
            component.contains(anchor),
            "the schedule catalog component carries the sample anchor {anchor}"
        );
    }
    // The changed-edge subscription rides the events face (the W4-b
    // flipped-live row).
    let events = read_web("src/api/events.ts");
    assert!(
        events.contains("'schedule/changed'"),
        "the events registry names the schedule edge"
    );
    assert!(
        !events.contains("'schedule/changed',\n  ]\n}\n\n/** The dead"),
        "the schedule edge must not sit in the dead list"
    );
    let live_section = events
        .split("const LIVE_EMIT_EVENTS: readonly string[] = [")
        .nth(1)
        .and_then(|rest| rest.split("];").next())
        .unwrap_or_default();
    assert!(
        live_section.contains("'schedule/changed'"),
        "the schedule edge is a live emit row: {live_section}"
    );
    // The fixture file exists and carries the overdue judgement rows the
    // vitest pins share (the protocol-fact-anchor judgment).
    let fixture = read_web("../web/test-fixtures/schedule-catalog.json");
    assert!(
        fixture.contains("schedule-overdue") && fixture.contains("schedule-future"),
        "the shared fixture carries both catalogue rows"
    );
}

// ---------------------------------------------------------------------------
// Rule: w4c-terminal-jobs — the terminal page and jobs menu faces (W4-c)
// ---------------------------------------------------------------------------

/// The W4-c faces: the terminal page carries the sample dockkit geometry
/// and the zh dictionary lines; the jobs menu carries the trigger/menu
/// anchors and the ui-jobs dictionary lines (the vitest half pins the
/// behavior; this Rust face pins the sources exist and name the sample
/// classes — the cargo-only `TestVerifier` judgment).
#[test]
fn the_web_components_contract_pins_the_terminal_page_anchors() {
    let page = read_web("src/components/TerminalPage.tsx");
    for anchor in [
        "dkStrip",
        "dkTab",
        "dkTabActive",
        "dkTabClose",
        "dkStripFill",
        "dkStripChrome",
        "dkAddTab",
        "termRoot",
        "termScreen",
        "termCursor",
        "termStatus",
        "termError",
        "新建终端",
        "连接已断开。",
        "重新连接",
        "终端数量已达上限",
    ] {
        assert!(
            page.contains(anchor),
            "the terminal page component carries the sample anchor {anchor}"
        );
    }
    let api = read_web("src/api/terminal.ts");
    for anchor in [
        "terminal/environment",
        "terminal/shells",
        "terminal/list",
        "terminal/create",
        "terminal/rename",
        "terminal/close",
        "terminal/retain",
        "terminal/attach",
        "TerminalCreateRequest",
        "WebTerminalInfo",
    ] {
        assert!(
            api.contains(anchor),
            "the terminal api names the wire face {anchor}"
        );
    }
    // The stylesheet transcription exists and names the terminal faces.
    let stylesheet = read_web("src/styles/terminal-jobs.css");
    assert!(
        stylesheet.contains(".dkStrip") && stylesheet.contains(".termScreen"),
        "the terminal stylesheet carries the sample geometry"
    );
}

#[test]
fn the_web_components_contract_pins_the_job_menu_anchors() {
    let menu = read_web("src/components/JobMenu.tsx");
    for anchor in [
        "jobTrigger",
        "jobMenu",
        "jobMenuBody",
        "jobSectionHeader",
        "jobRowLine",
        "jobRow",
        "jobMain",
        "jobPrimary",
        "jobLabel",
        "jobSecondary",
        "jobKind",
        "jobStatus",
        "jobDuration",
        "jobChevronBox",
        "jobStop",
        "jobRowSettled",
        "进行中",
        "已结束",
        "再次点击确认停止",
        "停止失败",
        "个后台任务运行中",
    ] {
        assert!(
            menu.contains(anchor),
            "the job menu component carries the sample anchor {anchor}"
        );
    }
    let api = read_web("src/api/jobs.ts");
    for anchor in [
        "job/kill",
        "job/list",
        "job/follow",
        "outputLimitBytes",
        "startedAt",
        "finishedAt",
        "spillPaths",
        "already-finished",
    ] {
        assert!(
            api.contains(anchor),
            "the jobs api names the wire face {anchor}"
        );
    }
}

/// The subagent read face (W5-e-2): the lineage switcher, the read-only
/// composer and the wire calls all carry the dsh faces and the sample's
/// copy verbatim.
#[test]
fn the_web_components_contract_pins_the_subagent_face_anchors() {
    let lineage = read_web("src/components/SubagentLineage.tsx");
    for anchor in [
        "saRoot",
        "saSwitcherTrigger",
        "saSwitcherTitle",
        "saTrigger",
        "saTriggerOpen",
        "saMenu",
        "subagentComposer",
        "subagentBadge",
        "子智能体会话",
        "切换子智能体：",
        "个子智能体",
        "一次性任务不支持后续消息",
        "读取子会话后才能确定是否可继续",
        "父会话当前不在线",
        "subagentCatalog",
    ] {
        assert!(
            lineage.contains(anchor),
            "the subagent shell anchor {anchor}"
        );
    }
    let tree = read_web("src/state/subagent-tree.tsx");
    for anchor in [
        "saMenuBody",
        "saNode",
        "saRow",
        "saClickarea",
        "saRowActivitySlot",
        "saDisclosure",
        "saContent",
        "saLabel",
        "saCurrentLabel",
        "saSummary",
        "正在加载子智能体…",
        "subagentCatalog",
    ] {
        assert!(tree.contains(anchor), "the subagent tree anchor {anchor}");
    }
    let api = read_web("src/api/subagents.ts");
    for anchor in [
        "subagents/prompt",
        "subagents/interruptByParent",
        "SubagentPromptRequest",
        "SubagentCatalogEntry",
        "continuable",
    ] {
        assert!(api.contains(anchor), "subagent wire face {anchor}");
    }
    // The catalogue projection wire shape (one entry per direct child), which
    // only exists because the registry now serves the owner-side view.
    assert!(
        api.contains("createdAt") && api.contains("catalogueOf"),
        "the subagents api decodes the catalogue wire rows"
    );
    let stylesheet = read_web("src/styles/subagent.css");
    assert!(
        stylesheet.contains(".saSwitcherTrigger") && stylesheet.contains(".saChildren"),
        "the subagent stylesheet carries the dsh lineage geometry"
    );
    // The sidebar hides child rows (the dsh `sessionVisible`).
    let sidebar = read_web("src/components/Sidebar.tsx");
    assert!(
        sidebar.contains("origin !== 'subagent'"),
        "the sidebar filters subagent rows out of the session list"
    );
}

/// The catalogue decoder accepts only wire-shaped rows: the pre-view host
/// fold shape (`{inheritedEventCount, head}`) must never decode as a
/// catalogue, and an unknown mode is dropped rather than rendered.
#[test]
fn the_web_components_contract_decodes_only_catalogue_shaped_rows() {
    let api = read_web("src/api/subagents.ts");
    for anchor in [
        "export function catalogueOf",
        "export function joinActivity",
        "export function rowLabel",
        // The three decodable modes plus the projection's own `unknown` arm.
        "'one-shot'",
        "'continuable'",
        "'external'",
        "'unknown'",
        "Array.isArray(value)",
        "typeof createdAt !== 'number'",
    ] {
        assert!(
            api.contains(anchor),
            "the catalogue decoder carries the shape gate {anchor}"
        );
    }
    // A `throw`-free fallback to the id keeps a label-less row addressable.
    assert!(
        api.contains("return entry.label ?? entry.id"),
        "a label-less row keeps its id as the display label"
    );
}

/// The read-only composer's three arms carry the dsh copy verbatim, and the
/// selector that drives it is keyed on the identity projection alone.
#[test]
fn the_web_components_contract_pins_the_read_only_composer_copy() {
    let lineage = read_web("src/components/SubagentLineage.tsx");
    for anchor in [
        "一次性任务不支持后续消息，可在这里查看完整执行记录。",
        "读取子会话后才能确定是否可继续。",
        "父会话当前不在线，重新打开父会话后即可继续发送消息。",
    ] {
        assert!(
            lineage.contains(anchor),
            "the read-only composer carries the dsh copy {anchor}"
        );
    }
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("readOnlyReasonOf") && app.contains("identity === null"),
        "the composer owner is keyed on the identity projection"
    );
    assert!(
        app.contains("mode === 'one-shot'"),
        "a one-shot identity claims the read-only composer"
    );
}

// ---------------------------------------------------------------------------
// Rule: w5e3-faces — the four W5-e-3 faces (plugin inventory / deliverables /
// message feedback / subagent badge)
// ---------------------------------------------------------------------------

/// The plugin inventory card reads the real `pluginInventory.list` face and
/// renders the sample's `invCard` geometry. No install affordance is
/// advertised (fr has no npm carrier), and no row fabricates a `fiberPhase`.
#[test]
fn the_web_components_contract_pins_the_plugin_inventory_card() {
    let api = read_web("src/api/plugins.ts");
    for anchor in [
        "pluginInventory/list",
        "PluginInventoryEntry",
        "moduleName",
        "fiberPhase",
        "inventoryMatches",
        "inventoryCounts",
    ] {
        assert!(
            api.contains(anchor),
            "the plugins api names the face {anchor}"
        );
    }
    let card = read_web("src/components/PluginInventoryCard.tsx");
    for anchor in [
        "invSectionHead",
        "invStatus",
        "invCatalog",
        "invSearch",
        "invCards",
        "invCard",
        "invCardContent",
        "invCardMainRow",
        "invCardTitle",
        "invPhaseDot",
        "invCardDescription",
        "invCardMeta",
        "invCardIdentity",
        "搜索插件",
        "读取中…",
    ] {
        assert!(
            card.contains(anchor),
            "the plugin inventory card carries the sample anchor {anchor}"
        );
    }
    // No install affordance: the npm family has no carrier (PRD 19.2 items
    // 26/31), so the card never calls the manager band.
    assert!(
        !card.contains("installBundle") && !card.contains("removeBundle"),
        "the inventory card advertises no install/remove affordance"
    );
}

/// The deliverables cards read the two real data sources — the durable
/// `deliverables/presented` / `workspace/changes` events and the
/// `/api/changes.summary` route — and render the sample's `presentedCard` /
/// `changedFilesCard` geometry. The open affordance reports the route's
/// refusal instead of a fabricated success.
#[test]
fn the_web_components_contract_pins_the_deliverables_cards() {
    let api = read_web("src/api/deliverables.ts");
    for anchor in [
        "deliverables/presented",
        "workspace/changes",
        "/api/changes.summary",
        "/api/present.open",
        "presentedPayloadOf",
        "changesTurnOf",
        "turnDeliverablesOf",
        "decodeChangesSummary",
        "fetchChangesSummary",
        "requestPresentedOpen",
    ] {
        assert!(
            api.contains(anchor),
            "the deliverables api names the face {anchor}"
        );
    }
    let card = read_web("src/components/DeliverablesCard.tsx");
    for anchor in [
        "presentedCard",
        "presentedCardIcon",
        "presentedFileBody",
        "presentedFileName",
        "presentedFileDesc",
        "presentedCardActions",
        "ChangedFiles",
    ] {
        assert!(
            card.contains(anchor),
            "the deliverables card carries the sample anchor {anchor}"
        );
    }
    // The turn-tail seat is the dsh `conversation.chat.turnTail`: the chat
    // flow renders it right after a `turn/end` closes its turn.
    let flow = read_web("src/components/ChatFlow.tsx");
    assert!(
        flow.contains("turnTail") && flow.contains("turn/end"),
        "the chat flow renders the turn tail after a turn/end"
    );
}

/// K7 mounts the delivered dsh comparison components with real routes and an open-file dock action.
#[test]
fn the_web_components_contract_pins_the_changes_review_face() {
    let api = read_web("src/api/deliverables.ts");
    for anchor in [
        "changesDiffUrl",
        "fetchChangesDiff",
        "decodeChangesDiff",
        "/api/changes.diff",
        "DiffHunk",
    ] {
        assert!(
            api.contains(anchor),
            "changes comparison api carries {anchor}"
        );
    }
    let diff = read_web("src/components/deliverables/FileDiff.tsx");
    for anchor in [
        "hunkRows",
        "splitRows",
        "renderedHunks",
        "MAX_RENDERED_LINES = 5000",
        "useCodeHighlighter",
        "data-review-view",
        "data-diff-note",
    ] {
        assert!(
            diff.contains(anchor),
            "comparison renderer carries {anchor}"
        );
    }
    let card = read_web("src/components/deliverables/ChangedFiles.tsx");
    for anchor in [
        "HoverCard",
        "ChangedFilePreview",
        "openReview(index)",
        "openReview(0)",
        "useChangesDiff",
    ] {
        assert!(card.contains(anchor), "changed-file card carries {anchor}");
    }
    let review = read_web("src/components/deliverables/ReviewTab.tsx");
    for anchor in [
        "parseChangesReviewAddress",
        "loadChangesSummary",
        "data-review-tool=\"split\"",
        "data-review-tool=\"wrap\"",
        "data-review-tool=\"open-file\"",
        "retry={diff.retry}",
    ] {
        assert!(review.contains(anchor), "review tab carries {anchor}");
    }
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("changesReviewTab") && app.contains("openReview"),
        "the turn card opens a review through App"
    );
    let dock = read_web("src/components/rightdock/RightDock.tsx");
    assert!(dock.contains("case CHANGES_REVIEW_KIND") && dock.contains("DOCUMENT_KIND"));
}

/// The message-feedback controls and dialog carry the sample's
/// `fbAction`/`fbModal` geometry, the seven real durable category ids, and
/// the dsh controller's version-reconcile semantics. The regression this
/// slice fixed (the `ifVersion: null` cold write) is pinned on the Rust side
/// in `fr-web-api::roster::tests`.
#[test]
fn the_web_components_contract_pins_the_feedback_face() {
    let api = read_web("src/api/feedback.ts");
    for anchor in [
        "messageFeedback/list",
        "messageFeedback/put",
        "messageFeedback/delete",
        "sessionFeedback/record",
        "task-result",
        "instruction-following",
        "product-interaction",
        "service-stability",
        "resource-cost",
        "security-privacy-permission",
        "other",
        "任务结果",
        "安全隐私与权限",
        "describeFeedbackCode",
    ] {
        assert!(
            api.contains(anchor),
            "the feedback api names the face {anchor}"
        );
    }
    let controller = read_web("src/api/feedback-controller.ts");
    for anchor in [
        "MessageFeedbackController",
        "version-conflict",
        "currentItemOf",
        "operationTail",
        "observed?.version ?? null",
    ] {
        assert!(
            controller.contains(anchor),
            "the feedback controller carries the dsh semantics {anchor}"
        );
    }
    let face = read_web("src/components/FeedbackActions.tsx");
    for anchor in [
        "fbAction",
        "fbModal",
        "fbDialog",
        "fbCategories",
        "fbChip",
        "fbChipActive",
        "fbDetail",
        "fbSubmit",
        "好的回答",
        "有问题的回答",
        "提交反馈",
    ] {
        assert!(
            face.contains(anchor),
            "the feedback face carries the sample anchor {anchor}"
        );
    }
}

// ---------------------------------------------------------------------------
// W6-a: the attachment face (REQ-FR-WEB-W6A)
// ---------------------------------------------------------------------------

/// The upload module carries BOTH dsh carriers: the unary encoding arm for
/// exact bytes and the raw route for a browser Blob, with the dsh route
/// constant and the `credentials:'include'` posture on the raw arm.
#[test]
fn the_upload_api_surface_carries_both_dsh_carriers() {
    let upload = read_web("src/api/upload.ts");
    // The raw route constant is the wire path with its leading slash dropped
    // (the dsh `FILE_UPLOAD_ROUTE`).
    assert!(
        upload.contains("'/api/session/uploadFileBinary'"),
        "the upload module names the raw route"
    );
    assert!(
        upload.contains("FILE_UPLOAD_PATH.slice(1)"),
        "the browser-relative form drops the leading slash"
    );
    // Arm 1: the unary call, wrapped in the shared `/api` envelope.
    assert!(
        upload.contains("callApi<FileUploadValue>"),
        "exact bytes ride the unary endpoint"
    );
    assert!(
        upload.contains("'fileUploads/upload'"),
        "the unary endpoint is the dsh namespace/method"
    );
    assert!(
        upload.contains("bytesToBase64"),
        "bytes are canonical base64"
    );
    // Arm 2: the raw route with its octet-stream content type.
    assert!(
        upload.contains("'application/octet-stream'"),
        "the raw arm declares octet-stream"
    );
    assert!(
        upload.contains("credentials: 'include'"),
        "the raw arm carries the auth cookie"
    );
    assert!(
        upload.contains("file upload transport failed with HTTP"),
        "a non-200 raw answer refuses with the dsh text"
    );
}

/// A malformed success envelope and a wrong status are refused rather than
/// surfacing undefined fields (the dsh `parseFileUploadResult` guards).
#[test]
fn the_upload_envelope_guards_reject_malformed_answers() {
    let upload = read_web("src/api/upload.ts");
    for guard in [
        "file upload transport returned an invalid result",
        "file upload transport returned an invalid failure",
        "file upload transport returned an invalid receipt",
    ] {
        assert!(upload.contains(guard), "the parser raises: {guard}");
    }
    // Every receipt field is type-checked before it is handed back.
    assert!(
        upload.contains("Number.isSafeInteger(file.bytes)"),
        "the byte count is validated as a safe integer"
    );
}

/// The front-end raw route and the backend route table agree byte for byte.
#[test]
fn the_upload_route_matches_the_backend_table() {
    let upload = read_web("src/api/upload.ts");
    assert!(
        upload.contains(fr_wire::services::web_api::PATH_SESSION_UPLOAD_BINARY),
        "the front-end path equals fr-wire's PATH_SESSION_UPLOAD_BINARY"
    );
    // The backend registers it POST-only with streaming body semantics.
    let shell = std::fs::read_to_string(repo_root().join("crates/fr-web-api/src/plugin_shell.rs"))
        .expect("the fr-web-api shell reads");
    assert!(
        shell.contains("(web_api::PATH_SESSION_UPLOAD_BINARY, &[\"POST\"], \"streaming\")"),
        "the backend route is POST + streaming"
    );
}

/// The draft split follows the backend's admission arms: a raster image stays
/// in the page (base64 at prompt time), every other file uploads for a
/// receipt. dsh's four accepted media types are the split's boundary.
#[test]
fn the_draft_split_follows_the_backend_admission_arms() {
    let drafts = read_web("src/api/drafts.ts");
    for media in ["image/png", "image/jpeg", "image/webp", "image/gif"] {
        assert!(drafts.contains(media), "the image arm accepts {media}");
    }
    // The image draft keeps the browser file and a preview URL; the file
    // draft starts an upload immediately.
    assert!(
        drafts.contains("previewUrl"),
        "image drafts carry a preview"
    );
    assert!(
        drafts.contains("beginUpload(sessionId, draft)"),
        "file drafts upload on intake"
    );
    assert!(
        drafts.contains("IMAGE_MEDIA_TYPES"),
        "the split is one named table, not scattered literals"
    );
}

/// The upload queue honours the dsh concurrency cap (2) and drains FIFO;
/// removing a draft aborts its upload and revokes its preview.
#[test]
fn the_upload_queue_pumps_under_the_dsh_concurrency_cap() {
    let drafts = read_web("src/api/drafts.ts");
    assert!(
        drafts.contains("concurrency: 2"),
        "the browser host defaults to the dsh cap of 2"
    );
    assert!(
        drafts.contains("active < concurrency"),
        "the pump runs at most the cap at once"
    );
    assert!(drafts.contains("queue.shift()"), "the queue drains FIFO");
    assert!(
        drafts.contains("operation?.abort()"),
        "a removed draft aborts its in-flight upload"
    );
    assert!(
        drafts.contains("revokePreviewUrl"),
        "a removed image draft revokes its object URL"
    );
    assert!(
        drafts.contains("operation.abort()"),
        "dispose aborts every live upload"
    );
}

/// The rail renders the sample's `attRail` family and the three card states
/// the copy table names.
#[test]
fn the_attachment_rail_carries_the_sample_anchors() {
    let rail = read_web("src/components/AttachmentRail.tsx");
    for anchor in [
        "attRail",
        "attItem",
        "attThumb",
        "attRemove",
        "fileCard",
        "fileCardFailed",
        "fileCardSpinner",
        "fileCardProgressTrack",
    ] {
        assert!(
            rail.contains(anchor),
            "the rail carries the sample anchor {anchor}"
        );
    }
    let copy = read_web("src/api/attachment-copy.ts");
    for line in [
        "上传中…",
        "上传失败，点击重试",
        "文件还在上传，请等待上传完成后发送",
    ] {
        assert!(copy.contains(line), "the copy table carries {line}");
    }
}

/// The drop listeners count nested drags, gate on the `Files` type, and reset
/// on a viewport exit.
#[test]
fn the_drop_events_count_nested_drags() {
    let intake = read_web("src/components/attachment-intake.ts");
    assert!(
        intake.contains("dragDepth.current += 1"),
        "enter increments the depth"
    );
    assert!(
        intake.contains("Math.max(0, dragDepth.current - 1)"),
        "leave decrements without going negative"
    );
    assert!(
        intake.contains("includes('Files')"),
        "only a file drag is intercepted"
    );
    assert!(
        intake.contains("dropEffect = canAcceptDrop() ? 'copy' : 'none'"),
        "the cursor follows the accept decision"
    );
    assert!(
        intake.contains("leftViewport"),
        "a viewport exit resets outright"
    );
    assert!(
        intake.contains("webkitGetAsEntry"),
        "the entry API identifies dropped directories"
    );
}

/// Paste intake prefers file items, consumes a file-only clipboard, and leaves
/// a text-only paste to the browser default it then replaces with its own.
#[test]
fn the_paste_intake_prefers_files_then_text() {
    let intake = read_web("src/components/attachment-intake.ts");
    assert!(
        intake.contains("clipboardData"),
        "the paste face reads the clipboard"
    );
    assert!(
        intake.contains("item.kind !== 'file'"),
        "only file items enter intake"
    );
    assert!(
        intake.contains("getData('text/plain')"),
        "plain text keeps its own path"
    );
    assert!(
        intake.contains("if (files.length > 0) event.preventDefault()"),
        "a file-only clipboard is consumed"
    );
}

/// The prompt serializer orders attachments before the text part, refuses an
/// unready receipt, and releases drafts only after the backend accepts.
#[test]
fn the_prompt_serialization_orders_attachments_before_text() {
    let assembly = read_web("src/api/prompt-attachments.ts");
    assert!(
        assembly.contains("type: 'image'"),
        "image drafts serialize as base64 parts"
    );
    assert!(
        assembly.contains("type: 'file', receiptId"),
        "file drafts serialize as receipt references"
    );
    assert!(
        assembly.contains("if (text !== '') parts.push({ type: 'text', text })"),
        "the text part rides last and only when present"
    );
    assert!(
        assembly.contains("refusal: { key: 'file.stillUploading' }"),
        "an unready file draft refuses the submission"
    );
    assert!(
        assembly.contains("registry.releaseClaimed(drafts)"),
        "drafts release only on success"
    );
}

/// The admission gate names every limit arm in the copy table's vocabulary.
#[test]
fn the_admission_gate_uses_the_limits_when_present() {
    let assembly = read_web("src/api/prompt-attachments.ts");
    for key in [
        "image.tooMany",
        "image.fileTooLarge",
        "image.totalTooLarge",
        "image.dimensionTooLarge",
        "image.unsupportedType",
    ] {
        assert!(assembly.contains(key), "the gate raises {key}");
    }
    assert!(
        assembly.contains("if (limits === undefined) return undefined"),
        "an absent ceiling admits everything"
    );
    // The App reads the ceiling through the unary face, not a projection.
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("'fileUploads/limits'"),
        "the ceiling comes from the unary face"
    );
    assert!(
        app.contains("parseImageLimits"),
        "a partial ceiling document is not trusted as a gate"
    );
}

/// The failure copy maps every dsh `attachmentErrorText` arm and falls back
/// with the reason intact.
#[test]
fn the_attachment_failure_copy_maps_the_dsh_codes() {
    let copy = read_web("src/api/attachment-copy.ts");
    for reason in [
        "MODEL_DOES_NOT_SUPPORT_IMAGES",
        "FILE_NOT_STAGED",
        "IMAGE_TOO_MANY_PIXELS",
        "IMAGE_DIMENSION_TOO_LARGE",
        "INVALID_IMAGE",
        "INVALID_IMAGE_BASE64",
        "IMAGE_TYPE_MISMATCH",
        "TOO_MANY_IMAGES",
        "IMAGE_TOO_LARGE",
        "IMAGES_TOO_LARGE",
    ] {
        assert!(copy.contains(reason), "the switch covers {reason}");
    }
    assert!(
        copy.contains("copyOf('image.sendFailed', { reason })"),
        "an unknown reason keeps its own text"
    );
    assert!(
        copy.contains("文件尚未上传成功，请重新添加后再试"),
        "the FILE_NOT_STAGED line is the dsh zh text"
    );
}

// ---------------------------------------------------------------------------
// W6-b: the slash surfaces (REQ-FR-WEB-W6B)
// ---------------------------------------------------------------------------

/// The trigger core carries the dsh word-boundary rules verbatim: the URL
/// scheme carve-out, the double-slash carve-out, the `@` shared grammar, and
/// the three guard tiers. The vitest face (`tests/components/slash.test.ts`)
/// drives the behavior; this probe pins the rules are present at all.
#[test]
fn the_slash_trigger_core_carries_the_dsh_word_boundary_rules() {
    let detect = read_web("src/components/slash/detect.ts");
    for anchor in [
        // the two URL carve-outs
        "if (prev === '/') return false",
        "if (prev === ':' && index >= 2 && !WHITESPACE.test(draft.charAt(index - 2))) return false",
        // the shared `@` grammar (quoted opens first)
        "/(?:^|\\s)(@\"([^\"]*))$/u",
        "/(?:^|\\s)(@([^\\s]*))$/u",
        // the three guard tiers
        "if (guard.tier === 'frozen') return null",
        "if (guard.tier === 'claimed') continue",
        // the position split
        "position: draft.search(/\\S/u) === start ? 'leading' : 'inline'",
    ] {
        assert!(detect.contains(anchor), "the trigger core carries {anchor}");
    }
}

/// The menu reducer is the dsh `menuReduce`: generation-gated settlements,
/// stale-while-revalidate on a new hit, auto-close on every-ready-empty,
/// cross-group move, and ready-only hover.
#[test]
fn the_slash_menu_reducer_carries_the_dsh_reduction_rules() {
    let menu = read_web("src/components/slash/menu.ts");
    for anchor in [
        "export const MENU_CLOSED",
        "export function seedGroups",
        "export function menuReduce",
        "if (!state.open || event.generation !== state.generation) return state",
        "groups: state.groups.map(group => ({ ...group, status: 'pending' as const }))",
        "if (allReadyEmpty(groups)) return closed(state)",
        "(at + event.dir + order.length) % order.length",
        "const target = validHighlight(",
    ] {
        assert!(menu.contains(anchor), "the menu reducer carries {anchor}");
    }
}

/// The catalogue synthesis keeps the dsh two sections in usage order, the
/// localized built-in faces, and the collision-throws rule.
#[test]
fn the_slash_catalogue_carries_the_dsh_sections_and_collision() {
    let catalogue = read_web("src/components/slash/catalogue.ts");
    for anchor in [
        "export const SECTION_ROWS",
        "add: ['file', 'goal', 'plan', 'feedback']",
        "commands: ['compact', 'permission', 'model', 'export']",
        "collides with a host command",
        "export function sectionRows",
        "export function composeCandidates",
        // the localized zh faces (dsh `locales.ts`)
        "label: '目标'",
        "label: '下载日志'",
        "token: '导出'",
    ] {
        assert!(catalogue.contains(anchor), "the catalogue carries {anchor}");
    }
}

/// The pick paths keep the three dsh columns: the attachment refusal text,
/// the typed-spelling claim token, and the catalogue-name submit line.
#[test]
fn the_slash_pick_paths_carry_the_dsh_three_columns() {
    let pick = read_web("src/components/slash/pick.ts");
    for anchor in [
        "不接受附件，请先移除附件",
        "export function pickFromMenu",
        "export function claimAtSpace",
        "export function matchEnter",
        "return leadingClaim(descriptor, typedName)",
        "function resolveTyped",
    ] {
        assert!(pick.contains(anchor), "the pick paths carry {anchor}");
    }
}

/// The `@` grammar mirrors dsh `formatFileMention` and the row composition
/// keeps the child-session ordering plus the drill/settle split.
#[test]
fn the_reference_grammar_and_rows_carry_the_dsh_shapes() {
    let at = read_web("src/components/reference/at-token.ts");
    for anchor in [
        "export function formatFileMention",
        "if (/[\\u0000-\\u001F\\u007F-\\u009F\"]/u.test(path)) return undefined",
        "if (candidate.kind === 'directory') return `@\"${path}`",
        "export function composeReferenceRows",
        "export function pickReference",
        "export function crumbsFor",
        "if (!drilled) return undefined",
        "continue: true",
    ] {
        assert!(at.contains(anchor), "the reference source carries {anchor}");
    }
}

/// The popupSelect shell keeps the dsh focus/keys contract and the
/// unselectable failure row.
#[test]
fn the_model_popup_shell_carries_the_dsh_popup_contract() {
    let popup = read_web("src/components/slash/popup.ts");
    for anchor in [
        "export class PopupController",
        "export const POPUP_CLOSED",
        "export function filterOptions",
        "export function initialHighlight",
        "export function groupOptions",
    ] {
        assert!(popup.contains(anchor), "the popup shell carries {anchor}");
    }
    let view = read_web("src/components/ModelSelect.tsx");
    for anchor in [
        // the sample shell classes
        "cmdSelect",
        "cmdSearch",
        "cmdRow",
        "cmdDetail",
        "cmdCheck",
        "cmdStatus",
        // the held-focus keys
        "case 'Escape':",
        "case 'Tab':",
        "searchRef.current?.focus()",
        // a failure row never settles a selection
        "if (option.group === undefined) return",
    ] {
        assert!(view.contains(anchor), "the popup view carries {anchor}");
    }
}

/// The `/model` directory reads the catalogue and submits through
/// `session.selectModel`; its current value is `projected.next ?? default`
/// with no third fallback.
#[test]
fn the_model_directory_reads_the_catalogue_and_selects() {
    let directory = read_web("src/api/model-directory.ts");
    for anchor in [
        "session/modelCatalog",
        "session/selectModel",
        "export function currentSelection",
        "if (projected?.next !== undefined && projected.next !== null) return projected.next",
        "if (catalog !== undefined && catalog.default !== null) return catalog.default",
        "return null",
        "目录加载失败",
    ] {
        assert!(
            directory.contains(anchor),
            "the model directory carries {anchor}"
        );
    }
    let backends = read_web("src/api/commands.ts");
    for anchor in ["commands/list", "invalidate"] {
        assert!(
            backends.contains(anchor),
            "the command catalogue carries {anchor}"
        );
    }
    let refs = read_web("src/api/references.ts");
    for anchor in [
        "fileReferences/list",
        "sessionReferenceResolver/remoteExportCandidates",
        "onDegraded",
    ] {
        assert!(refs.contains(anchor), "the reference api carries {anchor}");
    }
}

/// The menu surface renders the sample `slashMenu` family, and the composer
/// mounts it in the sample `overlayAnchor` seat with the sample placeholder.
#[test]
fn the_slash_surface_carries_the_sample_slash_menu_anchors() {
    let menu = read_web("src/components/SlashMenu.tsx");
    for anchor in [
        "className=\"slashMenu\"",
        "className=\"slashViewport\"",
        "role=\"listbox\"",
        "slashItemIcon",
        "slashItemName",
        "slashItemAlias",
        "slashItemDesc",
        "slashSectionTitle",
    ] {
        assert!(menu.contains(anchor), "the slash menu carries {anchor}");
    }
    let composer = read_web("src/components/Composer.tsx");
    for anchor in [
        "overlayAnchor",
        "SlashMenu",
        "ModelSelect",
        // the keyboard arbitration order: the open surface first (the
        // composer reaches the live menu session through an optional chain,
        // so the stable anchor is the method call, not the property path)
        "session.arbitrate(",
        "session.adjudicateEnter(",
    ] {
        assert!(composer.contains(anchor), "the composer carries {anchor}");
    }
    let styles = read_web("src/styles/composer-slash.css");
    for anchor in [
        "slashCrumbs",
        "slashCrumb",
        "cmdViewport",
        "cmdGroupTitle",
        "cmdError",
    ] {
        assert!(
            styles.contains(anchor),
            "the supplementary sheet carries {anchor}"
        );
    }
}

/// The wiring that makes the surfaces live: the pipeline-owned drill fact
/// (a typed slash query publishes no breadcrumb), the `/file` action opening
/// the composer's own picker, the `commands/change` cache drop, and the
/// durable `modelSelection` projection reaching the directory on its first
/// open. Each was a dead path the first transcription left dangling.
#[test]
fn the_slash_surfaces_are_wired_end_to_end() {
    // The drilled fact is threaded, not inferred from `query.includes('/')`:
    // the reference source reads the flag the pipeline threads.
    let source = read_web("src/components/reference/source.ts");
    assert!(
        source.contains("crumbsFor(hit.query, hit.quoted, drilled)"),
        "the reference header reads the threaded drill fact"
    );
    assert!(
        !source.contains("hit.query.includes('/')"),
        "the reference header never infers drill from the query text"
    );
    // The session records the drill before the composer re-tracks, and clears
    // it when the menu closes.
    let session = read_web("src/components/slash/session.ts");
    assert!(
        session.contains("this.drilled = true"),
        "the drill pick records the pipeline-owned fact"
    );
    assert!(
        session.contains("source.header?.({ ...hit }, this.drilled)"),
        "the header poll threads the drill fact"
    );
    // `/file` runs its own action (open the composer's file picker), not a
    // silent no-op.
    let hook = read_web("src/components/slash/use-slash.ts");
    assert!(
        hook.contains("else if (name === 'file') pickFilesRef.current?.()"),
        "the /file contribution opens the composer's picker"
    );
    assert!(
        hook.contains("created.applyProjection(projectionRef.current.value)"),
        "a directory created after a projection frame is seeded from it"
    );
    let composer = read_web("src/components/Composer.tsx");
    assert!(
        composer.contains("bindPickFiles"),
        "the composer binds the /file picker"
    );
    // The App drops the catalogue on `commands/change` and forwards the
    // selected session's `modelSelection` projection.
    let app = read_web("src/App.tsx");
    for anchor in [
        "client.events.subscribe('commands/change'",
        "slash.invalidateCommands(",
        "useProjection(selectedId, 'modelSelection')",
        "slash.applyProjection(selectedId, modelSelection)",
    ] {
        assert!(app.contains(anchor), "the App wiring carries {anchor}");
    }
}

/// The web bundle turns the `web-commands` switch on for the commands row, so
/// the Web-only `/export` row registers there and the TUI bundle (which never
/// sets it) stays at the five core commands (REQ-FR-WEB-W6B-5).
#[test]
fn the_web_bundle_turns_the_web_commands_switch_on() {
    let web =
        std::fs::read_to_string(repo_root().join("crates/fr-config/src/bundles/web/fr.patch.yml"))
            .expect("the web bundle patch reads");
    // The commands row is the only one that names fr-commands; the switch must
    // sit in its config block (the next `- id:` line closes the row).
    let row_start = web
        .find("name: fr-commands")
        .expect("the web bundle mounts the commands row");
    let row = &web[row_start..];
    let row_end = row.find("\n    - id:").unwrap_or(row.len());
    let row = &row[..row_end];
    assert!(
        row.contains("web-commands: true"),
        "the web commands row turns the export switch on: {row}"
    );
    // The TUI bundle has no such switch, so `/export` never registers there.
    let tui =
        std::fs::read_to_string(repo_root().join("crates/fr-config/src/bundles/tui/fr.patch.yml"))
            .expect("the tui bundle patch reads");
    assert!(
        !tui.contains("web-commands"),
        "the tui bundle leaves the export switch off"
    );
}

// ---------------------------------------------------------------------------
// Rule: menu-primitive — the dropdown menu (W6-c)
// ---------------------------------------------------------------------------

/// The ported menu keeps the dsh keyboard walk contract: Tab settles the
/// focused row, Escape/Shift+Tab close and refocus the anchor, the arrows
/// cycle through enabled rows, disabled rows are skipped by the
/// `button:not(:disabled)` selector, and a submenu parent opens its card
/// without selecting.
#[test]
fn the_menu_primitive_carries_the_dsh_keyboard_walk() {
    let menu = read_web("src/components/menu/Menu.tsx");
    for anchor in [
        // Tab settles the focused menuitem, and from the trigger it enters.
        "if (focused instanceof Element && focused.getAttribute('role') === 'menuitem')",
        "selectingWithTab.current = true",
        "const row = list.querySelector<HTMLButtonElement>('button:not(:disabled)')",
        // Escape and Shift+Tab close and hand the keyboard back.
        "if (e.key === 'Escape' && !e.shiftKey) {",
        "refocusAnchor(true)",
        // The directional walk wraps and skips disabled rows.
        "(from + (e.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length",
        "const buttons = Array.from(list.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'))",
        // The submenu parent opens its card and does not select.
        "if (hasSub) {",
        "aria-haspopup={hasSub ? 'menu' : undefined}",
    ] {
        assert!(menu.contains(anchor), "the menu primitive carries {anchor}");
    }
}

/// The ported menu's placement keeps the dsh viewport clamp and portal
/// contract: fixed positioning from the anchor rect, a 12px margin clamped on
/// both axes, the frame's overlay inset on top, and the modal-layer yield.
#[test]
fn the_menu_primitive_carries_the_dsh_overlay_placement() {
    let menu = read_web("src/components/menu/Menu.tsx");
    for anchor in [
        "const MARGIN = 12",
        "y = Math.min(Math.max(y, overlayTopMargin(MARGIN)), vh - lh - MARGIN)",
        "x = Math.min(Math.max(x, MARGIN), vw - lw - MARGIN)",
        "createPortal(list, document.body)",
        "if (composition.guards(e) || isBehindModal(rootRef.current)",
    ] {
        assert!(menu.contains(anchor), "the menu placement carries {anchor}");
    }
    let surface = read_web("src/components/menu/MenuSurface.tsx");
    assert!(
        surface.contains("document.body.appendChild(backingRef.current)"),
        "the macOS backing portal mounts before placement"
    );
    assert!(
        surface.contains("--dsh-menu-anchor"),
        "the surface publishes its CSS anchor name"
    );
}

/// The six support modules the menu composes are all present with their dsh
/// behavior anchors.
#[test]
fn the_menu_primitive_carries_the_dsh_support_modules() {
    let grace = read_web("src/components/menu/pointer-grace.ts");
    assert!(grace.contains("export const POINTER_GRACE_MS = 200"));
    assert!(grace.contains("export function usePointerGrace"));
    let inset = read_web("src/components/menu/overlay-top-margin.ts");
    assert!(inset.contains("export function overlayTopMargin"));
    assert!(inset.contains("--dsh-frame-top-clearance"));
    let modal = read_web("src/components/menu/useModalLayer.ts");
    assert!(modal.contains("export function useModalLayer"));
    assert!(modal.contains("export function isBehindModal"));
    let composition = read_web("src/components/menu/keyboard-composition.ts");
    assert!(composition.contains("export function observeComposition"));
    assert!(composition.contains("event.keyCode === 229"));
    let shortcuts = read_web("src/components/menu/ShortcutKeys.tsx");
    assert!(shortcuts.contains("export function ShortcutKeys"));
    let focus = read_web("src/components/menu/focus.ts");
    assert!(focus.contains("export function focusWithoutRing"));
    assert!(focus.contains("data-dsh-automatic-focus"));
}

// ---------------------------------------------------------------------------
// Rule: row-menu — the five session row actions (W6-c)
// ---------------------------------------------------------------------------

/// The row menu carries the five fixed entries in the dsh order and honours
/// the archived / pinned / access conditions; the row trigger is a real
/// focusable control, not the dead decorative span the sample shipped.
#[test]
fn the_session_row_menu_carries_the_five_dsh_actions() {
    let wiring = read_web("src/api/session-row-menu.tsx");
    let order = [
        "<PinSessionMenuItem",
        "<RenameSessionMenuItem",
        "<ForkSessionMenuItem",
        "<ArchiveSessionMenuItem",
        "<SessionIdMenuItem",
    ];
    let mut at = 0;
    for entry in order {
        let found = wiring[at..]
            .find(entry)
            .unwrap_or_else(|| panic!("the row menu carries {entry} after offset {at}"));
        at += found + entry.len();
    }
    assert!(
        wiring.contains("aria-haspopup=\"menu\"") && wiring.contains("aria-expanded={open}"),
        "the row trigger is a real menu control"
    );
    let rows = read_web("src/components/session-actions/rows.tsx");
    for anchor in [
        "export function PinSessionMenuItem",
        "if (props.state.archived) return null",
        "export function ForkSessionMenuItem",
        "if (!props.state.forkAllowed) return null",
        "export function ArchiveSessionMenuItem",
        "export function SessionIdMenuItem",
        "export function PinSessionRowButton",
        "export function ArchiveSessionRowButton",
        // Menu-dismiss-before-act is the shared ordering.
        "props.setMenuOpen(false)",
    ] {
        assert!(rows.contains(anchor), "the row actions carry {anchor}");
    }
    // The dead decorative strip the sample shipped is gone: the list renders
    // the injected menu instead.
    let list = read_web("src/components/SessionList.tsx");
    assert!(
        !list.contains("rowActionButton\" aria-hidden=\"true\""),
        "the dead action strip must not remain"
    );
    assert!(
        list.contains("props.rowMenu(props.row)") || list.contains("props.rowMenu(row)"),
        "the row renders the injected menu"
    );
}

// ---------------------------------------------------------------------------
// Rule: rename-dialog / row-toasts (W6-c)
// ---------------------------------------------------------------------------

/// The rename dialog keeps the dsh submission rules: an unchanged title is NOT
/// blocked, a blank title is, an IME composition Enter does not submit, and a
/// failure renders inside the dialog as an alert.
#[test]
fn the_rename_dialog_carries_the_dsh_submission_rules() {
    let rows = read_web("src/components/session-actions/rows.tsx");
    for anchor in [
        "export function SessionRenameDialog",
        // Only a blank draft blocks; the unchanged title is allowed.
        "const blocked = renaming || trimmed === ''",
        // The IME guard on Enter.
        "if (event.key === 'Enter' && !composingRef.current) {",
        "onCompositionStart",
        "onCompositionEnd",
        // The in-dialog alert.
        "<div className=\"saRenameError\" role=\"alert\">",
    ] {
        assert!(rows.contains(anchor), "the rename dialog carries {anchor}");
    }
}

/// The row notices carry the seven dsh kinds with their tones and hold times.
#[test]
fn the_session_row_toasts_carry_the_dsh_kinds() {
    let rows = read_web("src/components/session-actions/rows.tsx");
    for anchor in [
        "export function presentNotice",
        "会话已归档，可",
        "已停止并归档，可",
        "请先打开原会话完成迁移，再创建分支",
        "Session ID 已复制",
        "复制失败，请重试",
        "置顶失败，请稍后重试",
        "取消置顶失败，请稍后重试",
        "已归档对话暂时无法查看，请取消归档后查看",
        "holdMs: 6000",
    ] {
        assert!(rows.contains(anchor), "the row toasts carry {anchor}");
    }
}

// ---------------------------------------------------------------------------
// Rule: fork-front-end — the client fork orchestration (W6-c)
// ---------------------------------------------------------------------------

/// The client fork orchestration keeps the dsh title arithmetic and the
/// create-then-rename ordering with no rollback on a failed rename.
#[test]
fn the_fork_front_end_increases_the_child_title() {
    let actions = read_web("src/api/session-actions.ts");
    for anchor in [
        // The three arithmetic arms, verbatim.
        "const ascii = /^(.*?)\\((\\d+)\\)$/u.exec(title)",
        "const fullWidth = /^(.*?)（(\\d+)）$/u.exec(title)",
        "return `${title} (1)`",
        // The create-then-rename ordering, and the no-rollback rule.
        "export async function forkSession",
        "opts.onCreated?.(childId)",
        "title: increasedForkTitle(sourceTitle)",
        // The refusal wrapper carries the code.
        "export class SessionForkError",
    ] {
        assert!(
            actions.contains(anchor),
            "the fork front end carries {anchor}"
        );
    }
    let app = read_web("src/App.tsx");
    // A fork failure is silent except the migration gate, and the child is
    // never selected by the row path.
    assert!(
        app.contains("reason.rpcError.code === 'session/migration-required'"),
        "only the migration gate reaches the row notice"
    );
    // The row fork refreshes the list on success (the child arrives beside
    // its source) and never selects the child.
    assert!(
        app.contains("void refreshSessions()") && app.contains("rowActions")
            || app.contains("forkSession: (sessionId: string) =>"),
        "a successful row fork refreshes the list"
    );
}

// ---------------------------------------------------------------------------
// Rule: branch-button (W6-c)
// ---------------------------------------------------------------------------

/// The turn-tail branch button forks at the `turn/end` seq (not a message id),
/// opens the child on success, and marks itself unavailable when a later chat
/// node exists.
#[test]
fn the_turn_tail_branch_button_forks_at_the_turn_end_seq() {
    // The turn-tail branch seat now rides the `turn-tail` node: the row reads
    // the node's `endSeq` and calls `onBranch(endSeq)` (Phase 2 moved the
    // `turnTail(turn, endSeq)` callback to this node-driven shape).
    let flow = read_web("src/components/ChatFlow.tsx");
    for anchor in [
        "readonly onBranch?: ((endSeq: number) => void) | undefined",
        "onBranch(node.endSeq)",
    ] {
        assert!(flow.contains(anchor), "the chat flow carries {anchor}");
    }
    // The branch button marks itself unavailable when a later chat node exists.
    assert!(
        flow.contains("branchUnavailable ? 'true' : undefined"),
        "the branch button carries the unavailable marker"
    );
    let app = read_web("src/App.tsx");
    for anchor in [
        "const branchAt = useCallback((endSeq: number)",
        "atSeq: endSeq",
        "appStore.selectSession(childId)",
    ] {
        assert!(app.contains(anchor), "the branch action carries {anchor}");
    }
}

// ---------------------------------------------------------------------------
// Rule: archive-without-confirm (W6-c)
// ---------------------------------------------------------------------------

/// The archive path never fabricates a `workspace/session-active` refusal: it
/// archives directly and raises the undo notice.
#[test]
fn the_archive_surface_never_fabricates_session_active() {
    let actions = read_web("src/api/session-actions.ts");
    assert!(
        actions.contains("fr never returns this code"),
        "the session-actions module documents the unreachable activity arm"
    );
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("rowNotice.raise({ kind: 'archived', sessionId })"),
        "archive raises the undo notice"
    );
    assert!(
        !app.contains("session-active"),
        "the app never fabricates session-active"
    );
}

// ---------------------------------------------------------------------------
// Rule: settings-page (W6-d)
// ---------------------------------------------------------------------------

/// The describe mirror carries the dsh in-flight/rerun/generation invariants:
/// one wire read at a time, exactly one rerun for a mid-read invalidation, the
/// in-flight slot cleared in the same segment that observes `rerun === false`,
/// and a write answer invalidating an older read through a generation bump.
#[test]
fn the_settings_mirror_folds_reads_and_write_answers() {
    let mirror = read_web("src/state/settings-mirror.ts");
    for anchor in [
        "private inFlight: Promise<void> | undefined",
        "private rerun = false",
        "private generation = 0",
        "if (this.inFlight !== undefined) {\n      this.rerun = true\n      return this.inFlight",
        "this.rerun = false",
        "const generation = ++this.generation",
        "if (generation !== this.generation) continue",
        "} finally {\n      this.inFlight = undefined",
    ] {
        assert!(
            mirror.contains(anchor),
            "the describe mirror carries {anchor:?}"
        );
    }
    // The fold replaces one row and appends an unheld one; no held view means
    // no partial document.
    assert!(
        mirror.contains("before.view.namespaces.some(row => row.ns === view.ns)"),
        "acceptView replaces the matching row"
    );
    assert!(
        mirror.contains("if (before.view === undefined) return"),
        "acceptView never publishes a partial document"
    );
}

/// The config form derives only object sections and fences every write with
/// the latest revision, recording a superseded write's revision for its
/// successor and recovering through one mirror read on refusal.
#[test]
fn the_config_form_fences_writes_with_the_latest_revision() {
    let form = read_web("src/state/config-form.ts");
    for anchor in [
        "private pendingRevision: number | undefined",
        "const revision = expectedRevision ?? this.pendingRevision ?? this.snapshot.revision",
        "this.pendingRevision = answer.revision",
        "await this.mirror.load()",
        "status: 'unavailable' as const, value: undefined",
        "private enqueue(operation: () => Promise<boolean>): Promise<boolean>",
    ] {
        assert!(form.contains(anchor), "the config form carries {anchor:?}");
    }
    // The queue tail stays fulfilled so one failed write cannot strand later
    // operations.
    assert!(
        form.contains("this.tail = task.then(\n      () => {},\n      () => {},\n    )"),
        "the queue tail swallows settlement failures"
    );
}

/// The staged form model writes only on save, marks an override by user-layer
/// presence (not value equality), plans an unset only for a stored field, and
/// refuses to save an invalid draft.
#[test]
fn the_settings_form_model_stages_edits_and_plans_writes() {
    let model = read_web("src/components/settings/form-model.ts");
    for anchor in [
        "return user !== undefined && Object.hasOwn(user, field)",
        "if (this.stored(field)) plan.push({ field, op: { op: 'unset', path: [field] } })",
        "if (staged.text === spec.format(this.sectionValue(field))) continue",
        "plan.some(item => item.run === undefined && item.op === undefined)",
        "export function settingsNumberField(field: string): SettingsFieldSpec",
        "export function settingsTextField(field: string): SettingsFieldSpec",
    ] {
        assert!(
            model.contains(anchor),
            "the staged form model carries {anchor:?}"
        );
    }
    assert!(
        model.contains("this.saved = true"),
        "a landed save records the restart-to-apply notice"
    );
}

/// The form frame renders the unavailable line in place of controls, gates the
/// save on writability, and states the restart-to-apply fact after a landed
/// save (the user decision).
#[test]
fn the_settings_form_frame_carries_the_dsh_gates() {
    let frame = read_web("src/components/settings/SettingsForm.tsx");
    for anchor in [
        "if (!state.available)",
        "role=\"status\"",
        "disabled={blocked}",
        "const blocked = !state.dirty || state.invalid || state.saving",
        "saved: '已保存，重启后生效'",
        "useEffect(() => () => {\n    discard.current()\n  }, [])",
    ] {
        assert!(frame.contains(anchor), "the form frame carries {anchor:?}");
    }
    let fields = read_web("src/components/settings/fields.tsx");
    for anchor in [
        "type={revealed ? 'text' : 'password'}",
        "autoComplete=\"new-password\"",
        "aria-invalid",
        "export function SettingsSecretField",
        "export function SettingsSwitchField",
        "export function SettingsChoiceField",
    ] {
        assert!(
            fields.contains(anchor),
            "the form controls carry {anchor:?}"
        );
    }
}

/// The section registry is built from fr assembly-row ids, states the absence
/// of a row rather than fabricating one, and the models section joins the two
/// provider sources with the derived credential reference.
#[test]
fn the_settings_sections_are_built_from_fr_row_ids() {
    let page = read_web("src/components/settings/SettingsPage.tsx");
    for anchor in [
        "{ id: 'web', ns: 'web-entry', label: 'Web 服务', order: SECTION_ORDER.web }",
        "{ id: 'agent-loop', ns: 'agent-loop', label: 'Agent 循环', order: SECTION_ORDER.agentLoop }",
        "{ id: 'shell', ns: 'shell', label: 'Shell', order: SECTION_ORDER.shell }",
        "{ id: 'subagent', ns: 'subagent', label: '子代理', order: SECTION_ORDER.subagent }",
        "{ id: 'web-tools', ns: 'tools-builtin', label: '内置工具', order: SECTION_ORDER.webTools }",
    ] {
        assert!(
            page.contains(anchor),
            "the section registry carries {anchor:?}"
        );
    }
    // No fabricated session-log or theme namespace: fr composes neither.
    assert!(
        !page.contains("session-log-deepseek"),
        "the page never fabricates the dsh session-log namespace"
    );
    let sections = read_web("src/components/settings/SchemaSection.tsx");
    assert!(
        sections.contains("for (const name of declaredFieldsOf(schema))"),
        "the schema section renders only the row's declared fields"
    );
}

/// The models section joins the live routes with the declared directory
/// without duplicating a provider, orders the two official routes first, and
/// derives the credential reference when the profile names none.
#[test]
fn the_models_section_joins_the_provider_directory() {
    let models = read_web("src/components/settings/sections/ModelsSection.tsx");
    for anchor in [
        "export function joinProviderDirectory(",
        "return `${provider.toUpperCase().replace(/[^A-Z0-9]+/g, '_')}_API_KEY`",
        "provider === 'deepseek-account' ? 0 : provider === 'deepseek-official' ? 1 : 2",
        "if (declared.has(provider.id)) continue",
        "export function apiKeyRefOf(",
    ] {
        assert!(
            models.contains(anchor),
            "the models section carries {anchor:?}"
        );
    }
}

/// Every const/enum candidate is read from fr's JSON Schema projection (never
/// the schemastery internal shape), the loader-expression wrapper is skipped,
/// and an undeclared field resolves to null.
#[test]
fn the_schema_field_tree_reads_the_json_schema_projection() {
    let tree = read_web("src/components/settings/schema-form.ts");
    for anchor in [
        "export function fieldNodeOf(",
        "export function declaredFieldsOf(",
        "export function getPath(",
        "export function protocolChoices(",
        "if (candidate.$ref !== undefined) continue",
        "const choices = values.filter((value): value is string => typeof value === 'string')",
    ] {
        assert!(tree.contains(anchor), "the schema tree carries {anchor:?}");
    }
    // The schemastery shape must not leak in.
    assert!(
        !tree.contains("node.type === 'union'"),
        "the tree reads JSON Schema, not the schemastery node shape"
    );
}

/// The admitted expansion: live subagent catalogue is projected without a
/// guessed timestamp, refresh cannot downgrade live state, and its aside reuses
/// one durable session/address owner.
#[test]
fn the_web_subagent_activity_derives_from_durable_projections() {
    let activity = read_web("src/components/subagent-activity.ts");
    for anchor in [
        "subagentTimingOf",
        "tokenUsageOf",
        "usage.cacheReadTokens ?? 0",
        "usage.cacheWriteTokens ?? 0",
        "const end = timing.active.through",
        "timing.settledMs + Math.max(0, end - timing.active.since)",
    ] {
        assert!(
            activity.contains(anchor),
            "durable subagent metric {anchor}"
        );
    }
    let refresh = read_web("src/api/projection-refresh.ts");
    assert!(refresh.contains("applyCached(value.values)"));
    assert!(!refresh.contains(".asOfSeq"));
    let chat = read_web("src/components/SubagentSidebarChat.tsx");
    for anchor in [
        "sessionAddressOf(props.row)",
        "props.parentSessionId",
        "promptSubagent(",
        "interruptSubagent(",
        "const addressKey = JSON.stringify(address)",
        "appStore.applySnapshot(id,", // 4966473 snapshot-merge face; replaces the retired timeline-spread pin
        "appStore.appendAssistant(id, frame.frame)",
        "controller.abort()",
    ] {
        assert!(chat.contains(anchor), "retained sidebar stream {anchor}");
    }
    assert!(
        read_web("src/api/subagents.ts").contains("subagents/interruptByParent"),
        "the sidebar interrupt wire face"
    );
    let lineage = read_web("src/components/SubagentLineage.tsx");
    assert!(lineage.contains("refreshSessionProjections"));
    let dock = read_web("src/components/rightdock/RightDock.tsx");
    assert!(dock.contains("SUBAGENT_CHAT_KIND"));
    assert!(dock.contains("parseSubagentChatAddress(tab.contentId)"));
}

/// localStorage and applies to the document, and never calls `settings.*`.
#[test]
fn the_appearance_section_stays_a_local_preference() {
    let theme = read_web("src/components/theme.ts");
    for anchor in [
        "fr-theme-preference",
        "export function writeAppearance(",
        "export function applyAppearance(",
        "document.body.toggleAttribute('data-ds-dark-theme', active)",
        "export function bootAppearance(",
    ] {
        assert!(
            theme.contains(anchor),
            "the theme module carries {anchor:?}"
        );
    }
    let general = read_web("src/components/chat-preferences.ts");
    assert!(general.contains("export function shouldFoldTurn("));
    assert!(general.contains("preferences.collapseTiming === 'completion' || newerInput"));
    let flow = read_web("src/components/ChatFlow.tsx");
    assert!(
        flow.contains("shouldFoldTurn(preferences")
            && flow.contains("shouldFoldTurn(preferences, foldableTurns.has(turn)")
    );
    let local = read_web("src/components/settings/sections/GeneralConversationSection.tsx");
    assert!(local.contains("role=\"switch\"") && local.contains("writeChatPreferences"));
    let app = read_web("src/App.tsx");
    assert!(
        app.contains("setActiveDockSessionId")
            && app.contains("onInspectCall={preferences.codingView ? onInspectCall : undefined}")
    );
}

/// The document opener is owner-gated (the dsh `isLoopback` counterpart), and
/// the shell closes on Escape and mask click.
#[test]
fn the_settings_shell_gates_the_document_action_on_owner() {
    let root = read_web("src/components/settings/SettingsRoot.tsx");
    for anchor in [
        "export function isOwnerPage(): boolean",
        "snapshot?.owner === true",
        "useModalLayer(dialog, props.open, props.onClose)",
        // The modal overlay (LEDGER C1): a portalled dialog with a mask, a
        // left navigation tablist and a close control — no longer a center
        // page (`viewArea settingsView`).
        "export function SettingsOverlay",
        "createPortal(",
        "role=\"dialog\"",
        "aria-modal=\"true\"",
        "settingsOverlayMask",
        "role=\"tablist\" aria-label=\"设置分区\"",
        "aria-selected={selected}",
    ] {
        assert!(
            root.contains(anchor),
            "the settings shell carries {anchor:?}"
        );
    }
    let page = read_web("src/components/settings/SettingsPage.tsx");
    assert!(
        page.contains("const actions = owner && rpc !== undefined"),
        "the document action is owner-gated"
    );
    assert!(
        page.contains("<SettingsOverlay"),
        "the page composes the overlay shell"
    );
}

/// C9 keeps one editable command catalog across settings, keycaps and dispatch.
#[test]
fn the_shortcut_catalog_drives_local_preferences_and_global_commands() {
    let app = read_web("src/App.tsx");
    for anchor in [
        "shortcuts.register(command)",
        "'shortcuts.open' as ShortcutCommand['id']",
        "'session.new' as ShortcutCommand['id']",
        "newSessionShortcut === undefined",
    ] {
        assert!(
            app.contains(anchor),
            "shortcut catalog wiring carries {anchor:?}"
        );
    }
    let editor = read_web("src/components/shortcuts/Editor.tsx");
    let storage = read_web("src/components/shortcuts/persistence.ts");
    assert!(editor.contains("document.addEventListener('keyup', up, true)"));
    assert!(storage.contains("await this.storage.write(raw)"));
    assert!(storage.contains("revision !== this.snapshot.revision"));
    let elevation = read_web("src/components/menu/elevate-modal.ts");
    assert!(elevation.contains("Math.max(1000, ...used) + 1"));
}

/// The invalidation subscriptions are exactly the four forwarded notifications
/// the existing whitelist already carries.
#[test]
fn the_settings_invalidations_refresh_the_mirror() {
    let page = read_web("src/components/settings/SettingsPage.tsx");
    for event in [
        "'settings/document-updated'",
        "'credentials/record-updated'",
        "'credentials/reference-updated'",
        "'llm/adapters-updated'",
    ] {
        assert!(page.contains(event), "the page subscribes to {event}");
    }
    // The names come from the live emit whitelist, not a second source.
    let events = read_web("src/api/events.ts");
    for name in [
        "'settings/document-updated'",
        "'credentials/record-updated'",
        "'credentials/reference-updated'",
        "'llm/adapters-updated'",
    ] {
        assert!(events.contains(name), "the forwarded table carries {name}");
    }
}

/// The new modules export through their barrels, the settings stylesheet is
/// prefixed and the sample sheets stay byte-identical, and the entry mounts
/// the stylesheet plus the boot appearance.
#[test]
fn the_settings_modules_export_through_the_barrel_files() {
    let api = read_web("src/api/index.ts");
    assert!(
        api.contains("settingsDescribe"),
        "the api barrel re-exports the settings face"
    );
    assert!(
        api.contains("credentialsDescribe"),
        "the api barrel re-exports credentials"
    );
    let state = read_web("src/state/index.ts");
    assert!(
        state.contains("SettingsDescribeMirror"),
        "the state barrel re-exports the mirror"
    );
    assert!(
        state.contains("ConfigFormController"),
        "the state barrel re-exports the config form"
    );
    let components = read_web("src/components/index.ts");
    assert!(
        components.contains("SettingsOverlay"),
        "the components barrel re-exports the shell"
    );
    assert!(
        components.contains("bootAppearance"),
        "the components barrel re-exports the appearance boot"
    );

    // The stylesheet anchors every rule on a settings-prefixed class.
    let css = read_web("src/styles/settings.css");
    for line in css.lines() {
        let selector = line.trim_end();
        if !selector.ends_with('{') || selector.starts_with('@') || selector.starts_with("/*") {
            continue;
        }
        let head = selector
            .trim_start_matches(|c: char| c.is_whitespace())
            .trim_end_matches('{')
            .trim();
        if head.is_empty()
            || head.starts_with("body[data-ds-dark-theme]")
            || head.starts_with(":root")
        {
            continue;
        }
        let anchored: Vec<&str> = head.split(',').map(str::trim).collect();
        assert!(
            anchored.iter().all(|part| part.starts_with(".settings")
                || part.starts_with("body[data-ds-dark-theme] .settings")),
            "every settings rule anchors a settings class: {head}"
        );
    }

    let main = read_web("src/main.tsx");
    assert!(
        main.contains("import './styles/settings.css'"),
        "the entry imports the settings sheet"
    );
    assert!(
        main.contains("bootAppearance()"),
        "the entry paints the stored appearance before mount"
    );
    let sample_index = main
        .find("import './styles/session-actions.css'")
        .expect("sample sheet import");
    let settings_index = main
        .find("import './styles/settings.css'")
        .expect("settings sheet import");
    assert!(
        sample_index < settings_index,
        "the settings sheet follows the sample sheets"
    );
}

/// The config form derives only object sections: a null value is editable
/// only with a schema; an array value is reported unavailable.
#[test]
fn the_config_form_derives_only_object_sections() {
    let form = read_web("src/state/config-form.ts");
    for anchor in [
        "const hasSchema = view.schema !== null && view.schema !== undefined\n    const editable = view.value === null\n      ? hasSchema\n      : typeof view.value === 'object' && !Array.isArray(view.value)\n    const value = view.value === null ? {} : view.value",
        "? { status: 'ready' as const, value }",
        ": { status: 'unavailable' as const, value: undefined }",
        "if (view === undefined) {\n      this.publish({ ...this.snapshot, status: 'unavailable', writable })",
    ] {
        assert!(form.contains(anchor), "the config form carries {anchor:?}");
    }
}

/// The host's `attach_web_api` API-attach sequence drives `webServer` and
/// `typertGateway` through numeric selectors. The host library cannot depend on
/// `fr-wire` (PRD 4.5: the host depends only on `fr-config` + entry crates, so
/// `fr-wire` is a dev-dependency only), so those selectors are plain literals in
/// `assembly.rs` — this eq-pin forces each literal to match the fr-wire owner
/// tables, so a wire renumber cannot silently misroute the host sequence.
#[test]
fn the_assembly_api_attach_selectors_match_the_wire_table() {
    use fr_wire::services::typert_gateway::{METHOD_REGISTER_ENDPOINT, METHOD_REGISTER_EVENTS};
    use fr_wire::services::web_api::METHOD_DESCRIBE as WEB_API_DESCRIBE;
    use fr_wire::services::web_server::{METHOD_API_ATTACH, METHOD_PUBLISH_READY};

    let assembly = std::fs::read_to_string(repo_root().join("crates/fr/src/assembly.rs"))
        .expect("the assembly source reads");
    for (name, value) in [
        ("METHOD_API_ATTACH", METHOD_API_ATTACH),
        ("METHOD_PUBLISH_READY", METHOD_PUBLISH_READY),
        ("METHOD_WEB_API_DESCRIBE", WEB_API_DESCRIBE),
        ("METHOD_GATEWAY_REGISTER_ENDPOINT", METHOD_REGISTER_ENDPOINT),
        ("METHOD_GATEWAY_REGISTER_EVENTS", METHOD_REGISTER_EVENTS),
    ] {
        let anchor = format!("const {name}: u32 = {value};");
        assert!(
            assembly.contains(&anchor),
            "the host selector {name} must equal the fr-wire value {value} ({anchor:?})"
        );
    }
}
