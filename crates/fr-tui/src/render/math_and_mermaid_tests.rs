use std::fmt::Write as _;

use super::markdown::{MdColors, render_markdown, render_markdown_with};

fn line_text(line: &ratatui::text::Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn joined(source: &str) -> String {
    render_markdown(source)
        .lines
        .iter()
        .map(line_text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn inline_latex_renders_unicode_scripts_fractions_and_symbols() {
    let out = joined("$E = mc^2$ and $x_i + \\alpha$ and $\\frac{a+b}{c}$ and $\\sqrt{x^2+1}$");
    assert!(out.contains("E = mc²"), "{out}");
    assert!(out.contains("xᵢ + α"), "{out}");
    assert!(out.contains("(a+b)/c"), "{out}");
    assert!(out.contains("√(x²+1)"), "{out}");
    assert!(
        !out.contains("\\frac"),
        "latex commands are consumed: {out}"
    );
}

#[test]
fn display_latex_renders_separate_styled_lines() {
    let out = render_markdown("Before\n\n$$\n\\int_0^1 x\\,dx\n$$\n\nAfter");
    let lines: Vec<String> = out.lines.iter().map(line_text).collect();
    let rendered = lines.join("\n");
    assert!(rendered.contains("∫₀¹ x dx"), "{rendered}");
    assert!(rendered.contains("Before") && rendered.contains("After"));
    let math_line = out
        .lines
        .iter()
        .find(|line| line_text(line).contains("∫₀¹"))
        .expect("math line");
    let span = &math_line.spans[0];
    assert_ne!(
        span.style,
        ratatui::style::Style::default(),
        "math gets a semantic style"
    );
}

#[test]
fn math_inside_code_and_escaped_dollars_are_left_untouched() {
    let out = joined("`$x^2$` and \\$5 and $y$");
    assert!(out.contains("$x^2$"), "inline code stays verbatim: {out}");
    assert!(out.contains("$5"), "escaped dollar stays visible: {out}");
    assert!(out.contains('y'), "{out}");

    let code = render_markdown("```text\n$x^2$\n```");
    let rendered: String = code
        .lines
        .iter()
        .map(line_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("$x^2$"), "{rendered}");
}

#[test]
fn math_is_rendered_inside_table_cells_without_markers() {
    let out = render_markdown_with(
        "| expr | meaning |\n|---|---|\n| $x^2$ | square |\n",
        MdColors::default(),
        80,
    );
    let rendered: String = out
        .lines
        .iter()
        .map(line_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("x²"), "{rendered}");
    assert!(
        !rendered.contains('\u{e000}') && !rendered.contains('\u{e001}'),
        "math markers never reach the screen: {rendered}"
    );
}

#[test]
fn mermaid_flowchart_horizontal_renders_labels_and_arrows() {
    let out =
        joined("```mermaid\nflowchart LR\n  A[Start] --> B[Stop]\n  B -->|retry| C[Retry]\n```\n");
    assert!(out.contains("Start"), "{out}");
    assert!(out.contains("Stop"), "{out}");
    assert!(out.contains("Retry"), "{out}");
    assert!(out.contains("──▶"), "{out}");
    assert!(out.contains("retry"), "{out}");
    assert!(!out.contains("flowchart"), "{out}");
    assert!(!out.contains("-->"), "{out}");
}

#[test]
fn mermaid_flowchart_vertical_draws_stacked_boxes() {
    let out = joined("```mermaid\ngraph TD\n  A[Build] --> B[Test]\n  B --> C[Ship]\n```\n");
    assert!(out.contains("│ Build │"), "{out}");
    assert!(out.contains("│ Test │"), "{out}");
    assert!(out.contains("│ Ship │"), "{out}");
    assert!(out.contains("▼"), "{out}");
    assert!(!out.contains("graph TD"), "{out}");
}

#[test]
fn mermaid_sequence_diagram_renders_participants_and_messages() {
    let out = joined(
        "```mermaid\nsequenceDiagram\n  participant A as Alice\n  participant B as Bob\n  A->>B: Hello\n  B-->>A: Hi\n  Note over A,B: done\n```\n",
    );
    assert!(out.contains("[Alice]"), "{out}");
    assert!(out.contains("[Bob]"), "{out}");
    assert!(out.contains("Alice → Bob: Hello"), "{out}");
    assert!(out.contains("Bob ⇢ Alice: Hi"), "{out}");
    assert!(out.contains("note over A,B: done"), "{out}");
}

#[test]
fn unsupported_mermaid_falls_back_to_code_block_text() {
    let out = joined("```mermaid\npie\n  \"Dogs\": 40\n```\n");
    assert!(out.contains("pie"), "fallback keeps source visible: {out}");
    assert!(out.contains("Dogs"), "{out}");
}

#[test]
fn mermaid_accepts_arrows_without_spaces_and_streams_partial_blocks() {
    let out = joined("```mermaid\nflowchart LR\n  A-->B\n```\n");
    assert!(out.contains('A') && out.contains('B'), "{out}");
    assert!(out.contains("──▶"), "{out}");

    let partial = joined("```mermaid\nflowchart LR\n  A[Start] -->");
    assert!(
        partial.contains("Start"),
        "partial block stays visible: {partial}"
    );
    let partial_source = joined("```mermaid\nflowchart");
    assert!(partial_source.contains("flowchart"), "{partial_source}");
}

#[test]
fn raw_marker_characters_in_model_text_are_not_mistaken_for_math() {
    let out = joined("before \u{e000}spoof\u{e001} after");
    assert!(
        !out.contains('\u{e000}') && !out.contains('\u{e001}'),
        "{out}"
    );
    assert!(out.contains("spoof"), "user text survives: {out}");
}

#[test]
fn mermaid_flowchart_handles_source_and_target_groups() {
    let out = joined("```mermaid\nflowchart LR\n  A[Start] --> B[Left] & C[Right]\n```\n");
    assert!(out.contains("Start ──▶ Left"), "{out}");
    assert!(out.contains("Start ──▶ Right"), "{out}");
    let source_group = joined("```mermaid\nflowchart LR\n  A[One] & B[Two] --> C[End]\n```\n");
    assert!(source_group.contains("One ──▶ End"), "{source_group}");
    assert!(source_group.contains("Two ──▶ End"), "{source_group}");
}

#[test]
fn latex_preprocess_respects_link_destinations_autolinks_and_indented_code() {
    let link = joined("[x](https://example.com/$a$)");
    assert!(link.contains("https://example.com/$a$"), "{link}");
    assert!(
        !link.contains('\u{e000}') && !link.contains('\u{e001}'),
        "{link}"
    );
    let autolink = joined("<https://example.com/$a$>");
    assert!(!autolink.contains('\u{e000}'), "{autolink}");
    let indented = joined("    $\\alpha$\n\n$x$");
    assert!(
        indented.contains("$\\alpha$"),
        "indented code stays literal: {indented}"
    );
    assert!(
        indented.contains('x'),
        "following math still renders: {indented}"
    );
    let inline_fence = joined("```cargo test``` runs\n\n$x^2$");
    assert!(
        inline_fence.contains("x²"),
        "inline code line is not a fence: {inline_fence}"
    );
}

#[test]
fn mermaid_handles_unicode_edge_labels_and_semicolon_statements() {
    let unicode = joined("```mermaid\nflowchart LR\n  A -->|重试| B\n```\n");
    assert!(
        unicode.contains("重试") && unicode.contains('B'),
        "{unicode}"
    );
    assert!(unicode.contains('A') && unicode.contains('B'), "{unicode}");

    let multi = joined("```mermaid\nflowchart LR\n  A-->B; B-->C\n```\n");
    assert!(multi.contains("A ──▶ B"), "{multi}");
    assert!(multi.contains("B ──▶ C"), "{multi}");
    assert!(multi.contains('C'), "{multi}");
}

#[test]
fn streaming_block_ranges_keep_display_math_whole() {
    let source = "intro\n\n$$\na\n\nb\n$$\n\noutro";
    let ranges = super::markdown::top_level_block_ranges(source);
    let math_start = source.find("$$").expect("math start");
    let math_end = source.rfind("$$").expect("math end") + 2;
    assert!(
        ranges
            .iter()
            .any(|range| range.start <= math_start && range.end >= math_end),
        "math span sits in one range: {ranges:?}"
    );
    let partial = "$$\na\n\nb";
    let partial_ranges = super::markdown::top_level_block_ranges(partial);
    assert!(
        partial_ranges
            .last()
            .is_some_and(|range| range.end == partial.len()),
        "{partial_ranges:?}"
    );
}

#[test]
fn latex_reference_definitions_and_mermaid_label_semicolons_survive() {
    let reference = joined("[x][id]\n\n[id]: https://example.com/$a$\n");
    assert!(
        !reference.contains('\u{e000}') && !reference.contains('\u{e001}'),
        "{reference}"
    );
    let labels = joined("```mermaid\nflowchart LR\n  A[\"one; two\"] --> B[three]\n```\n");
    assert!(labels.contains("one; two"), "{labels}");
    assert!(labels.contains("three"), "{labels}");
}

#[test]
fn latex_text_content_is_not_reinterpreted_as_markdown() {
    let html = joined("$\\text{a<b>c}$");
    assert!(html.contains("a<b>c"), "{html}");
    let underscores = joined("$\\text{x_y_z}$");
    assert!(underscores.contains("x_y_z"), "{underscores}");
    let emphasis = joined("$\\text{a*b*c}$");
    assert!(emphasis.contains("a*b*c"), "{emphasis}");
}

#[test]
fn latex_spacing_commands_do_not_leak_raw_tex() {
    let out = joined("$\\quad$ and $\\displaystyle$");
    assert!(!out.contains("quad"), "{out}");
    assert!(!out.contains("displaystyle"), "{out}");
}

#[test]
fn latex_sqrt_index_is_rendered() {
    let out = joined("$\\sqrt[\\alpha]{x}$");
    assert!(out.contains("α√x"), "{out}");
    let fraction = joined("$\\sqrt[\\frac{1}{2}]{x}$");
    assert!(fraction.contains("(1/2)√x"), "{fraction}");
}

#[test]
fn latex_nested_environments_balance_and_render_inner_cells() {
    let out = joined(
        "$\\begin{pmatrix} a & \\begin{pmatrix} b & c \\\\ d & e \\end{pmatrix} \\\\ f & g \\end{pmatrix}$",
    );
    assert!(out.contains("a │"), "{out}");
    assert!(out.contains("d │ e"), "{out}");
    assert!(!out.contains("begin"), "{out}");
    assert!(!out.contains("end"), "{out}");
}

#[test]
fn deeply_nested_latex_braces_do_not_overflow_the_stack() {
    let nested = format!("${}$", "{".repeat(2_000));
    let out = render_markdown(&nested);
    assert!(out.lines.len() <= 2, "bounded output: {}", out.lines.len());
}

#[test]
fn long_unclosed_backtick_runs_stay_linear() {
    let source = format!("a{}", "`".repeat(20_000));
    let out = joined(&source);
    assert!(
        out.len() < source.len() * 2,
        "output stays linear: {}",
        out.len()
    );
}

#[test]
fn mermaid_long_edge_chain_parses_without_quadratic_copying() {
    let mut body = String::from("flowchart LR\n  N0");
    for index in 1..600 {
        let _ = write!(body, "-->N{index}");
    }
    let out = joined(&format!("```mermaid\n{body}\n```\n"));
    assert!(out.contains("N0 ──▶ N1"), "{}", &out[..out.len().min(200)]);
    assert!(out.contains("N599"), "{}", &out[..out.len().min(200)]);
}

#[test]
fn latex_environment_names_keep_following_math_outside_the_cells() {
    let out = joined("$$\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix} + x$$");
    assert!(out.contains("( a │ b )"), "{out}");
    assert!(out.contains("( c │ d ) + x"), "{out}");
    assert!(!out.contains("d + x"), "trailing math stays outside: {out}");
    assert!(!out.contains("matrix"), "env name is consumed: {out}");
}

#[test]
fn latex_display_matrix_keeps_its_rows() {
    let out = render_markdown("$$\\begin{pmatrix}1&2\\\\3&4\\end{pmatrix}$$");
    let lines: Vec<String> = out.lines.iter().map(line_text).collect();
    assert!(
        lines.iter().any(|line| line == "( 1 │ 2 )"),
        "first row: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line == "( 3 │ 4 )"),
        "second row: {lines:?}"
    );
}

#[test]
fn latex_deep_command_recursion_is_bounded() {
    let fracs = format!("${}$", "\\frac".repeat(1_000));
    let out = render_markdown(&fracs);
    assert!(out.lines.len() <= 2, "bounded frac output: {:?}", out.lines);
}

#[test]
fn latex_deep_sqrt_index_recursion_is_bounded() {
    let sqrt = format!("${}x{}$", "\\sqrt[".repeat(4_000), "]{x}".repeat(4_000));
    let out = render_markdown(&sqrt);
    assert!(out.lines.len() <= 4, "bounded sqrt output: {:?}", out.lines);
}

#[test]
fn latex_deep_environment_recursion_is_bounded() {
    let env = format!("${}x{}$", "\\begin{a}".repeat(500), "\\end{a}".repeat(500));
    let out = render_markdown(&env);
    assert!(
        out.lines.len() <= 1_000,
        "bounded environment output: {} lines",
        out.lines.len()
    );
}

#[test]
fn latex_code_span_with_embedded_backticks_is_untouched() {
    let out = joined("`a``` $x^2$`");
    assert!(out.contains("$x^2$"), "code math stays literal: {out}");
    assert!(
        !out.contains("x²"),
        "math inside code is not rendered: {out}"
    );
}

#[test]
fn display_math_ranges_ignore_bare_backticks_and_non_math_destinations() {
    let stray = "It`s wrong.\n\n$$\na + b\n\nc + d\n$$\n";
    let ranges = super::markdown::top_level_block_ranges(stray);
    let start = stray.find("$$").expect("math start");
    let end = stray.rfind("$$").expect("math end") + 2;
    assert!(
        ranges
            .iter()
            .any(|range| range.start <= start && range.end >= end),
        "stray backtick must not hide the math block: {ranges:?}"
    );

    let escaped = "Cost \\$$x^2$\n\nsecond paragraph\n";
    let ranges = super::markdown::top_level_block_ranges(escaped);
    assert_eq!(
        ranges.len(),
        2,
        "escaped dollar plus inline math is not display math: {ranges:?}"
    );

    let link = "[x](https://example.com/$$a)\n\nsecond paragraph\n";
    let ranges = super::markdown::top_level_block_ranges(link);
    assert_eq!(
        ranges.len(),
        2,
        "link destination is not display math: {ranges:?}"
    );
}

#[test]
fn mermaid_partial_parse_falls_back_to_source() {
    let out = joined("```mermaid\nflowchart LR\n  A <--> B\n```\n");
    assert!(
        out.contains("A <--> B"),
        "source fallback stays visible: {out}"
    );
    assert!(out.contains("flowchart LR"), "{out}");
}

#[test]
fn mermaid_comment_before_header_is_skipped() {
    let out = joined(
        "```mermaid\n%%{init: {'theme': 'dark'}}%%\nflowchart LR\n  A[Start] --> B[Stop]\n```\n",
    );
    assert!(out.contains("Start ──▶ Stop"), "{out}");
    assert!(!out.contains("init"), "{out}");
}

#[test]
fn mermaid_vertical_cjk_box_width_and_reversed_dashed_arrow() {
    let cjk = joined("```mermaid\nflowchart TD\n  A[登录] --> B[完成]\n```\n");
    let box_lines: Vec<&str> = cjk.lines().collect();
    let border = box_lines
        .iter()
        .find(|line| line.starts_with('┌'))
        .copied()
        .expect("border");
    let content = box_lines
        .iter()
        .find(|line| line.contains("登录"))
        .copied()
        .expect("content");
    assert_eq!(
        unicode_width::UnicodeWidthStr::width(border),
        unicode_width::UnicodeWidthStr::width(content),
        "CJK box border aligns: {cjk}"
    );
    let reversed = joined("```mermaid\nflowchart RL\n  A -.-> B\n```\n");
    assert!(reversed.contains("B ◀┄┄ A"), "{reversed}");
}

#[test]
fn unclosed_math_delimiters_stay_literal() {
    let source = format!("{} tail", "\\[".repeat(2_000));
    let out = joined(&source);
    assert!(out.contains("tail"), "{out}");
    assert!(
        out.matches('[').count() >= 2_000,
        "each escaped opener stays literal: {}",
        out.matches('[').count()
    );
}
