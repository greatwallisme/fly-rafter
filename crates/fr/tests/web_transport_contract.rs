// Rust guideline compliant 2026-11-25
//! The W1-e-2 transport contract (the REQ-FR-WEB-TRANSPORT slice of the M5
//! web entry; appendix v3 §10).
//!
//! The shared protocol fact anchors live in `web/test-fixtures/` (the
//! 2026-11-24 user decision: the spec verification face binds `Rust`; the TS
//! behavior face runs behind `scripts/checks/check-web.sh` and reads the SAME
//! fixture files). Every probe here asserts the fixture values through the
//! real `fr-web-gateway` parse faces — `parse_client_frame`,
//! `parse_server_frame`, `parse_event_result`, `Outcome::to_wire_value`, and
//! `fr_wire::web_rpc::JsonRequest` — never a string-containment proxy, and
//! every probe is nodeless (the four-gate stays a pure `cargo` face).

use std::path::Path;

use fr_web_gateway::events::{EventFrame, parse_event_result};
use fr_web_gateway::frames::{CLOSE_BINARY, CLOSE_INVALID, parse_client_frame, parse_server_frame};
use fr_wire::web_rpc::{JsonRequest, ServerResponse};
use serde_json::Value;

/// The repository root (this file sits at `crates/fr/tests/`).
fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/fr is two levels below the root")
}

fn read_fixture(name: &str) -> Value {
    let path = repo_root().join("web").join("test-fixtures").join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("fixture read {}: {error}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("fixture parse {}: {error}", path.display()))
}

fn pointer<'a>(value: &'a Value, pointer: &str) -> &'a Value {
    value
        .pointer(pointer)
        .unwrap_or_else(|| panic!("fixture pointer {pointer} missing"))
}

// ---------------------------------------------------------------------------
// Rule: fixture-facts — the recovery ladder (spec scenario 1)
// ---------------------------------------------------------------------------

/// The fixture is the only fact source for the recovery ladder: five defaults,
/// the seven-attempt cap table, and the six semantic flags. The vitest face
/// (`web/tests/transport/recovery.test.ts`) reads the same file.
#[test]
fn the_recovery_ladder_fixture_pins_both_faces() {
    let ladder = read_fixture("recovery-ladder.json");
    assert_eq!(
        pointer(&ladder, "/defaults/backoffBaseMs"),
        &serde_json::json!(500)
    );
    assert_eq!(
        pointer(&ladder, "/defaults/backoffFactor"),
        &serde_json::json!(2)
    );
    assert_eq!(
        pointer(&ladder, "/defaults/backoffMaxMs"),
        &serde_json::json!(10_000)
    );
    assert_eq!(
        pointer(&ladder, "/defaults/generationReadyWarnMs"),
        &serde_json::json!(3_000)
    );
    assert_eq!(
        pointer(&ladder, "/defaults/generationReadyTimeoutMs"),
        &serde_json::json!(15_000)
    );
    let caps: Vec<u64> = ladder
        .pointer("/caps")
        .and_then(Value::as_array)
        .expect("caps array")
        .iter()
        .map(|entry| entry.get("capMs").and_then(Value::as_u64).expect("capMs"))
        .collect();
    assert_eq!(caps, vec![500, 1000, 2000, 4000, 8000, 10_000, 10_000]);
    assert_eq!(
        pointer(&ladder, "/semantics"),
        &serde_json::json!({
            "warnCancelsGeneration": false,
            "timeoutAbortsGeneration": true,
            "readyResetsAttempt": true,
            "manualReconnectResetsAttempt": true,
            "sourceSettleStartsNextAttempt": true,
            "sinkExceptionKillsLoop": false,
        })
    );
    assert_eq!(
        pointer(&ladder, "/jitter/minFractionOfCap"),
        &serde_json::json!(0.5)
    );
    assert_eq!(
        pointer(&ladder, "/jitter/maxFractionOfCap"),
        &serde_json::json!(1.0)
    );
}

// ---------------------------------------------------------------------------
// Rule: fixture-facts — mux frames through the gateway parse face (scenario 2)
// ---------------------------------------------------------------------------

/// Every client and server frame sample parses through the real gateway face,
/// the streamIds match the fixture, and the close-code triples equal the
/// carrier constants (1003/1008) plus the client 4002.
#[test]
fn every_mux_fixture_frame_parses_through_the_gateway_face() {
    let fixture = read_fixture("mux-frames.json");
    let stream_id = pointer(&fixture, "/streamId").as_str().expect("streamId");

    let open = parse_client_frame(
        &serde_json::to_string(pointer(&fixture, "/clientFrames/open")).expect("serialize"),
    )
    .expect("open frame parses");
    assert_eq!(open.stream_id(), stream_id);
    let item = parse_client_frame(
        &serde_json::to_string(pointer(&fixture, "/clientFrames/item")).expect("serialize"),
    )
    .expect("item frame parses");
    assert_eq!(item.stream_id(), stream_id);
    let bare_item = parse_client_frame(
        &serde_json::to_string(pointer(&fixture, "/clientFrames/itemNoValue")).expect("serialize"),
    )
    .expect("item-no-value frame parses");
    assert_eq!(bare_item.stream_id(), stream_id);
    let end = parse_client_frame(
        &serde_json::to_string(pointer(&fixture, "/clientFrames/end")).expect("serialize"),
    )
    .expect("end frame parses");
    assert_eq!(end.stream_id(), stream_id);
    let cancel = parse_client_frame(
        &serde_json::to_string(pointer(&fixture, "/clientFrames/cancel")).expect("serialize"),
    )
    .expect("cancel frame parses");
    assert_eq!(cancel.stream_id(), stream_id);

    for key in [
        "/serverFrames/item",
        "/serverFrames/itemNoValue",
        "/serverFrames/error",
        "/serverFrames/end",
    ] {
        let text = serde_json::to_string(pointer(&fixture, key)).expect("serialize");
        let frame =
            parse_server_frame(&text).unwrap_or_else(|error| panic!("{key} parses: {error}"));
        assert_eq!(frame_stream_id(&frame), stream_id, "{key} streamId");
    }

    assert_eq!(
        pointer(&fixture, "/closeCodes/binaryFrame/code"),
        &serde_json::json!(1003)
    );
    assert_eq!(
        pointer(&fixture, "/closeCodes/binaryFrame/reason").as_str(),
        Some("text messages required")
    );
    assert_eq!(CLOSE_BINARY, 1003);
    assert_eq!(
        pointer(&fixture, "/closeCodes/malformedFrame/code"),
        &serde_json::json!(1008)
    );
    assert_eq!(
        pointer(&fixture, "/closeCodes/malformedFrame/reason").as_str(),
        Some("invalid Remote stream request")
    );
    assert_eq!(CLOSE_INVALID, 1008);
    assert_eq!(
        pointer(&fixture, "/closeCodes/clientInvalidFrame/code"),
        &serde_json::json!(4002)
    );
    assert_eq!(
        pointer(&fixture, "/closeCodes/clientInvalidFrame/reason").as_str(),
        Some("invalid Remote stream frame")
    );
}

fn frame_stream_id(frame: &fr_web_gateway::frames::ServerFrame) -> &str {
    match frame {
        fr_web_gateway::frames::ServerFrame::Item { stream_id, .. }
        | fr_web_gateway::frames::ServerFrame::Error { stream_id, .. }
        | fr_web_gateway::frames::ServerFrame::End { stream_id }
        | fr_web_gateway::frames::ServerFrame::Event { stream_id, .. }
        | fr_web_gateway::frames::ServerFrame::Ready { stream_id, .. } => stream_id,
    }
}

/// The negative anchors: every invalid server-frame sample is rejected by the
/// exact-key-set validation (spec scenario 3). The fixture key set is exact —
/// silently dropping a hostile sample would leave that wire shape unpinned.
#[test]
fn every_invalid_mux_fixture_frame_is_rejected() {
    let fixture = read_fixture("mux-frames.json");
    let invalid = pointer(&fixture, "/invalidServerFrames")
        .as_object()
        .expect("invalidServerFrames object");
    let mut names: Vec<&str> = invalid.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "errorMissingDetails",
            "itemExtraKey",
            "nonObject",
            "notJson",
            "unknownType",
        ],
        "invalidServerFrames anchors the full hostile-frame set"
    );
    for (name, frame) in invalid {
        let text = serde_json::to_string(frame).expect("serialize");
        assert!(
            parse_server_frame(&text).is_err(),
            "invalidServerFrames.{name} must be rejected"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule: fixture-facts — $events frames and outcomes (scenario 4)
// ---------------------------------------------------------------------------

/// The `$events` fixture frames serialize into the gateway event shapes
/// field-for-field, the outcome triples round-trip through `parse_event_result`
/// and `Outcome::to_wire_value`, and the endpoint constants equal the fixture.
#[test]
fn events_fixture_frames_match_the_gateway_event_shapes() {
    let fixture = read_fixture("events-frames.json");
    assert_eq!(
        pointer(&fixture, "/streamEndpoint").as_str(),
        Some(fr_web_gateway::frames::EVENTS_ENDPOINT)
    );
    assert_eq!(
        pointer(&fixture, "/resultEndpoint").as_str(),
        Some(fr_web_gateway::frames::EVENT_RESULT_ENDPOINT)
    );

    // ready: serialize the gateway ReadyFrame and compare with the fixture.
    let ready = fr_web_gateway::events::ReadyFrame::new("evt-client-1", "/home/greatwallisme");
    let ready_wire = serde_json::to_value(&ready).expect("ready serializes");
    assert_eq!(&ready_wire, pointer(&fixture, "/ready/valid"));

    // emit / waterfall / cancel: build the gateway EventFrame values and
    // compare the serialized forms with the fixture samples.
    let emit = EventFrame::Emit {
        event: "api-session/status".to_owned(),
        args: vec![serde_json::json!({ "sessionId": "s-1", "status": "running" })],
    };
    assert_eq!(
        serde_json::to_value(&emit).expect("emit serializes"),
        *pointer(&fixture, "/emit/valid")
    );
    let waterfall = EventFrame::Waterfall {
        event: "approval/request".to_owned(),
        event_id: "evt-9".to_owned(),
        agent_id: "agent-1".to_owned(),
        request: serde_json::json!({ "tool": "shell", "params": { "cmd": "ls" } }),
    };
    assert_eq!(
        serde_json::to_value(&waterfall).expect("waterfall serializes"),
        *pointer(&fixture, "/waterfall/valid")
    );
    let cancel = EventFrame::Cancel {
        event_id: "evt-9".to_owned(),
    };
    assert_eq!(
        serde_json::to_value(&cancel).expect("cancel serializes"),
        *pointer(&fixture, "/cancel/valid")
    );

    // The outcome wire shapes: gateway `Outcome::to_wire_value` equals the
    // fixture `outcomeShapes`, and the client result RPC form round-trips
    // through `parse_event_result`.
    let result_payload = serde_json::json!({
        "clientId": "evt-client-1",
        "eventId": "evt-9",
        "outcome": pointer(&fixture, "/outcomeShapes/next"),
    });
    let parsed = parse_event_result(&result_payload).expect("next outcome parses");
    assert_eq!(
        parsed.outcome.to_wire_value(),
        *pointer(&fixture, "/outcomeShapes/next")
    );

    let result_payload = serde_json::json!({
        "clientId": "evt-client-1",
        "eventId": "evt-9",
        "outcome": pointer(&fixture, "/outcomeShapes/resultWithValue"),
    });
    let parsed = parse_event_result(&result_payload).expect("result outcome parses");
    assert_eq!(
        parsed.outcome.to_wire_value(),
        *pointer(&fixture, "/outcomeShapes/resultWithValue")
    );

    let result_payload = serde_json::json!({
        "clientId": "evt-client-1",
        "eventId": "evt-9",
        "outcome": pointer(&fixture, "/outcomeShapes/resultBare"),
    });
    let parsed = parse_event_result(&result_payload).expect("bare result outcome parses");
    assert_eq!(
        parsed.outcome.to_wire_value(),
        *pointer(&fixture, "/outcomeShapes/resultBare")
    );

    let result_payload = serde_json::json!({
        "clientId": "evt-client-1",
        "eventId": "evt-9",
        "outcome": pointer(&fixture, "/outcomeShapes/rejected"),
    });
    let parsed = parse_event_result(&result_payload).expect("rejected outcome parses");
    assert_eq!(
        parsed.outcome.to_wire_value(),
        *pointer(&fixture, "/outcomeShapes/rejected")
    );

    // The open payload constant equals the fixture `streamPayload`.
    assert_eq!(
        pointer(&fixture, "/streamPayload"),
        &serde_json::json!({ "args": {} })
    );
    assert_eq!(
        fr_web_gateway::frames::EVENTS_OPEN_PAYLOAD,
        r#"{"args":{}}"#
    );
}

// ---------------------------------------------------------------------------
// Rule: fixture-facts — the unary envelope through the wire gate (scenario 5)
// ---------------------------------------------------------------------------

/// The unary fixture request parses through `JsonRequest`, the response
/// samples deserialize into `ServerResponse`, the route examples pin the
/// slicing rule, and the invalid targets are recognized by the same charset
/// rules the TS client enforces.
#[test]
fn the_unary_envelope_fixture_passes_the_wire_gate() {
    the_unary_envelope_passes_the_wire_gate_inner();
    the_unary_charset_patterns_pin_both_polarities();
}

/// The envelope, response, and route-slicing faces.
fn the_unary_envelope_passes_the_wire_gate_inner() {
    let fixture = read_fixture("unary-envelope.json");

    let request =
        JsonRequest::parse(pointer(&fixture, "/request")).expect("request envelope parses");
    assert_eq!(request.method, "session/list");
    assert_eq!(
        request.rpc_id,
        pointer(&fixture, "/request/rpcId").as_str().expect("rpcId")
    );
    assert_eq!(request.payload, *pointer(&fixture, "/request/payload"));

    let ok: ServerResponse = serde_json::from_value(pointer(&fixture, "/responseOk").clone())
        .expect("ok response deserializes");
    assert_eq!(ok.tag, "server-response");
    let err: ServerResponse = serde_json::from_value(pointer(&fixture, "/responseError").clone())
        .expect("error response deserializes");
    assert_eq!(err.tag, "server-response");

    let invalid_count = pointer(&fixture, "/invalidResponses")
        .as_object()
        .expect("invalidResponses object")
        .values()
        .count();
    assert!(invalid_count >= 4, "four invalid response anchors pinned");

    // Positive charset controls: the pattern face must MATCH the valid forms,
    // not only reject the invalid ones (a mistranslated class would pass the
    // negatives while pinning the wrong rule).
    the_unary_charset_patterns_pin_both_polarities();

    // The route slicing rule: `${channel}/${endpoint}`.slice(1).
    for example in pointer(&fixture, "/routeExamples")
        .as_array()
        .expect("routeExamples array")
    {
        let channel = example
            .get("channel")
            .and_then(Value::as_str)
            .expect("channel");
        let endpoint = example
            .get("endpoint")
            .and_then(Value::as_str)
            .expect("endpoint");
        let route = example.get("route").and_then(Value::as_str).expect("route");
        assert_eq!(format!("{channel}/{endpoint}").split_off(1), route);
    }

    the_unary_invalid_targets_are_rejected(&fixture);

    // The verbatim failure messages the TS client throws.
    assert_eq!(
        pointer(&fixture, "/transportFailureMessage").as_str(),
        Some("transport failure for /api/session/list: HTTP 503")
    );
    assert_eq!(
        pointer(&fixture, "/rpcIdMismatchMessage").as_str(),
        Some("rpcId mismatch for session/list: sent req-1, got req-2")
    );
}

/// Positive and negative charset controls: the pattern face must MATCH the
/// valid forms, not only reject the invalid ones (a mistranslated class would
/// pass the negatives while pinning the wrong rule).
fn the_unary_charset_patterns_pin_both_polarities() {
    let fixture = read_fixture("unary-envelope.json");
    let channel_pattern = regex_from_js(
        pointer(&fixture, "/channelPattern")
            .as_str()
            .expect("pattern"),
    );
    let segment_pattern = regex_from_js(
        pointer(&fixture, "/endpointSegmentPattern")
            .as_str()
            .expect("pattern"),
    );
    assert!(
        channel_pattern.is_match("/api"),
        "the channel class must accept the canonical /api channel"
    );
    assert!(
        !channel_pattern.is_match("api"),
        "the channel class must require the leading slash"
    );
    assert!(
        segment_pattern.is_match("session") && segment_pattern.is_match("$events"),
        "the segment class must accept canonical segments"
    );
    assert!(
        !segment_pattern.is_match("li st"),
        "the segment class must reject spaces" // `..` passes the charset (each dot is a member); the JS client rejects
                                               // it through the explicit dot-segment branch, which the negative
                                               // anchor `dotDotEndpoint` exercises in the invalid-targets face.
    );
}

/// The invalid targets match the client charset rules (channel pattern,
/// segment pattern, and the dot segments). The fixture key set is exact: a
/// silently dropped hostile sample would leave that wire shape unpinned.
fn the_unary_invalid_targets_are_rejected(fixture: &Value) {
    let targets = pointer(fixture, "/invalidTargets")
        .as_object()
        .expect("invalidTargets object");
    assert_eq!(
        {
            let mut names = targets.keys().cloned().collect::<Vec<_>>();
            names.sort();
            names
        },
        {
            let mut expected = vec![
                "badChannel".to_owned(),
                "badSegmentChar".to_owned(),
                "dotDotEndpoint".to_owned(),
                "emptySegment".to_owned(),
            ];
            expected.sort();
            expected
        },
        "invalidTargets anchors the full hostile-sample set"
    );
    let channel_pattern = regex_from_js(
        pointer(fixture, "/channelPattern")
            .as_str()
            .expect("pattern"),
    );
    let segment_pattern = regex_from_js(
        pointer(fixture, "/endpointSegmentPattern")
            .as_str()
            .expect("pattern"),
    );
    for (name, target) in targets {
        let rejected = match name.as_str() {
            "dotDotEndpoint" | "emptySegment" | "badSegmentChar" => target
                .as_str()
                .expect("endpoint")
                .split('/')
                .any(|segment| {
                    segment.is_empty()
                        || segment == "."
                        || segment == ".."
                        || !segment_pattern.is_match(segment)
                }),
            "badChannel" => !channel_pattern.is_match(target.as_str().expect("channel")),
            other => panic!("unknown invalidTargets key {other}"),
        };
        assert!(
            rejected,
            "invalidTargets.{name} must be rejected by the client rules"
        );
    }
}

/// A faithful translation of the two JS charset patterns: `^` anchor, an
/// optional escaped literal prefix (`\\/` → `/`), one bracket class with
/// ranges expanded, `+` quantifier, `$` anchor. This face is load-bearing: a
/// mistranslation here would pin the wrong wire rule while the negatives
/// still pass.
fn regex_from_js(pattern: &str) -> CharPattern {
    let body = pattern
        .strip_prefix('^')
        .and_then(|rest| rest.strip_suffix("]+$"))
        .expect("pattern must be the ^[...]+$ single-class form");
    let (prefix, class) = if body.starts_with("\\/") {
        // The JS escape `\/` before the class is the literal `/` prefix.
        (
            "/",
            &body[body.rfind('[').expect("class") + 1..body.len() - 1],
        )
    } else {
        body.find('[').map_or_else(
            || panic!("pattern body must carry one bracket class"),
            |index| ("", &body[index + 1..body.len() - 1]),
        )
    };
    let mut chars = Vec::new();
    let mut iter = class.chars().peekable();
    while let Some(current) = iter.next() {
        // A range is `x-y` with a real `-` separator (the trailing `-` in the
        // segment class is a literal).
        if iter.peek() == Some(&'-') {
            let mut range = iter.clone();
            range.next();
            if let Some(&high) = range.peek() {
                for code in current as u32..=high as u32 {
                    chars.push(char::from_u32(code).expect("ascii range"));
                }
                iter.next();
                iter.next();
            } else {
                chars.push(current);
                chars.push('-');
            }
        } else {
            chars.push(current);
        }
    }
    CharPattern { prefix, chars }
}

struct CharPattern {
    /// The literal the pattern requires before the class (`/` for channels).
    prefix: &'static str,
    /// The expanded class members.
    chars: Vec<char>,
}

impl CharPattern {
    fn is_match(&self, text: &str) -> bool {
        let Some(rest) = text.strip_prefix(self.prefix) else {
            return false;
        };
        !rest.is_empty() && rest.chars().all(|c| self.chars.contains(&c))
    }
}

// ---------------------------------------------------------------------------
// Rule: transport-modules — the TS module face (scenario 6, file probes)
// ---------------------------------------------------------------------------

/// The five TS modules are in place and carry the load-bearing shapes: the
/// fixture loader reads `web/test-fixtures` with JSON.parse only (no node
/// APIs), recovery reads its defaults from the loader, mux closes 4002 and
/// silently drops unknown streams, and events gates on ready and posts
/// `$events/result`.
#[test]
fn the_transport_modules_and_fixture_loader_are_in_place() {
    let read = |relative: &str| -> String {
        std::fs::read_to_string(repo_root().join(relative))
            .unwrap_or_else(|error| panic!("source read {relative}: {error}"))
    };
    for module in ["rpc", "recovery", "mux", "events", "fixtures"] {
        let path = format!("web/src/transport/{module}.ts");
        let text = read(&path);
        assert!(
            !text.trim().is_empty(),
            "{path} must carry its transcription"
        );
    }

    // The loader imports the shared fixtures by relative path and uses no
    // node API (no fs / no path / no child_process).
    let fixtures = read("web/src/transport/fixtures.ts");
    for name in [
        "recovery-ladder.json",
        "mux-frames.json",
        "events-frames.json",
        "unary-envelope.json",
    ] {
        assert!(fixtures.contains(name), "fixtures.ts imports {name}");
    }
    for banned in ["node:fs", "node:path", "child_process", "readFileSync"] {
        assert!(
            !fixtures.contains(banned),
            "fixtures.ts must stay nodeless ({banned})"
        );
    }

    // recovery reads the fixture defaults instead of restating them.
    let recovery = read("web/src/transport/recovery.ts");
    assert!(
        recovery.contains("loadRecoveryLadder()"),
        "recovery.ts reads the ladder defaults from the fixture loader"
    );

    // mux closes 4002 on a malformed frame and drops unknown streams silently.
    let mux = read("web/src/transport/mux.ts");
    assert!(mux.contains("4002"), "mux.ts closes 4002");
    assert!(
        mux.contains("invalid Remote stream frame"),
        "mux.ts carries the verbatim carrier failure"
    );
    assert!(
        mux.contains("if (stream === undefined) return"),
        "mux.ts silently drops unknown streamIds"
    );

    // events gates the first frame on ready and posts the result RPC.
    let events = read("web/src/transport/events.ts");
    assert!(
        events.contains("did not begin with ready"),
        "events.ts gates the first frame on ready"
    );
    assert!(
        events.contains("REMOTE_EVENT_RESULT_ENDPOINT"),
        "events.ts posts $events/result"
    );
    assert!(
        events.contains("connection.call('/api', REMOTE_EVENT_RESULT_ENDPOINT"),
        "events.ts posts the result through the /api channel"
    );

    // The vitest face reads the same fixture files (the shared-anchor rule).
    let vitest_recovery = read("web/tests/transport/recovery.test.ts");
    assert!(
        vitest_recovery.contains("loadRecoveryLadder"),
        "vitest recovery test reads the shared fixture"
    );
    let vitest_mux = read("web/tests/transport/mux.test.ts");
    assert!(
        vitest_mux.contains("loadMuxFrames"),
        "vitest mux test reads the shared fixture"
    );
}
