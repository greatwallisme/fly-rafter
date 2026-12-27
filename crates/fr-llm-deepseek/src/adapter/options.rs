use crate::request_pricing::deep_seek_image_request_pricing;
use crate::types::ConnectionOptions;
use crate::types::Dependencies;
use crate::types::ImageAccessCallback;
use fr_llm::adapter::ImageRequestPrice;
use fr_llm::adapter::ImageRequestPricing;
use fr_wire::ContentBlock;
use fr_wire::ImageAttachmentRef;

/// The request-image pricing of one route: the snapshot-frozen catalog
/// facts of `deep_seek_image_request_pricing` behind a `'static` trait
/// object that rebuilds the pricing per call with the live access
/// resolution (dsh constructs the pricing over the same snapshot once).
pub(super) struct RoutePricing {
    pub(super) connection: ConnectionOptions,
    pub(super) model: String,
    pub(super) access: Option<ImageAccessCallback>,
}

impl ImageRequestPricing for RoutePricing {
    fn price_images(&self, images: &[ContentBlock]) -> Option<Vec<ImageRequestPrice>> {
        let access = self.access.clone();
        let resolve = move |reference: &ImageAttachmentRef| {
            access.as_ref().and_then(|resolve| resolve(reference))
        };
        let pricing =
            deep_seek_image_request_pricing(&self.connection, &self.model, Some(&resolve));
        pricing.price_images(images)
    }
}

/// The execution-world access resolution as the plain closure the
/// serializer and the image preparation take (dsh `this.imageAccess`).
pub(super) fn image_access_view(
    dependencies: &Dependencies,
) -> impl Fn(&ImageAttachmentRef) -> Option<fr_llm::projection::ImageAttachmentAccess> {
    let resolve = dependencies.image_access.clone();
    move |reference: &ImageAttachmentRef| resolve.as_ref().and_then(|resolve| resolve(reference))
}
