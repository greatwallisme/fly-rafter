use super::terminal_ops::{
    OPEN_URL_FAILURE_CAP, record_open_url_failure, take_open_url_failures, validate_open_url,
};

#[test]
fn url_validation_accepts_case_insensitive_http_schemes() {
    for valid in [
        "HTTPS://example.com/path",
        "Http://example.com",
        "http://example.com",
        "https://example.com",
    ] {
        assert_eq!(
            validate_open_url(valid),
            Ok(()),
            "{valid} should be accepted"
        );
    }
    for invalid in [
        "ftp://example.com",
        "javascript:alert(1)",
        "https://example.com/\x07",
        "https://example.com/with space",
    ] {
        let error = validate_open_url(invalid).expect_err("invalid URL is refused");
        assert!(!error.is_empty(), "{invalid}: {error}");
    }
}

#[test]
fn open_url_failures_are_bounded_and_drained() {
    let _ = take_open_url_failures();
    for index in 0..(OPEN_URL_FAILURE_CAP + 4) {
        record_open_url_failure(format!("failure {index}"));
    }
    let drained = take_open_url_failures();
    assert_eq!(drained.len(), OPEN_URL_FAILURE_CAP);
    assert_eq!(drained[0], "failure 4");
    assert!(
        take_open_url_failures().is_empty(),
        "draining empties the queue"
    );
}
