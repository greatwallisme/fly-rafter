use super::*;

fn folder() -> TextFolder {
    TextFolder::new()
}

fn compile(query: &str) -> Option<CompiledQuery> {
    compile_query(query, &folder())
}

fn terms(query: &str) -> Vec<QueryTerm> {
    compile(query).expect("compiled").terms
}

fn hit(text: &str, query: &str) -> Option<TextMatch> {
    match_text(&clean_text(text), &terms(query), &folder())
}

fn excerpt(text: &str, query: &str, max_chars: usize) -> (String, Vec<SessionSearchHighlightSpan>) {
    build_excerpt(text, &terms(query), max_chars, &folder())
}

/// Slices a string by UTF-16 code-unit offsets (the wire span unit).
fn slice_utf16(text: &str, start: usize, end: usize) -> String {
    text.encode_utf16()
        .skip(start)
        .take(end.saturating_sub(start))
        .map(|unit| {
            char::decode_utf16([unit])
                .next()
                .and_then(Result::ok)
                .unwrap_or('\u{FFFD}')
        })
        .collect()
}

#[test]
fn query_terms_split_on_whitespace_and_keep_quoted_spans() {
    assert!(compile("   ").is_none());
    assert!(compile("\"\"").is_none());
    assert_eq!(
        compile("Foo foo \"exact  one\" \"open phrase")
            .expect("compiled")
            .terms
            .iter()
            .map(|term| term.folded.clone())
            .collect::<Vec<_>>(),
        vec!["foo", "exact one", "open phrase"]
    );
    let cjk = compile("会话 ab").expect("compiled");
    assert!(cjk.trigrams.is_none());
    assert_eq!(cjk.terms[0].length, 2);
    assert_eq!(cjk.terms[1].length, 2);
    assert!(compile("a \"b\"c").expect("compiled").trigrams.is_none());
}

#[test]
fn trigrams_and_long_terms_are_sampled() {
    assert_eq!(
        compile("edle-1973").expect("compiled").trigrams.as_deref(),
        Some("\"edl\" AND \"dle\" AND \"le-\" AND \"e-1\" AND \"-19\" AND \"197\" AND \"973\"")
    );
    assert_eq!(
        compile("say \"q\"\"x\"")
            .expect("compiled")
            .trigrams
            .as_deref(),
        Some("\"say\"")
    );
    assert_eq!(
        compile("a\"\"\"b").expect("compiled").trigrams.as_deref(),
        Some("\"a\"\"\"\"\" AND \"\"\"\"\"\"\"\" AND \"\"\"\"\"b\"")
    );
    let long = compile("abcdefghijklmnopqrstuvwxyz0123456789")
        .expect("compiled")
        .trigrams
        .expect("trigrams");
    let grams: Vec<&str> = long.split(" AND ").collect();
    assert!(grams.len() <= 25);
    assert_eq!(grams[0], "\"abc\"");
    assert_eq!(*grams.last().expect("last"), "\"789\"");
}

#[test]
fn verification_requires_every_term_as_a_folded_substring() {
    assert!(hit("rare-needle-19739", "edle-1973").is_some());
    assert!(hit("Straße", "STRASSE").is_some());
    assert!(hit("abc", "abcd").is_none());
    assert!(hit("alpha beta", "alpha gamma").is_none());
}

#[test]
fn occurrence_counts_and_word_boundaries_match_dsh() {
    let matched = hit("latest contest test", "test").expect("hit");
    assert_eq!(
        (matched.hits, matched.words.clone(), matched.whole),
        (3, vec![2], false)
    );
    assert_eq!(hit("latest", "test").expect("hit").words, vec![0]);
    assert_eq!(hit("testing", "test").expect("hit").words, vec![1]);
    let whole = hit("test", "test").expect("hit");
    assert!(whole.whole);
    assert_eq!(whole.words, vec![2]);
    assert_eq!(hit("a.b", ".").expect("hit").words, vec![2]);
    assert_eq!(hit("x😀y", "😀").expect("hit").words, vec![2]);
    assert_eq!(hit("😀b c", "b").expect("hit").words, vec![2]);
    assert_eq!(hit("𝒜b", "b").expect("hit").words, vec![0]);
    assert_eq!(hit("你好世界", "好世").expect("hit").words, vec![0]);
    assert_eq!(
        hit("missingDescription", "missing script")
            .expect("hit")
            .words,
        vec![1, 0]
    );
    let both = hit("Missing Script", "missing script").expect("hit");
    assert!(both.whole);
    assert_eq!(both.words, vec![2, 2]);
}

#[test]
fn runs_and_stretches_measure_like_dsh() {
    let matched = hit("ERR_NO_SCRIPT  Missing script: dev", "missing script: dev").expect("hit");
    assert_eq!((matched.run, matched.span, matched.query), (17, 19, 17));
    let reversed = hit("script then missing", "missing script").expect("hit");
    assert_eq!((reversed.run, reversed.span), (7, 19));
    let gap = hit("missing the script", "missing script").expect("hit");
    assert_eq!((gap.run, gap.span), (7, 18));
    assert_eq!(
        hit("missing - script", "missing script").expect("hit").run,
        13
    );
    assert_eq!(
        hit("missing ---- script", "missing script")
            .expect("hit")
            .run,
        7
    );
    let repeated = hit("alpha alpha beta", "alpha beta").expect("hit");
    assert_eq!((repeated.hits, repeated.run, repeated.span), (3, 9, 10));
    assert_eq!(hit("beta alpha alpha", "alpha beta").expect("hit").span, 10);
    let spread = hit("alpha alpha x beta", "alpha beta").expect("hit");
    assert_eq!((spread.run, spread.span), (5, 12));
    assert_eq!(
        hit("alpha x beta alpha x x beta", "alpha beta")
            .expect("hit")
            .span,
        10
    );
    assert_eq!(hit(&"x ".repeat(300), "x").expect("hit").hits, 300);
    let single = hit("a needle b", "needle").expect("hit");
    assert_eq!((single.run, single.span, single.query), (6, 6, 6));
}

#[test]
fn full_fold_describes_text_beyond_lowercase() {
    let matched = hit("strasse Straße", "strasse").expect("hit");
    assert_eq!(matched.hits, 2);
    assert_eq!(matched.length, "strasse strasse".len());
    assert_eq!(excerpt("strasse Straße", "strasse", 40).1.len(), 2);
}

#[test]
fn ranking_prefers_whole_matches_words_occurrences_and_shorter_text() {
    let score = |text: &str, query: &str| match_score(&hit(text, query).expect("hit"));
    assert!(score("test", "test") > score("test run", "test"));
    assert!(score("a test b", "test") > score("a latest b", "test"));
    assert!(score("test test", "test") > score("test word", "test"));
    assert!(score("test", "test") > score(&format!("test {}", "x".repeat(5000)), "test"));
    assert!(
        score("missing script", "missing script") > score("missing the script", "missing script")
    );
    assert!(
        score("missing the script", "missing script")
            > score(
                &format!("missing {}script", "x ".repeat(200)),
                "missing script"
            )
    );
    assert!(
        score("the missing script", "missing script")
            > score("missingDescription", "missing script")
    );
}

#[test]
fn excerpts_highlight_every_occurrence_in_utf16_offsets() {
    assert_eq!(excerpt("", "a", 20), (String::new(), vec![]));
    assert_eq!(
        excerpt("Straße und Strasse", "strasse", 40),
        (
            "Straße und Strasse".to_owned(),
            vec![
                SessionSearchHighlightSpan { start: 0, end: 6 },
                SessionSearchHighlightSpan { start: 11, end: 18 },
            ]
        )
    );
    assert_eq!(
        excerpt("İstanbul", "i̇st", 40),
        (
            "İstanbul".to_owned(),
            vec![SessionSearchHighlightSpan { start: 0, end: 3 }]
        )
    );
    assert_eq!(excerpt("abc", "zz", 20), ("abc".to_owned(), vec![]));
    assert_eq!(
        excerpt("abcd xyz", "ab bc abc cd xy z", 40).1,
        vec![
            SessionSearchHighlightSpan { start: 0, end: 4 },
            SessionSearchHighlightSpan { start: 5, end: 8 },
        ]
    );
}

#[test]
fn excerpts_center_on_the_longest_run_and_bound_long_text() {
    let text = format!(
        "run dev here {}error: missing script dev {}",
        "z ".repeat(60),
        "w ".repeat(60)
    );
    let (snippet, highlights) = excerpt(&text, "missing script dev", 40);
    assert!(snippet.contains("missing script dev"));
    let marked: Vec<String> = highlights
        .iter()
        .map(|span| slice_utf16(&snippet, span.start, span.end))
        .collect();
    assert_eq!(marked, vec!["missing", "script", "dev"]);
    let scattered = excerpt(
        &format!("alpha {}beta x alpha {}", "q ".repeat(60), "r ".repeat(60)),
        "alpha beta",
        30,
    );
    assert!(scattered.0.contains("beta x alpha"));
    let long = format!("{}needle {}", "x ".repeat(40), "y ".repeat(40));
    let middle = excerpt(&long, "needle", 30);
    assert_eq!(middle.0.chars().count(), 30);
    assert!(middle.0.starts_with('…') && middle.0.ends_with('…'));
    let span = middle.1[0];
    assert_eq!(slice_utf16(&middle.0, span.start, span.end), "needle");
    let tail = excerpt(&format!("{}end", "z ".repeat(40)), "end", 12);
    assert!(tail.0.starts_with('…') && tail.0.ends_with("end"));
    assert_eq!(tail.0.chars().count(), 12);
    let head = excerpt(&format!("😀needle {}", "w ".repeat(30)), "needle", 10);
    assert_eq!(head.0, "😀needle w…");
    assert_eq!(
        head.1,
        vec![SessionSearchHighlightSpan { start: 2, end: 8 }]
    );
    assert_eq!(
        excerpt(&"a".repeat(50), "zz", 10).0,
        format!("{}…", "a".repeat(9))
    );
}
