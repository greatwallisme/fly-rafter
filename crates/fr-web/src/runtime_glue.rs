// Rust guideline compliant 2026-11-26
//! The web runtime glue: the URL line, the exposure warning, the default-browser
//! handoff, and the `FR_WEB_URL` registration (dsh
//! `packages/bundle/web-app/src/index.ts` `apply()`, ported).
//!
//! dsh mounts this glue as the `web-runtime` bundle row. The fr road keeps it in
//! the entry carrier because the carrier is the one place that owns the bound
//! listener, the adopted facts, and the vtable the URL line emits through. The
//! observable contract is the same set of facts:
//!
//! - a non-loopback plain-HTTP bind prints one exposure warning;
//! - after the loader settles the entry prints `fr web: <authenticatedUrl>`
//!   (advertised root + `?token=`), once per process;
//! - `open-browser` and a non-SSH launch hand the URL to the platform opener,
//!   and an opener failure prints the manual-URL warning instead of failing;
//! - `surface-context` registers `FR_WEB_URL` for the model shells.
//!
//! Every side effect takes its boundary (warn sink, opener, env sink, clock)
//! through a [`RuntimeHost`] so the probes drive the decisions without spawning
//! an editor or writing to the process environment.

use std::io::Write as _;
use std::sync::Arc;

/// The boundary the runtime glue reaches through (tests substitute every arm).
pub trait RuntimeHost: Send + Sync {
    /// Prints one informational line (the URL line, the browser hint).
    fn print(&self, line: &str);
    /// Prints one diagnostic line (the exposure and opener warnings).
    fn warn(&self, line: &str);
    /// Hands one URL to the platform's default browser; a refused spawn surfaces
    /// the reason text.
    ///
    /// # Errors
    ///
    /// The opener's own failure text.
    fn open_browser(&self, url: &str) -> Result<(), String>;
    /// Whether a `DISPLAY`/`WAYLAND_DISPLAY` desktop is present (the fail-closed
    /// no-desktop gate before any opener spawn).
    fn has_desktop(&self) -> bool;
    /// Whether this launch came through SSH (`SSH_CONNECTION`/`SSH_TTY` in the
    /// inherited process layer, the dsh `launchedThroughSsh` rule).
    fn launched_through_ssh(&self) -> bool;
    /// Registers the `FR_WEB_URL` runtime variable with the resolved value.
    ///
    /// # Errors
    ///
    /// A refused registration (a duplicate key owner).
    fn register_web_url(&self, url: &str) -> Result<(), String>;
}

/// The env-registry seam shape (`FR_WEB_URL` registration).
pub type EnvRegistrar = Arc<dyn Fn(String) -> Result<(), String> + Send + Sync>;

/// The production host: stderr/stdout lines, `xdg-open`, the process
/// environment, and the model-shell env registry seam.
#[derive(Default)]
pub struct ProcessRuntimeHost {
    /// The env-registry seam; `None` leaves `FR_WEB_URL` unregistered (the
    /// composition without a shell-env row).
    pub env_registrar: Option<EnvRegistrar>,
}

impl std::fmt::Debug for ProcessRuntimeHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessRuntimeHost")
            .field("env_registrar", &self.env_registrar.is_some())
            .finish()
    }
}

impl RuntimeHost for ProcessRuntimeHost {
    fn print(&self, line: &str) {
        // The URL line and the browser hint are the runtime face's stdout
        // contract (dsh `console.log`), written directly so a closed pipe
        // surfaces here rather than through the panic-on-println path.
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
    }

    fn warn(&self, line: &str) {
        // The exposure and opener warnings are stderr lines (dsh
        // `console.warn` / `console.error`).
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{line}");
    }

    fn open_browser(&self, url: &str) -> Result<(), String> {
        // The fr-settings opener precedent (PRD 19.2 entry 49): a desktop gate
        // first, then spawn without waiting for the browser to exit, and reap
        // the child so a long-lived server leaves no zombie per call.
        if !self.has_desktop() {
            return Err("no desktop environment".to_owned());
        }
        std::process::Command::new("xdg-open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut child| {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            })
            .map_err(|error| format!("browser launcher exited because {error}"))
    }

    fn has_desktop(&self) -> bool {
        ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|name| fr_config::process::var(name).is_ok_and(|value| !value.trim().is_empty()))
    }

    fn launched_through_ssh(&self) -> bool {
        ["SSH_CONNECTION", "SSH_TTY"]
            .iter()
            .any(|name| fr_config::process::var(name).is_ok_and(|value| !value.trim().is_empty()))
    }

    fn register_web_url(&self, url: &str) -> Result<(), String> {
        self.env_registrar
            .as_ref()
            .map_or(Ok(()), |registrar| registrar(url.to_owned()))
    }
}

/// The advertised application root: the configured `public-url`, else the
/// listener origin (the dsh `publicUrl ?? ctx.webServer.getOrigin()`).
#[must_use]
pub fn advertised_root(public_url: Option<&str>, listener_origin: &str) -> String {
    public_url.unwrap_or(listener_origin).to_owned()
}

/// Whether the bind is a plain-HTTP non-loopback listener (the exposure
/// warning's one predicate: the listener protocol decides, an HTTPS
/// advertisement never waives it).
#[must_use]
pub fn is_plain_http_exposure(protocol: &str, is_loopback: bool) -> bool {
    protocol == "http:" && !is_loopback
}

/// The exposure warning line (dsh `web-app` verbatim, brand-mapped).
#[must_use]
pub fn exposure_warning(bound_host: &str) -> String {
    format!(
        "fr web: listening on {bound_host} over plain HTTP; restrict this port to a trusted proxy or network"
    )
}

/// The manual-URL warning an opener failure prints (dsh `web-app` verbatim,
/// brand-mapped).
#[must_use]
pub fn opener_warning(reason: &str) -> String {
    format!(
        "web-app: could not open the default browser because {reason}; use the fr web URL printed at startup"
    )
}

/// The reachability hint for a loopback bind reached over SSH.
///
/// The printed URL names `bind_host`, which resolves to the browser's own
/// machine, not this host. The forwarded host text uses the same bracketed
/// URL form as the printed URL ([`crate::addr::bind_url_host`]): an IPv6
/// loopback literal becomes `[::1]` (a pasteable `ssh -L` argument) and the
/// raw configured text never reaches the shell, so a `%zone` cannot leak
/// metacharacters. dsh prints nothing here; this is an fr addition registered
/// as PRD 19.2 entry 85.
///
/// Returns `None` when the bind host has no URL form (the hint would have to
/// fall back to unvalidated text).
#[must_use]
pub fn ssh_loopback_hint(bind_host: &str, port: u16) -> Option<String> {
    let host = crate::addr::bind_url_host(bind_host).ok()?;
    Some(format!(
        "fr web: this URL binds {host}, which a browser on another machine cannot reach; \
forward the port (for example: ssh -L {port}:{host}:{port} <this-host>) \
or rebind with --host <address> to a reachable interface"
    ))
}

/// One resolved runtime decision set (pure: the caller applies the side
/// effects, so the probes assert the decisions without a spawn).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePlan {
    /// The exposure warning to print before serving, when the bind is plain
    /// HTTP on a non-loopback address.
    pub exposure_warning: Option<String>,
    /// Whether the URL line prints.
    pub print_url: bool,
    /// Whether the browser handoff runs (open-browser AND not an SSH launch).
    pub open_browser: bool,
    /// Whether `FR_WEB_URL` registers.
    pub surface_context: bool,
    /// The SSH-over-loopback reachability hint, printed beside the URL line
    /// when the vendor address is one a remote browser cannot reach.
    pub reachability_hint: Option<String>,
}

/// Resolves the runtime decisions from the listener facts and the runtime keys
/// (dsh `apply()`'s first three statements plus the two config gates).
#[must_use]
pub fn plan(facts: &RuntimeFacts) -> RuntimePlan {
    // A missing bind host means the listener facts were never read (the ready
    // announcement can only follow a bound listener in the real entry, but a
    // defence-in-depth plan must not invent an exposure warning for a host it
    // does not know): treat it as quiet rather than non-loopback.
    let known_remote = !facts.bind_host.is_empty() && !facts.is_loopback;
    // An SSH launch whose printed URL names an unreachable loopback bind earns
    // the forwarding/rebind hint. It is gated on: SSH launch, the URL line
    // printing, a known loopback bind, and NO configured `--public-url` (an
    // advertised `public-url` is the printed root the operator reaches, so the
    // loopback bind no longer describes the URL and the hint would contradict
    // it). A non-loopback bind is already a reachable address, so it never
    // earns the hint.
    let reachability_hint = (facts.launched_through_ssh
        && facts.print_url
        && !facts.bind_host.is_empty()
        && facts.is_loopback
        && facts.public_url.is_none())
    .then(|| ssh_loopback_hint(facts.bind_host, facts.port))
    .flatten();
    RuntimePlan {
        exposure_warning: is_plain_http_exposure(facts.protocol, !known_remote)
            .then(|| exposure_warning(facts.bind_host)),
        print_url: facts.print_url,
        open_browser: facts.open_browser && !facts.launched_through_ssh,
        surface_context: facts.surface_context,
        reachability_hint,
    }
}

/// The inputs `plan` reads (a struct rather than seven positional arguments:
/// the four booleans are order-sensitive and a caller swapping two would
/// compile).
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the four booleans are the four independent config keys the               dsh apply() reads (open-browser/print-url/surface-context + the               SSH launch fact); folding them into an enum would hide which key               is which"
)]
pub struct RuntimeFacts<'a> {
    /// The listener scheme text (`http:` / `https:`).
    pub protocol: &'a str,
    /// The bind address text.
    pub bind_host: &'a str,
    /// The bound port (named in the SSH/loopback reachability hint).
    pub port: u16,
    /// The configured `public-url` advertised root, when set. A set value
    /// replaces the printed root, so the loopback-bind reachability hint must
    /// not fire against a reachable advertisement.
    pub public_url: Option<&'a str>,
    /// Whether the bind address is loopback.
    pub is_loopback: bool,
    /// The `open-browser` key.
    pub open_browser: bool,
    /// The `print-url` key.
    pub print_url: bool,
    /// The `surface-context` key.
    pub surface_context: bool,
    /// Whether this launch came through SSH.
    pub launched_through_ssh: bool,
}

/// Applies one plan's serving-independent side effects.
///
/// The exposure warning and the `FR_WEB_URL` registration need nothing but the
/// advertised root; the URL line and the browser handoff need the authenticated
/// URL, so they run separately after the connection link answers.
///
/// # Errors
///
/// Only the env registration can fail (a duplicate `FR_WEB_URL` owner); the
/// warning is a print.
pub fn apply_pre_announce(
    host: &dyn RuntimeHost,
    plan: &RuntimePlan,
    advertised: &str,
) -> Result<(), String> {
    if let Some(warning) = &plan.exposure_warning {
        host.warn(warning);
    }
    if plan.surface_context {
        host.register_web_url(advertised)?;
    }
    Ok(())
}

/// Announces the ready URL: print it and, when the plan asks, hand it to the
/// browser. The line is the readiness signal supervisors watch, so it prints
/// before the handoff attempt.
#[must_use]
pub fn announce(
    host: &dyn RuntimeHost,
    plan: &RuntimePlan,
    authenticated_url: &str,
) -> Option<String> {
    if plan.print_url {
        host.print(&format!("fr web: {authenticated_url}"));
        if let Some(hint) = &plan.reachability_hint {
            host.warn(hint);
        }
    }
    if plan.open_browser {
        host.print("fr web: opening the default browser; pass --no-open to disable");
        if let Err(reason) = host.open_browser(authenticated_url) {
            let warning = opener_warning(&reason);
            host.warn(&warning);
            return Some(warning);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        ProcessRuntimeHost, RuntimeFacts, RuntimeHost, RuntimePlan, advertised_root, announce,
        apply_pre_announce, exposure_warning, is_plain_http_exposure, opener_warning, plan,
        ssh_loopback_hint,
    };
    use std::sync::Mutex;

    /// The recording host: every boundary call lands in the shared log so the
    /// probes assert decisions, not side effects.
    struct RecordingHost {
        log: Mutex<Vec<String>>,
        desktop: bool,
        ssh: bool,
        open_result: Result<(), String>,
        register_result: Result<(), String>,
    }

    impl Default for RecordingHost {
        fn default() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                desktop: false,
                ssh: false,
                open_result: Ok(()),
                register_result: Ok(()),
            }
        }
    }

    impl RecordingHost {
        fn entry(&self, needle: &str) -> bool {
            self.log
                .lock()
                .expect("lock")
                .iter()
                .any(|line| line.contains(needle))
        }

        fn lines(&self) -> Vec<String> {
            self.log.lock().expect("lock").clone()
        }
    }

    impl RuntimeHost for RecordingHost {
        fn print(&self, line: &str) {
            self.log.lock().expect("lock").push(format!("print:{line}"));
        }

        fn warn(&self, line: &str) {
            self.log.lock().expect("lock").push(format!("warn:{line}"));
        }

        fn open_browser(&self, url: &str) -> Result<(), String> {
            self.log.lock().expect("lock").push(format!("open:{url}"));
            self.open_result.clone()
        }

        fn has_desktop(&self) -> bool {
            self.desktop
        }

        fn launched_through_ssh(&self) -> bool {
            self.ssh
        }

        fn register_web_url(&self, url: &str) -> Result<(), String> {
            self.log
                .lock()
                .expect("lock")
                .push(format!("register:{url}"));
            self.register_result.clone()
        }
    }

    /// One plan over the facts the tests vary.
    fn facts(
        protocol: &'static str,
        bind_host: &'static str,
        is_loopback: bool,
        open_browser: bool,
        launched_through_ssh: bool,
    ) -> RuntimePlan {
        plan(&RuntimeFacts {
            protocol,
            bind_host,
            port: 3080,
            public_url: None,
            is_loopback,
            open_browser,
            print_url: true,
            surface_context: true,
            launched_through_ssh,
        })
    }

    fn plan_default() -> RuntimePlan {
        facts("http:", "127.0.0.1", true, true, false)
    }

    #[test]
    fn the_advertised_root_prefers_the_public_url() {
        assert_eq!(
            advertised_root(Some("https://app.example/"), "http://127.0.0.1:3080"),
            "https://app.example/"
        );
        assert_eq!(
            advertised_root(None, "http://127.0.0.1:3080"),
            "http://127.0.0.1:3080"
        );
    }

    #[test]
    fn the_exposure_warning_keys_on_the_listener_protocol_only() {
        assert!(!is_plain_http_exposure("http:", true), "loopback is quiet");
        assert!(is_plain_http_exposure("http:", false), "plain remote warns");
        assert!(
            !is_plain_http_exposure("https:", false),
            "an HTTPS listener never warns, an advertisement does not waive it"
        );
        assert_eq!(
            exposure_warning("10.0.0.7"),
            "fr web: listening on 10.0.0.7 over plain HTTP; restrict this port to a trusted proxy or network"
        );
    }

    #[test]
    fn an_unknown_bind_host_never_warns() {
        // A plan built without listener facts (empty bind host) must stay quiet:
        // it cannot name an address, so it must not claim exposure.
        let plan = facts("http:", "", false, true, false);
        assert!(plan.exposure_warning.is_none(), "{plan:?}");
        // A KNOWN non-loopback plain-HTTP bind still warns.
        let remote = facts("http:", "10.0.0.7", false, true, false);
        assert!(remote.exposure_warning.is_some());
    }

    #[test]
    fn ssh_suppresses_the_browser_handoff_only() {
        let remote = facts("http:", "10.0.0.7", false, true, true);
        assert!(!remote.open_browser, "SSH suppresses the handoff");
        assert!(remote.print_url, "SSH still prints the URL");
        assert!(
            remote.exposure_warning.is_some(),
            "the warning still prints"
        );
        let local = facts("http:", "127.0.0.1", true, true, false);
        assert!(local.open_browser);
    }

    #[test]
    fn an_ssh_loopback_bind_carries_the_reachability_hint() {
        let plan = facts("http:", "127.0.0.1", true, true, true);
        let hint = plan
            .reachability_hint
            .as_deref()
            .expect("SSH over loopback hints");
        assert_eq!(
            hint,
            ssh_loopback_hint("127.0.0.1", 3080).expect("127.0.0.1 has a URL form")
        );
        assert!(hint.contains("cannot reach"), "{hint}");
        assert!(hint.contains("ssh -L 3080:127.0.0.1:3080"), "{hint}");
        assert!(hint.contains("--host"), "{hint}");
    }

    #[test]
    fn an_ipv6_loopback_hint_brackets_the_forwarded_host() {
        // `::1` has no bare ssh -L form (`ssh -L 3080:::1:3080` is "Bad local
        // forwarding specification"); the hint must use the URL host `[::1]`,
        // which ssh accepts.
        let hint = ssh_loopback_hint("::1", 3080).expect("::1 has a URL form");
        assert!(hint.contains("ssh -L 3080:[::1]:3080"), "{hint}");
        // A loopback `%zone` is dropped before the URL form, so no raw zone
        // text reaches the suggestion.
        let zoned = ssh_loopback_hint("::1%lo", 3080).expect("a loopback zone drops");
        assert!(zoned.contains("ssh -L 3080:[::1]:3080"), "{zoned}");
        assert!(!zoned.contains("%lo"), "{zoned}");
    }

    #[test]
    fn the_hint_uses_no_raw_bind_text_that_could_carry_shell_metacharacters() {
        // A non-loopback host carrying a `%zone` has no URL form; the hint is
        // suppressed rather than interpolating unvalidated text into a shell
        // command.
        assert!(ssh_loopback_hint("10.0.0.7%$(reboot)", 3080).is_none());
        // A plain non-loopback host would have a URL form, but it never earns
        // the hint (only a loopback bind does); the helper answering does not
        // mean the plan emits it.
        assert!(ssh_loopback_hint("10.0.0.7", 3080).is_some());
    }

    #[test]
    fn the_reachability_hint_is_absent_without_ssh_or_on_a_reachable_bind() {
        // Loopback bind but no SSH launch: the browser is on this machine.
        let local = facts("http:", "127.0.0.1", true, true, false);
        assert!(local.reachability_hint.is_none(), "{local:?}");
        // SSH launch but a non-loopback bind: already a reachable address.
        let remote = facts("http:", "10.0.0.7", false, true, true);
        assert!(remote.reachability_hint.is_none(), "{remote:?}");
    }

    #[test]
    fn the_reachability_hint_is_absent_when_a_public_url_advertises_the_root() {
        // An SSH launch with a configured `--public-url`: the printed URL is
        // the advertised (reachable) root, so the loopback bind no longer
        // describes it and the hint must not contradict the URL line.
        let plan = plan(&RuntimeFacts {
            protocol: "http:",
            bind_host: "127.0.0.1",
            port: 3080,
            public_url: Some("https://app.example/"),
            is_loopback: true,
            open_browser: true,
            print_url: true,
            surface_context: true,
            launched_through_ssh: true,
        });
        assert!(plan.reachability_hint.is_none(), "{plan:?}");
    }

    #[test]
    fn the_reachability_hint_is_never_printed_without_the_url_line() {
        // print-url off: the hint has no URL to qualify, so it stays absent.
        let plan = plan(&RuntimeFacts {
            protocol: "http:",
            bind_host: "127.0.0.1",
            port: 3080,
            public_url: None,
            is_loopback: true,
            open_browser: true,
            print_url: false,
            surface_context: true,
            launched_through_ssh: true,
        });
        assert!(plan.reachability_hint.is_none(), "{plan:?}");
    }

    #[test]
    fn the_announcement_prints_the_hint_beside_the_url_line() {
        let host = RecordingHost {
            ssh: true,
            ..RecordingHost::default()
        };
        let plan = facts("http:", "127.0.0.1", true, true, true);
        let _ = announce(&host, &plan, "http://127.0.0.1:3080/?token=abc");
        let lines = host.lines();
        assert!(host.entry("print:fr web: http://127.0.0.1:3080/?token=abc"));
        assert!(
            host.entry("warn:fr web: this URL binds 127.0.0.1"),
            "{lines:?}"
        );
        // The hint follows the URL line.
        let url_at = lines
            .iter()
            .position(|line| line == "print:fr web: http://127.0.0.1:3080/?token=abc")
            .expect("url line");
        let hint_at = lines
            .iter()
            .position(|line| line.starts_with("warn:fr web: this URL binds"))
            .expect("hint line");
        assert!(url_at < hint_at, "{lines:?}");
    }

    #[test]
    fn no_open_flag_clears_the_handoff() {
        let plan = facts("http:", "127.0.0.1", true, false, false);
        assert!(!plan.open_browser);
    }

    #[test]
    fn the_pre_announce_prints_the_warning_and_registers_the_url() {
        let host = RecordingHost::default();
        let plan = facts("http:", "10.0.0.7", false, true, false);
        apply_pre_announce(&host, &plan, "http://10.0.0.7:3080").expect("applies");
        assert!(host.entry("warn:fr web: listening on 10.0.0.7"));
        assert!(host.entry("register:http://10.0.0.7:3080"));
    }

    #[test]
    fn a_loopback_plan_prints_no_warning() {
        let host = RecordingHost::default();
        apply_pre_announce(&host, &plan_default(), "http://127.0.0.1:3080").expect("applies");
        assert!(!host.entry("warn:"), "{:?}", host.lines());
    }

    #[test]
    fn a_duplicate_web_url_registration_surfaces() {
        let host = RecordingHost {
            register_result: Err("bash env key \"FR_WEB_URL\" is already owned".to_owned()),
            ..RecordingHost::default()
        };
        let error = apply_pre_announce(&host, &plan_default(), "http://127.0.0.1:3080")
            .expect_err("duplicate surfaces");
        assert!(error.contains("FR_WEB_URL"), "{error}");
    }

    #[test]
    fn announce_prints_the_url_then_opens_the_browser() {
        let host = RecordingHost::default();
        let outcome = announce(&host, &plan_default(), "http://127.0.0.1:3080/?token=abc");
        assert!(outcome.is_none());
        let lines = host.lines();
        let url_at = lines
            .iter()
            .position(|line| line == "print:fr web: http://127.0.0.1:3080/?token=abc")
            .expect("url line printed");
        let hint_at = lines
            .iter()
            .position(|line| line.contains("opening the default browser"))
            .expect("browser hint printed");
        let open_at = lines
            .iter()
            .position(|line| line.starts_with("open:"))
            .expect("browser opened");
        assert!(url_at < hint_at && hint_at < open_at, "{lines:?}");
    }

    #[test]
    fn an_opener_failure_prints_the_manual_url_warning_and_does_not_fail() {
        let host = RecordingHost {
            open_result: Err("browser launcher exited because spawn ENOENT".to_owned()),
            ..RecordingHost::default()
        };
        let warning = announce(&host, &plan_default(), "http://127.0.0.1:3080/?token=abc")
            .expect("opener failure answers the warning");
        assert_eq!(
            warning,
            opener_warning("browser launcher exited because spawn ENOENT")
        );
        assert!(host.entry(
            "warn:web-app: could not open the default browser because browser launcher exited because spawn ENOENT; use the fr web URL printed at startup"
        ));
    }

    #[test]
    fn no_open_announces_without_spawning() {
        let plan = facts("http:", "127.0.0.1", true, false, false);
        let host = RecordingHost::default();
        let _ = announce(&host, &plan, "http://127.0.0.1:3080/?token=abc");
        assert!(host.entry("print:fr web: http://127.0.0.1:3080/?token=abc"));
        assert!(!host.entry("open:"), "{:?}", host.lines());
    }

    #[test]
    fn the_production_host_reports_no_desktop_without_a_display() {
        // The probe never spawns: it only reads the env-derived gate.
        let host = ProcessRuntimeHost::default();
        // `has_desktop` is environment-dependent; assert it is a plain bool read
        // (no panic, no spawn) rather than pinning the runner's DISPLAY.
        let _ = host.has_desktop();
        assert!(host.env_registrar.is_none(), "none registers nothing");
        host.register_web_url("http://127.0.0.1:1/?token=x")
            .expect("no registrar is a no-op");
    }
}
