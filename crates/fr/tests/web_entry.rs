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

/// Holds the `FR_HOME` gate for the test's lifetime and pins the web
/// profile the in-process boots run under.
fn home_gate() -> MutexGuard<'static, ()> {
    let guard = FR_HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner);
    // The in-process boot skips `fr`'s launcher env publication, so an
    // ambient `FR_PROFILE` (for example `tui` when the tests run inside a
    // Fly Rafter shell) would fold the TUI preset layer into every web
    // boot and make the roster depend on the caller's environment.
    // SAFETY: every web boot test in this binary holds this gate; the
    // tests that bypass it only inspect files and never read the env.
    unsafe {
        std::env::set_var("FR_PROFILE", "web");
    }
    guard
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
#[rustfmt::skip]
const REQUIRED_ARTIFACTS: &[&str] = &[
    "fr-web", "fr-auxiliary-model", "fr-auxiliary-model-slot", "fr-deliverable-file-references",
    "fr-mcp-manager",
    "fr-web-connection", "fr-web-gateway", "fr-web-api", "fr-remote-access", "fr-settings",
    "fr-workspace", "fr-schedule", "fr-agent-preset", "fr-feedback", "fr-office-kit", "fr-tool-document", "fr-skill-office",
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
/// (the real browser run lives behind `scripts/checks/check-web.sh`, never in
/// `cargo test` — node stays out of the Rust gate).
#[test]
fn web_e2e_gate_carries_its_preconditions() {
    let gate = read("scripts/checks/check-web.sh");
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
    let rust_gate = read("scripts/checks/check.sh");
    assert!(
        !rust_gate.contains("check-web.sh"),
        "check.sh must not invoke the web gate"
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
    // W6-g: the timeline renders the streamed reasoning block (PRD 18.5 item 3),
    // asserted in the real browser against the scripted provider's thinking
    // burst.
    assert!(
        chat.contains(".reasoningRoot"),
        "the full-turn case asserts the reasoning disclosure renders"
    );
    let roster = read("web/tests/e2e/roster.spec.ts");
    for needle in [
        "#rightDock",
        ".schedMenu",
        "settings-overlay",
        "#sessionList",
        // W6-g: the roster RPC face (every unary namespace answers over /api)
        // and the fork/slash browser seats.
        "every roster namespace answers over /api",
        "sessionRowMenuTrigger",
        "分叉会话",
        ".slashMenu",
    ] {
        assert!(roster.contains(needle), "roster covers {needle}");
    }
    // W6-g: the roster probes must call the real namespaces whose inject gap was
    // fixed (a regression to a dead `undeclared_dependency` face fails here).
    for endpoint in [
        "pluginInventory/list",
        "pluginManager/listBundles",
        "officeKit/generation",
        "directoryPicker/list",
    ] {
        assert!(
            roster.contains(endpoint),
            "the roster RPC probe covers {endpoint}"
        );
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
            &ephemeral_port_invocation(home.path()),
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
    // its credentials and builtin-tools edges (the latter registers the
    // web-runtime FR_WEB_URL contributor through the shell-env wire face).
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
        connection_inject.contains("\"credentials\"")
            && connection_inject.contains("\"builtin-tools\""),
        "fr-web-connection keeps credentials and builtin-tools edges: {connection_inject}"
    );
    assert_eq!(
        connection_inject.matches('"').count(),
        4,
        "fr-web-connection declares exactly two static inject edges: {connection_inject}"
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
    "office-kit",
    "skill-office",
    "tool-document",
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

/// The W6 (Phase 2) probe: the `sessionStats` projection unit registers with
/// the web assembly, so a session's `session/projections` read carries the key
/// (the Activity pill's whole-log counts and wall times). A freshly created
/// session answers the all-zero totals — the key is present, never fabricated.
#[test]
fn web_assembly_serves_the_session_stats_projection_key() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("session-stats");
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
        let created = probe_until_named(
            &gateway,
            "probe-stats-create",
            "session/create",
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(created["result"]["ok"], true, "{created}");
        let session_id = created["result"]["value"]["sessionId"]
            .as_str()
            .expect("the created session id")
            .to_owned();
        // The registered `sessionStats` unit answers its key on the
        // projections read: a fresh session folds to the all-zero totals.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let stats = loop {
            let read = probe_until_named(
                &gateway,
                "probe-stats-projections",
                "session/projections",
                &serde_json::json!({ "sessionId": session_id }),
            )
            .await;
            if let Some(stats) = read["result"]["value"]["values"].get("sessionStats")
                && !stats.is_null()
            {
                break stats.clone();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the sessionStats key lands within the window: {read}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        assert_eq!(
            stats,
            serde_json::json!({
                "turns": 0, "steps": 0, "llmMs": 0, "toolMs": 0,
                "ttftMs": 0, "ttftSteps": 0, "decodeMs": 0, "decodeTokens": 0,
            }),
            "the eight published totals: {stats}"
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

// ---------------------------------------------------------------------------
// §13 item 3: a web turn's session log carries the same event-type set and
// per-event field-path set as the frozen dsh golden (the headless acceptance-3
// cross-check, `golden_session.rs`, replayed through the web entry).
//
// The golden's dimensions are the tool-name set, the event-type set, and each
// event type's field-path set; cross-type ordering and event counts are not
// asserted (the golden's cli-mock flips reasoning effort at step 2, and the
// host event pump seeds asynchronously). The web driver and the headless driver
// run the same agent-loop over the same canonical path, so the same task must
// produce the same shape.

#[path = "common/mod.rs"]
mod common;

use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::Value;

/// The one task both the golden and this probe run (verbatim from the golden's
/// prompt).
const WEB_TASK_PROMPT: &str =
    "Prove the product headless profile path with one real tool round trip.";

/// The dsh golden's first exchange: one reasoning block and the bash tool call
/// (the deepseek SSE `tool_use` shape), copied verbatim from `golden_session.rs`
/// so the two runs drive the identical script.
const WEB_TOOL_CALL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Inspecting the task before the tool call.\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"cli-smoke-call\",\"name\":\"bash\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"command\\\":\\\"printf CLI_TOOL_ROUND_TRIP\\\",\\\"description\\\":\\\"Prove the CLI tool round trip.\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":1}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":3}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// The dsh golden's final answer after the tool result.
const WEB_FINAL_BODY: &str = ": ping

event: message_start
data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"CLI tool round trip complete: CLI_TOOL_ROUND_TRIP\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

/// One scripted Messages provider for the web turn (the `golden_session`
/// `MockMessages` shape: connection N receives `bodies[N]`, the auxiliary title
/// request is rejected without consuming a scripted body).
struct WebMockProvider {
    stop: std::sync::Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl WebMockProvider {
    fn spawn_scripted(bodies: Vec<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the mock binds");
        let port = listener.local_addr().expect("the mock addr").port();
        listener
            .set_nonblocking(true)
            .expect("the mock goes nonblocking");
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop_thread = std::sync::Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let mut served = 0_usize;
            while !stop_thread.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = listener.accept() {
                    let request = common::read_http_request(&mut stream);
                    if common::is_title_request(&request) {
                        common::answer_title_rejection(&mut stream);
                        continue;
                    }
                    if common::is_model_listing_request(&request) {
                        common::answer_model_listing(&mut stream);
                        continue;
                    }
                    let body = bodies[served.min(bodies.len() - 1)];
                    common::answer_scripted(&mut stream, body);
                    served += 1;
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
            port,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for WebMockProvider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Protocol-declared subtrees the shape comparison excludes (copied from
/// `golden_session.rs` so both faces share one exclusion set).
const WEB_EXCLUDED_SUBTREES: &[&str] = &[
    "data.header.config",
    "data.header.adapterDefaults",
    "data.header.tools",
    "data.usage",
    "data.stream[].chunk.usage",
    "data.stream[].chunk.replayState",
    "data.message.source.replayState",
    "data.meta",
];

/// Optional per-event paths the golden does not carry (copied from
/// `golden_session.rs`).
const WEB_OPTIONAL_PATHS: &[&str] = &[
    "data.contextWindow",
    "data.systemPromptUpdate",
    "data.startsSeries",
    "data.interrupted",
    "data.error",
    "data.error.name",
    "data.error.code",
    "data.error.reason",
    "data.message.source.sections",
    "data.message.source.sections[].content_index",
    "data.message.source.sections[].name",
    "data.message.source.sections[].order",
    "data.message.source.sections[].state",
    // The Web entry records the prompting caller on the user message source
    // (dsh `session-controller/src/index.ts:480-486`: `rpcId` plus optional
    // `clientTimeZone`/`principal`). The golden is generated by the headless
    // entry, which carries none of the three, so a web turn legitimately adds
    // exactly these source paths — the entry difference, not a wire divergence.
    "data.inserted[].source.rpcId",
    "data.inserted[].source.clientTimeZone",
    "data.inserted[].source.principal",
    "data.source.rpcId",
    "data.source.clientTimeZone",
    "data.source.principal",
    // The web profile bundles skill-office: the first turn publishes the skill catalog source.
    "data.source.entries",
    "data.source.entries[].name",
    "data.source.entries[].description",
    // The 9g default-preset arm stamps the composed preset into create meta, so the
    // session line carries `agentPreset` (dsh `SessionHeader` optional key, fr-session
    // `header_line`); the headless golden names no preset — an entry difference.
    "agentPreset",
];

fn web_excluded(path: &str) -> bool {
    WEB_EXCLUDED_SUBTREES
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}.")))
        || path == "seq"
        || path == "time"
}

fn web_walk(value: &Value, path: &str, out: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                if web_excluded(&child_path) {
                    continue;
                }
                out.insert(child_path.clone());
                web_walk(child, &child_path, out);
            }
        }
        Value::Array(items) => {
            let item_path = format!("{path}[]");
            if items.is_empty() {
                out.insert(item_path.clone());
            }
            for item in items {
                web_walk(item, &item_path, out);
            }
        }
        _ => {}
    }
}

fn web_shapes(
    events: &[Value],
) -> std::collections::BTreeMap<String, std::collections::BTreeSet<String>> {
    let mut map: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    for event in events {
        let Some(event_type) = event.get("type").and_then(Value::as_str) else {
            continue;
        };
        web_walk(event, "", map.entry(event_type.to_owned()).or_default());
    }
    map
}

fn web_tool_names(events: &[Value]) -> std::collections::BTreeSet<String> {
    events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("tool/call"))
        .filter_map(|event| event.pointer("/data/name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

fn web_walk_logs(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            web_walk_logs(&path, found);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("session.v4.jsonl"))
        {
            found.push(path);
        }
    }
}

fn web_read_session_log(home: &Path) -> String {
    let mut found = Vec::new();
    web_walk_logs(&home.join("sessions"), &mut found);
    assert_eq!(found.len(), 1, "one session log for the web run");
    let log = found.remove(0);
    let bytes = std::fs::read(&log).expect("the log reads");
    let text = if log.to_string_lossy().ends_with(".zstd") {
        zstd::stream::decode_all(bytes.as_slice()).expect("the log decodes")
    } else {
        bytes
    };
    String::from_utf8(text).expect("the log is utf-8")
}

fn web_parse_log(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{line}: {error}")))
        .collect()
}

/// Drives one full bash round trip through the real web composition over the
/// gateway `rpc-dispatch` face (create → prompt → wait for `turn/end`), with the
/// `llm-primary` row patched at the scripted provider. Returns nothing: the
/// durable log it wrote is what the caller compares.
fn drive_web_turn_log(home: &Path, provider: &WebMockProvider) {
    // SAFETY: every publisher of process env vars in this binary holds
    // [`FR_HOME_GATE`]; the neutral snapshot is unaffected by the ambient value
    // because the row key outranks it. `FR_PERMISSION_MODE` is the golden's own
    // switch (`golden_session.rs` sets it on the child): this host has no
    // sandbox backend, so the default `workspace-write` would refuse the bash
    // call with `SANDBOX_UNAVAILABLE` and the turn would never reach the tool
    // round trip.
    unsafe {
        std::env::set_var("FR_WEB_TURN_KEY", "test-key");
        std::env::set_var("FR_PERMISSION_MODE", "danger-full-access");
    }
    let patch = home.join("web-turn.patch.yml");
    let patch_text = [
        "- id: web-entry\n  config:\n    host: 127.0.0.1\n    port: 0".to_owned(),
        format!(
            "- id: llm-primary\n  config:\n    base-url: \"{}\"\n    api-key-env: FR_WEB_TURN_KEY",
            provider.base_url()
        ),
    ]
    .join("\n");
    std::fs::write(&patch, patch_text).expect("the web turn patch writes");
    let invocation = BootInvocation::new("web", None, vec![patch]);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(&invocation, home, &fr_config::EnvSnapshot::neutral())
            .await
            .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let created = probe_until_named(
            &gateway,
            "probe-w6g-create",
            "session/create",
            &serde_json::json!({ "cwd": home.display().to_string() }),
        )
        .await;
        assert_eq!(created["result"]["ok"], true, "{created}");
        let session_id = created["result"]["value"]["sessionId"]
            .as_str()
            .expect("the created session id")
            .to_owned();
        let prompted = probe_until_named(
            &gateway,
            "probe-w6g-prompt",
            "session/prompt",
            &serde_json::json!({
                "requestId": uuid::Uuid::new_v4().to_string(),
                "sessionId": session_id,
                "mode": "queue",
                "content": [{ "type": "text", "text": WEB_TASK_PROMPT }],
                "clientTimeZone": "UTC",
            }),
        )
        .await;
        assert_eq!(prompted["result"]["ok"], true, "{prompted}");
        wait_for_turn_end(home).await;
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
    // SAFETY: the gate is still held here.
    unsafe {
        std::env::remove_var("FR_WEB_TURN_KEY");
        std::env::remove_var("FR_PERMISSION_MODE");
    }
}

/// Polls the sessions dir until any stored log carries a `turn/end` (the turn
/// settled) or the window expires.
async fn wait_for_turn_end(home: &Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let mut found = Vec::new();
        web_walk_logs(&home.join("sessions"), &mut found);
        let settled = found.iter().any(|log| {
            let bytes = std::fs::read(log).unwrap_or_default();
            let text = if log.to_string_lossy().ends_with(".zstd") {
                zstd::stream::decode_all(bytes.as_slice()).unwrap_or_default()
            } else {
                bytes
            };
            String::from_utf8(text).is_ok_and(|text| {
                web_parse_log(&text)
                    .iter()
                    .any(|event| event.get("type").and_then(Value::as_str) == Some("turn/end"))
            })
        });
        if settled {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the web turn settles (turn/end) within the window; logs under {}",
            home.join("sessions").display()
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// Compares one web-turn log with the frozen dsh golden on the three
/// acceptance-3 dimensions and asserts the bash round trip's marker.
fn assert_web_log_matches_golden(home: &Path) {
    let golden_text = std::fs::read_to_string(
        repo_root().join("crates/fr-session/tests/fixtures/golden/headless-bash.session.v4.jsonl"),
    )
    .expect("the golden fixture reads");
    let golden = web_parse_log(&golden_text);
    let live = web_parse_log(&web_read_session_log(home));

    assert_eq!(
        web_tool_names(&live),
        web_tool_names(&golden),
        "the web tool-name set differs from the golden"
    );
    let golden_shapes = web_shapes(&golden);
    let live_shapes = web_shapes(&live);
    // The 9g create arm appends the `agent-preset/selected` record (the
    // dsh `agent.ts:537` selection append). The headless golden names no
    // preset, so its one-shot create writes no such record — the event
    // type is the web entry's own addition, not a wire divergence.
    let live_types: std::collections::BTreeSet<&str> = live_shapes
        .keys()
        .map(String::as_str)
        .filter(|event_type| *event_type != "agent-preset/selected")
        .collect();
    assert_eq!(
        live_types,
        golden_shapes
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        "the web event-type set differs from the golden"
    );
    let optional: std::collections::BTreeSet<&str> = WEB_OPTIONAL_PATHS.iter().copied().collect();
    for (event_type, golden_paths) in &golden_shapes {
        let live_paths = live_shapes
            .get(event_type)
            .unwrap_or_else(|| panic!("{event_type} present in both logs"));
        let missing: Vec<&String> = golden_paths.difference(live_paths).collect();
        assert!(
            missing.is_empty(),
            "web {event_type} lacks golden field paths {missing:?}"
        );
        let extra: Vec<&String> = live_paths
            .difference(golden_paths)
            .filter(|path| !optional.contains(path.as_str()))
            .collect();
        assert!(
            extra.is_empty(),
            "web {event_type} carries field paths outside the frozen golden: {extra:?}"
        );
    }
    assert!(
        live.iter().any(|event| {
            event.get("type").and_then(Value::as_str) == Some("tool/result")
                && event
                    .pointer("/data/message/content/0/text")
                    .and_then(Value::as_str)
                    == Some("CLI_TOOL_ROUND_TRIP")
        }),
        "the web turn ran the bash round trip and returned the golden marker"
    );
}

#[test]
fn web_turn_session_log_matches_the_frozen_dsh_structure() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("web-turn-log");
    let provider = WebMockProvider::spawn_scripted(vec![WEB_TOOL_CALL_BODY, WEB_FINAL_BODY]);
    drive_web_turn_log(home.path(), &provider);
    assert_web_log_matches_golden(home.path());
}

// ---------------------------------------------------------------------------
// Phase 9i: the preset selection's observable consequence reaches the wire
// schema face in one process. Two sessions created in the SAME boot under
// different presets present different tool sets, a ptc session collapses to
// the single `run_code` transport, and a minimal session keeps only
// `read_image` — the end-to-end proof of the restriction/presentation faces
// the 9a-9e slices built.

/// The reserved PTC transport name (fr-tools' `RUN_CODE_NAME`, a wire-level
/// constant; fr-tools is a plugin crate, so the e2e binary cannot link it).
const RUN_CODE_TOOL: &str = "run_code";

/// Reads one session's model-facing known-name set through the `tools` wire
/// schema face (`METHOD_WIRE_SCHEMAS`, scoped by `{agent}`).
async fn session_schema_names(tools: &Invoker, session: &str) -> Vec<String> {
    let payload = serde_json::json!({ "agent": session })
        .to_string()
        .into_bytes();
    let reply = tools
        .call(fr_wire::services::tools::METHOD_WIRE_SCHEMAS, payload)
        .await
        .expect("the tools wire-schema face answers");
    let document: serde_json::Value =
        serde_json::from_slice(&reply).expect("the schema reply decodes");
    let mut names: Vec<String> = document["knownNames"]
        .as_array()
        .expect("knownNames is an array")
        .iter()
        .map(|name| name.as_str().expect("a known name").to_owned())
        .collect();
    names.sort();
    names
}

/// Polls one session's schema names until `settled` accepts them (the driver
/// mount runs on a detached thread after the create returns — the 9d root-fix
/// shape, whose idempotent faces converge within milliseconds).
async fn wait_for_schema_names(
    tools: &Invoker,
    session: &str,
    deadline: std::time::Instant,
    mut settled: impl FnMut(&[String]) -> bool,
) -> Vec<String> {
    loop {
        let names = session_schema_names(tools, session).await;
        if settled(&names) {
            return names;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the preset face settles for session {session} within the window: {names:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// Creates one session per preset in the running web boot and returns the
/// preset→sessionId map, asserting each create reply names its preset.
async fn create_four_preset_sessions(
    gateway: &Invoker,
    cwd: &std::path::Path,
    presets: &[&str],
) -> std::collections::BTreeMap<String, String> {
    let mut ids = std::collections::BTreeMap::new();
    for preset in presets {
        let created = probe_until_named(
            gateway,
            &format!("probe-preset-create-{preset}"),
            "session/create",
            &serde_json::json!({
                "cwd": cwd.display().to_string(),
                "agentPreset": preset,
            }),
        )
        .await;
        assert_eq!(created["result"]["ok"], true, "{preset}: {created}");
        assert_eq!(
            created["result"]["value"]["agentPreset"], *preset,
            "the create reply names the composed preset: {created}"
        );
        let session = created["result"]["value"]["sessionId"]
            .as_str()
            .expect("the created session id")
            .to_owned();
        ids.insert((*preset).to_owned(), session);
    }
    ids
}

/// Assembles one session's system prompt and returns the concatenated section
/// text (the model-facing prose the preset must keep consistent with its tool
/// set — the 2026-11-30 defect shipped bash/read guidance to a minimal
/// session that had none of those tools).
async fn session_prompt_text(prompt: &Invoker, session: &str) -> String {
    let payload = serde_json::json!({ "sessionId": session })
        .to_string()
        .into_bytes();
    let reply = prompt
        .call(fr_wire::services::system_prompt::METHOD_ASSEMBLE, payload)
        .await
        .expect("the system-prompt assemble face answers");
    let document: serde_json::Value = serde_json::from_slice(&reply).expect("the assembly decodes");
    document["sections"]
        .as_array()
        .expect("sections is an array")
        .iter()
        .filter_map(|section| section.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Polls one session's assembled prompt until `settled` accepts it.
async fn wait_for_prompt_text(
    prompt: &Invoker,
    session: &str,
    deadline: std::time::Instant,
    mut settled: impl FnMut(&str) -> bool,
) -> String {
    loop {
        let text = session_prompt_text(prompt, session).await;
        if settled(&text) {
            return text;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the prompt settles for session {session} within the window"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// Polls the four presets' wire-schema faces and returns
/// (standard, minimal, ptc, cordis) name sets, each settled to its expected
/// shape: standard carries the fs/web/delegation face, minimal carries
/// `read_image` plus the persistent-shell twin mounted into its session
/// overlay (`bash`; the dsh minimal preset's only shell face), ptc collapses
/// to the transport, cordis is standard plus the inspect pair (it mounts
/// `tool-web` too, so `web_search` rides it).
async fn collect_four_preset_faces(
    tools: &Invoker,
    ids: &std::collections::BTreeMap<String, String>,
    deadline: std::time::Instant,
) -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
    let standard = wait_for_schema_names(tools, &ids["standard"], deadline, |names| {
        [
            "bash",
            "read",
            "write",
            "glob",
            "subagent",
            "todo_write",
            "web_search",
            "web_fetch",
        ]
        .iter()
        .all(|name| names.iter().any(|n| n == name))
            && !names.iter().any(|name| name == "cordis_inspect")
            && !names.iter().any(|name| name == "session_search")
    })
    .await;
    let minimal = wait_for_schema_names(tools, &ids["minimal"], deadline, |names| {
        names.len() == 2
            && names.iter().any(|name| name == "bash")
            && names.iter().any(|name| name == "read_image")
    })
    .await;
    let ptc = wait_for_schema_names(tools, &ids["ptc"], deadline, |names| {
        names.len() == 1 && names[0] == RUN_CODE_TOOL
    })
    .await;
    let cordis = wait_for_schema_names(tools, &ids["cordis"], deadline, |names| {
        names.iter().any(|name| name == "cordis_inspect")
            && names.iter().any(|name| name == "bash")
            && names.iter().any(|name| name == "web_search")
            && !names.iter().any(|name| name == RUN_CODE_TOOL)
            && !names.iter().any(|name| name == "session_search")
            && !names.iter().any(|name| name == "working_directory")
    })
    .await;
    (standard, minimal, ptc, cordis)
}

#[test]
fn web_assembly_presents_each_preset_tool_set_in_one_process() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("preset-tool-sets");
    let invocation = BootInvocation::new("web", None, vec![]);
    // SAFETY: this test owns the home gate; the existing golden uses the same
    // explicit unconfined arm on hosts without a sandbox backend.
    unsafe {
        std::env::set_var("FR_PERMISSION_MODE", "danger-full-access");
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(&invocation, home.path(), &fr_config::EnvSnapshot::neutral())
            .await
            .expect("the web composition boots over real dylibs");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let tools = live
            .ctx
            .require::<Invoker>(fr_wire::services::tools::SERVICE_NAME)
            .expect("the tools service resolves");
        let prompt = live
            .ctx
            .require::<Invoker>(fr_wire::services::system_prompt::SERVICE_NAME)
            .expect("the system-prompt service resolves");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        // All four presets in ONE boot, each naming a different preset.
        let ids = create_four_preset_sessions(
            &gateway,
            home.path(),
            &["standard", "ptc", "minimal", "cordis"],
        )
        .await;

        // standard: the row-driven delegation/fs/search/web face is present
        // (the dsh standard mounts tool-web, so web_search/web_fetch ride
        // it), and only the preset-external globals (the cordis inspect
        // pair, the PTC transport) are masked.
        let (standard, minimal, ptc, cordis) =
            collect_four_preset_faces(&tools, &ids, deadline).await;
        assert_standard_face(&standard);
        assert_cordis_extends_standard(&standard, &cordis);

        // The minimal preset's shell face is the dsh persistent twin, not
        // the plain global (the scoped overlay shadows `bash`).
        assert_minimal_bash_is_persistent(&tools, &ids["minimal"]).await;
        assert_minimal_bash_executes_and_retains_state(&tools, &ids["minimal"]).await;

        // The prompt's tool-guidance sections track the preset's tool set:
        // the minimal session must carry NO bash/read/glob/web guidance,
        // while standard keeps the bash guidance. (The 2026-11-30 defect:
        // minimal shipped guide text for tools it did not have.)
        let minimal_prompt = wait_for_prompt_text(&prompt, &ids["minimal"], deadline, |text| {
            text.contains("You are an AI agent powered by Fly Rafter")
        })
        .await;
        for leaked in [
            "Use the read tool",
            "Use the glob tool",
            "Check the [exit code",
            "web_search results",
        ] {
            assert!(
                !minimal_prompt.contains(leaked),
                "the minimal prompt must not leak {leaked:?}"
            );
        }
        let standard_prompt = wait_for_prompt_text(&prompt, &ids["standard"], deadline, |text| {
            text.contains("Check the [exit code")
        })
        .await;
        assert!(
            standard_prompt.contains("Use the read tool"),
            "the standard prompt keeps the read guidance"
        );
        // standard mounts tool-web (the 1:1 restoration), so it keeps the
        // web guidance — opposite of the pre-fix masked-web state.
        assert!(
            standard_prompt.contains("web_search"),
            "the standard prompt keeps the web_search guidance (tool-web mounted)"
        );

        // The decisive same-process claims.
        assert_ne!(
            standard, minimal,
            "standard and minimal present different tool sets"
        );
        assert!(
            standard.len() > minimal.len() && minimal.len() >= ptc.len(),
            "sizes shrink standard > minimal >= ptc: \
             standard={standard:?} minimal={minimal:?} ptc={ptc:?}"
        );

        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
    // SAFETY: restore the process mode while still holding the gate.
    unsafe {
        std::env::remove_var("FR_PERMISSION_MODE");
    }
}

/// Asserts the minimal session's `bash` is the persistent twin: the tool
/// arrives through the session overlay (the scoped registration shadows the
/// global plain pair), so its model-facing description is the dsh
/// `tool-bash-persistent` one.
async fn assert_minimal_bash_is_persistent(tools: &Invoker, session: &str) {
    let reply = tools
        .call(
            fr_wire::services::tools::METHOD_WIRE_SCHEMAS,
            serde_json::json!({ "agent": session })
                .to_string()
                .into_bytes(),
        )
        .await
        .expect("the minimal schema face answers");
    let document: serde_json::Value =
        serde_json::from_slice(&reply).expect("the minimal schema reply decodes");
    let bash = document["schemas"]
        .as_array()
        .expect("schemas is an array")
        .iter()
        .find(|schema| schema["name"] == "bash")
        .expect("the minimal session ships bash");
    assert!(
        bash["description"]
            .as_str()
            .unwrap_or_default()
            .contains("State is persistent across command calls"),
        "minimal's bash is the persistent twin, not the plain global: {bash:?}"
    );
}

async fn assert_minimal_bash_executes_and_retains_state(tools: &Invoker, session: &str) {
    for (call_id, command) in [
        (
            "minimal-persistent-export",
            "export FR_MINIMAL_PERSISTENCE=retained",
        ),
        (
            "minimal-persistent-read",
            "printf '%s' \"$FR_MINIMAL_PERSISTENCE\"",
        ),
    ] {
        let reply = tools
            .call(
                fr_wire::services::tools::METHOD_EXECUTE,
                serde_json::json!({
                    "call_id": call_id,
                    "name": "bash",
                    "arguments": { "command": command },
                    "agent": session,
                })
                .to_string()
                .into_bytes(),
            )
            .await
            .expect("the minimal bash executes through the real tools pipeline");
        let result: serde_json::Value =
            serde_json::from_slice(&reply).expect("the minimal bash result decodes");
        assert_eq!(result["kind"], "success", "{result}");
        if call_id == "minimal-persistent-read" {
            assert!(
                serde_json::to_string(&result)
                    .expect("the result renders")
                    .contains("retained"),
                "the second command sees the first command's exported environment: {result}"
            );
        }
    }
}

/// Minimal stdio MCP server used by the preset-visibility regression: one
/// `echo` tool and a stable handshake.
const FAKE_MCP_SERVER_PY: &str = r#"
import json
import sys


def reply(ident, result):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}) + "\n")
    sys.stdout.flush()


for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    method = frame.get("method")
    if method == "initialize":
        reply(
            frame.get("id"),
            {
                "protocolVersion": frame["params"]["protocolVersion"],
                "capabilities": {"tools": {"listChanged": False}},
                "serverInfo": {"name": "fake-demo", "version": "0.1.0"},
            },
        )
    elif method == "tools/list":
        reply(
            frame.get("id"),
            {
                "tools": [
                    {
                        "name": "echo",
                        "description": "Echo the text back.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"text": {"type": "string"}},
                            "required": ["text"],
                        },
                    }
                ]
            },
        )
    elif method == "tools/call":
        reply(
            frame.get("id"),
            {"content": [{"type": "text", "text": "mcp mocked answer"}]},
        )
"#;

/// Static MCP tools are external globals: a preset session must inherit them
/// (and the MCP resource tools) while still masking unselected builtins.
#[test]
fn web_preset_keeps_static_mcp_tools_visible() {
    let _gate = home_gate();
    require_artifacts();
    let home = TempHome::new("preset-mcp-tools");
    let server_py = home.path().join("fake_mcp_server.py");
    std::fs::write(&server_py, FAKE_MCP_SERVER_PY).expect("fake server writes");
    let patch = home.path().join("preset-mcp.patch.yml");
    std::fs::write(
        &patch,
        format!(
            "- id: web-entry\n  config:\n    host: 127.0.0.1\n    port: 0\n\
             - insert:\n    - id: mcp-demo\n      name: fr-mcp\n      config:\n\
             \x20       transport: stdio\n        server-name: demo\n        command: python3\n\
             \x20       args:\n          - {}\n",
            server_py.display()
        ),
    )
    .expect("mcp patch writes");
    let invocation = BootInvocation::new("web", None, vec![patch]);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    runtime.block_on(async {
        let mut live = boot(&invocation, home.path(), &fr_config::EnvSnapshot::neutral())
            .await
            .expect("the web composition boots over real dylibs with a static MCP row");
        let gateway = live
            .ctx
            .require::<Invoker>(fr_wire::services::typert_gateway::SERVICE_NAME)
            .expect("the gateway resolves");
        let tools = live
            .ctx
            .require::<Invoker>(fr_wire::services::tools::SERVICE_NAME)
            .expect("the tools service resolves");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let ids =
            create_four_preset_sessions(&gateway, home.path(), &["standard", "minimal"]).await;

        let mcp_present = |names: &[String]| {
            [
                "mcp__demo__echo",
                "list_mcp_resources",
                "read_mcp_resource",
                "list_mcp_resource_templates",
            ]
            .iter()
            .all(|wanted| names.iter().any(|name| name == wanted))
        };
        let standard = wait_for_schema_names(&tools, &ids["standard"], deadline, |names| {
            mcp_present(names)
                && names.iter().any(|name| name == "web_search")
                && !names.iter().any(|name| name == "cordis_inspect")
        })
        .await;
        assert!(
            !standard.iter().any(|name| name == "cordis_inspect"),
            "standard still masks unselected builtins: {standard:?}"
        );
        let minimal = wait_for_schema_names(&tools, &ids["minimal"], deadline, |names| {
            mcp_present(names)
                && names.iter().any(|name| name == "read_image")
                && names.iter().any(|name| name == "bash")
                && !names.iter().any(|name| name == "web_search")
                && !names.iter().any(|name| name == "cordis_inspect")
        })
        .await;
        assert!(
            !minimal.iter().any(|name| name == "web_search"),
            "minimal still masks unselected builtins: {minimal:?}"
        );

        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "SIGTERM maps to exit 0");
    });
}

/// Asserts the standard face carries the delegation/fs/interaction tools and
/// masks the preset-external globals.
fn assert_standard_face(standard: &[String]) {
    for present in [
        "read_image",
        "subagent_fork",
        "ask_user_question",
        "web_search",
        "web_fetch",
    ] {
        assert!(
            standard.iter().any(|name| name == present),
            "standard carries {present}: {standard:?}"
        );
    }
    for masked in ["cordis_inspect", RUN_CODE_TOOL] {
        assert!(
            !standard.iter().any(|name| name == masked),
            "standard masks {masked}: {standard:?}"
        );
    }
}

/// Asserts cordis is exactly standard plus the two inspect tools.
fn assert_cordis_extends_standard(standard: &[String], cordis: &[String]) {
    let mut expected: Vec<String> = standard.to_vec();
    expected.push("cordis_inspect".to_owned());
    expected.sort();
    assert_eq!(
        cordis, expected,
        "cordis is exactly standard plus the inspect pair"
    );
}
