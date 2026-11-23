// Rust guideline compliant 2026-11-23
//! The three-priority resource resolution (appendix v3 §7, dsh
//! `packages/api/gateway/src/access.ts`).
//!
//! Pure shape logic shared by the gateway (which resolves a call's resources)
//! and the access mechanism (which judges them): no state, no registry. The
//! tiers merge per kind, a later tier replacing an earlier one for the same kind
//! while the kind keeps its first-seen position; without any contribution the
//! `global` element alone; any malformed contribution makes the whole resolution
//! invalid, which the caller refuses with `resource-invalid` before asking a
//! policy.

use serde_json::Value;

use super::Resource;

/// One kind's resource-id contribution, as one tier read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceSource {
    /// The ids this kind contributed (a reader may name several).
    Ids(Vec<String>),
    /// A malformed value: a thrown reader, an empty reader list, a non-string
    /// id, or an array where a single default id belongs.
    Invalid,
}

/// The resolution outcome the gateway hands to `decide`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceResolution {
    /// The touched resources (never empty; `global` alone when none).
    Resolved(Vec<Resource>),
    /// The resources are invalid; the gateway refuses with `resource-invalid`
    /// without asking any policy.
    Invalid,
}

impl ResourceResolution {
    /// The resolved list, or `None` when invalid.
    #[must_use]
    pub fn as_resolved(&self) -> Option<&[Resource]> {
        match self {
            Self::Resolved(resources) => Some(resources),
            Self::Invalid => None,
        }
    }
}

/// Merges the three tiers per kind: a later tier replaces an earlier tier's
/// contribution for the same kind while the kind keeps its first-seen
/// position (the dsh `sources.set(...)` map semantics).
#[must_use]
fn merge_tiers(
    defaults: &[(String, ResourceSource)],
    lookups: &[(String, ResourceSource)],
    readers: &[(String, ResourceSource)],
) -> Vec<(String, ResourceSource)> {
    let mut merged: Vec<(String, ResourceSource)> = Vec::new();
    for tier in [defaults, lookups, readers] {
        for (kind, source) in tier {
            match merged.iter_mut().find(|(seen, _)| seen == kind) {
                Some(slot) => slot.1 = source.clone(),
                None => merged.push((kind.clone(), source.clone())),
            }
        }
    }
    merged
}

/// Folds one merged tier list into a resolution.
#[must_use]
fn fold(merged: &[(String, ResourceSource)]) -> ResourceResolution {
    let mut resources: Vec<Resource> = Vec::new();
    for (kind, source) in merged {
        let ResourceSource::Ids(ids) = source else {
            return ResourceResolution::Invalid;
        };
        for id in ids {
            if id.is_empty() {
                return ResourceResolution::Invalid;
            }
            resources.push(Resource::scoped(kind, id));
        }
    }
    if resources.is_empty() {
        ResourceResolution::Resolved(vec![Resource::global()])
    } else {
        ResourceResolution::Resolved(resources)
    }
}

/// Resolves one call's resources from its three tiers (the gateway's
/// `callResources` face). Without any contribution the resources are the
/// `global` element alone.
#[must_use]
pub fn resolve_call_resources(
    defaults: &[(String, ResourceSource)],
    lookups: &[(String, ResourceSource)],
    readers: &[(String, ResourceSource)],
) -> ResourceResolution {
    fold(&merge_tiers(defaults, lookups, readers))
}

/// Resolves the resources one forwarded event notification touches.
///
/// The gateway's `eventResources` face: an event carries every resource it
/// declares, so without readers it is `global` alone, but a declared reader that
/// answers nothing makes the notification invalid instead of global, because an
/// event cannot silently widen its audience.
#[must_use]
pub fn resolve_event_resources(readers: &[(String, ResourceSource)]) -> ResourceResolution {
    if readers.is_empty() {
        return ResourceResolution::Resolved(vec![Resource::global()]);
    }
    let mut resources: Vec<Resource> = Vec::new();
    for (kind, source) in readers {
        let ResourceSource::Ids(ids) = source else {
            return ResourceResolution::Invalid;
        };
        if ids.is_empty() {
            return ResourceResolution::Invalid;
        }
        for id in ids {
            if id.is_empty() {
                return ResourceResolution::Invalid;
            }
            resources.push(Resource::scoped(kind, id));
        }
    }
    ResourceResolution::Resolved(resources)
}

/// Reads one default-field id from the named arguments.
///
/// The dsh `defaultFieldId`: a top-level argument when the descriptor declares
/// that wire field, else that field of the first object argument. An absent
/// field yields `Ids([])`; an array yields `Invalid` (only a reader may name
/// several ids).
#[must_use]
pub fn default_field_source(
    args: &Value,
    declared_wires: &[String],
    field: &str,
) -> ResourceSource {
    let id = if declared_wires.iter().any(|wire| wire == field) {
        args.get(field).cloned()
    } else {
        args.as_object().and_then(|map| {
            map.values()
                .find(|value| value.is_object())
                .and_then(|value| value.get(field).cloned())
        })
    };
    match id {
        None | Some(Value::Null) => ResourceSource::Ids(Vec::new()),
        Some(Value::String(text)) if !text.is_empty() => ResourceSource::Ids(vec![text]),
        Some(_) => ResourceSource::Invalid,
    }
}

/// The resolved resources as the wire carries them (`{kind, id?}` objects).
#[must_use]
pub fn resources_to_wire(resources: &[Resource]) -> Value {
    serde_json::to_value(resources).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::{
        ResourceSource, default_field_source, resolve_call_resources, resolve_event_resources,
    };
    use crate::access::Resource;
    use serde_json::json;

    fn ids(kind: &str, values: &[&str]) -> (String, ResourceSource) {
        (
            kind.to_owned(),
            ResourceSource::Ids(values.iter().map(|s| (*s).to_owned()).collect()),
        )
    }

    #[test]
    fn priorities_run_reader_over_lookup_over_default() {
        let defaults = vec![ids("session", &["from-default"])];
        let lookups = vec![ids("session", &["from-lookup"])];
        let readers = vec![ids("session", &["from-reader"])];
        assert_eq!(
            resolve_call_resources(&defaults, &lookups, &readers),
            super::ResourceResolution::Resolved(vec![Resource::scoped("session", "from-reader")])
        );
        assert_eq!(
            resolve_call_resources(&defaults, &lookups, &[]),
            super::ResourceResolution::Resolved(vec![Resource::scoped("session", "from-lookup")])
        );
        assert_eq!(
            resolve_call_resources(&defaults, &[], &[]),
            super::ResourceResolution::Resolved(vec![Resource::scoped("session", "from-default")])
        );
    }

    #[test]
    fn no_sources_yield_the_global_element_alone() {
        assert!(matches!(
            resolve_call_resources(&[], &[], &[]),
            super::ResourceResolution::Resolved(ref resources) if resources == &[Resource::global()]
        ));
        assert!(matches!(
            resolve_event_resources(&[]),
            super::ResourceResolution::Resolved(ref resources) if resources == &[Resource::global()]
        ));
    }

    #[test]
    fn invalid_sources_make_the_whole_resolution_invalid() {
        assert_eq!(
            resolve_event_resources(&[("session".to_owned(), ResourceSource::Ids(Vec::new()))]),
            super::ResourceResolution::Invalid
        );
        assert_eq!(
            resolve_call_resources(&[], &[], &[ids("session", &[""])]),
            super::ResourceResolution::Invalid
        );
        assert_eq!(
            resolve_call_resources(&[("x".to_owned(), ResourceSource::Invalid)], &[], &[]),
            super::ResourceResolution::Invalid
        );
    }

    #[test]
    fn kinds_keep_their_first_seen_position_across_tiers() {
        let defaults = vec![ids("a", &["d-a"])];
        let lookups = vec![ids("b", &["l-b"])];
        let readers = vec![ids("a", &["r-a"])];
        assert_eq!(
            resolve_call_resources(&defaults, &lookups, &readers),
            super::ResourceResolution::Resolved(vec![
                Resource::scoped("a", "r-a"),
                Resource::scoped("b", "l-b"),
            ])
        );
    }

    #[test]
    fn default_field_reads_top_level_then_first_object() {
        let declared = vec!["sessionId".to_owned()];
        assert_eq!(
            default_field_source(&json!({"sessionId": "s1"}), &declared, "sessionId"),
            ResourceSource::Ids(vec!["s1".to_owned()])
        );
        assert_eq!(
            default_field_source(
                &json!({"args": {"sessionId": "s2"}}),
                &["args".to_owned()],
                "sessionId"
            ),
            ResourceSource::Ids(vec!["s2".to_owned()])
        );
        assert_eq!(
            default_field_source(&json!({"sessionId": ["s1", "s2"]}), &declared, "sessionId"),
            ResourceSource::Invalid
        );
        assert_eq!(
            default_field_source(&json!({}), &declared, "sessionId"),
            ResourceSource::Ids(Vec::new())
        );
    }
}
