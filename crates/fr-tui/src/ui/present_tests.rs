use super::{display_width, tool_argument_summary, tool_lines};
use crate::env::ColorMode;
use crate::model::Model;
use crate::model::ToolCard;
use crate::theme::Palette;
use serde_json::json;

fn present_card(files: &serde_json::Value, result: Option<&str>, error: Option<bool>) -> ToolCard {
    ToolCard {
        call_id: "present-1".to_owned(),
        name: "present".to_owned(),
        arguments: json!({ "files": files }).to_string(),
        created_ms: 1,
        started_ms: Some(1),
        finished_ms: Some(2),
        error,
        result: result.map(str::to_owned),
        expanded: false,
    }
}

fn malformed_card(arguments: &serde_json::Value, result: &str) -> ToolCard {
    ToolCard {
        call_id: "present-2".to_owned(),
        name: "present".to_owned(),
        arguments: arguments.to_string(),
        created_ms: 1,
        started_ms: Some(1),
        finished_ms: Some(2),
        error: Some(false),
        result: Some(result.to_owned()),
        expanded: false,
    }
}

fn rendered(card: &ToolCard, expanded: bool) -> String {
    let palette = Palette::default();
    let mode = ColorMode::Sixteen;
    let model = Model::new("s", "/work");
    let mut card = card.clone();
    card.expanded = expanded;
    tool_lines(&model, &card, 0, &palette, mode, 80)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn present_summary_lists_short_file_names_and_counts_many() {
    let two = present_card(
        &json!([
            {"path": "/work/out/report.md"},
            {"path": "/work/data/data.csv"}
        ]),
        None,
        None,
    );
    assert_eq!(
        tool_argument_summary(&two).as_deref(),
        Some("report.md, data.csv")
    );

    let many = present_card(
        &json!([
            {"path": "/w/a.md"},
            {"path": "/w/b.md"},
            {"path": "/w/c.md"},
            {"path": "/w/d.md"},
            {"path": "/w/e.md"}
        ]),
        None,
        None,
    );
    assert_eq!(tool_argument_summary(&many).as_deref(), Some("5 files"));

    let windows = present_card(&json!([{"path": "C:\\out\\deck.pptx"}]), None, None);
    assert_eq!(
        tool_argument_summary(&windows).as_deref(),
        Some("deck.pptx")
    );
}

#[test]
fn present_summary_truncates_long_paths_to_eighty_columns() {
    let long = format!("/work/{}", "a".repeat(120));
    let card = present_card(&json!([{"path": long}]), None, None);
    let summary = tool_argument_summary(&card).expect("present summary");
    assert!(display_width(&summary) <= 80, "{summary}");
    assert!(summary.ends_with('…'), "{summary}");
}

#[test]
fn present_collapsed_body_shows_preview_hint_and_expands_each_file() {
    let single = present_card(
        &json!([{"path": "/work/out/report.md", "description": "Final\nreport"}]),
        Some("Presented /work/out/report.md"),
        Some(false),
    );
    let collapsed = rendered(&single, false);
    assert!(
        collapsed.contains("  /work/out/report.md · ctrl+o expand"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("Final report"), "{collapsed}");
    let expanded = rendered(&single, true);
    assert!(expanded.contains("  /work/out/report.md"), "{expanded}");
    assert!(expanded.contains("    Final report"), "{expanded}");

    let pair = present_card(
        &json!([{"path": "/work/a.md"}, {"path": "/work/b.md"}]),
        Some("Presented /work/a.md\nPresented /work/b.md"),
        Some(false),
    );
    let collapsed = rendered(&pair, false);
    assert!(
        collapsed.contains("  … 2 files · ctrl+o expand"),
        "{collapsed}"
    );
    let expanded = rendered(&pair, true);
    assert!(expanded.contains("  /work/a.md"), "{expanded}");
    assert!(expanded.contains("  /work/b.md"), "{expanded}");
}

#[test]
fn present_expanded_body_caps_large_file_lists() {
    let files: Vec<serde_json::Value> = (1..=105)
        .map(|index| json!({"path": format!("/work/file-{index:03}.md")}))
        .collect();
    let card = present_card(&json!(files), Some("Presented"), Some(false));
    let expanded = rendered(&card, true);
    assert!(expanded.contains("  /work/file-001.md"), "{expanded}");
    assert!(expanded.contains("  /work/file-100.md"), "{expanded}");
    assert!(!expanded.contains("  /work/file-101.md"), "{expanded}");
    assert!(expanded.contains("  … +5 more files"), "{expanded}");
}

#[test]
fn present_error_and_malformed_arguments_keep_the_generic_body() {
    let error_text = "line one\nline two\nline three\nline four";
    let failed = present_card(
        &json!([{"path": "/work/report.md", "description": "Final report"}]),
        Some(error_text),
        Some(true),
    );
    let collapsed = rendered(&failed, false);
    assert!(
        collapsed.contains("line one") && collapsed.contains("line three"),
        "{collapsed}"
    );
    assert!(
        collapsed.contains("… +1 more lines · ctrl+o expand"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("Final report"), "{collapsed}");
    let expanded = rendered(&failed, true);
    assert!(expanded.contains("line four"), "{expanded}");
    assert!(!expanded.contains("Final report"), "{expanded}");

    let palette = Palette::default();
    let model = Model::new("s", "/work");
    let mut failed_card = failed;
    failed_card.expanded = true;
    let lines = tool_lines(&model, &failed_card, 0, &palette, ColorMode::Sixteen, 80);
    assert!(
        lines.iter().flat_map(|line| line.spans.iter()).any(|span| {
            span.content.contains("line one") && span.style.fg == Some(palette.error)
        }),
        "the error result keeps the error colour"
    );

    let malformed = malformed_card(&json!({"not_files": true}), "first\nsecond\nthird");
    let collapsed = rendered(&malformed, false);
    assert!(
        collapsed.contains("… 3 lines · ctrl+o expand"),
        "{collapsed}"
    );
    let expanded = rendered(&malformed, true);
    assert!(
        expanded.contains("  first") && expanded.contains("  third"),
        "{expanded}"
    );
}
