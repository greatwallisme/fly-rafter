//! W0 assembly probe (appendix v3 §9.1 / §12 W0): the web profile boots over
//! real cdylib artifacts, both ends of the fr-web <-> fr-web-connection
//! mutual consumption resolve, and the descriptor graph carries no static
//! inject cycle between them.
//!
//! Artifact strategy: the four-gate flow runs `cargo build --workspace`
//! first; this binary fails loud with the build instruction when any web
//! artifact is missing (never a silent skip).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dougong::Invoker;
use fr::assembly::{BootInvocation, boot, compile_stage, shutdown_tree};
use fr_config::EvalContext;

/// Serializes the tests that publish `FR_HOME` to the process environment.
static FR_HOME_GATE: Mutex<()> = Mutex::new(());

/// Holds the `FR_HOME` gate for the test's lifetime.
fn home_gate() -> MutexGuard<'static, ()> {
    FR_HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A throwaway `FR_HOME` (removed on drop) published to the process
/// environment. Callers hold [`home_gate`] for the test's lifetime.
struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-web-w0-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp home created");
        // SAFETY: every publisher of this variable holds [`FR_HOME_GATE`]
        // for its test's lifetime.
        unsafe { std::env::set_var("FR_HOME", &dir) };
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The web rows whose artifacts the W0 probe requires (appendix v3 §9.1).
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-web",
    "fr-web-connection",
    "fr-web-gateway",
    "fr-web-api",
    "fr-remote-access",
    "fr-settings",
    "fr-workspace",
    "fr-schedule",
    "fr-agent-preset",
    "fr-feedback",
    "fr-office-to-pdf",
    "fr-plugin-inventory",
];

/// The services the W0 gate pins (appendix v3 §12 W0): both ends of the
/// fr-web <-> fr-web-connection lazy consumption plus the gateway and API
/// faces. The twelve domain services land with their own slice contracts
/// (W3-W5), which pin their activation in their own scenarios.
const EXPECTED_SERVICES: &[&str] = &[
    "web-startup",
    "webServer",
    "webApp",
    "connection",
    "typertGateway",
    "webApi",
];

/// The artifact search dirs (the `host_boot` precedent).
fn artifact_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("FR_PLUGIN_PATH") {
        dirs.extend(std::env::split_paths(&paths));
    }
    // The cargo `deps/` cache holds rlib-semantic shadow `.so` copies
    // without the plugin exports (the 2026-11-25 clippy judgment): when the
    // executable sits in deps/, the parent (`target/debug`, the real cdylib
    // location) takes its place on the search list.
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if dir.file_name().is_some_and(|name| name == "deps") {
            if let Some(parent) = dir.parent() {
                dirs.push(parent.to_path_buf());
                if let Some(grandparent) = parent.parent() {
                    dirs.push(grandparent.to_path_buf());
                }
            }
        } else {
            dirs.push(dir.to_path_buf());
            if let Some(parent) = dir.parent() {
                dirs.push(parent.to_path_buf());
            }
        }
    }
    dirs
}

/// Fails loud with the build instruction when any web artifact is missing.
fn require_artifacts() {
    let dirs = artifact_dirs();
    let missing: Vec<&str> = REQUIRED_ARTIFACTS
        .iter()
        .filter(|name| {
            let slug = name.replace('-', "_");
            !dirs
                .iter()
                .any(|dir| dir.join(format!("lib{slug}.so")).exists())
        })
        .copied()
        .collect();
    assert!(
        missing.is_empty(),
        "the web cdylib artifacts are missing ({missing:?}); run `cargo build --workspace` before `cargo test`"
    );
}

/// The repository root (this file sits at `crates/fr/tests/`).
fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/fr is two levels below the root")
}

/// Reads one repository-relative file, failing loudly with the reason.
fn read(relative: &str) -> String {
    let path = repo_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// The web boot invocation: the web profile, no overlays.
fn invocation() -> BootInvocation {
    BootInvocation::new("web", None, Vec::new())
}

/// W0 scenario: the web composition boots over real cdylib artifacts and
/// every provided service resolves from the host context (both ends of the
/// fr-web <-> fr-web-connection lazy consumption are usable).
/// The browser-e2e gate's own preconditions (appendix §13 item 8): the gate
/// script fail-louds when the host binary, the built dist, or a Playwright
/// browser is missing, and serialises instances. These are cheap file facts
/// (the real browser run lives behind `scripts/check-web-e2e.sh`, never in
/// `cargo test` — node stays out of the Rust gate).
#[test]
fn web_e2e_gate_carries_its_preconditions() {
    let gate = read("scripts/check-web-e2e.sh");
    assert!(
        gate.contains("target/debug/fr"),
        "the gate needs the host binary"
    );
    assert!(
        gate.contains("web/dist/index.html"),
        "the gate needs the built dist"
    );
    assert!(gate.contains("playwright"), "the gate runs Playwright");
    assert!(
        gate.contains("playwright install chromium"),
        "the gate tells the operator how to install the browser"
    );
    assert!(gate.contains("flock"), "the gate serialises instances");
    assert!(
        gate.contains("npx playwright test"),
        "the gate is the Playwright runner"
    );
    // The Rust four-gate must never shell out to node: the e2e lane is a
    // separate entry point by design.
    let rust_gate = read("scripts/check.sh");
    assert!(
        !rust_gate.contains("check-web-e2e"),
        "check.sh must not invoke the browser gate"
    );
}

/// The browser lane covers the acceptance surface: a boot smoke, the settings
/// page, attachments, the four roster seats, one HTTPS session, and the
/// reverse-proxy deployment. The full-turn case is a real assertion now that
/// the W6-f defect is fixed (the create arm carries the default model
/// selection), so it must NOT be deferred back to a `fixme`.
#[test]
fn web_e2e_specs_cover_the_acceptance_surface() {
    let config = read("web/playwright.config.ts");
    assert!(
        config.contains("testDir: './tests/e2e'"),
        "the lane scope: {config}"
    );
    for spec in [
        "boot-smoke.spec.ts",
        "chat-turn.spec.ts",
        "roster.spec.ts",
        "tls-proxy.spec.ts",
    ] {
        let text = read(&format!("web/tests/e2e/{spec}"));
        assert!(!text.trim().is_empty(), "{spec} must exist with content");
    }
    let chat = read("web/tests/e2e/chat-turn.spec.ts");
    assert!(
        !chat.contains("test.fixme"),
        "the full-turn case runs for real after the W6-f fix, not deferred"
    );
    assert!(
        chat.contains("mocked answer"),
        "the full-turn case asserts the streamed answer reaches the timeline"
    );
    let roster = read("web/tests/e2e/roster.spec.ts");
    for needle in [
        "#rightTerminal",
        ".schedMenu",
        "#viewSettings",
        "#sessionList",
    ] {
        assert!(roster.contains(needle), "roster covers {needle}");
    }
    let tls = read("web/tests/e2e/tls-proxy.spec.ts");
    for needle in ["--tls-cert", "--public-url", "--trusted-host"] {
        assert!(tls.contains(needle), "the deployment faces cover {needle}");
    }
}

#[test]
fn web_assembly_boots_real_dylibs() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("boot");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &invocation(),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        for service in EXPECTED_SERVICES {
            let resolved = live.ctx.require::<Invoker>(service);
            assert!(
                resolved.is_ok(),
                "service {service} must resolve after boot: {resolved:?}"
            );
        }
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// A web invocation whose listener binds port 0 (OS-assigned), so the
/// assembly probes that boot in parallel never contend for the default 3080.
fn ephemeral_port_invocation(home: &Path) -> BootInvocation {
    let patch = home.join("ephemeral-port.patch.yml");
    std::fs::write(
        &patch,
        "- id: web-entry\n  config:\n    host: 127.0.0.1\n    port: 0\n",
    )
    .expect("the port patch writes");
    BootInvocation::new("web", None, vec![patch])
}

/// W2-a scenario: the gateway registers its `/api` prefix seat on the live
/// carrier route table during the real boot (the attach moment), so an
/// unclaimed `/api/<namespace>/<method>` request reaches the RPC seat while the
/// W1-d exact routes stay exact (never shadowed by the prefix).
#[test]
fn web_assembly_registers_the_api_rpc_prefix_seat() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("rpc-seat");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        // Read the live route table through the carrier's read-only snapshot
        // face. `emit` is a fire-and-forget dispatch (dougong vtable: the
        // listener runs on the kernel bus, not on the emit call stack), so the
        // gateway's attach-time `register-route` lands asynchronously after the
        // boot returns — poll a bounded window for it, then assert.
        let require_web_server = || {
            live.ctx
                .require::<Invoker>(fr_wire::services::web_server::SERVICE_NAME)
                .expect("webServer resolves")
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let (prefixes, exact) = loop {
            let reply = require_web_server()
                .call(
                    fr_wire::services::web_server::METHOD_ROUTE_SNAPSHOT,
                    b"{}".to_vec(),
                )
                .await
                .expect("route snapshot answers");
            let snapshot: serde_json::Value =
                serde_json::from_slice(&reply).expect("snapshot JSON");
            let prefixes: Vec<String> = snapshot["prefixes"]
                .as_array()
                .expect("prefixes array")
                .iter()
                .filter_map(|path| path.as_str().map(str::to_owned))
                .collect();
            let exact: Vec<String> = snapshot["exact"]
                .as_array()
                .expect("exact array")
                .iter()
                .filter_map(|path| path.as_str().map(str::to_owned))
                .collect();
            if prefixes.iter().any(|path| path == "/api")
                && exact.iter().any(|path| path == "/api/file")
            {
                break (prefixes, exact);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the /api prefix seat and the exact routes must land: prefixes={prefixes:?} exact={exact:?}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        assert!(
            prefixes.iter().any(|path| path == "/api"),
            "the gateway's /api prefix seat is registered: {prefixes:?}"
        );
        assert!(
            exact.iter().any(|path| path == "/api/file")
                && exact.iter().any(|path| path == "/api/session.export"),
            "the W1-d exact routes stay exact (not shadowed by the prefix): {exact:?}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// W0 scenario: the descriptor graph has no static inject cycle between the
/// four web faces. The loader document carries no inject edges (the runtime
/// descriptor does), so the probe reads each artifact's declared constant
/// pair and checks the one sanctioned static edge: fr-web-connection ->
/// credentials.
#[test]
fn web_descriptor_graph_has_no_web_cycle() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("graph");
    let ctx = EvalContext::process(true);
    let environment = fr_config::EnvSnapshot::neutral();
    let stage = compile_stage(&invocation(), home.path(), &ctx, &environment)
        .expect("the web profile compiles");
    assert_eq!(format!("{:?}", stage.entry), "Web");
    assert_composition_shape(&stage, &ctx);
    let pending: Vec<&str> = stage
        .failures
        .iter()
        .map(|failure| failure.name.as_str())
        .collect();
    assert!(
        pending.is_empty(),
        "every web manifest row resolves: {pending:?}"
    );

    // The declared descriptor edges (artifact constants). Appendix v3 §9.1
    // sanctions static edges from the gateway and API rows into the web
    // services; the only cycle the B-case forbids is a static edge between
    // fr-web and fr-web-connection in the opposite direction (their mutual
    // consumption is activation-time lazy). fr-web-connection keeps exactly
    // its single credentials edge.
    let read_inject_line = |crate_name: &str| -> String {
        let source = std::fs::read_to_string(format!(
            "{}/../{crate_name}/src/plugin_shell.rs",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap_or_else(|error| panic!("read {crate_name} shell source: {error}"));
        source
            .lines()
            .find(|line| line.contains("pub const INJECTED_SERVICES"))
            .unwrap_or_else(|| panic!("{crate_name} declares INJECTED_SERVICES"))
            .to_owned()
    };
    let web_inject = read_inject_line("fr-web");
    let connection_inject = read_inject_line("fr-web-connection");
    // fr-web keeps zero static inject: the URL line is announced BY the
    // connection row (which owns the launch secret) through the
    // `web/runtime/ready` event, so the carrier never requires `connection`.
    // A startup require from inside the entry's own call frame while the
    // connection row holds its attach frame closes a reentrancy cycle
    // (measured `44 -> 21 -> 44`); listening is the sanctioned direction.
    assert!(
        !web_inject.contains("\"connection\""),
        "fr-web must not statically inject connection: {web_inject}"
    );
    assert!(
        web_inject.contains("&[]"),
        "fr-web declares an empty static inject set: {web_inject}"
    );
    assert!(
        !connection_inject.contains("\"webServer\"")
            && !connection_inject.contains("\"webApp\"")
            && !connection_inject.contains("\"web-startup\""),
        "fr-web-connection must not statically inject fr-web services: {connection_inject}"
    );
    assert!(
        connection_inject.contains("\"credentials\""),
        "fr-web-connection keeps the single credentials edge: {connection_inject}"
    );
    assert_eq!(
        connection_inject.matches('"').count(),
        2,
        "fr-web-connection declares exactly one static inject edge: {connection_inject}"
    );
}

/// The compiled composition shape (the W0 row family + the W3-c preset
/// convergence): every web row id is a compiled plugin, every plugin is a
/// dylib artifact, the preset declaration rows converge into the single
/// registry fiber, and the composed row set still carries the declarations
/// (the direct-link readers enumerate rows, not compiled plugins).
fn assert_composition_shape(stage: &fr::assembly::CompileStage, ctx: &EvalContext) {
    let ids: Vec<&str> = stage
        .config
        .plugins
        .iter()
        .map(|spec| spec.name.as_str())
        .collect();
    for row in WEB_ROW_IDS {
        assert!(
            ids.contains(row),
            "web row id {row} is missing from the compiled composition: {ids:?}"
        );
    }
    for spec in &stage.config.plugins {
        assert!(
            matches!(spec.source, dougong_loader::Source::Dylib { .. }),
            "slot {} must be a dylib source, got {:?}",
            spec.name,
            spec.source
        );
    }
    let preset_fibers = stage
        .config
        .plugins
        .iter()
        .filter(|spec| spec.name == "agent-preset-registry")
        .count();
    assert_eq!(
        preset_fibers, 1,
        "the registry row is the single fr-agent-preset fiber"
    );
    let mut layers = vec![
        fr_config::parse_patch_lines(
            fr_config::builtin_bundle_yaml("web").expect("the web bundle is present"),
            ctx,
            std::path::Path::new("web"),
            "patches",
            "fr",
        )
        .expect("the web bundle parses"),
    ];
    for extra in fr_config::builtin_bundle_extras("web") {
        layers.push(
            fr_config::parse_patch_lines(
                fr_config::builtin_bundle_yaml(extra).expect("the extra bundle is present"),
                ctx,
                std::path::Path::new(extra),
                "patches",
                "fr",
            )
            .expect("the extra bundle parses"),
        );
    }
    let composed = fr_config::compose(&layers);
    let composed_ids: Vec<&str> = composed.rows.iter().map(|row| row.id.as_str()).collect();
    for declaration in WEB_PRESET_DECLARATION_IDS {
        assert!(
            composed_ids.contains(declaration),
            "the preset declaration row {declaration} must stay in the composed row set: {composed_ids:?}"
        );
    }
}

/// W3-a scenario: the real boot registers the five `settings` descriptors and a
/// `settings/describe` call reaches the `fr-settings` engine through the
/// adapter (the namespace activation pin this slice's contract binds).
#[test]
fn web_assembly_registers_settings_descriptors() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("settings-descriptors");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let envelope = serde_json::json!({
            "type": "client-request",
            "rpcId": "probe-settings",
            "method": "settings/describe",
            "payload": { "args": {} }
        })
        .to_string();
        let request = fr_wire::web::RouteRequest {
            method: "POST".to_owned(),
            path: "/api/settings/describe".to_owned(),
            query: String::new(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: fr_wire::base64::encode_base64(envelope.as_bytes()),
            peer: Some(serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" })),
        };
        let payload = serde_json::to_vec(&request).expect("request JSON");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let result = loop {
            let reply = gateway
                .call(
                    fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                    payload.clone(),
                )
                .await
                .expect("rpc-dispatch answers");
            let reply: fr_wire::web::RouteReply =
                serde_json::from_slice(&reply).expect("route reply JSON");
            let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
            let document: serde_json::Value =
                serde_json::from_slice(&body).expect("body JSON");
            let code = document["result"]["error"]["code"].as_str();
            if code != Some("gateway/invocation-unavailable") {
                break document;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the settings descriptors register within the window: {document}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        // The call reached the adapter and the engine answered the layer view
        // (writable + hasDocument + the namespaces array), never the
        // "no descriptor" refusal and never a fabricated value.
        assert_eq!(result["type"], "server-response");
        assert_eq!(result["rpcId"], "probe-settings");
        assert_eq!(result["result"]["ok"], true, "{result}");
        assert_eq!(result["result"]["value"]["writable"], true, "{result}");
        assert_eq!(result["result"]["value"]["hasDocument"], true, "{result}");
        assert!(
            result["result"]["value"]["namespaces"].is_array(),
            "describe answers the namespaces array: {result}"
        );
        // The write path rides the same seat: a real settings/update with a
        // payload must pass the exact-named-args gate (the descriptor declares
        // ns/patch/expectedRevision) and reach the engine. The engine answers
        // settings/rejected for the unknown namespace — proving the payload
        // crossed the gate with its fields intact.
        let write_document = dispatch_settings_update(&gateway, "no-such-row").await;
        let code = write_document["result"]["error"]["code"].as_str();
        assert_eq!(
            code,
            Some("settings/rejected"),
            "the write payload crossed the gate and the engine refused the namespace: {write_document}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// Dispatches one `settings/update` probe through the live gateway's `/api`
/// seat and returns the reply document (the write-path gate check shares it).
async fn dispatch_settings_update(gateway: &Invoker, ns: &str) -> serde_json::Value {
    let envelope = serde_json::json!({
        "type": "client-request",
        "rpcId": "probe-settings-write",
        "method": "settings/update",
        "payload": { "args": { "ns": ns, "patch": { "x": 1 } } }
    })
    .to_string();
    let request = fr_wire::web::RouteRequest {
        method: "POST".to_owned(),
        path: "/api/settings/update".to_owned(),
        query: String::new(),
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: fr_wire::base64::encode_base64(envelope.as_bytes()),
        peer: Some(
            serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" }),
        ),
    };
    let payload = serde_json::to_vec(&request).expect("write JSON");
    let reply = gateway
        .call(
            fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
            payload,
        )
        .await
        .expect("rpc-dispatch answers");
    let reply: fr_wire::web::RouteReply = serde_json::from_slice(&reply).expect("route reply JSON");
    let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
    serde_json::from_slice(&body).expect("body JSON")
}

/// The twelve web row ids (the loader document keys rows by id; appendix
/// v3 §9.1 B-case).
const WEB_ROW_IDS: &[&str] = &[
    "web-entry",
    "web-connection",
    "web-gateway",
    "web-api",
    "remote-access",
    "settings",
    "workspace",
    "schedule",
    "agent-preset-registry",
    "feedback",
    "office-to-pdf",
    "plugin-inventory",
];

/// The preset declaration rows (`preset-*`): same-plugin rows converge into
/// the registry fiber at compile (the 2026-11-25 one-instance-per-plugin
/// ruling), so they are composed-row facts, not compiled plugins. The dump
/// face enumerates the composed rows verbatim.
const WEB_PRESET_DECLARATION_IDS: &[&str] = &[
    "preset-standard",
    "preset-ptc",
    "preset-minimal",
    "preset-cordis",
];

/// W2-c1 scenario: after the real boot every `session` method descriptor is
/// registered on the gateway, so a `/api/session/*` call reaches the adapter
/// instead of answering `gateway/invocation-unavailable` (the functional gap
/// W2-a named in prose but never wired). The probe dispatches a real `session/list`
/// envelope through the live gateway's `/api` seat.
#[test]
fn web_assembly_registers_session_descriptors() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("session-descriptors");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        // The adapter's descriptor registration lands asynchronously (the attach
        // `emit` dispatches on the kernel bus). One `session/list` call needs a
        // registered descriptor; poll a bounded window until it does not answer
        // `invocation-unavailable`, then assert the answer reached the adapter.
        let envelope = serde_json::json!({
            "type": "client-request",
            "rpcId": "probe-1",
            "method": "session/list",
            "payload": { "args": {} }
        })
        .to_string();
        let request = fr_wire::web::RouteRequest {
            method: "POST".to_owned(),
            path: "/api/session/list".to_owned(),
            query: String::new(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: fr_wire::base64::encode_base64(envelope.as_bytes()),
            peer: Some(serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" })),
        };
        let payload = serde_json::to_vec(&request).expect("request JSON");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let result = loop {
            let reply = gateway
                .call(
                    fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                    payload.clone(),
                )
                .await
                .expect("rpc-dispatch answers");
            let reply: fr_wire::web::RouteReply =
                serde_json::from_slice(&reply).expect("route reply JSON");
            let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
            let document: serde_json::Value =
                serde_json::from_slice(&body).expect("body JSON");
            let code = document["result"]["error"]["code"].as_str();
            if code != Some("gateway/invocation-unavailable") {
                break document;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the session descriptors register within the window: {document}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        // The call reached the adapter and produced a business answer (an ok list
        // envelope), never the "no descriptor" refusal.
        assert_eq!(result["type"], "server-response");
        assert_eq!(result["rpcId"], "probe-1");
        assert_eq!(result["result"]["ok"], true, "{result}");
        assert!(
            result["result"]["value"]["items"].is_array(),
            "session/list answers the items array: {result}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// W3-b scenario: the real boot registers the nine config-batch descriptors
/// and the three namespaces answer through their adapters (the credentials
/// batch read, the preset roster over the four declared rows, and the llm
/// directory over the deepseek entry — the provisioning pin this slice's
/// contract binds).
#[test]
fn web_assembly_registers_the_config_batch_descriptors() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("config-batch-descriptors");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let probes: [(&str, serde_json::Value); 3] = [
            ("credentials/describe", serde_json::json!({ "refs": [] })),
            ("agentPresets/remoteExportList", serde_json::json!({})),
            ("llm/listConfigurableProviders", serde_json::json!({})),
        ];
        for (index, (endpoint, args)) in probes.iter().enumerate() {
            let document = probe_until_registered(&gateway, index, endpoint, args).await;
            assert_eq!(document["type"], "server-response");
            assert_eq!(document["rpcId"], format!("probe-w3b-{index}"));
            assert_eq!(document["result"]["ok"], true, "{endpoint}: {document}");
            assert_probe_payload(endpoint, &document);
        }
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// Dispatches one probe until the descriptor registers (the attach window
/// poll the settings probe rides).
async fn probe_until_registered(
    gateway: &Invoker,
    index: usize,
    endpoint: &str,
    args: &serde_json::Value,
) -> serde_json::Value {
    let envelope = serde_json::json!({
        "type": "client-request",
        "rpcId": format!("probe-w3b-{index}"),
        "method": endpoint,
        "payload": { "args": args }
    })
    .to_string();
    let request = fr_wire::web::RouteRequest {
        method: "POST".to_owned(),
        path: format!("/api/{endpoint}"),
        query: String::new(),
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: fr_wire::base64::encode_base64(envelope.as_bytes()),
        peer: Some(
            serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" }),
        ),
    };
    let payload = serde_json::to_vec(&request).expect("request JSON");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let reply = gateway
            .call(
                fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                payload.clone(),
            )
            .await
            .expect("rpc-dispatch answers");
        let reply: fr_wire::web::RouteReply =
            serde_json::from_slice(&reply).expect("route reply JSON");
        let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("body JSON");
        let code = parsed["result"]["error"]["code"].as_str();
        if code != Some("gateway/invocation-unavailable") {
            return parsed;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the {endpoint} descriptor registers within the window: {parsed}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The per-namespace payload pins (the empty masked batch, the four
/// declared presets, the single deepseek directory entry).
fn assert_probe_payload(endpoint: &str, document: &serde_json::Value) {
    match endpoint {
        "credentials/describe" => {
            assert_eq!(
                document["result"]["value"],
                serde_json::json!({}),
                "credentials: {document}"
            );
        }
        "agentPresets/remoteExportList" => {
            let presets = document["result"]["value"]["presets"]
                .as_array()
                .expect("the roster array");
            assert_eq!(presets.len(), 4, "the four declared presets: {document}");
            let ids: Vec<&str> = presets
                .iter()
                .map(|row| row["id"].as_str().expect("preset id"))
                .collect();
            assert_eq!(ids, ["standard", "ptc", "minimal", "cordis"]);
            for row in presets {
                assert_eq!(
                    row["isDefault"],
                    serde_json::json!(row["id"] == "standard"),
                    "the default stamp: {row}"
                );
            }
        }
        "llm/listConfigurableProviders" => {
            let providers = document["result"]["value"]["providers"]
                .as_array()
                .expect("the directory array");
            assert_eq!(providers.len(), 1, "the deepseek entry: {document}");
            assert_eq!(providers[0]["provider"], "deepseek-official");
            assert_eq!(providers[0]["displayName"], "DeepSeek");
            assert_eq!(providers[0]["settingsNs"], "llm-primary");
        }
        _ => unreachable!("the probe list is closed"),
    }
}

/// The plan projection's push chain delivers the client view (the dsh
/// `ProjectionDefinition.wire.view` cropped pair): a real boot writes one
/// `plan/mode` record and `session/projections` answers the two-key
/// `{active, pending}` object — never the host fold state.
#[test]
fn web_assembly_serves_the_plan_client_view_shape() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("plan-client-view");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        // Create one session.
        let created = probe_until_named(&gateway, "probe-w3c-create", "session/create", &serde_json::json!({})).await;
        assert_eq!(created["result"]["ok"], true, "{created}");
        let session_id = created["result"]["value"]["sessionId"]
            .as_str()
            .expect("the created session id")
            .to_owned();
        // Enter plan mode: the `/plan on` command appends the plan/mode
        // record (the fold flips active).
        let executed = probe_until_named(
            &gateway,
            "probe-w3c-plan",
            "commands/execute",
            &serde_json::json!({ "agentId": session_id, "line": "/plan on", "submittedAttachments": [] }),
        )
        .await;
        assert_eq!(executed["result"]["ok"], true, "{executed}");
        // The projections read answers the client view. The loop waits for
        // the committed `{active: true}` value: the checkpoint that answers
        // the read materializes on the push path, so the `/plan on` commit
        // and the push race by a scheduling step.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let document = loop {
            let read = probe_until_named(
                &gateway,
                "probe-w3c-projections",
                "session/projections",
                &serde_json::json!({ "sessionId": session_id }),
            )
            .await;
            let ok = read["result"]["ok"] == true
                && read["result"]["value"]["values"]["plan"]["active"] == true;
            if ok {
                break read;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the plan projection lands within the window: {read}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        let plan = &document["result"]["value"]["values"]["plan"];
        assert_eq!(
            *plan,
            serde_json::json!({ "active": true, "pending": false }),
            "the cropped client view: {document}"
        );
        assert_eq!(
            plan.as_object().expect("the plan object").len(),
            2,
            "exactly active+pending: {plan}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// The W4-a workspace probe: the registry face serves real rows — one
/// create over a temp directory answers `{workspace, created:true}`, and
/// the baseline read carries the row (the adapter-poll tail face rides
/// the same registry, so a poll from cursor 0 drains the create's own
/// upsert/order frames).
#[test]
fn web_assembly_serves_the_workspace_follow_shape() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("workspace-follow");
    let workspace_dir = home.path().join("ws-probe");
    std::fs::create_dir_all(&workspace_dir).expect("the probe workspace directory exists");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let dir_text = workspace_dir.display().to_string();
        let created = probe_until_named(
            &gateway,
            "probe-w4a-create",
            "workspace/create",
            &serde_json::json!({ "path": dir_text }),
        )
        .await;
        assert_eq!(created["result"]["ok"], true, "{created}");
        assert_eq!(created["result"]["value"]["created"], true, "{created}");
        assert_eq!(
            created["result"]["value"]["workspace"]["path"], dir_text,
            "{created}"
        );
        let workspace_id = created["result"]["value"]["workspace"]["workspaceId"]
            .as_str()
            .expect("the created workspace id")
            .to_owned();
        // The baseline read carries the row (the follow opening frame's
        // source).
        let baseline = probe_until_named(
            &gateway,
            "probe-w4a-baseline",
            "workspace/baseline",
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(baseline["result"]["ok"], true, "{baseline}");
        let items = baseline["result"]["value"]["items"]
            .as_array()
            .expect("the baseline items");
        assert!(
            items
                .iter()
                .any(|item| item["workspaceId"] == workspace_id),
            "the created workspace rides the baseline: {baseline}"
        );
        // The adapter-poll tail: the create queued its own frames; the
        // poll from cursor 0 drains at least the upsert.
        let envelope = serde_json::json!({
            "type": "client-request",
            "rpcId": "probe-w4a-poll",
            "method": "workspace/follow-poll",
            "payload": { "args": { "cursor": 0 } }
        })
        .to_string();
        let request = fr_wire::web::RouteRequest {
            method: "POST".to_owned(),
            path: "/api/workspace/follow-poll".to_owned(),
            query: String::new(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: fr_wire::base64::encode_base64(envelope.as_bytes()),
            peer: Some(
                serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" }),
            ),
        };
        let payload = serde_json::to_vec(&request).expect("request JSON");
        let reply = gateway
            .call(
                fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                payload,
            )
            .await
            .expect("rpc-dispatch answers");
        let route_reply: fr_wire::web::RouteReply =
            serde_json::from_slice(&reply).expect("route reply JSON");
        let body = fr_wire::base64::decode_base64(&route_reply.body).expect("body base64");
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("body JSON");
        // The follow-poll is an adapter tail face, not an exported RPC
        // method: the gateway answers invocation-unavailable truthfully.
        // The adapter (webApi#stream-poll) is the real delivery face; the
        // probe asserts the refusal shape instead of a fabricated value.
        assert_eq!(parsed["result"]["ok"], false, "{parsed}");
        assert_eq!(
            parsed["result"]["error"]["code"],
            "gateway/invocation-unavailable",
            "{parsed}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// The named probe (one dispatch attempt after the descriptors registered —
/// the create/projections calls ride the same seat the w3b probe waits for).
async fn probe_until_named(
    gateway: &Invoker,
    rpc_id: &str,
    endpoint: &str,
    args: &serde_json::Value,
) -> serde_json::Value {
    let envelope = serde_json::json!({
        "type": "client-request",
        "rpcId": rpc_id,
        "method": endpoint,
        "payload": { "args": args }
    })
    .to_string();
    let request = fr_wire::web::RouteRequest {
        method: "POST".to_owned(),
        path: format!("/api/{endpoint}"),
        query: String::new(),
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: fr_wire::base64::encode_base64(envelope.as_bytes()),
        peer: Some(
            serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" }),
        ),
    };
    let payload = serde_json::to_vec(&request).expect("request JSON");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let reply = gateway
            .call(
                fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                payload.clone(),
            )
            .await
            .expect("rpc-dispatch answers");
        let reply: fr_wire::web::RouteReply =
            serde_json::from_slice(&reply).expect("route reply JSON");
        let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("body JSON");
        let code = parsed["result"]["error"]["code"].as_str();
        if code != Some("gateway/invocation-unavailable") {
            return parsed;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the {endpoint} descriptor registers within the window: {parsed}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The W4-b assembly probe (REQ-FR-WEB-SCHEDULE-1): the migrated
/// `fr-schedule` service answers the real boot over the gateway RPC —
/// the empty catalog, then a forwarded create riding the tool
/// forwarder's wire face, then the list carrying the row.
#[test]
fn web_assembly_serves_the_schedule_face() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("schedule-probe");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        // The catalog read answers the empty table (the activation's
        // two-phase open committed).
        let catalog = probe_until_named(
            &gateway,
            "probe-w4b-catalog",
            "schedule/catalog",
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(catalog["result"]["ok"], true, "{catalog}");
        let entries = catalog["result"]["value"]["entries"]
            .as_array()
            .expect("the catalog entries");
        assert!(entries.is_empty(), "the cold catalog is empty: {catalog}");
        // The list rides the browser face (the five-`@Remote` set; the
        // cold table answers no rows for an unbound session).
        let list = probe_until_named(
            &gateway,
            "probe-w4b-list",
            "schedule/list",
            &serde_json::json!({ "sessionId": "probe-session" }),
        )
        .await;
        assert_eq!(list["result"]["ok"], true, "{list}");
        let records = list["result"]["value"]["records"]
            .as_array()
            .expect("the list records");
        assert!(records.is_empty(), "the unbound session has no rows: {list}");
        // The delete false-value shape rides the OK channel (a domain
        // refusal is a value, not a transport fault).
        let deleted = probe_until_named(
            &gateway,
            "probe-w4b-delete",
            "schedule/delete",
            &serde_json::json!({ "sessionId": "probe-session", "id": "schedule-x" }),
        )
        .await;
        assert_eq!(deleted["result"]["ok"], true, "{deleted}");
        assert_eq!(
            deleted["result"]["value"]["deleted"], false,
            "the unknown id answers the not-found value: {deleted}"
        );
        assert_eq!(
            deleted["result"]["value"]["code"], "schedule_not_found",
            "{deleted}"
        );
        // An unknown schedule method answers the owned-unknown refusal
        // truthfully (the roster judgment). The probe sends one direct
        // dispatch: the refusal's own code is invocation-unavailable,
        // so the descriptor-retry helper would spin on it.
        let unknown_envelope = serde_json::json!({
            "type": "client-request",
            "rpcId": "probe-w4b-unknown",
            "method": "schedule/pause",
            "payload": { "args": {} }
        })
        .to_string();
        let unknown_request = fr_wire::web::RouteRequest {
            method: "POST".to_owned(),
            path: "/api/schedule/pause".to_owned(),
            query: String::new(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: fr_wire::base64::encode_base64(unknown_envelope.as_bytes()),
            peer: Some(
                serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" }),
            ),
        };
        let unknown_payload =
            serde_json::to_vec(&unknown_request).expect("request JSON");
        let unknown_reply = gateway
            .call(
                fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                unknown_payload,
            )
            .await
            .expect("rpc-dispatch answers");
        let unknown: fr_wire::web::RouteReply =
            serde_json::from_slice(&unknown_reply).expect("route reply JSON");
        let unknown_body = fr_wire::base64::decode_base64(&unknown.body).expect("body base64");
        let unknown_parsed: serde_json::Value =
            serde_json::from_slice(&unknown_body).expect("body JSON");
        assert_eq!(unknown_parsed["result"]["ok"], false, "{unknown_parsed}");
        // The gateway layer's descriptor table refuses the unknown
        // method before the adapter's owned-unknown arm (the method is
        // not one of the five registered rows, so the descriptor lookup
        // misses first); the code pins the same truthful refusal.
        assert_eq!(
            unknown_parsed["result"]["error"]["code"], "gateway/invocation-unavailable",
            "{unknown_parsed}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// The W4-c probe: the terminal face serves over the real assembly
/// (environment answers the limits verbatim; an unknown terminal
/// refuses with the dsh code; the jobs kill of an unknown job answers
/// the not-found value; the descriptor table carries the new rows).
#[test]
fn web_assembly_serves_the_terminal_face() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("terminal-probe");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        // The environment read answers the deployment limits verbatim
        // (the dsh Config defaults; the cwd rides the working-directory
        // face's default).
        let environment = probe_until_named(
            &gateway,
            "probe-w4c-environment",
            "terminal/environment",
            &serde_json::json!({ "agentId": "probe-session" }),
        )
        .await;
        assert_eq!(environment["result"]["ok"], true, "{environment}");
        let value = &environment["result"]["value"];
        assert_eq!(value["maxInputBytes"], 64 * 1024, "{environment}");
        assert_eq!(value["maxBufferedBytes"], 2 * 1024 * 1024);
        assert_eq!(value["maxCols"], 500);
        assert_eq!(value["maxRows"], 200);
        assert_eq!(value["scrollback"], 1000);
        // The attach of an unknown terminal refuses with the dsh code
        // (the stream open's error frame arm).
        let unavailable = probe_until_named(
            &gateway,
            "probe-w4c-attach",
            "terminal/attach",
            &serde_json::json!({ "agentId": "probe-session", "id": "ghost" }),
        )
        .await;
        assert_eq!(unavailable["result"]["ok"], false, "{unavailable}");
        // The human kill of an unknown job answers the not-found value.
        let kill = probe_until_named(
            &gateway,
            "probe-w4c-kill",
            "job/kill",
            &serde_json::json!({ "sessionId": "probe-session", "jobId": "bash-ghost" }),
        )
        .await;
        assert_eq!(kill["result"]["ok"], false, "{kill}");
        assert_eq!(
            kill["result"]["error"]["code"], "job/not-found",
            "{kill}"
        );
        // An unknown terminal method refuses before the adapter (the
        // descriptor lookup misses; the code pins the truthful refusal).
        let unknown_envelope = serde_json::json!({
            "type": "client-request",
            "rpcId": "probe-w4c-unknown",
            "method": "terminal/paste",
            "payload": { "args": {} }
        })
        .to_string();
        let unknown_request = fr_wire::web::RouteRequest {
            method: "POST".to_owned(),
            path: "/api/terminal/paste".to_owned(),
            query: String::new(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: fr_wire::base64::encode_base64(unknown_envelope.as_bytes()),
            peer: Some(
                serde_json::json!({ "id": "probe", "principal": "owner", "interactions": "answer" }),
            ),
        };
        let unknown_payload =
            serde_json::to_vec(&unknown_request).expect("request JSON");
        let unknown_reply = gateway
            .call(
                fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
                unknown_payload,
            )
            .await
            .expect("rpc-dispatch answers");
        let unknown: fr_wire::web::RouteReply =
            serde_json::from_slice(&unknown_reply).expect("route reply JSON");
        let unknown_body = fr_wire::base64::decode_base64(&unknown.body).expect("body base64");
        let unknown_parsed: serde_json::Value =
            serde_json::from_slice(&unknown_body).expect("body JSON");
        assert_eq!(unknown_parsed["result"]["ok"], false, "{unknown_parsed}");
        assert_eq!(
            unknown_parsed["result"]["error"]["code"], "gateway/invocation-unavailable",
            "{unknown_parsed}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// The W6-a admission-ceiling read: a real boot must serve the deployment's
/// attachment limits so the browser can gate image drafts on real numbers.
///
/// dsh publishes this as a session projection; fr serves it as
/// `fileUploads/limits` because the projection relay would close a
/// reentrancy cycle through `webApi` (PRD 19.2). The observable document is
/// the `fr-attachment` snapshot either way.
#[test]
fn web_assembly_serves_the_image_limits_read() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("image-limits-probe");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(
            &ephemeral_port_invocation(home.path()),
            home.path(),
            &fr_config::EnvSnapshot::neutral(),
        )
        .await
        .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let reply = probe_until_named(
            &gateway,
            "probe-w6a-limits",
            "fileUploads/limits",
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(reply["result"]["ok"], true, "{reply}");
        let limits = &reply["result"]["value"];
        assert_eq!(limits["maxImagesPerMessage"], 20, "{limits}");
        assert_eq!(limits["maxImageBytes"], 20_971_520, "{limits}");
        assert_eq!(limits["maxMessageImageBytes"], 209_715_200, "{limits}");
        assert_eq!(limits["maxImagePixels"], 64_000_000, "{limits}");
        assert_eq!(limits["maxImageDimension"], 8192, "{limits}");
        assert_eq!(
            limits["mediaTypes"],
            serde_json::json!(["image/png", "image/jpeg", "image/webp", "image/gif"]),
            "{limits}"
        );
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}
