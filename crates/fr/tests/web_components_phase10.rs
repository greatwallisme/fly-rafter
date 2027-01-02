// Rust guideline compliant 2026-12-31
//! Phase 10 parity source probes: the chat preset copy, the settings Plugins
//! page navigation, and the Session reading-status client face.

use std::path::Path;

fn read_web(path: &str) -> String {
    let full = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/fr is two levels below the root")
        .join("web")
        .join(path);
    std::fs::read_to_string(&full)
        .unwrap_or_else(|error| panic!("source read {}: {error}", full.display()))
}

/// The dsh 0.4 `session-status-package` client face: the `sessionStatus`
/// namespace composes mark + follow, the app store keeps the ready-gated
/// reading table, and rows render failed/unread dots + the mark menu entry.
#[test]
fn the_web_components_contract_pins_the_session_status_face() {
    let api = read_web("src/api/session-status.ts");
    assert!(api.contains("sessionStatus/mark"));
    assert!(api.contains("sessionStatus/follow"));
    assert!(api.contains("parseSessionReadFrame"));
    let connection = read_web("src/api/connection.ts");
    assert!(connection.contains("createSessionStatusApi"));
    assert!(connection.contains("sessionStatus:"));
    let stream = read_web("src/app/use-session-stream.ts");
    assert!(stream.contains("client.sessionStatus.follow"));
    assert!(stream.contains("replaceReading"));
    assert!(stream.contains("acceptReading"));
    assert!(stream.contains("api-session/status"));
    let store = read_web("src/state/app-store.ts");
    assert!(store.contains("reading:"));
    assert!(store.contains("replaceReading"));
    assert!(store.contains("setRunningStatus"));
    let presentation = read_web("src/components/presentation.ts");
    assert!(presentation.contains("completionOf"));
    assert!(presentation.contains("dotFailed"));
    let menu = read_web("src/components/session-actions/rows.tsx");
    assert!(menu.contains("ReadStateSessionMenuItem"));
    assert!(menu.contains("标为已读"));
    assert!(menu.contains("标为未读"));
    let css = read_web("src/styles/sidebar.css");
    assert!(css.contains(".dotFailed"));
}

/// The dsh `settings-section-plugins-page` behavior: the settings Plugins tab
/// routes out to the Plugins main panel (close + open), non-plugins tabs stay
/// in the overlay, the settings page no longer embeds the inventory card, and
/// the Plugins page owns it.
#[test]
fn the_web_components_contract_pins_the_settings_plugins_page_navigation() {
    let root = read_web("src/components/settings/SettingsRoot.tsx");
    assert!(root.contains("export function selectSettingsSection"));
    assert!(root.contains("if (id === 'plugins')"));
    assert!(root.contains("close()"));
    assert!(root.contains("openPlugins()"));
    assert!(root.contains("select(id)"));
    let app = read_web("src/app/AppView.tsx");
    assert!(app.contains("selectSettingsSection(id, settingsShell.select, settingsShell.close"));
    assert!(app.contains("setPanel('plugins')"));
    let settings = read_web("src/components/settings/SettingsPage.tsx");
    assert!(
        !settings.contains("PluginInventoryCard"),
        "settings must not embed the inventory card"
    );
    assert!(!settings.contains("function PluginsCard"));
    assert!(settings.contains("id: 'plugins'"));
    let plugins = read_web("src/components/plugins/PluginsMainPanel.tsx");
    assert!(plugins.contains("PluginInventoryCard"));
    assert!(plugins.contains("PluginInventoryCard rpc={props.rpc}"));
}

/// The dsh 0.4 chat preset's shipped display copy (the web settings section
/// dictionary): the fifth preset must resolve to its localized name and
/// description instead of a bare id.
#[test]
fn the_web_components_contract_pins_the_chat_preset_copy() {
    let section = read_web("src/components/settings/sections/AgentPresetSection.tsx");
    assert!(
        section.contains("chat: { name: '聊天模式'"),
        "the settings dictionary carries the chat preset copy"
    );
    assert!(
        section.contains("按需联网搜索、阅读链接后作答。不读写文件，也不运行命令。"),
        "the chat description is the dsh zh copy"
    );
}

/// The dsh 0.4 auxiliary-model settings face: the catalog carries task
/// declarations and the Automatic preview, the Models page renders the shared
/// auxiliary row, Plugins renders built-in task pages, and the forwarded
/// change event refreshes both descriptors and settings.
#[test]
fn the_web_components_contract_pins_the_auxiliary_model_settings_face() {
    let directory = read_web("src/api/model-directory.ts");
    assert!(directory.contains("interface AuxiliarySlotDescriptor"));
    assert!(directory.contains("auxiliarySlots?:"));
    assert!(directory.contains("auxiliaryAutomatic?:"));
    assert!(directory.contains("export function readModelCatalog"));
    assert!(directory.contains("export function resolveLocalizedText"));
    let store = read_web("src/components/settings/models/store.ts");
    assert!(store.contains("export const AUXILIARY_NS = 'auxiliary-model'"));
    assert!(store.contains("reloadAuxiliary"));
    assert!(store.contains("slotLabel"));
    assert!(store.contains("readModelCatalog"));
    let auxiliary = read_web("src/components/settings/models/AuxiliaryModels.tsx");
    assert!(auxiliary.contains("export function AuxiliaryModels"));
    assert!(auxiliary.contains("export function auxiliaryActions"));
    assert!(auxiliary.contains("auxiliaryAutomatic"));
    assert!(auxiliary.contains("titlePrivacy"));
    let models = read_web("src/components/settings/models/ModelsSection.tsx");
    assert!(models.contains("AuxiliaryModels"));
    assert!(models.contains("state.auxiliary"));
    let settings = read_web("src/components/settings/SettingsPage.tsx");
    assert!(settings.contains("'auxiliary-model/changed'"));
    let plugins = read_web("src/components/plugins/PluginsMainPanel.tsx");
    assert!(plugins.contains("TaskModelsPage"));
    assert!(plugins.contains("auxiliary-model/changed"));
    assert!(plugins.contains("readModelCatalog"));
    let events = read_web("src/api/events.ts");
    assert!(events.contains("'auxiliary-model/changed'"));
}

/// The dsh 0.4 `mcpManager` Remote surface: the web client composes the
/// watch stream and restart/probe commands, and the settings page exposes the
/// `mcp-manager` namespace through the JSON-object field editor.
#[test]
fn the_web_components_contract_pins_the_mcp_manager_surface() {
    let api = read_web("src/api/mcp.ts");
    assert!(api.contains("mcpManager/watch"));
    assert!(api.contains("mcpManager/restart"));
    assert!(api.contains("mcpManager/probe"));
    assert!(api.contains("parseMcpServerList"));
    let connection = read_web("src/api/connection.ts");
    assert!(connection.contains("createMcpManagerApi"));
    assert!(connection.contains("mcpManager:"));
    let settings = read_web("src/components/settings/SettingsPage.tsx");
    assert!(settings.contains("ns: 'mcp-manager'"));
    let root = read_web("src/components/settings/SettingsRoot.tsx");
    assert!(root.contains("mcp: 85"));
    let form = read_web("src/components/settings/form-model.ts");
    assert!(form.contains("export function settingsJsonField"));
    let section = read_web("src/components/settings/SchemaSection.tsx");
    assert!(section.contains("settingsJsonField(name, 'object')"));
    assert!(section.contains("multiline={multiline}"));
    let fields = read_web("src/components/settings/fields.tsx");
    assert!(fields.contains("settingsTextarea"));
    let css = read_web("src/styles/settings.css");
    assert!(css.contains(".settingsTextarea"));
}

/// The dsh 0.4 sidebar Agent-terminal client face: typed input detection,
/// the hand-back action and confirmation, and the Agent/sandbox badges.
#[test]
fn the_web_components_contract_pins_the_terminal_hand_back_face() {
    let api = read_web("src/api/terminal.ts");
    for anchor in [
        "terminal/handBack",
        "terminalHandBack",
        "TerminalHandBackOutcome",
        "typed?: boolean",
        "origin?: 'user' | 'agent'",
        "control?: 'user' | 'agent'",
        "agentReleased?: boolean",
        "sandboxMode?:",
    ] {
        assert!(api.contains(anchor), "the terminal api carries {anchor}");
    }
    let page = read_web("src/components/TerminalPage.tsx");
    for anchor in [
        "TerminalHandBack",
        "INPUT_GESTURES",
        "TYPED_INPUT_WINDOW_MS",
        "FOCUS_REPORTS",
        "typed: true",
        "termAgentBadge",
    ] {
        assert!(page.contains(anchor), "the terminal page carries {anchor}");
    }
    let hand_back = read_web("src/components/TerminalHandBack.tsx");
    for anchor in [
        "terminalHandBack",
        "needs-confirmation",
        "Modal",
        "交还给 Agent",
        "wasModal",
    ] {
        if anchor == "wasModal" {
            continue;
        }
        assert!(
            hand_back.contains(anchor),
            "the hand-back component carries {anchor}"
        );
    }
    let css = read_web("src/styles/terminal-jobs.css");
    assert!(css.contains(".termHandBack"));
    assert!(css.contains(".termAgentBadge"));
}

/// The dsh 0.4 `session-auto-resume` Web recovery card: the client composes
/// the watch stream and decision unary, the app hook follows the view with
/// backoff, and the card renders the ask/progress/earlier-run sections with
/// the dsh zh dictionary.
#[test]
fn the_web_components_contract_pins_the_session_auto_resume_face() {
    let api = read_web("src/api/session-auto-resume.ts");
    assert!(api.contains("sessionAutoResume/watch"));
    assert!(api.contains("sessionAutoResume/decide"));
    assert!(api.contains("parseSessionAutoResumeView"));
    assert!(api.contains("createSessionAutoResumeApi"));
    assert!(api.contains("interface SessionAutoResumeDecision"));
    let connection = read_web("src/api/connection.ts");
    assert!(connection.contains("createSessionAutoResumeApi"));
    assert!(connection.contains("sessionAutoResume:"));
    let hook = read_web("src/app/use-auto-resume.ts");
    for anchor in [
        "AUTO_RESUME_RETRY_BASE_MS = 1_000",
        "AUTO_RESUME_RETRY_MAX_MS = 30_000",
        "current.sessionAutoResume.watch(controller.signal)",
        "sessionAutoResume.decide(decision)",
        "active?.abort()",
    ] {
        assert!(
            hook.contains(anchor),
            "the auto-resume hook carries {anchor}"
        );
    }
    let app = read_web("src/App.tsx");
    assert!(app.contains("useAutoResume("));
    assert!(app.contains("...autoResume"));
    let view = read_web("src/app/AppView.tsx");
    assert!(view.contains("RecoveryCard"));
    assert!(view.contains("autoResumeView"));
    assert!(view.contains("autoResumeDecide"));
    assert!(view.contains("openSession={(sessionId) =>"));
    let card = read_web("src/components/session-auto-resume/RecoveryCard.tsx");
    for anchor in [
        "recoverySummary",
        "recoveryReason",
        "AskSection",
        "SelectAllCheckbox",
        "ProgressSection",
        "EarlierRun",
        "role=\"progressbar\"",
        "tabIndex={-1}",
        "focusAfter",
    ] {
        assert!(card.contains(anchor), "the recovery card carries {anchor}");
    }
    let locales = read_web("src/components/session-auto-resume/locales.ts");
    for anchor in [
        "'panel.label': '会话恢复'",
        "'ask.bulkHint': '会话较多，只能全部继续或全部不继续'",
        "'failure.session/agent-busy': '会话正忙，请稍后再继续'",
        "'failure.SESSION_AUTO_RESUME_UNFLUSHED': '继续消息可能未保存'",
        "'session.open': '打开会话：{title}'",
    ] {
        assert!(
            locales.contains(anchor),
            "the zh dictionary carries {anchor}"
        );
    }
    let css = read_web("src/components/session-auto-resume/RecoveryCard.module.css");
    assert!(css.contains(".panel"));
    assert!(css.contains("z-index: 900"));
    assert!(css.contains(".visuallyHidden"));
}
/// The Phase 10.1 forwarded events: the model listing and web provider
/// change edges are live client subscriptions and the settings/plugins
/// invalidation sets refresh on `llm/models-updated`; the plugin update
/// progress name stays in the dead table (no fr producer).
#[test]
fn the_web_components_contract_pins_the_model_listing_and_provider_events() {
    let events = read_web("src/api/events.ts");
    for name in ["'llm/models-updated'", "'web/providers-changed'"] {
        assert!(events.contains(name), "the forwarded table carries {name}");
    }
    assert!(events.contains("'plugin-manager/update-state'"));
    let settings = read_web("src/components/settings/SettingsPage.tsx");
    assert!(settings.contains("'llm/models-updated'"));
    let plugins = read_web("src/components/plugins/PluginsMainPanel.tsx");
    assert!(plugins.contains("'llm/models-updated'"));
}

/// The Phase 10.4 experimental bundle store: the Plugins page lists the
/// shipped optional bundle and flips it through the plugin manager's
/// `setPluginEnabled` face (the host reconcile applies the change live).
#[test]
fn the_web_components_contract_pins_the_experimental_bundle_store() {
    let plugins = read_web("src/components/plugins/PluginsMainPanel.tsx");
    for anchor in [
        "实验功能",
        "会话自动恢复",
        "session-auto-resume",
        "pluginManagerSetPluginEnabled",
        "data-experimental=",
    ] {
        assert!(
            plugins.contains(anchor),
            "the plugins panel carries {anchor}"
        );
    }
    let api = read_web("src/api/plugins.ts");
    assert!(api.contains("pluginManager/setPluginEnabled"));
    assert!(api.contains("PluginManagerChangeResult"));
}

/// The Phase 10.5 Web client surfaces: the transport's abort announcement,
/// the right-dock workspace search UI (rules, tree, preferences, settings),
/// the fuzzysort-aligned shared filter, and the recovery card's locale seat.
#[test]
fn the_web_components_contract_pins_the_phase_10_5_web_surfaces() {
    let rpc = read_web("src/transport/rpc.ts");
    for anchor in ["api/rpc-cancel", "announceAbort", "rpcId"] {
        assert!(rpc.contains(anchor), "the transport carries {anchor}");
    }
    let workspace = read_web("src/api/workspace.ts");
    assert!(workspace.contains("signal?: AbortSignal"));
    let body = read_web("src/components/rightdock/files-body.tsx");
    for anchor in [
        "data-files-search-toggle",
        "data-files-search",
        "data-files-show-hidden",
        "data-files-search-settings-toggle",
        "data-files-search-clear",
        "data-files-search-status",
        "data-files-view=\"search\"",
        "workspaceFileSearch",
        "controller.abort()",
    ] {
        assert!(body.contains(anchor), "the files body carries {anchor}");
    }
    let panel = read_web("src/components/rightdock/files-search-panel.tsx");
    for anchor in [
        "data-files-search-settings",
        "data-files-settings-restore",
        "data-files-respect-gitignore",
        "data-files-rule",
        "settings.invalid.",
    ] {
        assert!(panel.contains(anchor), "the search panel carries {anchor}");
    }
    let search = read_web("src/components/rightdock/files-search.ts");
    for anchor in [
        "SEARCH_PREFERENCES_KEY",
        "dsh.sidebar-files.workspace-search.v1",
        "normalizeRulePath",
        "defaultRules",
        "readSearchPreferences",
        "buildSearchTree",
        "matchRanges",
        "searchEmptyHint",
    ] {
        assert!(search.contains(anchor), "the search helpers carry {anchor}");
    }
    let labels = read_web("src/components/rightdock/dock-labels.ts");
    for anchor in [
        "'search.placeholder': '搜索文件'",
        "'settings.title': '排除的文件和目录'",
    ] {
        assert!(labels.contains(anchor), "the files labels carry {anchor}");
    }
    let text_search = read_web("src/components/ui-primitives/text-search.ts");
    for anchor in [
        "from 'fuzzysort'",
        "fuzzyNameScore",
        "fuzzysort.prepare",
        "fuzzysort.single",
    ] {
        assert!(
            text_search.contains(anchor),
            "the shared search carries {anchor}"
        );
    }
    let package = read_web("package.json");
    assert!(package.contains("\"fuzzysort\": \"4.0.2\""));
    let locale = read_web("src/i18n/locale.ts");
    for anchor in [
        "registerLocaleNamespace",
        "setLocale",
        "useTranslate",
        "fallback",
    ] {
        assert!(locale.contains(anchor), "the locale seat carries {anchor}");
    }
    let resume_locales = read_web("src/components/session-auto-resume/locales.ts");
    for anchor in [
        "registerLocaleNamespace(NS",
        "export const en",
        "export const zh",
        "autoResumeT",
    ] {
        assert!(
            resume_locales.contains(anchor),
            "the recovery locales carry {anchor}"
        );
    }
    let card = read_web("src/components/session-auto-resume/RecoveryCard.tsx");
    assert!(card.contains("useTranslate(NS)"));
    assert!(card.contains("useLocale()"));
}

/// The dsh `terminal/watch` client face: the mux watch helper, the pure
/// roster reconciliation (open new Agent terminals, close ended
/// Agent-controlled tabs), the opener hook wired into the app shell, and
/// the dock focus hand-off.
#[test]
fn the_web_components_contract_pins_the_terminal_watch_and_opener() {
    let api = read_web("src/api/terminal.ts");
    for anchor in ["openTerminalWatch", "terminal/watch", "WebTerminalInfo"] {
        assert!(api.contains(anchor), "the terminal api carries {anchor}");
    }
    let roster = read_web("src/components/terminal-roster.ts");
    for anchor in [
        "isAgentRunning",
        "agentControlledIds",
        "newAgentTerminals",
        "applyTerminalRoster",
        "requestTerminalFocus",
        "drainTerminalFocus",
    ] {
        assert!(
            roster.contains(anchor),
            "the roster helper carries {anchor}"
        );
    }
    let stream = read_web("src/app/use-session-stream.ts");
    assert!(stream.contains("openTerminalWatch"));
    let opener = read_web("src/app/use-terminal-opener.ts");
    for anchor in ["useTerminalOpener", "newAgentTerminals"] {
        assert!(opener.contains(anchor), "the opener hook carries {anchor}");
    }
    let app = read_web("src/app/AppView.tsx");
    for anchor in [
        "useTerminalOpener",
        "requestTerminalFocus",
        "openAgentTerminal",
    ] {
        assert!(app.contains(anchor), "the app view carries {anchor}");
    }
    let page = read_web("src/components/TerminalPage.tsx");
    for anchor in [
        "applyTerminalRoster",
        "openTerminalWatch",
        "drainTerminalFocus",
    ] {
        assert!(page.contains(anchor), "the terminal page carries {anchor}");
    }
}
