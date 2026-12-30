//! Tests for the Anthropic route image target.

use super::route_image::route_image_target;

/// The route target derives the effective per-image cap from the
/// aggregate allocation and the 2000px default dimensions
/// (dsh `resolveImageRequestBudget` / `requestImageTarget`).
#[test]
fn route_image_target_uses_allocated_cap_and_default_dimensions() {
    let mut profile = crate::config::resolve_route_profile(
        "p",
        &serde_json::json!({
            "api": "anthropic-messages",
            "base-url": "https://gw.example/v1",
            "models": [{ "id": "acme-large" }],
        }),
    )
    .expect("profile");
    profile.max_request_image_bytes = 20 * 1024 * 1024;
    profile.request_image_budget_count = 20;
    profile.request_image_max_bytes = 2 * 1024 * 1024;
    let image = fr_wire::ImageAttachmentRef {
        attachment_id: fr_wire::AttachmentId::new("a"),
        media_type: fr_wire::ImageMediaType::Png,
        bytes: 100,
        width: 4096,
        height: 2048,
        name: None,
        original_dimensions: None,
    };
    let target = route_image_target(&image, &profile);
    assert_eq!(target.max_image_bytes, 786_432);
    assert_eq!(target.image_target_bytes, 786_432);
    assert_eq!((target.width, target.height), (2000, 1000));
}
