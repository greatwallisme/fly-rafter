// Rust guideline compliant 2026-12-29
//! The `web_tools` module tests.

use super::*;

/// The wire render reply must decode as the consumer's block list.
///
/// `fr-tools` decodes a render reply as `Vec<ContentBlock>`; a bare JSON
/// string fails that decode and `unwrap_or_default()` turns the failure
/// into `content: []`, so the model saw nothing while the UI card showed a
/// successful fetch. Both arms are pinned here by decoding the reply
/// exactly as the consumer does.
#[test]
fn web_render_replies_decode_as_the_consumers_block_list() {
    let search = json!({
        "sources": [
            {"url": "https://example.com/a", "title": "A"},
            {"url": "https://example.com/b", "title": "B"},
        ],
        "truncated": true,
    });
    let reply = render_search_output(&search);
    let blocks: Vec<fr_wire::content::ContentBlock> =
        serde_json::from_value(reply.clone()).expect("search render decodes as blocks");
    assert_eq!(blocks.len(), 1, "{reply}");
    let text = serde_json::to_string(&reply).expect("json");
    assert!(text.contains("External web content"), "{text}");
    assert!(text.contains("- [A](https://example.com/a)"), "{text}");

    let fetch = json!({
        "url": "https://example.com",
        "statusCode": 200,
        "body": {"kind": "text", "content": "hello body"},
        "truncated": false,
    });
    let reply = render_fetch_output(&fetch, DEFAULT_FETCH_MAX_OUTPUT_CHARS);
    let blocks: Vec<fr_wire::content::ContentBlock> =
        serde_json::from_value(reply.clone()).expect("fetch render decodes as blocks");
    assert_eq!(blocks.len(), 1, "{reply}");
    let text = serde_json::to_string(&reply).expect("json");
    assert!(
        text.contains("Fetched https://example.com (HTTP 200)"),
        "{text}"
    );
    assert!(text.contains("hello body"), "{text}");
}

/// End to end inside the owning crate: execute a real scripted provider,
/// feed its value through the render wrapper, and decode the reply the way
/// `fr-tools` does. This is the chain the defect broke — the execute and
/// the formatter were both correct, and only the wrapper between them was
/// missing, which unit-testing either half could not see.
#[test]
fn a_scripted_fetch_reaches_the_model_as_a_non_empty_block() {
    struct Stub;
    impl crate::web_seam::WebFetchProvider for Stub {
        fn id(&self) -> &'static str {
            "stub"
        }

        fn available(&self) -> bool {
            true
        }

        fn fetch(
            &self,
            request: &crate::web_seam::WebFetchRequest,
        ) -> Result<crate::web_seam::WebFetchResult, crate::web_seam::WebError> {
            Ok(crate::web_seam::WebFetchResult {
                url: request.url.clone(),
                status_code: 200,
                body: crate::web_seam::WebFetchBody::Text {
                    content: "stub body text".to_owned(),
                },
                truncated: false,
            })
        }
    }
    let mut runtime = WebRuntime::new();
    runtime
        .register_fetch_provider(std::sync::Arc::new(Stub))
        .expect("register");
    let value = execute_fetch(
        &runtime,
        Some("stub"),
        &json!({"url": "https://stub.example"}),
    )
    .expect("execute");
    let reply = render_fetch_output(&value, DEFAULT_FETCH_MAX_OUTPUT_CHARS);
    let blocks: Vec<fr_wire::content::ContentBlock> =
        serde_json::from_value(reply).expect("decodes as blocks");
    assert_eq!(blocks.len(), 1, "the model gets exactly one text block");
    assert!(
        matches!(
            &blocks[0],
            fr_wire::content::ContentBlock::Known(
                fr_wire::content::KnownContentBlock::Text { text }
            ) if text.contains("stub body text")
        ),
        "the fetched body reaches the model: {blocks:?}"
    );
}

/// The defect's shape: a bare formatter string is not a valid reply.
#[test]
fn a_bare_string_is_not_a_valid_render_reply() {
    let value = json!({
        "url": "https://example.com",
        "statusCode": 200,
        "body": {"kind": "text", "content": "x"},
    });
    let bare = json!(format_fetch_output(&value, DEFAULT_FETCH_MAX_OUTPUT_CHARS));
    assert!(
        serde_json::from_value::<Vec<fr_wire::content::ContentBlock>>(bare).is_err(),
        "the old shape must not decode — that is exactly what made it silent"
    );
}
use crate::web_seam::WebSearchProvider;
use std::sync::Arc;

fn source(url: &str) -> WebSearchSource {
    WebSearchSource {
        url: url.to_owned(),
        title: None,
        snippet: None,
        summary: None,
        published_at: None,
    }
}

/// The tool-web schema defaults stay pinned (the base composition
/// overrides ride the shipped bundle rows and are pinned by
/// `fr-config` and `web_config` tests).
#[test]
fn schema_defaults_stay_pinned() {
    assert!((DEFAULT_WEB_TOOL_TIMEOUT_MS - 30_000.0).abs() < f64::EPSILON);
    assert_eq!(WEB_SEARCH_MAX_RESULTS, 10);
    assert_eq!(WEB_SEARCH_MAX_QUERIES, 10);
    assert_eq!(WEB_SEARCH_SUMMARY_MAX_CHARS, 800);
    assert_eq!(DEFAULT_FETCH_MAX_OUTPUT_CHARS, 200_000);
}

/// The value-level refusals ride the dsh texts verbatim, including
/// the singular/plural noun and the untrimmed duplicate collapse.
#[test]
fn parse_args_pins_the_refusals() {
    let ok = json!({ "queries": ["one", "one", " two "] });
    assert_eq!(
        parse_search_args(&ok, WEB_SEARCH_MAX_QUERIES).expect("parses"),
        ["one", " two "]
    );
    let empty = json!({ "queries": [] });
    assert_eq!(
        parse_search_args(&empty, WEB_SEARCH_MAX_QUERIES)
            .expect_err("refused")
            .message,
        "queries must contain at least one query"
    );
    let one = json!({ "queries": ["one", "two"] });
    assert_eq!(
        parse_search_args(&one, 1).expect_err("refused").message,
        "queries must contain at most 1 query"
    );
    let two = json!({ "queries": ["one", "two", "three"] });
    assert_eq!(
        parse_search_args(&two, 2).expect_err("refused").message,
        "queries must contain at most 2 queries"
    );
    let blank = json!({ "queries": ["ok", " "] });
    assert_eq!(
        parse_search_args(&blank, WEB_SEARCH_MAX_QUERIES)
            .expect_err("refused")
            .message,
        "each query must be a non-empty string"
    );
    assert_eq!(
        parse_search_args(&json!({}), WEB_SEARCH_MAX_QUERIES)
            .expect_err("absent queries")
            .message,
        "queries must contain at least one query"
    );
}

/// The format arms: label forms, the metadata suffix, the
/// no-results and content-only arms, and the truncation note.
#[test]
fn format_pins_the_search_output_arms() {
    let value = json!({
        "content": "an answer",
        "sources": [
            { "url": "https://a.test/x", "title": "A", "snippet": "about a", "publishedAt": "2026-01-01" },
            { "url": "https://b.test/y" },
            { "url": "not a url" },
        ],
        "truncated": false,
    });
    let out = format_search_output(&value);
    assert!(out.contains("an answer"));
    assert!(out.contains("[A](https://a.test/x) — about a (2026-01-01)"));
    assert!(out.contains("[b.test](https://b.test/y)"));
    assert!(out.contains("[not a url](not a url)"));
    assert!(out.starts_with(EXTERNAL_WEB_CONTENT_NOTICE));
    assert!(out.ends_with("Cite the relevant URLs above as markdown links in your answer."));
    // Content present: the no-results arm never fires.
    assert!(!out.contains("No results found."));
}

/// The empty arms: neither content nor sources says no results;
/// content alone omits the Sources block; the truncation note
/// carries the source count.
#[test]
fn format_pins_the_empty_and_truncation_arms() {
    assert!(
        format_search_output(&json!({
            "sources": [], "truncated": false,
        }))
        .contains("No results found.")
    );
    let content_only = format_search_output(&json!({
        "content": "just an answer", "sources": [], "truncated": false,
    }));
    assert!(content_only.contains("just an answer"));
    assert!(!content_only.contains("No results found."));
    assert!(!content_only.contains("Sources:"));
    let truncated = format_search_output(&out_truncated_value());
    assert!(truncated.contains("(Showing the first 2 sources. Refine the query for more.)"));
}

fn out_truncated_value() -> Value {
    json!({
        "sources": [
            { "url": "https://a.test" },
            { "url": "https://b.test" },
        ],
        "truncated": true,
    })
}

/// The pending card, the meta projection (absent optionals stay
/// absent, the answer key rides only with string content), the
/// meta narrowing table, and the completed view shapes.
#[test]
fn search_presentation_pins_the_shapes() {
    assert_eq!(
        present_search_call(&json!({ "queries": ["one", "two"] })),
        json!({ "card": "generic", "title": "one, two", "kind": "search", "rawInput": "one, two" })
    );
    let meta = search_meta_from_value(&json!({
        "content": "an answer",
        "truncated": true,
        "sources": [
            { "url": "https://a.test", "title": "A", "snippet": "snip", "publishedAt": "2026-07-20" },
            { "url": "https://b.test" },
        ],
    }));
    assert_eq!(
        meta,
        json!({
            "sources": [
                { "url": "https://a.test", "title": "A", "snippet": "snip", "publishedAt": "2026-07-20" },
                { "url": "https://b.test" },
            ],
            "truncated": true,
            "answer": "an answer",
        })
    );
    assert_eq!(
        search_meta_from_value(&json!({
            "truncated": false, "sources": [{ "url": "https://b.test" }],
        })),
        json!({ "sources": [{ "url": "https://b.test" }], "truncated": false })
    );
    let ok = json!({
        "sources": [{ "url": "https://a.test", "title": "A" }],
        "truncated": true, "answer": "answer",
    });
    assert!(search_meta_from_result(&ok).is_some());
    assert_eq!(search_meta_from_result(&json!([])), None);
    assert_eq!(search_meta_from_result(&json!({ "truncated": true })), None);
    assert_eq!(
        search_meta_from_result(&json!({ "sources": [], "truncated": "yes" })),
        None
    );
    assert_eq!(
        search_meta_from_result(&json!({ "sources": [{ "url": 7 }], "truncated": true })),
        None
    );
    assert_eq!(
        search_meta_from_result(&json!({
            "sources": [{ "url": "https://a.test", "title": 3 }], "truncated": true,
        })),
        None
    );
    assert_eq!(
        search_meta_from_result(&json!({
            "sources": [{ "url": "https://a.test" }], "truncated": true, "answer": 9,
        })),
        None
    );
    let result = json!({
        "isError": false,
        "meta": ok,
    });
    let view = present_search_result(&json!({ "queries": ["q"] }), &result).expect("view");
    assert_eq!(view["card"], json!("web"));
    assert_eq!(view["kind"], json!("search"));
    assert_eq!(view["truncated"], json!(true));
    assert_eq!(view["answer"], json!("answer"));
    assert_eq!(
        present_search_result(
            &json!({ "queries": ["q"] }),
            &json!({ "isError": true, "meta": ok })
        ),
        None
    );
    assert_eq!(
        present_search_result(&json!({ "queries": ["q"] }), &json!({ "isError": false })),
        None
    );
}

/// A query-keyed provider: each registered query answers with its
/// own result, mirroring the dsh merge fixtures.
struct KeyedSearch {
    by_query: Vec<(&'static str, WebSearchResult)>,
}

impl WebSearchProvider for KeyedSearch {
    fn id(&self) -> &'static str {
        "keyed"
    }

    fn available(&self) -> bool {
        true
    }

    fn search(&self, request: &WebSearchRequest) -> Result<WebSearchResult, WebError> {
        self.by_query
            .iter()
            .find(|(query, _)| *query == request.query)
            .map(|(_, result)| result.clone())
            .ok_or_else(|| WebError::new("WEB_PROVIDER_ERROR", "unscripted query"))
    }
}

fn keyed_runtime(by_query: Vec<(&'static str, WebSearchResult)>) -> WebRuntime {
    let mut runtime = WebRuntime::new();
    runtime
        .register_search_provider(Arc::new(KeyedSearch { by_query }))
        .expect("registration");
    runtime
}

/// A single query keeps the provider result verbatim; a multi-query
/// batch merges round-robin with URL dedup and per-query `###`
/// answer headings.
#[test]
fn execute_pins_single_and_merged_batches() {
    let plain = WebSearchResult {
        content: Some("answer".to_owned()),
        sources: vec![WebSearchSource {
            url: "https://a.test".to_owned(),
            title: Some("A".to_owned()),
            snippet: Some("snip".to_owned()),
            summary: None,
            published_at: Some("2026-07-20".to_owned()),
        }],
        truncated: false,
    };
    let runtime = keyed_runtime(vec![("q", plain)]);
    let value = execute_search(
        &runtime,
        Some("keyed"),
        &json!({ "queries": ["q"] }),
        WEB_SEARCH_MAX_RESULTS,
        WEB_SEARCH_MAX_QUERIES,
        WEB_SEARCH_SUMMARY_MAX_CHARS,
    )
    .expect("executes");
    assert_eq!(
        value,
        json!({
            "content": "answer",
            "sources": [
                { "url": "https://a.test", "title": "A", "snippet": "snip", "publishedAt": "2026-07-20" },
            ],
            "truncated": false,
        })
    );

    let one = WebSearchResult {
        content: Some("answer one".to_owned()),
        sources: vec![
            WebSearchSource {
                url: "https://a.test".to_owned(),
                title: Some("A".to_owned()),
                snippet: None,
                summary: None,
                published_at: None,
            },
            source("https://shared.test"),
        ],
        truncated: false,
    };
    let two = WebSearchResult {
        content: Some("answer two".to_owned()),
        sources: vec![
            WebSearchSource {
                url: "https://b.test".to_owned(),
                title: Some("B".to_owned()),
                snippet: None,
                summary: None,
                published_at: None,
            },
            source("https://shared.test"),
        ],
        truncated: false,
    };
    let runtime = keyed_runtime(vec![("one", one), ("two", two)]);
    let value = execute_search(
        &runtime,
        Some("keyed"),
        &json!({ "queries": ["one", "one", "two"] }),
        WEB_SEARCH_MAX_RESULTS,
        WEB_SEARCH_MAX_QUERIES,
        WEB_SEARCH_SUMMARY_MAX_CHARS,
    )
    .expect("executes");
    assert_eq!(
        value,
        json!({
            "content": "### one\n\nanswer one\n\n### two\n\nanswer two",
            "sources": [
                { "url": "https://a.test", "title": "A" },
                { "url": "https://b.test", "title": "B" },
                { "url": "https://shared.test" },
            ],
            "truncated": false,
        })
    );
}

/// The first failure in COMPLETION order is the reported error,
/// even when the slower query started first: the slow query holds
/// the provider, the fast one fails, and the batch reports the
/// fast failure after both settle.
#[test]
fn execute_reports_the_first_completion_failure() {
    struct Mixed {
        slow: Result<WebSearchResult, WebError>,
        fast_error: WebError,
    }

    impl WebSearchProvider for Mixed {
        fn id(&self) -> &'static str {
            "mixed"
        }

        fn available(&self) -> bool {
            true
        }

        fn search(&self, request: &WebSearchRequest) -> Result<WebSearchResult, WebError> {
            if request.query == "slow" {
                std::thread::sleep(std::time::Duration::from_millis(150));
                return self.slow.clone();
            }
            Err(self.fast_error.clone())
        }
    }

    let mut runtime = WebRuntime::new();
    runtime
        .register_search_provider(Arc::new(Mixed {
            slow: Ok(WebSearchResult {
                content: None,
                sources: vec![source("https://slow.test")],
                truncated: false,
            }),
            fast_error: WebError::new("WEB_PROVIDER_ERROR", "fast search failed"),
        }))
        .expect("registration");
    let error = execute_search(
        &runtime,
        Some("mixed"),
        &json!({ "queries": ["slow", "fast"] }),
        WEB_SEARCH_MAX_RESULTS,
        WEB_SEARCH_MAX_QUERIES,
        WEB_SEARCH_SUMMARY_MAX_CHARS,
    )
    .expect_err("the fast failure wins");
    assert_eq!(error.code.as_deref(), Some("WEB_PROVIDER_ERROR"));
    assert_eq!(error.message, "fast search failed");
    assert_eq!(error.name, crate::web_seam::ERROR_NAME);
}

/// The cap drops round-robin sources with the truncated flag, and
/// the rendered body carries the count note.
#[test]
fn execute_caps_the_merged_sources() {
    let one = WebSearchResult {
        content: None,
        sources: vec![source("https://a.test"), source("https://b.test")],
        truncated: false,
    };
    let two = WebSearchResult {
        content: None,
        sources: vec![source("https://c.test"), source("https://d.test")],
        truncated: false,
    };
    let runtime = keyed_runtime(vec![("one", one), ("two", two)]);
    let value = execute_search(
        &runtime,
        Some("keyed"),
        &json!({ "queries": ["one", "two"] }),
        2,
        WEB_SEARCH_MAX_QUERIES,
        WEB_SEARCH_SUMMARY_MAX_CHARS,
    )
    .expect("executes");
    assert_eq!(
        value["sources"],
        json!([{ "url": "https://a.test" }, { "url": "https://c.test" }])
    );
    assert_eq!(value["truncated"], json!(true));
    assert!(format_search_output(&value).contains("Showing the first 2 sources."));
}

/// The fetch refusal, the pending card, the effective-truncation
/// meta, the meta narrowing table, and the completed view.
#[test]
fn fetch_presentation_pins_the_shapes() {
    assert_eq!(
        parse_fetch_args(&json!({ "url": "  " }))
            .expect_err("refused")
            .message,
        "url must be a non-empty string"
    );
    assert_eq!(
        parse_fetch_args(&json!({})).expect_err("absent").message,
        "url must be a non-empty string"
    );
    assert_eq!(
        parse_fetch_args(&json!({ "url": " https://a.test " })).expect("parses"),
        " https://a.test "
    );
    assert_eq!(
        present_fetch_call(&json!({ "url": "https://a.test" })),
        json!({ "card": "generic", "title": "https://a.test", "kind": "fetch", "rawInput": "https://a.test" })
    );
    // The cap cuts the complete output: the meta truncation is the
    // effective one, wider than the provider-only flag.
    let value = json!({
        "url": "https://a.test", "statusCode": 200,
        "body": { "kind": "text", "content": "x".repeat(40) },
        "truncated": false,
    });
    assert_eq!(
        fetch_meta_from_value(&value, 20),
        json!({ "url": "https://a.test", "statusCode": 200, "truncated": true })
    );
    assert_eq!(
        fetch_meta_from_value(
            &json!({
                "url": "https://a.test", "statusCode": 200,
                "body": { "kind": "text", "content": "x" },
                "truncated": true,
            }),
            1_000_000
        ),
        json!({ "url": "https://a.test", "statusCode": 200, "truncated": true })
    );
    let meta = json!({ "url": "https://final.test", "statusCode": 201, "truncated": false });
    let result = json!({ "isError": false, "meta": meta });
    let view = present_fetch_result(&json!({ "url": "https://a.test" }), &result).expect("view");
    assert_eq!(
        view,
        json!({
            "card": "web", "kind": "fetch", "title": "https://a.test",
            "url": "https://final.test", "statusCode": 201, "truncated": false,
        })
    );
    assert_eq!(
        present_fetch_result(
            &json!({ "url": "https://a.test" }),
            &json!({ "isError": true, "meta": meta })
        ),
        None
    );
    assert_eq!(
        present_fetch_result(
            &json!({ "url": "https://a.test" }),
            &json!({ "isError": false })
        ),
        None
    );
    assert_eq!(fetch_meta_from_result(&json!([])), None);
    assert_eq!(
        fetch_meta_from_result(&json!({ "statusCode": 200, "truncated": false })),
        None
    );
    assert_eq!(
        fetch_meta_from_result(
            &json!({ "url": "https://a.test", "statusCode": "200", "truncated": false })
        ),
        None
    );
    assert_eq!(
        fetch_meta_from_result(&json!({ "url": "https://a.test", "statusCode": 200 })),
        None
    );
}

/// The execute round trip over a scripted fetch provider: the
/// canonical value keeps the dsh key shapes.
#[test]
fn fetch_execute_round_trips_the_value() {
    struct FixedFetch;

    impl crate::web_seam::WebFetchProvider for FixedFetch {
        fn id(&self) -> &'static str {
            "fixed"
        }

        fn available(&self) -> bool {
            true
        }

        fn fetch(&self, request: &WebFetchRequest) -> Result<WebFetchResult, WebError> {
            Ok(WebFetchResult {
                url: request.url.clone(),
                status_code: 200,
                body: WebFetchBody::Text {
                    content: "ok".to_owned(),
                },
                truncated: false,
            })
        }
    }

    let mut runtime = WebRuntime::new();
    runtime
        .register_fetch_provider(Arc::new(FixedFetch))
        .expect("registration");
    let value = execute_fetch(&runtime, Some("fixed"), &json!({ "url": "https://a.test" }))
        .expect("executes");
    assert_eq!(
        value,
        json!({
            "url": "https://a.test", "statusCode": 200,
            "body": { "kind": "text", "content": "ok" },
            "truncated": false,
        })
    );
}

fn fetch_value(body: WebFetchBody, truncated: bool) -> WebFetchResult {
    WebFetchResult {
        url: "https://a.test".to_owned(),
        status_code: 200,
        body,
        truncated,
    }
}

fn header() -> String {
    format!("Fetched https://a.test (HTTP 200)\n\n{EXTERNAL_WEB_CONTENT_NOTICE}\n\n")
}

fn render_text(body: WebFetchBody, truncated: bool, cap: usize) -> String {
    compute_fetch_output(&fetch_value(body, truncated), cap).text
}

/// The header + body composition, the provider-truncation footer,
/// and the three output-cap arms (bounded, footer-kept, hard slice
/// below the footer length).
#[test]
fn fetch_render_pins_the_cap_arms() {
    let header = header();
    assert_eq!(
        render_text(
            WebFetchBody::Text {
                content: "x".to_owned()
            },
            false,
            1_000_000
        ),
        format!("{header}x")
    );
    let truncated = render_text(
        WebFetchBody::Text {
            content: "plain".to_owned(),
        },
        true,
        1_000_000,
    );
    assert!(truncated.starts_with(&header));
    assert!(truncated.ends_with(TRUNCATION_FOOTER));

    // The complete output fits the cap exactly: nothing changes.
    let exact = render_text(
        WebFetchBody::Text {
            content: "abc".to_owned(),
        },
        false,
        header.len() + 3,
    );
    assert_eq!(exact, format!("{header}abc"));
    // Below the footer length: the hard slice, no footer.
    let tiny = render_text(
        WebFetchBody::Text {
            content: "abcdef".to_owned(),
        },
        true,
        10,
    );
    assert_eq!(tiny, "Fetched ht");
    // Between: the prefix loses its tail, the footer stays.
    let body = "y".repeat(60);
    let cap = TRUNCATION_FOOTER.encode_utf16().count() + 10;
    let kept = render_text(
        WebFetchBody::Text {
            content: body.clone(),
        },
        false,
        cap,
    );
    let prefix = format!("{header}{body}");
    let expected = format!(
        "{}{}",
        crate::web_fetch_http::slice_to_utf16_len(
            &prefix,
            cap - TRUNCATION_FOOTER.encode_utf16().count()
        ),
        TRUNCATION_FOOTER
    );
    assert_eq!(kept, expected);
    assert_eq!(kept.encode_utf16().count(), cap);
}

/// A source cut (the provider body outgrowing the conversion
/// budget) flags truncation even when the provider did not.
#[test]
fn fetch_render_pins_the_source_cut() {
    let out = render_text(
        WebFetchBody::Text {
            content: "x".repeat(40),
        },
        false,
        20,
    );
    // The cap sits below the footer length: the hard slice bounds
    // the text while the meta still reports the effective cut.
    assert_eq!(out.encode_utf16().count(), 20);
    assert_eq!(out, "Fetched https://a.te");
    assert_eq!(
        fetch_meta_from_value(
            &json!({
                "url": "https://a.test", "statusCode": 200,
                "body": { "kind": "text", "content": "x".repeat(40) },
                "truncated": false,
            }),
            20
        ),
        json!({ "url": "https://a.test", "statusCode": 200, "truncated": true })
    );
}

/// HTML converts through the crate route: the pinned fr output for
/// the dsh active/hidden-content sample is byte-stable (Q16f-D:
/// the crate's markdown style, not turndown's, is the anchor).
#[test]
fn fetch_render_pins_the_html_route() {
    let out = render_text(
        WebFetchBody::Html {
            content: "<h1>Title</h1><p>Body text</p>".to_owned(),
        },
        false,
        1_000_000,
    );
    assert!(out.contains("# Title"));
    assert!(out.contains("Body text"));
    let hidden = render_text(
            WebFetchBody::Html {
                content: "<style>.x{}</style><script>bad()</script><noscript>ns</noscript><template>template</template><iframe>frame</iframe><object>object</object><embed src=\"hidden\"><p hidden>hidden</p><p aria-hidden=\"true\">aria</p><p style=\"display: none !important\">display</p><p style=\"visibility:collapse\">visibility</p><input type=\"hidden\" value=\"secret\"><p style=\"color red\">Tom &amp; Jerry &copy; R&eacute;sum&eacute;</p><a href=\"https://a.test\">link</a>".to_owned(),
            },
            false,
            1_000_000,
        );
    assert_eq!(
        hidden,
        format!(
            "{}Tom & Jerry © Résumé\n\n[link](https://a.test)\n",
            header()
        )
    );
}

fn html_render(content: &str, cap: usize) -> String {
    render_text(
        WebFetchBody::Html {
            content: content.to_owned(),
        },
        false,
        cap,
    )
}

fn omitted() -> String {
    format!("{}{HTML_OMITTED}", header())
}

/// The depth preflight rejects unclosed-tag nesting, including the
/// comment-concealed and abruptly-closed-comment shapes, and the
/// dsh-accepted forms convert.
#[test]
fn depth_preflight_pins_the_arms() {
    let deep = "<div>".repeat(20_000) + "x" + &"</div>".repeat(20_000);
    assert_eq!(html_render(&deep, 1_000_000), omitted());
    let concealed = "<div><!-- </div> --></span>".repeat(600) + "x";
    assert_eq!(html_render(&concealed, 1_000_000), omitted());
    let abrupt = "<div><!-->".repeat(600) + "x";
    assert_eq!(html_render(&abrupt, 1_000_000), omitted());
    let paragraphs = "<p title=''>'>x<br   ><img src=\"x\"><input/></p>".repeat(600);
    let script = format!(
        "<script>const invalid = '</scriptx>'; const template = '{}'</script >",
        "<div>".repeat(600)
    );
    let accepted = format!("<!doctype html><?pi><1bad>{paragraphs}{script}");
    let out = html_render(&accepted, 1_000_000);
    assert!(out.starts_with(&header()));
    assert!(!out.contains("[HTML content omitted"));
    assert!(!out.contains("<p"));
    assert_eq!(
        html_render("plain text", 1_000_000),
        format!("{}plain text\n", header())
    );
    assert_eq!(
        html_render("<p>x</p><!-- unfinished", 1_000_000),
        format!("{}x\n", header())
    );
}

/// Unclosed and incompletely-closed raw-text elements cut at their
/// open tag instead of leaking body text into the render.
#[test]
fn raw_text_cut_pins_the_no_leak_arms() {
    let bare = header();
    assert_eq!(html_render("<script>unclosed", 1_000_000), bare);
    assert_eq!(
        html_render("<script>closed by slash</script/>", 1_000_000),
        bare
    );
    assert_eq!(
        html_render("<script>closed at end</script", 1_000_000),
        bare
    );
    let mixed = html_render(
        "<p>x</p><script>later</script><p>y</p><script>unclosed",
        1_000_000,
    );
    assert_eq!(mixed, format!("{}x\n\ny\n", header()));
    // A malformed unterminated tag stream stays bounded.
    let malformed = "<a".repeat(100_000);
    let out = html_render(&malformed, 200_000);
    assert!(out.encode_utf16().count() <= 200_000);
}

/// Span attributes drop (output stays proportional to the source),
/// a border-collapse style survives, and the collapse-declaration
/// rewrite sends its element to the crate's hidden pass.
#[test]
fn remediation_pins_span_and_collapse() {
    let table = "<table><thead><tr><th colspan=\"1000000\">A</th></tr></thead><tbody><tr><td>B</td></tr></tbody></table>";
    assert_eq!(
        html_render(table, 1_000_000),
        format!("{}| A |\n| --- |\n| B |\n", header())
    );
    let border = html_render(
        "<table style=\"border-collapse: collapse\"><tr><td>keep</td></tr></table>",
        1_000_000,
    );
    assert!(border.contains("keep"));
    let collapse = html_render(
        "<p style=\"visibility: collapse !important\">vc</p>ok",
        1_000_000,
    );
    assert_eq!(collapse, format!("{}ok\n", header()));
}
