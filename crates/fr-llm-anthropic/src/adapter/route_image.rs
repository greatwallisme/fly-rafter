//! The request-image target one Anthropic route applies (dsh
//! `requestImageTarget` over the route budgets).

use crate::config::ResolvedRouteProfile;
use fr_wire::ImageAttachmentRef;

/// The dimensions and byte target one route applies to every request
/// image (dsh `requestImageTarget` over the route budgets).
pub(super) fn route_image_target(
    image: &ImageAttachmentRef,
    profile: &ResolvedRouteProfile,
) -> fr_llm::adapter::ImageRequestTarget {
    let max_image_bytes = {
        let allocated =
            (profile.max_request_image_bytes / profile.request_image_budget_count / 4) * 3;
        allocated.min(profile.request_image_max_bytes)
    };
    let dimension = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    let max_width = dimension(
        profile
            .request_image_max_dimension
            .unwrap_or(crate::config::DEFAULT_REQUEST_IMAGE_MAX_WIDTH),
    );
    let max_height = dimension(
        profile
            .request_image_max_dimension
            .unwrap_or(crate::config::DEFAULT_REQUEST_IMAGE_MAX_HEIGHT),
    );
    let dimensions = fr_llm::projection::request_image_dimensions_with_caps(
        image.width,
        image.height,
        profile.request_image_pixel_budget,
        max_width,
        max_height,
    );
    fr_llm::adapter::ImageRequestTarget {
        width: dimensions.width,
        height: dimensions.height,
        max_image_bytes,
        image_target_bytes: max_image_bytes,
    }
}
