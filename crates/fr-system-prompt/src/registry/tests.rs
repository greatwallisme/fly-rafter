use super::*;
use crate::interpolate::render_prompt;

fn endpoint(service: &str, method: u32) -> EndpointRef {
    EndpointRef {
        service: service.to_string(),
        method,
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "test placements are small integers, exact in f64"
)]
fn literal_section(name: &str, order: i64, text: &str) -> PromptSectionSpec {
    PromptSectionSpec {
        session_id: None,
        name: name.to_string(),
        order: order as f64,
        text: SectionText::Literal(text.to_string()),
        interpolate: None,
        complete: None,
        replacement: None,
        retirement: None,
        requires_tool: None,
    }
}

/// Drives every endpoint from lookup tables and records nothing else.
struct FakeResolver {
    texts: HashMap<EndpointRef, String>,
    variables: HashMap<EndpointRef, Option<String>>,
    tools: HashMap<EndpointRef, ToolProviderResult>,
}

impl ProviderResolver for FakeResolver {
    fn text(
        &mut self,
        endpoint: &EndpointRef,
        _context: &WireAssembleContext,
    ) -> Result<String, String> {
        self.texts
            .get(endpoint)
            .cloned()
            .ok_or_else(|| format!("no text fake for {endpoint:?}"))
    }

    fn variable(
        &mut self,
        endpoint: &EndpointRef,
        _context: &WireAssembleContext,
    ) -> Result<Option<String>, String> {
        self.variables
            .get(endpoint)
            .cloned()
            .ok_or_else(|| format!("no variable fake for {endpoint:?}"))
    }

    fn tools(
        &mut self,
        endpoint: &EndpointRef,
        _context: &WireAssembleContext,
    ) -> Result<ToolProviderResult, String> {
        self.tools
            .get(endpoint)
            .cloned()
            .ok_or_else(|| format!("no tools fake for {endpoint:?}"))
    }
}

fn blank_resolver() -> FakeResolver {
    FakeResolver {
        texts: HashMap::new(),
        variables: HashMap::new(),
        tools: HashMap::new(),
    }
}

/// The assemble context's serialized key set is exactly the closed set
/// the runtime-context text endpoints accept (`fr-wire`'s shared
/// reader): a new context field must be added there too, or every
/// `sandbox-policy`/`approval`/`working-directory` context resolve
/// would refuse the payload.
#[test]
fn the_context_key_set_is_pinned_to_the_serialized_shape() {
    let full = super::WireAssembleContext {
        session_id: Some("s1".to_owned()),
        agent: Some(super::WireAgentFacts {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
        }),
        model_selection: Some(super::WireModelSelection {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: None,
        }),
        committed_sections: Some(vec!["a".to_owned()]),
        tool_step: Some(7),
    };
    let serialized = serde_json::to_value(&full).expect("the full context encodes");
    let keys: Vec<&str> = serialized
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, fr_wire::context::CONTEXT_KEYS);
}

/// Session-scoped sections are visible only to their own session, the
/// same name is free across sessions and beside a global section, and
/// the scoped disposer removes only its own entry.
#[test]
fn scoped_sections_are_visible_only_to_their_session() {
    fn texts(registry: &SystemPromptRegistry, session: &str) -> Vec<(String, String)> {
        let context: WireAssembleContext =
            serde_json::from_value(serde_json::json!({ "sessionId": session })).expect("context");
        let mut resolver = blank_resolver();
        registry
            .assemble(&context, &mut resolver)
            .expect("assemble")
            .sections
            .into_iter()
            .map(|section| (section.name, section.text))
            .collect()
    }
    let mut registry =
        SystemPromptRegistry::new(&RegistryConfig::default()).expect("default config");
    registry
        .register_section(literal_section("guide", 100, "global"))
        .expect("global section");
    let mut first = literal_section("mcp:a", 200, "first instructions");
    first.session_id = Some("s1".to_owned());
    registry.register_section(first).expect("first scoped");
    let mut second = literal_section("mcp:b", 200, "second instructions");
    second.session_id = Some("s2".to_owned());
    registry.register_section(second).expect("second scoped");
    let mut shared = literal_section("guide", 300, "session guide");
    shared.session_id = Some("s1".to_owned());
    registry
        .register_section(shared)
        .expect("a scoped name may repeat beside the global one");

    let first = texts(&registry, "s1");
    assert!(
        first
            .iter()
            .any(|(name, text)| name == "mcp:a" && text == "first instructions")
    );
    assert!(
        first
            .iter()
            .any(|(name, text)| name == "guide" && text == "session guide")
    );
    assert!(!first.iter().any(|(name, _)| name == "mcp:b"));
    let second = texts(&registry, "s2");
    assert!(
        second
            .iter()
            .any(|(name, text)| name == "mcp:b" && text == "second instructions")
    );
    assert!(!second.iter().any(|(name, _)| name == "mcp:a"));
    let third = texts(&registry, "s3");
    assert!(
        !third
            .iter()
            .any(|(name, _)| name == "mcp:a" || name == "mcp:b")
    );
    assert!(
        third
            .iter()
            .any(|(name, text)| name == "guide" && text == "global")
    );

    registry.unregister_section_scoped("mcp:a", Some("s1"));
    assert!(
        !texts(&registry, "s1")
            .iter()
            .any(|(name, text)| name == "mcp:a" && text == "first instructions")
    );
    assert!(
        texts(&registry, "s2")
            .iter()
            .any(|(name, _)| name == "mcp:b")
    );
}

/// A tool-guidance section (`requires_tool`) renders only when its tool
/// is in the session's restriction-allowed set (`available_names` from
/// the tools provider). A preset that excludes a tool excludes its
/// guidance too (the 2026-11-30 defect: minimal shipped bash/read/write
/// guidance with none of those tools).
#[test]
fn tool_guidance_sections_follow_the_available_tool_set() {
    fn section_names(registry: &SystemPromptRegistry, resolver: &mut FakeResolver) -> Vec<String> {
        registry
            .assemble(&WireAssembleContext::default(), resolver)
            .expect("assemble")
            .sections
            .into_iter()
            .map(|section| section.name)
            .collect()
    }
    fn tool_result(available: &[&str]) -> ToolProviderResult {
        ToolProviderResult {
            schemas: available
                .iter()
                .map(|name| fr_wire::call_config::ToolSchema {
                    defer_loading: None,
                    name: (*name).to_string(),
                    description: String::new(),
                    parameters: serde_json::Map::new(),
                })
                .collect(),
            known_names: None,
            available_names: Some(available.iter().map(|s| (*s).to_string()).collect()),
        }
    }
    let mut registry =
        SystemPromptRegistry::new(&RegistryConfig::default()).expect("default config");
    let mut bash = literal_section("tool:bash", 1000, "bash guidance");
    bash.requires_tool = Some("bash".to_string());
    registry.register_section(bash).expect("bash section");
    let mut read = literal_section("tool:read", 1100, "read guidance");
    read.requires_tool = Some("read".to_string());
    registry.register_section(read).expect("read section");
    registry
        .register_section(literal_section("harness", 100, "always"))
        .expect("ungated section");
    registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 10),
    });

    // Allows only ["bash"]: bash guidance stays, read guidance drops.
    let mut resolver = FakeResolver {
        texts: HashMap::new(),
        variables: HashMap::new(),
        tools: HashMap::from([(endpoint("tools", 10), tool_result(&["bash"]))]),
    };
    let names = section_names(&registry, &mut resolver);
    assert!(names.contains(&"tool:bash".to_string()), "{names:?}");
    assert!(!names.contains(&"tool:read".to_string()), "{names:?}");
    assert!(names.contains(&"harness".to_string()), "{names:?}");

    // Allows nothing: both guidance sections drop, the ungated one stays.
    let mut none = FakeResolver {
        texts: HashMap::new(),
        variables: HashMap::new(),
        tools: HashMap::from([(endpoint("tools", 10), tool_result(&[]))]),
    };
    let names = section_names(&registry, &mut none);
    assert!(!names.contains(&"tool:bash".to_string()), "{names:?}");
    assert!(!names.contains(&"tool:read".to_string()), "{names:?}");
    assert!(names.contains(&"harness".to_string()), "{names:?}");
}

#[test]
fn constructor_registers_identity_and_both_personas() {
    let registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("default config");
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let names: Vec<&str> = assembly.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "harness:identity",
            "deployment:persona-prefix",
            "deployment:persona-suffix"
        ]
    );
    assert_eq!(assembly.sections[0].text, HARNESS_IDENTITY_TEXT);
    assert_eq!(
        SystemPromptRegistry::get_section_order("HARNESS_IDENTITY"),
        Some(-1000)
    );
}

#[test]
fn constructor_omits_identity_when_disabled() {
    let registry = SystemPromptRegistry::new(&RegistryConfig {
        include_harness_identity: Some(false),
        persona_prefix: Some("custom persona".to_string()),
        ..RegistryConfig::default()
    })
    .expect("config");
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(assembly.sections.len(), 2, "persona slots only");
    assert_eq!(assembly.sections[0].text, "custom persona");
}

#[test]
fn constructor_suppresses_runtime_context_when_disabled() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig {
        include_runtime_context: Some(false),
        ..RegistryConfig::default()
    })
    .expect("config");
    registry
        .register_context(PromptContextSpec {
            name: "optional".to_string(),
            order: 100.0,
            text: SectionText::Literal("cwd".to_string()),
            interpolate: None,
            required: None,
        })
        .expect("register");
    registry
        .register_context(PromptContextSpec {
            name: "must".to_string(),
            order: 110.0,
            text: SectionText::Literal("policy".to_string()),
            interpolate: None,
            required: Some(true),
        })
        .expect("register");
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let names: Vec<&str> = assembly.contexts.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["must"], "required context survives suppression");
}

#[test]
fn repeated_section_names_use_the_latest_live_registration() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    registry
        .register_section(literal_section("s", 10, "one"))
        .expect("first");
    registry
        .register_section(literal_section("s", 20, "two"))
        .expect("second");
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let section = assembly
        .sections
        .iter()
        .find(|section| section.name == "s")
        .expect("section");
    assert_eq!(section.text, "two");
    assert_eq!(section.order, 20);
    registry.unregister_section("s");
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let section = assembly
        .sections
        .iter()
        .find(|section| section.name == "s")
        .expect("section");
    assert_eq!(
        section.text, "one",
        "disposal reveals the next live definition"
    );
}

#[test]
fn retirement_requires_nonempty_literal_text() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let mut section = literal_section("s", 10, "one");
    section.retirement = Some("   ".to_owned());
    assert_eq!(
        registry.register_section(section).unwrap_err().0,
        "retirement for prompt section \"s\" requires nonempty literal text"
    );
}

#[test]
fn disposed_section_retires_only_for_sessions_that_admitted_it() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let mut section = literal_section("s", 10, "one");
    section.retirement = Some("The old rules are gone.".to_owned());
    registry.register_section(section).expect("register");
    let mut resolver = blank_resolver();
    let admitted = WireAssembleContext {
        session_id: Some("s1".to_owned()),
        committed_sections: Some(vec!["s".to_owned()]),
        ..WireAssembleContext::default()
    };
    let assembly = registry
        .assemble(&admitted, &mut resolver)
        .expect("assemble");
    let section = assembly
        .sections
        .iter()
        .find(|section| section.name == "s")
        .expect("section");
    assert_eq!(section.text, "one");
    registry.unregister_section("s");
    let assembly = registry
        .assemble(&admitted, &mut resolver)
        .expect("assemble");
    let section = assembly
        .sections
        .iter()
        .find(|section| section.name == "s")
        .expect("retired section");
    assert_eq!(section.text, "The old rules are gone.");
    assert_eq!(section.retire, Some(true));
    assert_eq!(section.interpolate, Some(false));
    // A session that never admitted the name gets no retirement notice.
    let fresh = WireAssembleContext {
        session_id: Some("s2".to_owned()),
        committed_sections: Some(Vec::new()),
        ..WireAssembleContext::default()
    };
    let assembly = registry.assemble(&fresh, &mut resolver).expect("assemble");
    assert!(assembly.sections.iter().all(|section| section.name != "s"));
}

#[test]
fn non_finite_orders_throw() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let mut section = literal_section("s", 1, "t");
    section.order = f64::NAN;
    assert_eq!(
        registry.register_section(section).unwrap_err().0,
        "prompt section \"s\" order must be a finite number"
    );
    let context = PromptContextSpec {
        name: "c".to_string(),
        order: f64::INFINITY,
        text: SectionText::Literal(String::new()),
        interpolate: None,
        required: None,
    };
    assert_eq!(
        registry.register_context(context).unwrap_err().0,
        "prompt context \"c\" order must be a finite number"
    );
}

#[test]
fn sections_sort_by_order_then_code_unit_name() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    for (name, order) in [("beta", 10), ("alpha", 10), ("late", 900)] {
        registry
            .register_section(literal_section(name, order, name))
            .expect("register");
    }
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let names: Vec<String> = assembly
        .sections
        .iter()
        .map(|s| s.name.clone())
        .filter(|name| name != "harness:identity" && !name.starts_with("deployment:"))
        .collect();
    assert_eq!(names, ["alpha", "beta", "late"]);
}

#[test]
fn complete_conflict_names_both_sections() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    for name in ["a", "b"] {
        let mut section = literal_section(name, 10, name);
        section.complete = Some(true);
        registry.register_section(section).expect("register");
    }
    let mut resolver = blank_resolver();
    let error = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .unwrap_err();
    assert_eq!(
        error.0,
        "multiple complete prompt sections are active: \"a\", \"b\""
    );
}

#[test]
fn complete_section_restored_after_the_waterfall() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let mut complete = literal_section("whole", 10, "the whole prompt");
    complete.complete = Some(true);
    registry.register_section(complete).expect("register");
    registry
        .register_section(literal_section("extra", 20, "extra"))
        .expect("register");
    registry.on_assemble(Arc::new(|mut assembly, _context, next| {
        // The listener replaces the sections wholesale; the registry
        // still restores the complete section afterwards.
        assembly.sections.push(AssembledSection {
            name: "listener".to_string(),
            order: 0,
            text: String::new(),
            interpolate: None,
            complete: None,
            replacement: None,
            retire: None,
        });
        next(assembly)
    }));
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(assembly.sections.len(), 1);
    assert_eq!(assembly.sections[0].name, "whole");
    assert_eq!(assembly.sections[0].text, "the whole prompt");
}

#[test]
fn waterfall_listener_can_veto_the_chain() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    registry.on_assemble(Arc::new(|assembly, _context, _next| {
        // Dropping `next` vetoes the rest of the chain.
        Ok(PromptPresentation {
            sections: vec![AssembledSection {
                name: "veto".to_string(),
                order: 0,
                text: "kept".to_string(),
                interpolate: None,
                complete: None,
                replacement: None,
                retire: None,
            }],
            ..assembly
        })
    }));
    registry.on_assemble(Arc::new(|assembly, _context, next| {
        let mut payload = assembly;
        payload.sections.push(AssembledSection {
            name: "second".to_string(),
            order: 0,
            text: String::new(),
            interpolate: None,
            complete: None,
            replacement: None,
            retire: None,
        });
        next(payload)
    }));
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let names: Vec<&str> = assembly.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["veto"]);
}

#[test]
fn endpoints_resolve_text_variables_and_tools() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    registry
        .register_section(PromptSectionSpec {
            session_id: None,
            name: "endpoint".to_string(),
            order: 5.0,
            text: SectionText::Endpoint {
                text_provider: endpoint("tools", 4),
            },
            interpolate: None,
            complete: None,
            replacement: None,
            retirement: None,
            requires_tool: None,
        })
        .expect("register");
    registry
        .register_variable(
            "cwd",
            VariableSource::Endpoint {
                value_provider: endpoint("env", 2),
            },
        )
        .expect("register");
    registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 6),
    });
    let mut resolver = FakeResolver {
        texts: HashMap::from([(endpoint("tools", 4), "working at {{cwd}}".to_string())]),
        variables: HashMap::from([(endpoint("env", 2), Some("/w".to_string()))]),
        tools: HashMap::from([(
            endpoint("tools", 6),
            ToolProviderResult {
                schemas: vec![fr_wire::call_config::ToolSchema {
                    defer_loading: None,
                    name: "bash".to_string(),
                    description: "shell".to_string(),
                    parameters: serde_json::Map::new(),
                }],
                known_names: Some(vec!["bash".to_string(), "hidden".to_string()]),
                available_names: None,
            },
        )]),
    };
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(assembly.variables.get("cwd"), Some(&Some("/w".to_string())));
    assert_eq!(assembly.tools.len(), 1);
    assert_eq!(assembly.tools[0].name, "bash");
    let rendered = render_prompt(&assembly).expect("render");
    assert!(rendered.contains("working at /w"), "{rendered}");
}

#[test]
fn tool_provider_registration_is_idempotent() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let first = registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 10),
    });
    let second = registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 10),
    });
    assert_eq!(first, second, "the same endpoint reuses its token");
    let other = registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 11),
    });
    assert_ne!(first, other);
}

#[test]
fn configured_tool_order_applies_to_collected_schemas() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig {
        tool_order: Some(vec!["z".to_string(), "<unlisted-tools>".to_string()]),
        ..RegistryConfig::default()
    })
    .expect("config");
    let schema = |name: &str| fr_wire::call_config::ToolSchema {
        defer_loading: None,
        name: name.to_string(),
        description: String::new(),
        parameters: serde_json::Map::new(),
    };
    registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 6),
    });
    let mut resolver = FakeResolver {
        texts: HashMap::new(),
        variables: HashMap::new(),
        tools: HashMap::from([(
            endpoint("tools", 6),
            ToolProviderResult {
                schemas: vec![schema("a"), schema("z")],
                known_names: None,
                available_names: None,
            },
        )]),
    };
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let names: Vec<&str> = assembly.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["z", "a"], "rest entry inserts unlisted tools");
}

#[test]
fn invalid_tool_order_fails_construction() {
    let error = SystemPromptRegistry::new(&RegistryConfig {
        tool_order: Some(vec!["only".to_string()]),
        ..RegistryConfig::default()
    })
    .unwrap_err();
    assert_eq!(
        error.0,
        "toolOrder must contain the \"<unlisted-tools>\" rest entry (where unlisted tools are inserted)"
    );
}

#[test]
fn refresh_reruns_contexts_and_keeps_accepted_sections() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    registry
        .register_section(literal_section("stable", 10, "section text"))
        .expect("register");
    registry
        .register_context(PromptContextSpec {
            name: "volatile".to_string(),
            order: 100.0,
            text: SectionText::Endpoint {
                text_provider: endpoint("env", 2),
            },
            interpolate: None,
            required: None,
        })
        .expect("register");
    let mut resolver = FakeResolver {
        texts: HashMap::from([(endpoint("env", 2), "first".to_string())]),
        variables: HashMap::new(),
        tools: HashMap::new(),
    };
    let accepted = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(accepted.contexts[0].text, "first");
    resolver
        .texts
        .insert(endpoint("env", 2), "second".to_string());
    let refreshed = registry
        .refresh_context(&accepted, &WireAssembleContext::default(), &mut resolver)
        .expect("refresh");
    assert_eq!(refreshed.contexts[0].text, "second");
    assert_eq!(refreshed.sections, accepted.sections);
    assert_eq!(refreshed.tools, accepted.tools);
}

#[test]
fn refresh_restores_missing_required_contexts_in_order() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    registry
        .register_context(PromptContextSpec {
            name: "later".to_string(),
            order: 200.0,
            text: SectionText::Literal("later".to_string()),
            interpolate: None,
            required: Some(true),
        })
        .expect("register");
    registry
        .register_context(PromptContextSpec {
            name: "missing".to_string(),
            order: 150.0,
            text: SectionText::Literal("middle".to_string()),
            interpolate: None,
            required: Some(true),
        })
        .expect("register");
    // An accepted assembly that predates the "missing" registration.
    let accepted = PromptAssembly {
        sections: Vec::new(),
        contexts: vec![AssembledContext {
            name: "later".to_string(),
            text: "stale".to_string(),
            interpolate: None,
        }],
        tools: Vec::new(),
        variables: IndexMap::new(),
    };
    let mut resolver = blank_resolver();
    let refreshed = registry
        .refresh_context(&accepted, &WireAssembleContext::default(), &mut resolver)
        .expect("refresh");
    let names: Vec<(&str, &str)> = refreshed
        .contexts
        .iter()
        .map(|c| (c.name.as_str(), c.text.as_str()))
        .collect();
    assert_eq!(names, [("missing", "middle"), ("later", "later")]);
}

#[test]
fn refresh_keeps_waterfall_additions_without_providers() {
    let registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let accepted = PromptAssembly {
        sections: Vec::new(),
        contexts: vec![AssembledContext {
            name: "expert".to_string(),
            text: "from listener".to_string(),
            interpolate: None,
        }],
        tools: Vec::new(),
        variables: IndexMap::new(),
    };
    let mut resolver = blank_resolver();
    let refreshed = registry
        .refresh_context(&accepted, &WireAssembleContext::default(), &mut resolver)
        .expect("refresh");
    assert_eq!(refreshed.contexts, accepted.contexts);
}

#[test]
fn suppression_release_restores_optional_contexts() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    registry
        .register_context(PromptContextSpec {
            name: "optional".to_string(),
            order: 100.0,
            text: SectionText::Literal("cwd".to_string()),
            interpolate: None,
            required: None,
        })
        .expect("register");
    let token = registry.suppress_runtime_context();
    let mut resolver = blank_resolver();
    let suppressed = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(suppressed.contexts, Vec::new());
    registry.release_suppression(token);
    let restored = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(restored.contexts.len(), 1);
}

#[test]
fn variable_registration_validates_and_rejects_duplicates() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let error = registry
        .register_variable(
            "BadName",
            VariableSource::Literal {
                value: String::new(),
            },
        )
        .unwrap_err();
    assert_eq!(
        error.0,
        "invalid prompt variable name \"BadName\" (must match /^[a-z][a-z0-9_]*$/)"
    );
    registry
        .register_variable(
            "good",
            VariableSource::Literal {
                value: "v".to_string(),
            },
        )
        .expect("register");
    let error = registry
        .register_variable(
            "good",
            VariableSource::Literal {
                value: "w".to_string(),
            },
        )
        .unwrap_err();
    assert_eq!(
        error.0,
        "prompt variable \"good\" is already registered (for a per-agent override, register through that agent's `agent.ctx` instead)"
    );
}

#[test]
fn unregister_removes_contributions() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    registry
        .register_section(literal_section("gone", 10, "text"))
        .expect("register");
    registry.unregister_section("gone");
    // Unregistering an absent name stays a no-op.
    registry.unregister_section("gone");
    let mut resolver = blank_resolver();
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert!(!assembly.sections.iter().any(|s| s.name == "gone"));
}
/// Scenario: variable interpolation and tool-order reordering — one
/// assembly asserting both halves of the Then (variables take their
/// runtime values, and the tool sections re-order under the
/// configured `toolOrder` with the rest insertion).
#[test]
fn interpolation_and_tool_order_recompose_the_assembly() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig {
        tool_order: Some(vec!["z".to_string(), "<unlisted-tools>".to_string()]),
        ..RegistryConfig::default()
    })
    .expect("config");
    registry
        .register_section(literal_section("greet", 10, "working at {{cwd}}"))
        .expect("register");
    registry
        .register_variable(
            "cwd",
            VariableSource::Literal {
                value: "/w".to_string(),
            },
        )
        .expect("register");
    registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 6),
    });
    let schema = |name: &str| fr_wire::call_config::ToolSchema {
        defer_loading: None,
        name: name.to_string(),
        description: "tool".to_string(),
        parameters: serde_json::Map::new(),
    };
    let mut resolver = FakeResolver {
        texts: HashMap::new(),
        variables: HashMap::new(),
        tools: HashMap::from([(
            endpoint("tools", 6),
            ToolProviderResult {
                // Delivered out of order; the configured order with
                // the rest marker must recompose them.
                schemas: vec![schema("a"), schema("z")],
                known_names: Some(vec!["a".to_string(), "z".to_string()]),
                available_names: None,
            },
        )]),
    };
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(assembly.variables.get("cwd"), Some(&Some("/w".to_string())));
    let names: Vec<&str> = assembly.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["z", "a"]);
    let rendered = render_prompt(&assembly).expect("render");
    assert!(rendered.contains("working at /w"), "{rendered}");
}

/// Scenario: equal-order name sorting and unlisted tools — equal-order
/// sections fall back to code-unit name order while unlisted tools
/// insert lexicographically at the rest marker.
#[test]
fn equal_orders_and_unlisted_tools_sort_deterministically() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig {
        tool_order: Some(vec!["m".to_string(), "<unlisted-tools>".to_string()]),
        ..RegistryConfig::default()
    })
    .expect("config");
    registry
        .register_section(literal_section("b-second", 10, "b text"))
        .expect("register");
    registry
        .register_section(literal_section("a-first", 10, "a text"))
        .expect("register");
    registry.register_tools(ToolProviderRegistration {
        provider: endpoint("tools", 6),
    });
    let schema = |name: &str| fr_wire::call_config::ToolSchema {
        defer_loading: None,
        name: name.to_string(),
        description: "tool".to_string(),
        parameters: serde_json::Map::new(),
    };
    let mut resolver = FakeResolver {
        texts: HashMap::new(),
        variables: HashMap::new(),
        tools: HashMap::from([(
            endpoint("tools", 6),
            ToolProviderResult {
                schemas: vec![schema("x"), schema("m"), schema("b")],
                known_names: Some(vec!["x".to_string(), "m".to_string(), "b".to_string()]),
                available_names: None,
            },
        )]),
    };
    let assembly = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    let pair: Vec<&str> = assembly
        .sections
        .iter()
        .map(|s| s.name.as_str())
        .filter(|name| *name != "harness:identity")
        .filter(|name| !name.starts_with("deployment:"))
        .collect();
    assert_eq!(pair, ["a-first", "b-second"]);
    let tools: Vec<&str> = assembly.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tools, ["m", "b", "x"]);
}

/// Scenario: complete section is unique — two effective complete
/// sections fail, one survives the waterfall as the sole section, and
/// a refresh reruns only the context providers.
#[test]
fn complete_conflict_and_refresh_context_only() {
    let mut registry = SystemPromptRegistry::new(&RegistryConfig::default()).expect("config");
    let mut first = literal_section("first", 10, "the whole prompt");
    first.complete = Some(true);
    let mut second = literal_section("second", 20, "another whole");
    second.complete = Some(true);
    registry.register_section(first).expect("register");
    registry.register_section(second).expect("register");
    let mut resolver = blank_resolver();
    let conflict = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect_err("two complete sections refuse");
    assert!(conflict.0.contains("complete"), "{}", conflict.0);
    registry.unregister_section("second");
    registry
        .register_context(PromptContextSpec {
            name: "volatile".to_string(),
            order: 100.0,
            text: SectionText::Endpoint {
                text_provider: endpoint("env", 2),
            },
            interpolate: None,
            required: None,
        })
        .expect("register");
    registry.on_assemble(Arc::new(|mut assembly, _context, next| {
        assembly.sections.push(AssembledSection {
            name: "listener".to_string(),
            order: 0,
            text: String::new(),
            interpolate: None,
            complete: None,
            replacement: None,
            retire: None,
        });
        next(assembly)
    }));
    let mut resolver = FakeResolver {
        texts: HashMap::from([(endpoint("env", 2), "first".to_string())]),
        variables: HashMap::new(),
        tools: HashMap::new(),
    };
    let accepted = registry
        .assemble(&WireAssembleContext::default(), &mut resolver)
        .expect("assemble");
    assert_eq!(accepted.sections.len(), 1);
    assert_eq!(accepted.sections[0].name, "first");
    resolver
        .texts
        .insert(endpoint("env", 2), "second".to_string());
    let refreshed = registry
        .refresh_context(&accepted, &WireAssembleContext::default(), &mut resolver)
        .expect("refresh");
    assert_eq!(refreshed.contexts[0].text, "second");
    assert_eq!(refreshed.sections, accepted.sections);
}

#[test]
fn get_section_order_service_reads_generated_placement_and_rejects_unknown_names() {
    assert_eq!(
        crate::section_order::METHOD_GET_SECTION_ORDER,
        fr_wire::services::system_prompt::METHOD_GET_SECTION_ORDER
    );
    let reply = crate::section_order::get_section_order(br#"{"name":"TOOL_PTY_PANEL"}"#)
        .expect("known placement");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("reply");
    assert_eq!(parsed["order"], serde_json::json!(1710));
    let failure = crate::section_order::get_section_order(br#"{"name":"NOT_A_PLACEMENT"}"#)
        .expect_err("unknown placement");
    assert!(failure.0.contains("unknown prompt section placement"));
}
