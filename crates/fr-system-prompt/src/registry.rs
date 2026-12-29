// Rust guideline compliant 2026-10-28
//! The prompt registry: ordered section/context registration, variables,
//! tool-schema providers, and assembly (dsh `SystemPrompt`, verbatim
//! semantics).
//!
//! Fr mapping of the dsh registration surface (Q86-A): dynamic text,
//! variable, and tool providers are callback endpoints — a
//! `(service, method)` pair the caller resolves at each assembly through
//! the [`ProviderResolver`] seam; static text registers inline. The
//! `system-prompt/assemble` waterfall is an in-process listener seam
//! (Q87-A; M1 has no cross-plugin listeners), and a listener that drops
//! its `next` token vetoes the rest of the chain, exactly like dsh.
//!
//! Scoped layers are structurally absent: dougong activates each plugin
//! once with no per-session realm (PRD 19.2 item 24), so one registry is
//! one global layer; the dsh duplicate-name message keeps its `agent.ctx`
//! hint verbatim.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::interpolate::{
    AssembledContext, AssembledSection, PromptAssembly, PromptError, PromptPresentation, Variables,
};
use crate::orders::{CONTEXT_ORDERS, SECTION_ORDERS};
use crate::prompts::{HARNESS_IDENTITY_TEXT, PERSONA_PREFIX_SECTION, PERSONA_SUFFIX_SECTION};
use crate::tool_order::{order_tools, validate_tool_order};

/// A `(service, method)` callback endpoint carrying one dynamic provider
/// (Q86-A); the registry resolves it at each assembly.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointRef {
    /// The providing dougong service name.
    pub service: String,
    /// The method selector on that service.
    pub method: u32,
}

/// One section's text: static, or a provider endpoint evaluated per
/// assembly. On the wire a static text is a bare string; an endpoint is
/// the `textProvider` object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SectionText {
    /// Static text.
    Literal(String),
    /// A callback endpoint returning the text for one assembly.
    #[serde(rename_all = "camelCase")]
    Endpoint {
        /// The provider endpoint.
        text_provider: EndpointRef,
    },
}

/// One variable's source: a static value, or a provider endpoint that may
/// return `None` for a valueless assembly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum VariableSource {
    /// A static value.
    Literal {
        /// The value this variable always resolves to.
        value: String,
    },
    /// A callback endpoint returning the value (or none) per assembly.
    #[serde(rename_all = "camelCase")]
    Endpoint {
        /// The provider endpoint.
        value_provider: EndpointRef,
    },
}

/// One tool-schema provider registration (dsh `tools(provider)`); always
/// a callback endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolProviderRegistration {
    /// The provider endpoint.
    pub provider: EndpointRef,
}

/// One section registration (dsh `PromptSection`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSectionSpec {
    /// Logical source name; the nearest scope and latest registration in
    /// that scope win (repeated names are allowed).
    pub name: String,
    /// The owning session for a session-scoped section (the M3 ACP
    /// dynamic MCP mounts); absent for the global layer. Assembly only
    /// includes a scoped section when its session matches the assembling
    /// context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Sections concatenate in ascending order; equal orders use
    /// code-unit name order.
    pub order: f64,
    /// Static text or a per-assembly provider.
    pub text: SectionText,
    /// Whether to interpolate prompt variables; absent means true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interpolate: Option<bool>,
    /// Treat this contribution as the complete system prompt; more than
    /// one effective complete section fails assembly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    /// Optional trimmed notice before changed text; blank text suppresses
    /// this notice. A provider endpoint resolves the notice per assembly
    /// (dsh's `system-prompt/assemble` listener setting `section.replacement`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<SectionText>,
    /// Literal notice, nonempty after trimming, sent when no visible
    /// registration remains to Sessions that previously admitted this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement: Option<String>,
    /// The single tool this section's guidance is about (a tool-guidance
    /// section). Assembly includes the section ONLY when this tool is in
    /// the session's restriction-allowed tool set, so a preset that
    /// excludes a tool excludes its guidance too (the dsh shape, where the
    /// section lives inside the tool plugin and only renders when the
    /// preset mounts it). Absent means the section always applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_tool: Option<String>,
}

/// One context registration (dsh `PromptContext`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptContextSpec {
    /// Unique name; a duplicate registration throws.
    pub name: String,
    /// Contexts join in ascending order.
    pub order: f64,
    /// Static text or a per-assembly provider; empty text contributes
    /// nothing.
    pub text: SectionText,
    /// Whether to interpolate prompt variables; absent means true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interpolate: Option<bool>,
    /// Keep this operational context when optional runtime context is
    /// disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
}

/// Tool schemas visible in one assembly and their pre-restriction name
/// universe (dsh `ToolProviderResult`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "ToolSchema embeds serde_json::Map (f64-containing Value), so Eq is not derivable"
)]
#[serde(rename_all = "camelCase")]
pub struct ToolProviderResult {
    /// The schemas this provider contributes to this assembly.
    pub schemas: Vec<fr_wire::call_config::ToolSchema>,
    /// The pre-restriction name universe for config validation; defaults
    /// to this result's schema names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_names: Option<Vec<String>>,
    /// The restriction-allowed tool names BEFORE the presentation-mode
    /// collapse (the preset's allow set). Tool-guidance sections gate on
    /// this set, so a `ptc` session keeps the guidance of every tool its
    /// preset allows even though `schemas` collapses to the transport.
    /// Absent means "no gating" (the legacy/global providers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_names: Option<Vec<String>>,
}

/// The per-assembly caller facts (dsh `AssembleContext` reduced to its
/// wire-carriable shape; scope and signal are structurally absent — PRD
/// 19.2 item 24 and the B2 abort ruling).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAssembleContext {
    /// The assembling session's durable id (the Phase 19 subagent
    /// ruling: the session-scoped prompt faces — the depth context, the
    /// delegation statement, and the structured-output section — key
    /// their per-session state off this id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The requesting agent's options, when an agent is bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<WireAgentFacts>,
    /// The captured step selection (dsh `context.modelSelection`); absent
    /// outside agent steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_selection: Option<WireModelSelection>,
    /// The Session's committed section names (the `systemSections`
    /// projection), used to decide whether a disposed registration retires
    /// for this Session. Absent on registry-only assemblies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_sections: Option<Vec<String>>,
    /// The model step whose declared entries the assembly lists (dsh
    /// `AssembleContext.toolStep`); absent when inspecting the root's
    /// current entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_step: Option<u64>,
}

/// The captured step selection prompt variables read (dsh
/// `ModelSelection` reduced to the wire fields).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireModelSelection {
    /// The selected provider id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The selected model id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The selected reasoning effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

/// The agent facts prompt providers may read (dsh
/// `context.agent?.options`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAgentFacts {
    /// The configured provider id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The configured model id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Registry configuration (dsh `Config`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryConfig {
    /// Include the fixed harness identity before the deployment persona
    /// (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_harness_identity: Option<bool>,
    /// Include optional runtime-context snapshots in model history
    /// (default true); required context remains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_runtime_context: Option<bool>,
    /// Deployment-wide persona prefix template before first-party
    /// guidance (default `''`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona_prefix: Option<String>,
    /// Persona suffix template after first-party guidance (default `''`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona_suffix: Option<String>,
    /// Model-facing tool names in order, with the rest marker exactly
    /// once; omitted means lexicographic order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_order: Option<Vec<String>>,
}

/// Resolves callback endpoints during one assembly (Q86-A). Implementations
/// perform the outbound `require`; tests drive stubs.
pub trait ProviderResolver {
    /// Evaluates one text provider endpoint.
    ///
    /// # Errors
    ///
    /// Returns the provider failure verbatim.
    fn text(
        &mut self,
        endpoint: &EndpointRef,
        context: &WireAssembleContext,
    ) -> Result<String, String>;

    /// Evaluates one variable provider endpoint; `Ok(None)` marks a
    /// registered name without a value for this assembly.
    ///
    /// # Errors
    ///
    /// Returns the provider failure verbatim.
    fn variable(
        &mut self,
        endpoint: &EndpointRef,
        context: &WireAssembleContext,
    ) -> Result<Option<String>, String>;

    /// Evaluates one tool-schema provider endpoint.
    ///
    /// # Errors
    ///
    /// Returns the provider failure verbatim.
    fn tools(
        &mut self,
        endpoint: &EndpointRef,
        context: &WireAssembleContext,
    ) -> Result<ToolProviderResult, String>;
}

/// One `system-prompt/assemble` waterfall listener (Q87-A in-process
/// seam).
///
/// Dropping `next` vetoes the rest of the chain and this listener's
/// return value becomes authoritative. The payload is the presentation
/// (sections, contexts, variables); tool declarations stay provider-owned
/// (dsh 0.4).
pub type AssembleListener = Arc<
    dyn for<'a> Fn(
            PromptPresentation,
            &'a WireAssembleContext,
            AssembleNext<'a>,
        ) -> Result<PromptPresentation, String>
        + Send
        + Sync,
>;

/// The continuation token one waterfall listener either calls or drops.
pub type AssembleNext<'a> =
    Box<dyn FnOnce(PromptPresentation) -> Result<PromptPresentation, String> + 'a>;

/// Disposer handle for one tool-provider registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolProviderToken(u64);

impl ToolProviderToken {
    /// Rebuilds a token from its wire value (the unregister round trip).
    #[must_use]
    pub const fn from_raw(id: u64) -> Self {
        Self(id)
    }

    /// The token's wire value.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Disposer handle for one runtime-context suppression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuppressionToken(u64);

impl SuppressionToken {
    /// Rebuilds a token from its wire value (the release round trip).
    #[must_use]
    pub const fn from_raw(id: u64) -> Self {
        Self(id)
    }
}

/// The registered identity name (dsh `harness:identity`).
const HARNESS_IDENTITY_SECTION: &str = "harness:identity";

/// The suffix appended to the dsh duplicate-name messages; dsh points
/// global re-registrations at the per-agent scope override, which fr
/// keeps verbatim.
const DUPLICATE_HINT: &str =
    " (for a per-agent override, register through that agent's `agent.ctx` instead)";

/// One live section registration: a unique id (so disposal order can be
/// looked up from per-session retained copies) plus its definition.
#[derive(Debug, Clone, PartialEq)]
struct SectionRegistration {
    id: u64,
    definition: PromptSectionSpec,
}

/// One effective section definition for an assembly: a live registration or
/// a disposed registration's retirement notice.
enum SectionSource {
    Live(PromptSectionSpec),
    Retired {
        name: String,
        order: f64,
        notice: String,
    },
}

/// The registry (dsh `SystemPrompt`): one global layer plus session-scoped
/// sections.
#[derive(Default)]
pub struct SystemPromptRegistry {
    include_runtime_context: bool,
    persona_prefix: String,
    persona_suffix: String,
    tool_order: Option<Vec<String>>,
    sections: IndexMap<String, Vec<SectionRegistration>>,
    contexts: IndexMap<String, PromptContextSpec>,
    variables: IndexMap<String, VariableSource>,
    tool_providers: IndexMap<u64, ToolProviderRegistration>,
    next_tool_provider: u64,
    suppressions: Vec<u64>,
    next_suppression: u64,
    waterfall: Vec<AssembleListener>,
    /// Raw endpoint section texts keyed by section + provider + context; only
    /// non-dynamic sections are cached and the cache clears on registrations
    /// or tool-universe changes.
    section_cache: std::sync::Mutex<std::collections::HashMap<String, String>>,
    section_tool_key: std::sync::Mutex<Option<String>>,
    /// Registration ids in disposal order (dsh `disposedAt`).
    disposed: HashMap<u64, u64>,
    next_registration: u64,
    next_disposal: u64,
    /// Per-session retained registrations (dsh `sessionSources`): the
    /// visible registrations captured at each assembly, including disposed
    /// ones awaiting their retirement notice.
    session_sources: std::sync::Mutex<HashMap<String, HashMap<String, Vec<SectionRegistration>>>>,
}

impl std::fmt::Debug for SystemPromptRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemPromptRegistry")
            .field("include runtime context", &self.include_runtime_context)
            .field("persona prefix", &self.persona_prefix)
            .field("persona suffix", &self.persona_suffix)
            .field("tool order", &self.tool_order)
            .field("sections", &self.sections.len())
            .field("contexts", &self.contexts.len())
            .field("variables", &self.variables.len())
            .field("tool providers", &self.tool_providers.len())
            .field("next tool provider", &self.next_tool_provider)
            .field("suppressions", &self.suppressions.len())
            .field("next suppression", &self.next_suppression)
            .field("listeners", &self.waterfall.len())
            .field("section cache", &self.section_cache)
            .field("section tool key", &self.section_tool_key)
            .field("disposed", &self.disposed.len())
            .field("next registration", &self.next_registration)
            .field("next disposal", &self.next_disposal)
            .field("session sources", &self.session_sources)
            .finish()
    }
}

/// Code-unit name comparison (dsh `compareNames`).
fn compare_names(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// The registry key of one section registration: the bare name for the
/// global layer, a NUL-joined key for a session scope (the same name may
/// exist globally and per session).
fn section_key(name: &str, session_id: Option<&str>) -> String {
    session_id.map_or_else(
        || name.to_owned(),
        |session| format!("{session}\u{0}{name}"),
    )
}

/// Narrow one section placement to the wire's signed integer order.
#[expect(
    clippy::cast_possible_truncation,
    reason = "section placements are integral (the generated tables and plugin registrations); the wire narrows to i64"
)]
const fn order_i64(order: f64) -> i64 {
    order as i64
}

/// Resolve one registered text against the resolver seam.
fn resolve_text(
    text: &SectionText,
    context: &WireAssembleContext,
    resolver: &mut dyn ProviderResolver,
) -> Result<String, PromptError> {
    match text {
        SectionText::Literal(text) => Ok(text.clone()),
        SectionText::Endpoint { text_provider } => resolver
            .text(text_provider, context)
            .map_err(PromptError::new),
    }
}

/// Resolve one registered context into its assembled form (dsh
/// `resolveContext`).
fn resolve_context(
    spec: &PromptContextSpec,
    context: &WireAssembleContext,
    resolver: &mut dyn ProviderResolver,
) -> Result<AssembledContext, PromptError> {
    Ok(AssembledContext {
        name: spec.name.clone(),
        text: resolve_text(&spec.text, context, resolver)?,
        interpolate: spec.interpolate,
    })
}

impl SystemPromptRegistry {
    fn clear_section_cache(&self) {
        self.section_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Builds the registry and registers the harness-owned openers (dsh
    /// constructor).
    ///
    /// # Panics
    ///
    /// Panics when a builtin placement is missing from the generated
    /// order table, which is a build-time inconsistency.
    ///
    /// # Errors
    ///
    /// Returns the verbatim `toolOrder` validation failure.
    pub fn new(config: &RegistryConfig) -> Result<Self, PromptError> {
        let tool_order = match &config.tool_order {
            Some(order) => {
                validate_tool_order(order)?;
                Some(order.clone())
            }
            None => None,
        };
        let mut registry = Self {
            include_runtime_context: config.include_runtime_context.unwrap_or(true),
            persona_prefix: config.persona_prefix.clone().unwrap_or_default(),
            persona_suffix: config.persona_suffix.clone().unwrap_or_default(),
            tool_order,
            ..Self::default()
        };
        // Keep harness-owned openers independent of the selected loop
        // plugin (dsh `includeHarnessIdentity ?? true`).
        if config.include_harness_identity.unwrap_or(true) {
            registry.register_section(PromptSectionSpec {
                session_id: None,
                name: HARNESS_IDENTITY_SECTION.to_string(),
                order: order_value("HARNESS_IDENTITY"),
                text: SectionText::Literal(HARNESS_IDENTITY_TEXT.to_string()),
                interpolate: None,
                complete: None,
                replacement: None,
                retirement: None,
                requires_tool: None,
            })?;
        }
        for (name, order_name, text) in [
            (
                PERSONA_PREFIX_SECTION,
                "DEPLOYMENT_PERSONA_PREFIX",
                registry.persona_prefix.clone(),
            ),
            (
                PERSONA_SUFFIX_SECTION,
                "DEPLOYMENT_PERSONA_SUFFIX",
                registry.persona_suffix.clone(),
            ),
        ] {
            registry.register_section(PromptSectionSpec {
                session_id: None,
                name: name.to_string(),
                order: order_value(order_name),
                text: SectionText::Literal(text),
                interpolate: None,
                complete: None,
                replacement: None,
                retirement: None,
                requires_tool: None,
            })?;
        }
        if !registry.include_runtime_context {
            registry.suppress_runtime_context();
        }
        Ok(registry)
    }

    /// Resolves a centrally owned section placement (dsh
    /// `getSectionOrder`).
    #[must_use]
    pub fn get_section_order(name: &str) -> Option<i64> {
        section_order(name)
    }

    /// Resolves a centrally owned context placement (dsh
    /// `getContextOrder`).
    #[must_use]
    pub fn get_context_order(name: &str) -> Option<i64> {
        context_order(name)
    }

    /// Registers one ordered prompt section (dsh `section`). Repeated names
    /// are allowed: the nearest scope and latest registration in that scope
    /// win; disposal reveals the next live definition.
    ///
    /// # Errors
    ///
    /// Returns the verbatim non-finite-order or empty-retirement failure.
    pub fn register_section(&mut self, spec: PromptSectionSpec) -> Result<(), PromptError> {
        self.clear_section_cache();
        if !spec.order.is_finite() {
            return Err(PromptError::new(format!(
                "prompt section \"{}\" order must be a finite number",
                spec.name
            )));
        }
        if spec
            .retirement
            .as_deref()
            .is_some_and(|text| text.trim().is_empty())
        {
            return Err(PromptError::new(format!(
                "retirement for prompt section \"{}\" requires nonempty literal text",
                spec.name
            )));
        }
        let key = section_key(&spec.name, spec.session_id.as_deref());
        let id = self.next_registration;
        self.next_registration += 1;
        self.sections
            .entry(key)
            .or_default()
            .push(SectionRegistration {
                id,
                definition: spec,
            });
        Ok(())
    }

    /// Removes one global section registration; an absent name is a no-op
    /// (the dsh disposer is idempotent). The latest live registration for
    /// the name is the one disposed; its disposal order is recorded so a
    /// Session that admitted the name receives the retirement notice.
    pub fn unregister_section(&mut self, name: &str) {
        self.unregister_section_scoped(name, None);
    }

    /// Removes one section registration in its scope; an absent entry is a
    /// no-op.
    pub fn unregister_section_scoped(&mut self, name: &str, session_id: Option<&str>) {
        self.clear_section_cache();
        let key = section_key(name, session_id);
        let removed = self.sections.get_mut(&key).and_then(Vec::pop);
        if let Some(registration) = removed {
            if self.sections.get(&key).is_some_and(Vec::is_empty) {
                self.sections.shift_remove(&key);
            }
            let order = self.next_disposal;
            self.next_disposal += 1;
            self.disposed.insert(registration.id, order);
        }
    }

    /// Drops one session's retained section sources (the session-disposed
    /// reclamation; dsh's `WeakMap` dies with the Session object).
    pub fn forget_session(&mut self, session: &str) {
        self.session_sources
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
    }

    /// Registers one ordered dynamic context (dsh `context`).
    ///
    /// # Errors
    ///
    /// Returns the verbatim duplicate-name or non-finite-order failure.
    pub fn register_context(&mut self, spec: PromptContextSpec) -> Result<(), PromptError> {
        if !spec.order.is_finite() {
            return Err(PromptError::new(format!(
                "prompt context \"{}\" order must be a finite number",
                spec.name
            )));
        }
        if self.contexts.contains_key(&spec.name) {
            return Err(PromptError::new(format!(
                "prompt context \"{}\" is already registered{DUPLICATE_HINT}",
                spec.name
            )));
        }
        self.contexts.insert(spec.name.clone(), spec);
        Ok(())
    }

    /// Removes one context registration; an absent name is a no-op.
    pub fn unregister_context(&mut self, name: &str) {
        self.contexts.shift_remove(name);
    }

    /// Registers one prompt variable (dsh `variable`).
    ///
    /// # Errors
    ///
    /// Returns the verbatim invalid-name or duplicate-name failure.
    pub fn register_variable(
        &mut self,
        name: &str,
        source: VariableSource,
    ) -> Result<(), PromptError> {
        if !valid_variable_name(name) {
            return Err(PromptError::new(format!(
                "invalid prompt variable name \"{name}\" (must match /^[a-z][a-z0-9_]*$/)"
            )));
        }
        if self.variables.contains_key(name) {
            return Err(PromptError::new(format!(
                "prompt variable \"{name}\" is already registered{DUPLICATE_HINT}"
            )));
        }
        self.variables.insert(name.to_string(), source);
        Ok(())
    }

    /// Removes one variable registration; an absent name is a no-op.
    pub fn unregister_variable(&mut self, name: &str) {
        self.variables.shift_remove(name);
    }

    /// Registers one tool-schema provider (dsh `tools`); the token
    /// unregisters it. Registering the same provider endpoint again is
    /// idempotent: a restarted activation reuses the existing token and
    /// replaces the registration instead of duplicating its schemas in
    /// every assembly.
    pub fn register_tools(&mut self, registration: ToolProviderRegistration) -> ToolProviderToken {
        self.clear_section_cache();
        if let Some((token, _)) = self
            .tool_providers
            .iter()
            .find(|(_, existing)| existing.provider == registration.provider)
        {
            let token = *token;
            self.tool_providers.insert(token, registration);
            return ToolProviderToken::from_raw(token);
        }
        let token = ToolProviderToken(self.next_tool_provider);
        self.next_tool_provider += 1;
        self.tool_providers.insert(token.0, registration);
        token
    }

    /// Removes one tool-provider registration; an absent token is a no-op.
    pub fn unregister_tools(&mut self, token: ToolProviderToken) {
        self.clear_section_cache();
        self.tool_providers.shift_remove(&token.0);
    }

    /// Suppresses optional dynamic runtime-context contributions (dsh
    /// `suppressRuntimeContext`); the token releases it.
    pub fn suppress_runtime_context(&mut self) -> SuppressionToken {
        let token = SuppressionToken(self.next_suppression);
        self.next_suppression += 1;
        self.suppressions.push(token.0);
        token
    }

    /// Releases one suppression; an absent token is a no-op.
    pub fn release_suppression(&mut self, token: SuppressionToken) {
        self.suppressions.retain(|id| *id != token.0);
    }

    /// Registers one `system-prompt/assemble` waterfall listener (Q87-A).
    pub fn on_assemble(&mut self, listener: AssembleListener) {
        self.waterfall.push(listener);
    }

    /// Whether optional runtime context is currently suppressed.
    #[must_use]
    pub const fn runtime_context_suppressed(&self) -> bool {
        !self.suppressions.is_empty()
    }

    /// The effective section definitions for one assembling context: the
    /// global layer plus the context session's scoped sections, resolving
    /// repeated names (nearest scope, latest live registration) and
    /// emitting retirement notices for admitted names whose registrations
    /// were all disposed.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the session-sources lock stays held across the retained-map update and retirement scan so concurrent assemblies see one consistent map"
    )]
    fn effective_sections(&self, context: &WireAssembleContext) -> Vec<SectionSource> {
        let session_id = context.session_id.as_deref();
        let mut visible: IndexMap<String, Vec<SectionRegistration>> = IndexMap::new();
        for (key, registrations) in &self.sections {
            if !key.contains('\0') {
                visible
                    .entry(key.clone())
                    .or_default()
                    .extend(registrations.iter().cloned());
            }
        }
        if let Some(session) = session_id {
            for (key, registrations) in &self.sections {
                if let Some((scope, name)) = key.split_once('\0')
                    && scope == session
                {
                    visible
                        .entry(name.to_owned())
                        .or_default()
                        .extend(registrations.iter().cloned());
                }
            }
        }
        let admitted: HashSet<&str> = context
            .committed_sections
            .as_deref()
            .map(|names| names.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let mut effective: IndexMap<String, SectionSource> = IndexMap::new();
        for (name, registrations) in &visible {
            if let Some(last) = registrations.last() {
                effective.insert(name.clone(), SectionSource::Live(last.definition.clone()));
            }
        }
        if let Some(session) = session_id {
            let mut sources = self
                .session_sources
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = sources.entry(session.to_owned()).or_default();
            for (name, registrations) in &visible {
                entry.insert(name.clone(), registrations.clone());
            }
            let mut forgotten = Vec::new();
            for (name, registrations) in entry.iter() {
                if visible.contains_key(name) {
                    continue;
                }
                let last_disposed = registrations
                    .iter()
                    .filter_map(|registration| {
                        self.disposed
                            .get(&registration.id)
                            .map(|order| (*order, &registration.definition))
                    })
                    .max_by_key(|(order, _)| *order);
                let Some((_, definition)) = last_disposed else {
                    continue;
                };
                if !admitted.contains(name.as_str()) {
                    forgotten.push(name.clone());
                    continue;
                }
                let notice = definition.retirement.clone().unwrap_or_else(|| {
                    format!("The earlier instructions from {name} no longer apply.")
                });
                effective.insert(
                    name.clone(),
                    SectionSource::Retired {
                        name: name.clone(),
                        order: definition.order,
                        notice,
                    },
                );
            }
            for name in forgotten {
                entry.remove(&name);
            }
        }
        effective.into_values().collect()
    }

    /// Collects the tool providers' schemas, the pre-restriction name
    /// universe, and (when any provider supplies it) the restriction-allowed
    /// tool set the tool-guidance sections gate on.
    ///
    /// # Errors
    ///
    /// Returns the first provider failure.
    #[expect(
        clippy::type_complexity,
        reason = "the three collected values feed assemble's ordering and section gating directly; a struct would only re-wrap them"
    )]
    fn collect_tools(
        &self,
        context: &WireAssembleContext,
        resolver: &mut dyn ProviderResolver,
    ) -> Result<
        (
            Vec<fr_wire::call_config::ToolSchema>,
            HashSet<String>,
            Option<HashSet<String>>,
        ),
        PromptError,
    > {
        let mut collected = Vec::new();
        let mut known_names = HashSet::new();
        let mut available_names: Option<HashSet<String>> = None;
        for registration in self.tool_providers.values() {
            let result = resolver
                .tools(&registration.provider, context)
                .map_err(PromptError::new)?;
            let known = result.known_names.clone().unwrap_or_else(|| {
                result
                    .schemas
                    .iter()
                    .map(|schema| schema.name.clone())
                    .collect()
            });
            collected.extend(result.schemas);
            known_names.extend(known);
            if let Some(available) = result.available_names {
                available_names
                    .get_or_insert_with(HashSet::new)
                    .extend(available);
            }
        }
        Ok((collected, known_names, available_names))
    }

    /// Assembles providers into one model input, applies canonical
    /// ordering, runs the waterfall, then enforces any complete section
    /// and current suppression (dsh `assemble`).
    ///
    /// # Errors
    ///
    /// Returns the first provider, ordering, or complete-section failure.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh assemble pipeline stays one ordered pass: tools, variables, sections, contexts, waterfall"
    )]
    pub fn assemble(
        &self,
        context: &WireAssembleContext,
        resolver: &mut dyn ProviderResolver,
    ) -> Result<PromptAssembly, PromptError> {
        let suppressed = self.runtime_context_suppressed();
        // Collect the tool providers FIRST so section gating and tool
        // ordering both read one pass.
        let (collected, known_names, available_names) = self.collect_tools(context, resolver)?;
        // Variables resolve in registration order.
        let mut variables: Variables = IndexMap::new();
        for (name, source) in &self.variables {
            let value = match source {
                VariableSource::Literal { value } => Some(value.clone()),
                VariableSource::Endpoint { value_provider } => resolver
                    .variable(value_provider, context)
                    .map_err(PromptError::new)?,
            };
            variables.insert(name.clone(), value);
        }
        let mut section_definitions = self.effective_sections(context);
        // Gate tool-guidance sections on the session's allowed tool set: a
        // section whose tool the preset excludes is omitted, matching dsh
        // (where the section lives in the tool plugin and is absent when the
        // preset does not mount it). A `None` available set (legacy
        // providers) leaves sections ungated.
        if let Some(available) = &available_names {
            section_definitions.retain(|section| match section {
                SectionSource::Live(spec) => spec
                    .requires_tool
                    .as_ref()
                    .is_none_or(|tool| available.contains(tool)),
                SectionSource::Retired { .. } => true,
            });
        }
        section_definitions.sort_unstable_by(|a, b| {
            let (a_order, a_name) = match a {
                SectionSource::Live(spec) => (spec.order, spec.name.as_str()),
                SectionSource::Retired { name, order, .. } => (*order, name.as_str()),
            };
            let (b_order, b_name) = match b {
                SectionSource::Live(spec) => (spec.order, spec.name.as_str()),
                SectionSource::Retired { name, order, .. } => (*order, name.as_str()),
            };
            a_order
                .total_cmp(&b_order)
                .then_with(|| compare_names(a_name, b_name))
        });
        let complete_names: Vec<&str> = section_definitions
            .iter()
            .filter_map(|section| match section {
                SectionSource::Live(spec) if spec.complete == Some(true) => {
                    Some(spec.name.as_str())
                }
                _ => None,
            })
            .collect();
        if complete_names.len() > 1 {
            let listed = complete_names
                .iter()
                .map(|name| serde_json::to_string(name).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(PromptError::new(format!(
                "multiple complete prompt sections are active: {listed}"
            )));
        }
        let mut complete_section: Option<AssembledSection> = None;
        let context_json = serde_json::to_string(context).unwrap_or_default();
        let tool_key = {
            let mut names: Vec<&str> = collected.iter().map(|t| t.name.as_str()).collect();
            names.sort_unstable();
            let mut available: Vec<&str> = available_names
                .as_ref()
                .map(|set| set.iter().map(String::as_str).collect())
                .unwrap_or_default();
            available.sort_unstable();
            let mut known: Vec<&str> = known_names.iter().map(String::as_str).collect();
            known.sort_unstable();
            format!("{names:?}|{available:?}|{known:?}")
        };
        let tool_key_changed = {
            let mut last = self
                .section_tool_key
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if last.as_deref() == Some(tool_key.as_str()) {
                false
            } else {
                *last = Some(tool_key);
                true
            }
        };
        if tool_key_changed {
            self.clear_section_cache();
        }
        let mut sections = Vec::with_capacity(section_definitions.len());
        for section in section_definitions {
            match section {
                SectionSource::Live(spec) => {
                    let text = match &spec.text {
                        SectionText::Endpoint { text_provider } if spec.name != "plan:policy" => {
                            let key = format!(
                                "{}:{}:{}:{}",
                                spec.name,
                                text_provider.service,
                                text_provider.method,
                                context_json
                            );
                            let cached = self
                                .section_cache
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .get(&key)
                                .cloned();
                            if let Some(text) = cached {
                                text
                            } else {
                                let text = resolver
                                    .text(text_provider, context)
                                    .map_err(PromptError::new)?;
                                self.section_cache
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .insert(key, text.clone());
                                text
                            }
                        }
                        _ => resolve_text(&spec.text, context, resolver)?,
                    };
                    let replacement = spec
                        .replacement
                        .as_ref()
                        .map(|replacement| resolve_text(replacement, context, resolver))
                        .transpose()?;
                    let assembled = AssembledSection {
                        name: spec.name.clone(),
                        order: order_i64(spec.order),
                        text,
                        interpolate: spec.interpolate,
                        complete: spec.complete,
                        replacement,
                        retire: None,
                    };
                    if spec.complete == Some(true) {
                        complete_section = Some(assembled.clone());
                    }
                    sections.push(assembled);
                }
                SectionSource::Retired {
                    name,
                    order,
                    notice,
                } => {
                    sections.push(AssembledSection {
                        name,
                        order: order_i64(order),
                        text: notice,
                        interpolate: Some(false),
                        complete: None,
                        replacement: None,
                        retire: Some(true),
                    });
                }
            }
        }
        let mut ordered_contexts: Vec<&PromptContextSpec> = self.contexts.values().collect();
        ordered_contexts.sort_by(|a, b| a.order.total_cmp(&b.order));
        let contexts: Vec<AssembledContext> = ordered_contexts
            .iter()
            .filter(|spec| !suppressed || spec.required == Some(true))
            .map(|spec| resolve_context(spec, context, resolver))
            .collect::<Result<_, _>>()?;
        let tools = order_tools(&collected, self.tool_order.as_deref(), &known_names)?;
        let presentation = PromptPresentation {
            sections,
            contexts,
            variables,
        };
        let listeners = self.waterfall.clone();
        let transformed = run_waterfall(&listeners, presentation, context, |payload| {
            Ok::<PromptPresentation, String>(payload)
        })?;
        let transformed = PromptAssembly {
            sections: transformed.sections,
            contexts: transformed.contexts,
            tools,
            variables: transformed.variables,
        };
        if complete_section.is_none() && !suppressed {
            return Ok(transformed);
        }
        let required: HashSet<&str> = self
            .contexts
            .values()
            .filter(|spec| spec.required == Some(true))
            .map(|spec| spec.name.as_str())
            .collect();
        Ok(PromptAssembly {
            sections: complete_section
                .map_or_else(|| transformed.sections, |section| vec![section]),
            contexts: if suppressed {
                transformed
                    .contexts
                    .into_iter()
                    .filter(|context| required.contains(context.name.as_str()))
                    .collect()
            } else {
                transformed.contexts
            },
            ..transformed
        })
    }

    /// Refreshes accepted runtime facts for request admission without
    /// reassembling sections, tools, or variables (dsh `refreshContext`).
    ///
    /// # Panics
    ///
    /// Panics when a required entry leaves the registry between the
    /// lookup and its resolution, which cannot happen under `&self`.
    ///
    /// # Errors
    ///
    /// Returns the first context provider failure.
    pub fn refresh_context(
        &self,
        assembly: &PromptAssembly,
        context: &WireAssembleContext,
        resolver: &mut dyn ProviderResolver,
    ) -> Result<PromptAssembly, PromptError> {
        let suppressed = self.runtime_context_suppressed();
        let mut required: IndexMap<&str, &PromptContextSpec> = self
            .contexts
            .iter()
            .filter(|(_, spec)| spec.required == Some(true))
            .map(|(name, spec)| (name.as_str(), spec))
            .collect();
        let mut contexts: Vec<AssembledContext> = Vec::new();
        for accepted in &assembly.contexts {
            required.shift_remove(accepted.name.as_str());
            let provider = self.contexts.get(&accepted.name);
            if suppressed && provider.map(|spec| spec.required) != Some(Some(true)) {
                continue;
            }
            contexts.push(match provider {
                None => accepted.clone(),
                Some(spec) => resolve_context(spec, context, resolver)?,
            });
        }
        for (name, spec) in required {
            // Insert before the first entry whose own provider sorts
            // later; otherwise append (dsh splice semantics).
            let index = contexts.iter().position(|entry| {
                self.contexts
                    .get(&entry.name)
                    .is_some_and(|next| next.order > spec.order)
            });
            let refreshed = resolve_context(
                self.contexts
                    .get(name)
                    .expect("required entries come from the registry"),
                context,
                resolver,
            )?;
            match index {
                Some(at) => contexts.insert(at, refreshed),
                None => contexts.push(refreshed),
            }
        }
        Ok(PromptAssembly {
            contexts,
            ..assembly.clone()
        })
    }
}

/// Runs the in-process assemble waterfall: the first listener is the
/// outermost frame (dsh dispatch order, Q87-A).
fn run_waterfall(
    listeners: &[AssembleListener],
    presentation: PromptPresentation,
    context: &WireAssembleContext,
    tail: impl FnOnce(PromptPresentation) -> Result<PromptPresentation, String>,
) -> Result<PromptPresentation, PromptError> {
    let Some((first, rest)) = listeners.split_first() else {
        return tail(presentation).map_err(PromptError::new);
    };
    let inner = Box::new(move |payload| {
        run_waterfall(rest, payload, context, tail).map_err(|error| error.0)
    });
    first(presentation, context, inner).map_err(PromptError::new)
}

/// A builtin placement as a finite section order (the generated tables
/// are integral and far below 2^52, so the widening cast is exact).
#[expect(
    clippy::cast_precision_loss,
    reason = "the generated order tables are small integers, exact in f64"
)]
fn order_value(name: &str) -> f64 {
    section_order(name).expect("the generated table names every builtin placement") as f64
}

/// Looks one placement up in the generated section table.
fn section_order(name: &str) -> Option<i64> {
    SECTION_ORDERS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| *value)
}

/// Looks one placement up in the generated context table.
fn context_order(name: &str) -> Option<i64> {
    CONTEXT_ORDERS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| *value)
}

/// `^[a-z][a-z0-9_]*$`.
fn valid_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests;
