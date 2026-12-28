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

pub(super) struct CacheSessionData;

impl fr_session_projection_cache::SessionDataSeam for CacheSessionData {
    fn checkpoint(&self, _id: &str) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({}))
    }

    fn hydrate(
        &self,
        _id: &str,
        rows: serde_json::Value,
        _header: serde_json::Value,
        _inherited_event_count: u64,
        _events: Vec<serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({"rows": rows, "asOfSeq": -1}))
    }
}
