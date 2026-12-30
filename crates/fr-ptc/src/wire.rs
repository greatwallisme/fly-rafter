// Rust guideline compliant 2026-11-07
//! The flat pre-order token transport (dsh `json-wire.ts` 1:1).
//!
//! One lossless-JSON value crosses the control channel as a flat token
//! array whose own nesting is bounded, so JSON serialization never
//! recurses through the value's application depth. This module is the
//! host-side mirror of the embedded child asset (`js/json-wire.js`):
//! [`encode_wire`] flattens a host binding's reply, [`decode_wire`]
//! rebuilds a program-supplied call argument or completion value, and
//! both apply the dsh validation rules exactly (finite non-negative-zero
//! numbers, exact container markers, dense unique keys, remaining-token
//! bounds, at-most-one root).
//!
//! On the host the candidate values are already parsed
//! `serde_json::Value`s (plain data by construction), so the dsh
//! snapshot's prototype and cycle rules collapse to the number rules:
//! JSON text cannot carry cycles, prototypes, or `undefined`, and
//! `serde_json` rejects non-finite literals at parse time.

use std::collections::HashMap;

use serde_json::{Value, json};

/// The safe-integer ceiling (the dsh `Number.isSafeInteger` bound).
const SAFE_INTEGER_MAX: f64 = 9_007_199_254_740_991.0;

/// Whether one number is the lossy negative zero (dsh
/// `Object.is(candidate, -0)`): `JSON.stringify(-0)` is `"0"`, so a
/// negative zero would not survive the JSON leg of the channel.
#[must_use]
pub fn is_negative_zero(value: f64) -> bool {
    value == 0.0 && value.is_sign_negative()
}

/// Whether one parsed value is lossless-JSON transportable.
///
/// This is the dsh `snapshotPtcJsonValue` accept set on already-plain
/// data: every floating-point number finite — `serde_json` guarantees —
/// and not negative zero.
#[must_use]
pub fn is_lossless_json(value: &Value) -> bool {
    match value {
        Value::Number(number) => number
            .as_f64()
            .is_some_and(|candidate| !is_negative_zero(candidate)),
        Value::Array(items) => items.iter().all(is_lossless_json),
        Value::Object(entries) => entries.values().all(is_lossless_json),
        Value::Null | Value::Bool(_) | Value::String(_) => true,
    }
}

/// Builds the image wire token from a host marker object
/// (`__fr_ptc_image: true` plus the wire fields and attachment reference).
fn image_token(entries: &serde_json::Map<String, Value>) -> Option<Value> {
    if entries.get("__fr_ptc_image").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let id = entries.get("id")?.as_str()?;
    let attachment_id = entries.get("attachmentId")?.as_str()?;
    let path = entries.get("path")?.as_str()?;
    let width = entries.get("width")?.as_u64()?;
    let height = entries.get("height")?.as_u64()?;
    if id.is_empty() || attachment_id.is_empty() || path.is_empty() || width == 0 || height == 0 {
        return None;
    }
    Some(json!({
        "kind": "image",
        "id": id,
        "attachmentId": attachment_id,
        "path": path,
        "width": width,
        "height": height,
    }))
}

/// Flattens one validated value into the pre-order token stream.
///
/// This is dsh `encodePtcJsonWire` (json-wire.ts lines 259-288):
/// container markers and scalar leaves share one flat array; children
/// stack in reverse so the pop order is document order.
///
/// Returns `None` when the value fails the lossless-JSON rules (the dsh
/// snapshot rejection; the caller turns it into the
/// `binding resolution must be lossless JSON` reply refusal).
#[must_use]
pub fn encode_wire(value: &Value) -> Option<Vec<Value>> {
    if !is_lossless_json(value) {
        return None;
    }
    let mut wire = Vec::new();
    let mut pending = vec![value];
    while let Some(current) = pending.pop() {
        match current {
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                wire.push(current.clone());
            }
            Value::Array(items) => {
                wire.push(json!({ "kind": "array", "length": items.len() }));
                pending.extend(items.iter().rev());
            }
            Value::Object(entries) => {
                if let Some(token) = image_token(entries) {
                    wire.push(token);
                    continue;
                }
                let keys: Vec<&String> = entries.keys().collect();
                wire.push(json!({ "kind": "object", "keys": keys }));
                pending.extend(entries.values().rev());
            }
        }
    }
    Some(wire)
}

/// One container frame under construction (dsh `DecodeFrame`,
/// json-wire.ts lines 290-292). Children attach into the frame's
/// target in place — exactly the dsh mutation of the already-attached
/// shell — and a completed frame attaches its built value to the
/// parent (or the root) on the way out.
#[derive(Debug)]
enum DecodeFrame {
    /// An array filling toward its declared length.
    Array {
        /// The values accepted so far.
        target: Vec<Value>,
        /// The declared token count.
        length: usize,
    },
    /// An object filling toward its declared key list.
    Object {
        /// The accepted entries, in declared key order.
        target: serde_json::Map<String, Value>,
        /// The declared keys, in document order.
        keys: Vec<String>,
    },
}

impl DecodeFrame {
    /// How many children this frame still accepts.
    fn remaining(&self) -> usize {
        match self {
            Self::Array { target, length } => length.saturating_sub(target.len()),
            Self::Object { target, keys } => keys.len().saturating_sub(target.len()),
        }
    }

    /// Whether one value attaches to this frame (the dsh `attach`
    /// parent arm), consuming the next slot.
    fn attach(&mut self, value: Value) -> bool {
        if self.remaining() == 0 {
            return false;
        }
        match self {
            Self::Array { target, .. } => target.push(value),
            Self::Object { target, keys } => {
                let Some(key) = keys.get(target.len()) else {
                    return false;
                };
                target.insert(key.clone(), value);
            }
        }
        true
    }

    /// The completed value, consumed when the frame drains.
    fn finish(self) -> Value {
        match self {
            Self::Array { target, .. } => Value::Array(target),
            Self::Object { target, .. } => Value::Object(target),
        }
    }
}

/// Validates one container marker token and returns its declared child
/// count (dsh `containerToken`, json-wire.ts lines 311-340): the token
/// must be a plain object with exactly the marker's two fields, a
/// safe-integer non-negative length (arrays) or a dense array of
/// unique strings (objects), and no more children than tokens remain.
///
/// # Panics
///
/// Never: the length gate above the cast keeps the value a
/// non-negative safe integer, which `f64 as u64` converts exactly.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the safe-integer gate above keeps the cast exact"
)]
fn decode_marker_children(token: &Value, remaining_tokens: usize) -> Option<usize> {
    let entries = token.as_object()?;
    if entries.len() != 2 {
        return None;
    }
    match entries.get("kind")?.as_str()? {
        "array" => {
            let length = entries.get("length")?.as_f64()?;
            if !length.is_finite()
                || length.fract() != 0.0
                || !(0.0..=SAFE_INTEGER_MAX).contains(&length)
            {
                return None;
            }
            let length = usize::try_from(length as u64).ok()?;
            if length > remaining_tokens {
                return None;
            }
            Some(length)
        }
        "object" => {
            let keys = entries.get("keys")?.as_array()?;
            if keys.len() > remaining_tokens {
                return None;
            }
            let mut unique = std::collections::HashSet::with_capacity(keys.len());
            for key in keys {
                let key = key.as_str()?;
                if !unique.insert(key.to_owned()) {
                    return None;
                }
            }
            Some(keys.len())
        }
        _ => None,
    }
}

/// Attaches one completed value to the innermost open frame, or to the
/// root when no frame is open (the dsh `attach` arms).
fn attach_value(
    frames: &mut [DecodeFrame],
    root: &mut Option<Value>,
    root_assigned: &mut bool,
    value: Value,
) -> bool {
    if let Some(parent) = frames.last_mut() {
        parent.attach(value)
    } else {
        if *root_assigned {
            return false;
        }
        *root = Some(value);
        *root_assigned = true;
        true
    }
}

/// Rebuilds one lossless-JSON value from the flat wire format.
///
/// This is dsh `decodePtcJsonWire` (json-wire.ts lines 349-419):
/// malformed or incomplete traffic returns `None`; traversal is
/// iterative and therefore independent of the transported value's
/// application depth.
///
/// Wire tokens arrive as already-parsed JSON, so the dsh dense-array
/// and plain-prototype checks hold by construction; the enforced rules
/// are the marker shape, the number rules, the remaining-token bounds,
/// the at-most-one root, and the exact final frame drain. Scalar leaves
/// attach as they arrive; container frames build in place and attach
/// their completed value when they drain (the dsh shell-mutation
/// shape, adapted to Rust ownership).
///
/// # Panics
///
/// Never in practice: the only `expect` guards the drain loop's
/// just-checked non-empty stack.
#[must_use]
pub fn decode_wire(input: &Value) -> Option<Value> {
    let wire = input.as_array()?;
    if wire.is_empty() {
        return None;
    }
    let mut frames: Vec<DecodeFrame> = Vec::new();
    let mut root: Option<Value> = None;
    let mut root_assigned = false;

    for (token_index, token) in wire.iter().enumerate() {
        let remaining_tokens = wire.len() - token_index - 1;
        match token {
            Value::Null | Value::Bool(_) | Value::String(_) => {
                if !attach_value(&mut frames, &mut root, &mut root_assigned, token.clone()) {
                    return None;
                }
            }
            Value::Number(number) => {
                let candidate = number.as_f64()?;
                if !candidate.is_finite() || is_negative_zero(candidate) {
                    return None;
                }
                if !attach_value(&mut frames, &mut root, &mut root_assigned, token.clone()) {
                    return None;
                }
            }
            // Arrays are never container markers (dsh `containerToken`
            // rejects them before the shape checks).
            Value::Array(_) => return None,
            Value::Object(_) => {
                let children = decode_marker_children(token, remaining_tokens)?;
                if children == 0 {
                    // An empty container completes immediately and
                    // attaches like a scalar (dsh pushes no frame for
                    // a zero child count); the drain below may then
                    // complete the parent.
                    let empty = if token.get("kind").and_then(Value::as_str)? == "array" {
                        Value::Array(Vec::new())
                    } else {
                        Value::Object(serde_json::Map::new())
                    };
                    if !attach_value(&mut frames, &mut root, &mut root_assigned, empty) {
                        return None;
                    }
                } else {
                    let is_array = token.get("kind").and_then(Value::as_str)? == "array";
                    let frame = if is_array {
                        DecodeFrame::Array {
                            target: Vec::new(),
                            length: children,
                        }
                    } else {
                        let keys: Vec<String> = token
                            .get("keys")?
                            .as_array()?
                            .iter()
                            .map(|key| key.as_str().map(str::to_owned))
                            .collect::<Option<Vec<_>>>()?;
                        DecodeFrame::Object {
                            target: serde_json::Map::new(),
                            keys,
                        }
                    };
                    frames.push(frame);
                }
            }
        }
        // Drain completed frames bottom-up; each popped value attaches
        // to the new innermost frame or becomes the root (the dsh
        // frame-drain loop).
        while frames.last().is_some_and(|frame| frame.remaining() == 0) {
            let completed = frames.pop().expect("non-empty checked").finish();
            if !attach_value(&mut frames, &mut root, &mut root_assigned, completed) {
                return None;
            }
        }
    }
    if !frames.is_empty() {
        return None;
    }
    root
}

/// Collects host-issued image marker objects from one binding value into the
/// per-run attachment map (the child sees only the wire image token).
pub(crate) fn collect_image_markers(value: &Value, images: &mut HashMap<String, Value>) {
    match value {
        Value::Object(object) => {
            if object.get("__fr_ptc_image").and_then(Value::as_bool) == Some(true)
                && let (Some(id), Some(attachment)) = (
                    object.get("id").and_then(Value::as_str),
                    object.get("attachment"),
                )
            {
                images.insert(id.to_owned(), attachment.clone());
                return;
            }
            for child in object.values() {
                collect_image_markers(child, images);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_image_markers(child, images);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip_nested_values() {
        let value = json!({
            "name": "tools",
            "items": [1, "two", null, true, { "nested": [3.5, "x"] }],
            "empty_arr": [],
            "empty_obj": {},
        });
        let wire = encode_wire(&value).expect("encode");
        // Pre-order shape: object marker first, then values in
        // document order (children stacked in reverse by the encoder).
        assert_eq!(
            wire[0],
            json!({ "kind": "object", "keys": ["name", "items", "empty_arr", "empty_obj"] })
        );
        assert_eq!(wire[1], json!("tools"));
        assert_eq!(wire[2], json!({ "kind": "array", "length": 5 }));
        let decoded = decode_wire(&Value::Array(wire)).expect("decode");
        assert_eq!(decoded, value);
    }

    #[test]
    fn encode_rejects_negative_zero() {
        let negative_zero: Value =
            serde_json::from_str("-0").expect("parsed negative zero literal");
        assert!(is_negative_zero(negative_zero.as_f64().expect("number")));
        assert!(encode_wire(&negative_zero).is_none());
        assert!(encode_wire(&json!([1.0, negative_zero])).is_none());
    }

    #[test]
    fn decode_rejects_negative_zero_token() {
        let wire: Value = serde_json::from_str("[1,-0,2]").expect("wire");
        assert!(decode_wire(&wire).is_none());
    }

    #[test]
    fn decode_rejects_duplicate_object_keys() {
        let wire: Value =
            serde_json::from_str(r#"[{"kind":"object","keys":["a","a"]},"x",1]"#).expect("wire");
        assert!(decode_wire(&wire).is_none());
    }

    #[test]
    fn decode_rejects_truncated_containers() {
        // The array declares two children but only one token remains.
        let wire: Value = serde_json::from_str(r#"[{"kind":"array","length":2},1]"#).expect("wire");
        assert!(decode_wire(&wire).is_none());
        // The object declares one key but no value token remains.
        let wire: Value =
            serde_json::from_str(r#"[{"kind":"object","keys":["a"]}]"#).expect("wire");
        assert!(decode_wire(&wire).is_none());
    }

    #[test]
    fn decode_rejects_array_tokens_and_extra_marker_fields() {
        // Arrays are never container markers.
        let wire: Value = serde_json::from_str("[[1]]").expect("wire");
        assert!(decode_wire(&wire).is_none());
        // A third marker field violates the exact-keys rule.
        let wire: Value =
            serde_json::from_str(r#"[{"kind":"array","length":0,"extra":1}]"#).expect("wire");
        assert!(decode_wire(&wire).is_none());
    }

    #[test]
    fn decode_rejects_second_root_and_unfinished_frames() {
        // Two scalar roots: the second attach finds the root assigned.
        let wire: Value = serde_json::from_str("[1,2]").expect("wire");
        assert!(decode_wire(&wire).is_none());
        // Two nested containers are valid wire for [[1]].
        let wire: Value =
            serde_json::from_str(r#"[{"kind":"array","length":1},{"kind":"array","length":1},1]"#)
                .expect("wire");
        assert_eq!(decode_wire(&wire), Some(json!([[1]])));
        // A marker declaring more children than remain is unfinished.
        let wire: Value =
            serde_json::from_str(r#"[{"kind":"array","length":1},{"kind":"array","length":1}]"#)
                .expect("wire");
        assert!(decode_wire(&wire).is_none());
    }

    #[test]
    fn decode_rejects_non_string_keys_and_unknown_kinds() {
        let wire: Value =
            serde_json::from_str(r#"[{"kind":"object","keys":[1]},"x"]"#).expect("wire");
        assert!(decode_wire(&wire).is_none());
        let wire: Value = serde_json::from_str(r#"[{"kind":"map","keys":[]}]"#).expect("wire");
        assert!(decode_wire(&wire).is_none());
    }
}
