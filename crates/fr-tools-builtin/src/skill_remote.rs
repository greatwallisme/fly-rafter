// Rust guideline compliant 2026-12-30
//! The remote skill provider adapter (the dsh `ctx.skills.registerProvider`
//! closures across the plugin boundary): provider callbacks over the copied
//! host link, the candidate/definition wire mapping, and the registration
//! and unregistration serve arms.

use serde_json::{Value, json};

use crate::skill_runtime::{
    SkillCandidate, SkillDefinition, SkillInvocationPolicy, SkillLocator, SkillLookupOptions,
    SkillProvider, SkillProviderOutput, SkillRegistry, SkillResourceBase,
};

/// Calls one remote skill provider endpoint (the dsh provider `list`/`get`
/// closures across the plugin boundary).
pub trait ProviderCall: Send + Sync {
    /// Performs one synchronous cross-plugin call.
    ///
    /// # Errors
    ///
    /// The transport refusal text.
    fn call(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String>;
}

/// A remote skill provider over one registered endpoint pair.
struct RemoteSkillProvider {
    name: String,
    list: (String, u32),
    get: (String, u32),
    call: std::sync::Arc<dyn ProviderCall>,
}

impl std::fmt::Debug for RemoteSkillProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteSkillProvider")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Reads one `SkillInvocationPolicy` from its camelCase wire object.
fn invocation_from_value(value: Option<&Value>) -> SkillInvocationPolicy {
    let field = |key: &str| {
        value
            .and_then(|object| object.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    };
    SkillInvocationPolicy {
        model_invocable: field("modelInvocable"),
        user_invocable: field("userInvocable"),
    }
}

/// Maps one wire candidate object into the registry vocabulary.
fn candidate_from_wire(value: &Value, provider: &str) -> Result<SkillCandidate, String> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("skill provider \"{provider}\" candidate requires name"))?;
    let description = value
        .get("description")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("skill provider \"{provider}\" candidate requires description"))?;
    Ok(SkillCandidate {
        path: value.get("path").and_then(Value::as_str).map(str::to_owned),
        name: name.to_owned(),
        description: description.to_owned(),
        when_to_use: value
            .get("whenToUse")
            .and_then(Value::as_str)
            .map(str::to_owned),
        invocation: invocation_from_value(value.get("invocation")),
        source: value
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("bundled")
            .to_owned(),
        provider: value
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(provider)
            .to_owned(),
        resource_base: value.get("resourceBase").and_then(resource_base_from_value),
        rank: value.get("rank").and_then(Value::as_i64).unwrap_or(600),
        locator: SkillLocator::Remote {
            name: name.to_owned(),
        },
        metadata: value.get("metadata").cloned(),
    })
}

impl SkillProvider for RemoteSkillProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn list(&self, options: &SkillLookupOptions) -> Result<SkillProviderOutput, String> {
        let payload = serde_json::to_vec(&json!({ "cwd": options.cwd }))
            .map_err(|error| format!("skill provider list encode failed: {error}"))?;
        let reply = self.call.call(&self.list.0, self.list.1, &payload)?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("skill provider list decode failed: {error}"))?;
        let candidates = document
            .get("candidates")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                format!(
                    "skill provider \"{}\" list reply requires candidates",
                    self.name
                )
            })?;
        let mut parsed = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            parsed.push(candidate_from_wire(candidate, &self.name)?);
        }
        let complete = document
            .get("complete")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if complete {
            Ok(SkillProviderOutput::Complete(parsed))
        } else {
            Ok(SkillProviderOutput::Observation {
                candidates: parsed,
                complete: false,
            })
        }
    }

    fn get(
        &self,
        candidate: &SkillCandidate,
        options: &SkillLookupOptions,
    ) -> Result<Option<SkillDefinition>, String> {
        let payload = serde_json::to_vec(&json!({ "name": candidate.name, "cwd": options.cwd }))
            .map_err(|error| format!("skill provider get encode failed: {error}"))?;
        let reply = self.call.call(&self.get.0, self.get.1, &payload)?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("skill provider get decode failed: {error}"))?;
        let Some(skill) = document.get("skill").filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        let name = skill
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&candidate.name)
            .to_owned();
        let description = skill
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or(&candidate.description)
            .to_owned();
        let content = skill
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("skill provider \"{}\" skill requires content", self.name))?
            .to_owned();
        Ok(Some(SkillDefinition {
            path: skill.get("path").and_then(Value::as_str).map(str::to_owned),
            name,
            description,
            when_to_use: skill
                .get("whenToUse")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| candidate.when_to_use.clone()),
            invocation: skill
                .get("invocation")
                .map_or(candidate.invocation, |value| {
                    invocation_from_value(Some(value))
                }),
            source: skill
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or(&candidate.source)
                .to_owned(),
            provider: skill
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or(&self.name)
                .to_owned(),
            resource_base: skill
                .get("resourceBase")
                .and_then(resource_base_from_value)
                .or_else(|| candidate.resource_base.clone()),
            content,
            metadata: skill
                .get("metadata")
                .cloned()
                .or_else(|| candidate.metadata.clone()),
        }))
    }
}

/// Reads one endpoint pair from a provider registration payload.
fn endpoint_pair(value: Option<&Value>, field: &str) -> Result<(String, u32), String> {
    let object = value.ok_or_else(|| format!("skill provider registration requires {field}"))?;
    let service = object
        .get("service")
        .and_then(Value::as_str)
        .filter(|service| !service.is_empty())
        .ok_or_else(|| format!("skill provider {field}.service requires a non-empty string"))?;
    let method = object
        .get("method")
        .and_then(Value::as_u64)
        .and_then(|method| u32::try_from(method).ok())
        .ok_or_else(|| format!("skill provider {field}.method requires a u32"))?;
    Ok((service.to_owned(), method))
}

/// Encodes one resource base onto the wire shape (the dsh spread: the
/// camelCase wire keys, protocol exemption).
#[must_use]
pub fn resource_base_value(base: &SkillResourceBase) -> Value {
    match base {
        SkillResourceBase::Directory { path } => json!({
            "kind": "directory",
            "path": path,
        }),
        SkillResourceBase::Url { url } => json!({
            "kind": "url",
            "url": url,
        }),
        SkillResourceBase::Opaque { description } => json!({
            "kind": "opaque",
            "description": description,
        }),
    }
}

/// Decodes one wire resource base (the schema oneOf).
#[must_use]
pub fn resource_base_from_value(value: &Value) -> Option<SkillResourceBase> {
    match value.get("kind").and_then(Value::as_str)? {
        "directory" => Some(SkillResourceBase::Directory {
            path: value.get("path").and_then(Value::as_str)?.to_owned(),
        }),
        "url" => Some(SkillResourceBase::Url {
            url: value.get("url").and_then(Value::as_str)?.to_owned(),
        }),
        "opaque" => Some(SkillResourceBase::Opaque {
            description: value.get("description").and_then(Value::as_str)?.to_owned(),
        }),
        _ => None,
    }
}

/// Registers one remote provider from the `register-provider` payload.
///
/// # Errors
///
/// The payload, duplicate-name, or seam refusal text.
pub fn register_provider(
    registry: &SkillRegistry,
    payload: &[u8],
    remote: Option<&std::sync::Arc<dyn ProviderCall>>,
) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("skills payload must be JSON: {error}"))?;
    let name = request
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "skills provider registration requires name".to_owned())?
        .to_owned();
    let list = endpoint_pair(request.get("list"), "list")?;
    let get = endpoint_pair(request.get("get"), "get")?;
    let remote = remote
        .ok_or_else(|| "skills provider registration requires a remote provider seam".to_owned())?;
    let provider = RemoteSkillProvider {
        name: name.clone(),
        list,
        get,
        call: std::sync::Arc::clone(remote),
    };
    let _disposer = registry
        .register_provider(|_control| Ok(Box::new(provider)))
        .map_err(|error| format!("skills provider registration failed: {error}"))?;
    serde_json::to_vec(&json!({ "token": name }))
        .map_err(|error| format!("skills reply encode failed: {error}"))
}

/// Unregisters one remote provider by token.
///
/// # Errors
///
/// The payload refusal text.
pub fn unregister_provider(registry: &SkillRegistry, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("skills payload must be JSON: {error}"))?;
    let token = request
        .get("token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| "skills provider unregistration requires token".to_owned())?;
    let removed = registry.unregister_provider(token);
    serde_json::to_vec(&json!({ "removed": removed }))
        .map_err(|error| format!("skills reply encode failed: {error}"))
}
