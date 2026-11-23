// Rust guideline compliant 2026-11-23
//! The typert-equivalent schema gate (appendix v3 §6.2): wire descriptors
//! validated through `fr-schema`, the workspace's single validation engine
//! (PRD CONFIG-3).
//!
//! A descriptor names one endpoint's `{namespace, method, mode, parameters}`;
//! each parameter's `schema` is a JSON shape that converts totally into a
//! [`fr_schema::Schema`] (nine kinds; an unknown `kind` is a construction
//! error). `exact named args` strips fields the descriptor does not declare
//! (the dsh `express` semantics) and validates every declared field; a failure
//! is `gateway/input-invalid` carrying the first violating field path.

use std::collections::BTreeMap;

use fr_schema::schema::{Properties, Property, Schema};
use serde::Deserialize;
use serde_json::{Map, Value};

/// The `gateway/input-invalid` failure code.
pub const CODE_INPUT_INVALID: &str = "gateway/input-invalid";
/// The `gateway/arguments-invalid` failure code.
pub const CODE_ARGUMENTS_INVALID: &str = "gateway/arguments-invalid";

/// One endpoint's invocation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// A unary call.
    Unary,
    /// A stream call.
    Stream,
}

/// One wire-schema shape (the descriptor's JSON form).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WireSchema {
    /// A UTF-8 string.
    String {
        /// Optional allowed values.
        #[serde(default)]
        candidates: Vec<String>,
    },
    /// A JSON integer.
    Integer {
        /// Optional inclusive lower bound.
        #[serde(default)]
        min: Option<i64>,
        /// Optional inclusive upper bound.
        #[serde(default)]
        max: Option<i64>,
    },
    /// A JSON number.
    Number {
        /// Optional inclusive lower bound.
        #[serde(default)]
        min: Option<f64>,
        /// Optional inclusive upper bound.
        #[serde(default)]
        max: Option<f64>,
    },
    /// A boolean.
    Boolean,
    /// An object with declared properties.
    Object {
        /// The declared keys.
        #[serde(default)]
        properties: Vec<WireProperty>,
        /// Whether undeclared keys are allowed (defaults to closed).
        #[serde(default)]
        additional_properties: bool,
    },
    /// An array of one element schema.
    Array {
        /// The element schema.
        items: Box<Self>,
    },
    /// A string-keyed map of one value schema.
    Dict {
        /// The value schema.
        values: Box<Self>,
    },
    /// One of several alternatives.
    Union {
        /// The alternatives.
        alternatives: Vec<Self>,
    },
    /// Any JSON value.
    Any,
}

/// One declared object key in a wire schema.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WireProperty {
    /// The key.
    pub name: String,
    /// Whether the key must be present.
    #[serde(default)]
    pub required: bool,
    /// The value schema.
    pub schema: WireSchema,
}

impl WireSchema {
    /// Converts one wire schema into the workspace validation schema.
    ///
    /// # Errors
    ///
    /// A declaration that `fr-schema` rejects (duplicate object keys) fails;
    /// every wire kind has a total conversion, so nothing else can.
    pub fn to_schema(&self) -> Result<Schema, String> {
        match self {
            Self::String { candidates } => Ok(Schema::String {
                candidates: candidates.clone(),
                default: None,
                description: None,
            }),
            Self::Integer { min, max } => Ok(Schema::Integer {
                min: *min,
                max: *max,
                default: None,
                description: None,
            }),
            Self::Number { min, max } => Ok(Schema::Number {
                min: *min,
                max: *max,
                default: None,
                description: None,
            }),
            Self::Boolean => Ok(Schema::Boolean {
                default: None,
                description: None,
            }),
            Self::Object {
                properties,
                additional_properties,
            } => {
                let props = properties
                    .iter()
                    .map(|property| {
                        property.schema.to_schema().map(|schema| Property {
                            name: property.name.clone(),
                            required: property.required,
                            schema,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let properties = Properties::try_from(props).map_err(|error| error.message)?;
                Ok(Schema::Object {
                    properties,
                    additional_properties: *additional_properties,
                    description: None,
                })
            }
            Self::Array { items } => Ok(Schema::Array {
                items: Box::new(items.to_schema()?),
                default: None,
                description: None,
            }),
            Self::Dict { values } => Ok(Schema::Dict {
                values: Box::new(values.to_schema()?),
                description: None,
            }),
            Self::Union { alternatives } => Ok(Schema::Union {
                alternatives: alternatives
                    .iter()
                    .map(Self::to_schema)
                    .collect::<Result<Vec<_>, String>>()?,
                default: None,
                description: None,
            }),
            Self::Any => Ok(Schema::Any { description: None }),
        }
    }
}

/// One parameter descriptor.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WireParameter {
    /// The wire field name.
    pub wire: String,
    /// Whether the field must be present.
    #[serde(default)]
    pub required: bool,
    /// The value schema.
    pub schema: WireSchema,
}

/// One endpoint descriptor.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EndpointDescriptor {
    /// The Remote namespace.
    pub namespace: String,
    /// The exported method name.
    pub method: String,
    /// The invocation mode.
    #[serde(default = "default_mode")]
    pub mode: Mode,
    /// The declared parameters.
    #[serde(default)]
    pub parameters: Vec<WireParameter>,
    /// The optional resource reader (`{service, method}`) for access resolution.
    #[serde(default)]
    pub resources: Option<crate::resource_reader::ReaderRef>,
    /// Whether the method accepts a trailing cancellation signal.
    #[serde(default)]
    pub cancellation: bool,
}

const fn default_mode() -> Mode {
    Mode::Unary
}

/// The canonical `<namespace>/<method>` action.
#[must_use]
pub fn endpoint_action(descriptor: &EndpointDescriptor) -> String {
    format!("{}/{}", descriptor.namespace, descriptor.method)
}

/// The validated, stripped named arguments one dispatch receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedArguments {
    /// The stripped argument object (only declared fields).
    pub args: Map<String, Value>,
}

/// The schema-gate failure (`gateway/input-invalid` or `gateway/arguments-invalid`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateFailure {
    /// The failure code.
    pub code: String,
    /// The offending field (empty when the whole args object is malformed).
    pub field: String,
    /// The correction-oriented message.
    pub message: String,
}

/// Applies the exact-named-args gate to one call.
///
/// `args` must be a JSON object; every field the descriptor does not declare is
/// stripped, every declared field is validated, and required fields must be
/// present.
///
/// # Errors
///
/// A non-object `args` is `gateway/arguments-invalid`; a missing required field
/// or a failed type check is `gateway/input-invalid` naming the first field.
pub fn validate_arguments(
    descriptor: &EndpointDescriptor,
    args: &Value,
) -> Result<ValidatedArguments, GateFailure> {
    let Some(map) = args.as_object() else {
        return Err(GateFailure {
            code: CODE_ARGUMENTS_INVALID.to_owned(),
            field: String::new(),
            message: "args must be a plain object".to_owned(),
        });
    };
    let declared: BTreeMap<&str, &WireParameter> = descriptor
        .parameters
        .iter()
        .map(|parameter| (parameter.wire.as_str(), parameter))
        .collect();
    let mut stripped = Map::new();
    for (wire, value) in map {
        if let Some(parameter) = declared.get(wire.as_str()) {
            stripped.insert(wire.clone(), value.clone());
            let schema = parameter
                .schema
                .to_schema()
                .map_err(|message| GateFailure {
                    code: CODE_INPUT_INVALID.to_owned(),
                    field: wire.clone(),
                    message,
                })?;
            let violations = fr_schema::validate(&schema, value);
            if let Some(violation) = violations.first() {
                return Err(GateFailure {
                    code: CODE_INPUT_INVALID.to_owned(),
                    field: wire.clone(),
                    message: format!("{}: {}", violation.path, violation.message),
                });
            }
        }
    }
    // Required fields must be present.
    for parameter in &descriptor.parameters {
        if parameter.required && !stripped.contains_key(&parameter.wire) {
            return Err(GateFailure {
                code: CODE_INPUT_INVALID.to_owned(),
                field: parameter.wire.clone(),
                message: format!("missing required key `{}`", parameter.wire),
            });
        }
    }
    Ok(ValidatedArguments { args: stripped })
}

#[cfg(test)]
mod tests {
    use super::{
        EndpointDescriptor, Mode, WireProperty, WireSchema, endpoint_action, validate_arguments,
    };
    use serde_json::{Value, json};

    fn stream_id_descriptor() -> EndpointDescriptor {
        EndpointDescriptor {
            namespace: "session".to_owned(),
            method: "follow".to_owned(),
            mode: Mode::Stream,
            parameters: vec![super::WireParameter {
                wire: "streamId".to_owned(),
                required: true,
                schema: WireSchema::String {
                    candidates: Vec::new(),
                },
            }],
            resources: None,
            cancellation: true,
        }
    }

    #[test]
    fn undeclared_fields_are_stripped() {
        let descriptor = stream_id_descriptor();
        let validated =
            validate_arguments(&descriptor, &json!({"streamId": "s1", "extra": 1})).expect("valid");
        assert_eq!(
            validated.args,
            json!({"streamId": "s1"}).as_object().cloned().unwrap()
        );
    }

    #[test]
    fn missing_and_mistyped_arguments_name_the_field() {
        let descriptor = stream_id_descriptor();
        let missing = validate_arguments(&descriptor, &json!({})).expect_err("missing");
        assert_eq!(missing.code, "gateway/input-invalid");
        assert_eq!(missing.field, "streamId");
        let mistyped = validate_arguments(&descriptor, &json!({"streamId": 1})).expect_err("type");
        assert_eq!(mistyped.code, "gateway/input-invalid");
        assert_eq!(mistyped.field, "streamId");
    }

    #[test]
    fn non_object_arguments_are_arguments_invalid() {
        let descriptor = stream_id_descriptor();
        let failure = validate_arguments(&descriptor, &json!([1, 2])).expect_err("non-object");
        assert_eq!(failure.code, "gateway/arguments-invalid");
    }

    /// Runs one (schema, value, expected) table through the conversion and the
    /// workspace validator.
    fn check_cases(cases: Vec<(WireSchema, Value, bool)>) {
        for (schema, value, expected) in cases {
            let schema = schema.to_schema().expect("converts");
            let valid = fr_schema::validate(&schema, &value).is_empty();
            assert_eq!(valid, expected, "{schema:?} vs {value}");
        }
    }

    #[test]
    fn every_wire_kind_converts_and_validates() {
        check_cases(vec![
            (
                WireSchema::String {
                    candidates: Vec::new(),
                },
                json!("x"),
                true,
            ),
            (
                WireSchema::String {
                    candidates: vec!["a".to_owned()],
                },
                json!("b"),
                false,
            ),
            (
                WireSchema::Integer {
                    min: Some(0),
                    max: Some(9),
                },
                json!(10),
                false,
            ),
            (
                WireSchema::Integer {
                    min: Some(0),
                    max: Some(9),
                },
                json!(5),
                true,
            ),
            (
                WireSchema::Integer {
                    min: Some(0),
                    max: None,
                },
                json!(1.5),
                false,
            ),
            (
                WireSchema::Number {
                    min: None,
                    max: None,
                },
                json!(1.5),
                true,
            ),
            (WireSchema::Boolean, json!(true), true),
            (WireSchema::Boolean, json!("true"), false),
        ]);
    }

    #[test]
    fn composite_wire_kinds_convert_and_validate() {
        check_cases(vec![
            (
                WireSchema::Object {
                    properties: vec![WireProperty {
                        name: "a".to_owned(),
                        required: true,
                        schema: WireSchema::Boolean,
                    }],
                    additional_properties: false,
                },
                json!({"a": true}),
                true,
            ),
            (
                WireSchema::Object {
                    properties: vec![],
                    additional_properties: false,
                },
                json!({"a": true}),
                false,
            ),
            (
                WireSchema::Array {
                    items: Box::new(WireSchema::Integer {
                        min: None,
                        max: None,
                    }),
                },
                json!([1, 2]),
                true,
            ),
            (
                WireSchema::Array {
                    items: Box::new(WireSchema::Integer {
                        min: None,
                        max: None,
                    }),
                },
                json!([1, "x"]),
                false,
            ),
            (
                WireSchema::Dict {
                    values: Box::new(WireSchema::Boolean),
                },
                json!({"a": true}),
                true,
            ),
            (
                WireSchema::Union {
                    alternatives: vec![
                        WireSchema::Boolean,
                        WireSchema::String {
                            candidates: Vec::new(),
                        },
                    ],
                },
                json!("x"),
                true,
            ),
            (WireSchema::Any, json!([1, {"a": 2}]), true),
        ]);
    }

    #[test]
    fn an_unknown_wire_kind_is_a_construction_error() {
        // A `{"kind":"date"}` schema does not map onto the WireSchema enum.
        serde_json::from_value::<WireSchema>(json!({"kind":"date"}))
            .expect_err("unknown kind is a construction error");
    }

    #[test]
    fn the_action_is_namespace_slash_method() {
        assert_eq!(endpoint_action(&stream_id_descriptor()), "session/follow");
    }
}
