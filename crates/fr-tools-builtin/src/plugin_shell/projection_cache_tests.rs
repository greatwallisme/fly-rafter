#[test]
fn projection_cache_selectors_match_the_owner_constants() {
    assert_eq!(
        super::activation::PROJECTION_CACHE_SERVICE_NAME,
        fr_session_projection_cache::SERVICE_NAME
    );
    assert_eq!(
        super::activation::PROJECTION_CACHE_METHOD_WRITE,
        fr_session_projection_cache::METHOD_WRITE
    );
    assert_eq!(
        super::activation::PROJECTION_CACHE_METHOD_SEED,
        fr_session_projection_cache::METHOD_SEED
    );
}
