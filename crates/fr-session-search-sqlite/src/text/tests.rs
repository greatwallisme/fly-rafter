use super::*;

#[test]
fn folding_matches_the_dsh_cases() {
    let folder = TextFolder::new();
    assert_eq!(folder.fold_text("Straße ẞ STRASSE"), "strasse ss strasse");
    assert_eq!(folder.fold_text("ΣΊΣΥΦΟΣ"), "σίσυφοσ");
    assert_eq!(folder.fold_text("ＡＰＩ ① ﬁle"), "api 1 file");
    assert_eq!(folder.fold_text("İ"), "i\u{307}");
    assert_eq!(folder.fold_text("sık SIK"), "sık sik");
    assert_eq!(folder.fold_text("Ꭰꭰ"), "ᎠᎠ");
    assert_eq!(folder.fold_text("Hello 你好"), "hello 你好");
    assert_eq!(folder.fold_text(""), "");
    assert_eq!(folder.fold_text("𝒜😀b"), "a😀b");
}

#[test]
fn folds_beyond_lowercase_reports_special_text() {
    let folder = TextFolder::new();
    assert!(!folder.folds_beyond_lowercase("Plain ASCII"));
    assert!(!folder.folds_beyond_lowercase("你好 Café"));
    assert!(folder.folds_beyond_lowercase("Straße"));
    assert!(folder.folds_beyond_lowercase("ΟΔΟΣ"));
    assert!(folder.folds_beyond_lowercase("é😀"));
}

#[test]
fn cjk_grams_index_bigrams_and_the_last_character() {
    assert_eq!(cjk_grams("ab 会话搜索 x 好"), "会话 话搜 搜索 索 好");
    assert_eq!(cjk_grams("no cjk"), "");
    assert!(is_cjk("会话"));
    assert!(!is_cjk("会a"));
}

#[test]
fn stored_text_compresses_long_text() {
    assert_eq!(
        encode_stored_text("short", 2048),
        StoredText::Text("short".to_owned())
    );
    let repetitive = "abc ".repeat(1000);
    assert_eq!(
        encode_stored_text(&repetitive, 0),
        StoredText::Text(repetitive.clone())
    );
    let packed = encode_stored_text(&repetitive, 2048);
    assert!(matches!(packed, StoredText::Blob(_)));
    assert_eq!(decode_stored_text(&packed), repetitive);
}

#[test]
fn fold_with_offsets_maps_every_folded_unit() {
    let folder = TextFolder::new();
    let mapped = folder.fold_with_offsets("aß😀");
    assert_eq!(mapped.folded, "ass😀");
    assert_eq!(mapped.starts, vec![0, 1, 1, 2, 2, 4]);
    assert_eq!(mapped.ends, vec![1, 2, 2, 4, 4, 4]);
}

#[test]
fn clean_text_stores_nfc_with_collapsed_whitespace() {
    assert_eq!(clean_text("  e\u{301}t\u{e9}\n\n\tdone\0x  "), "été done x");
    assert_eq!(code_point_length("a😀"), 2);
}
