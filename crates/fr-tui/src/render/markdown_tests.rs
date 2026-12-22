#![expect(
    clippy::assert_is_empty,
    reason = "the empty-output assertions are the test's point"
)]
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;

use super::markdown::{
    LineBuilder, MdColors, code_line_spans, render_markdown, render_markdown_with,
};

/// Plain text of a line, spans concatenated.
fn text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

fn italic() -> Style {
    Style::new().add_modifier(Modifier::ITALIC)
}

fn cyan() -> Style {
    Style::new().fg(Color::Cyan)
}

fn green() -> Style {
    Style::new().fg(Color::Green)
}

fn heading1() -> Style {
    Style::new()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
        .add_modifier(Modifier::UNDERLINED)
}

fn heading2() -> Style {
    Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
}

fn heading3() -> Style {
    Style::new()
        .fg(Color::DarkGray)
        .add_modifier(Modifier::BOLD)
}

#[test]
fn test_markdown_block_heading_bold_code_blockquote() {
    // Contract 131 + the 2026-08-31 rendering decision: headings lose
    // the raw `#` markers and read by the heading voice instead —
    // accent + bold (H1 underlined), H3+ one dimmer step. Inline `**`
    // is bold, a fenced code block is dim, a blockquote is green.
    let out = render_markdown("# 标题\n\n**加粗** 正文\n\n```rust\nfn main() {}\n```\n\n> 引用\n");
    let head = &out.lines[0];
    assert_eq!(text(head), "标题", "the raw `#` marker is consumed");
    assert_eq!(
        head.spans[0].style,
        heading1(),
        "heading text carries the heading voice"
    );

    let bold_line = &out.lines[1];
    assert_eq!(text(bold_line), "加粗 正文");
    assert_eq!(bold_line.spans[0].style, bold(), "`**bold**` is bold");

    let code = &out.lines[2];
    assert_eq!(text(code), "fn main() {}");
    let keyword = code
        .spans
        .iter()
        .find(|span| span.content == "fn")
        .expect("rust keyword span");
    assert_eq!(
        keyword.style,
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    );

    let quote = &out.lines[3];
    assert_eq!(text(quote), "引用");
    assert_eq!(quote.spans[0].style, green(), "blockquote is green");
}

#[test]
fn test_markdown_heading_hierarchy_levels() {
    // The hierarchy survives without the markers: H1/H2 use the bright
    // accent voice, H3+ steps down to dark gray.
    let out = render_markdown("# 一\n\n## 二\n\n### 三\n");
    assert_eq!(text(&out.lines[0]), "一");
    assert_eq!(out.lines[0].spans[0].style, heading1(), "H1 voice");
    assert_eq!(text(&out.lines[1]), "二");
    assert_eq!(out.lines[1].spans[0].style, heading2(), "H2 voice");
    assert_eq!(text(&out.lines[2]), "三");
    assert_eq!(out.lines[2].spans[0].style, heading3(), "H3 dimmed voice");
}

#[test]
fn test_markdown_table_renders_as_ruled_grid() {
    // The 2026-08-31 rendering decision (the pipe-row form read as
    // "not rendered"): a table draws as a ruled grid — borders on the
    // accent, cells padded to the widest entry per column, the header
    // bold and divided from the body. CJK cells pad by display width.
    let out = render_markdown(
        "| action | 作用 |\n| --- | --- |\n| `exec` | 远程执行命令 |\n| write | 写内容 |\n",
    );
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    assert_eq!(
        joined.len(),
        6,
        "top rule + header + divider + 2 rows + bottom rule: {joined:?}"
    );
    assert!(
        joined[0].starts_with('┌') && joined[0].ends_with('┐'),
        "top rule: {joined:?}"
    );
    assert!(
        joined[1].contains("action") && joined[1].contains("作用"),
        "header row keeps its cells: {joined:?}"
    );
    assert!(
        joined[2].starts_with('├') && joined[2].ends_with('┤'),
        "divider: {joined:?}"
    );
    assert!(
        joined[3].contains("exec") && joined[3].contains("远程执行命令"),
        "data row keeps its cells: {joined:?}"
    );
    assert!(
        joined[5].starts_with('└') && joined[5].ends_with('┘'),
        "bottom rule: {joined:?}"
    );
    // Column alignment: both data rows share the same border columns.
    let border_col = |row: &str| row.find('│');
    assert_eq!(
        border_col(&joined[3]),
        border_col(&joined[4]),
        "columns align across rows (CJK-aware padding): {joined:?}"
    );
    // Rules and rows are the same total width and the junctions sit on
    // the row border columns (the ragged-border defect: rules two cells
    // wider than rows).
    // Widths compare in DISPLAY cells (CJK counts 2): every rule must
    // span exactly the rows' cells, and the junction must sit on a row
    // border column.
    let cells = |row: &str| {
        row.chars()
            .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
            .sum::<usize>()
    };
    assert_eq!(
        cells(&joined[0]),
        cells(&joined[3]),
        "top rule display width == row width: {joined:?}"
    );
    assert_eq!(
        cells(&joined[2]),
        cells(&joined[3]),
        "divider display width == row width: {joined:?}"
    );
    assert_eq!(
        cells(&joined[5]),
        cells(&joined[3]),
        "bottom rule display width == row width: {joined:?}"
    );
    // The top rule's junction column must land on the row's last border.
    // The junction aligns with the INNER border between column 0 and
    // column 1: the row's second '│'.
    let second_border = joined[3]
        .match_indices('│')
        .nth(1)
        .map(|(pos, _)| pos)
        .expect("row has an inner border");
    let border_cells: usize = joined[3][..second_border]
        .chars()
        .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
        .sum();
    let junction_cells: usize = joined[0]
        .chars()
        .take_while(|ch| *ch != '┬')
        .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
        .sum();
    assert_eq!(
        junction_cells, border_cells,
        "junction sits on the row border column: {joined:?}"
    );
    // The header row is bold; a data row is not.
    assert!(
        out.lines[1].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert!(
        !out.lines[3].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
}

#[test]
fn test_markdown_inline_code_link_em() {
    // Contract 131: inline code is cyan, links are cyan+underlined,
    // emphasis is italic.
    let out = render_markdown("用 `git status` 看 [文档](https://x.dev) *注意*\n");
    let line = &out.lines[0];
    assert_eq!(
        text(line),
        "用 git status 看 文档 (https://x.dev) 注意",
        "markup delimiters are consumed and the link URL is shown"
    );
    let spans = &line.spans;
    let code_span = spans
        .iter()
        .find(|s| s.content == "git status")
        .expect("inline code span");
    assert_eq!(code_span.style, cyan(), "inline code is cyan");
    let link_span = spans
        .iter()
        .find(|s| s.content == "文档")
        .expect("link text span");
    assert_eq!(
        link_span.style,
        cyan().add_modifier(Modifier::UNDERLINED),
        "link is cyan + underlined"
    );
    let em_span = spans
        .iter()
        .find(|s| s.content == "注意")
        .expect("emphasis span");
    assert_eq!(em_span.style, italic(), "emphasis is italic");
    assert!(
        spans
            .iter()
            .any(|span| span.content.contains("https://x.dev")),
        "the URL is rendered after the link text"
    );
}

#[test]
fn markdown_renders_strikethrough_task_lists_and_language_comments() {
    let out = render_markdown("~~gone~~ stays\n\n- [x] done\n- [ ] todo\n");
    let joined: String = out.lines.iter().map(text).collect::<Vec<_>>().join("\n");
    assert!(
        joined.contains("gone") && joined.contains("stays"),
        "{joined}"
    );
    assert!(
        !joined.contains('~'),
        "strikethrough markers are consumed: {joined}"
    );
    let strike_span = out.lines[0]
        .spans
        .iter()
        .find(|span| span.content.contains("gone"))
        .expect("strike span");
    assert!(
        strike_span
            .style
            .add_modifier
            .contains(Modifier::CROSSED_OUT),
        "strikethrough text is crossed out"
    );
    assert!(joined.contains("[x] done"), "{joined}");
    assert!(joined.contains("[ ] todo"), "{joined}");

    let palette = MdColors::default();
    let rust = code_line_spans("let x = 1; // note", Some("rust"), palette);
    assert!(
        rust.iter()
            .any(|span| span.content == "let" && span.style.add_modifier.contains(Modifier::BOLD))
    );
    assert!(
        rust.iter().any(|span| span.content.contains("// note")
            && span.style.add_modifier.contains(Modifier::ITALIC)),
        "rust line comments are separate spans"
    );
    let python = code_line_spans("# note", Some("python"), palette);
    assert!(python.iter().any(|span| span.content.contains("# note")
        && span.style.add_modifier.contains(Modifier::ITALIC)));
    let python_let = code_line_spans("let x", Some("python"), palette);
    assert!(
        !python_let
            .iter()
            .any(|span| span.content == "let" && span.style.add_modifier.contains(Modifier::BOLD)),
        "rust keywords are not python keywords"
    );
    let bash = code_line_spans("if true; then # c", Some("bash"), palette);
    assert!(
        bash.iter()
            .any(|span| span.content == "if" && span.style.add_modifier.contains(Modifier::BOLD))
    );
    let typescript = code_line_spans("const x = 1; // c", Some("typescript"), palette);
    assert!(typescript.iter().any(
        |span| span.content == "const" && span.style.add_modifier.contains(Modifier::BOLD)
    ));
}

#[test]
fn markdown_highlights_code_and_shows_link_urls() {
    let out = render_markdown(
        "```rust\nlet answer = 42; // comment\nlet text = \"hello\";\n```\n\n[site](https://example.com)\n",
    );
    let code_text: Vec<String> = out.lines[..2].iter().map(text).collect();
    assert_eq!(code_text[0], "let answer = 42; // comment");
    let keyword = out.lines[0]
        .spans
        .iter()
        .find(|span| span.content == "let")
        .expect("keyword span");
    assert!(
        keyword.style.add_modifier.contains(Modifier::BOLD),
        "keywords are bold"
    );
    assert!(
        out.lines[0]
            .spans
            .iter()
            .any(|span| span.content.contains("// comment")),
        "comments are a separate span"
    );
    assert!(
        out.lines[1]
            .spans
            .iter()
            .any(|span| span.content == "\"hello\""),
        "strings are a separate span"
    );
    let link_line = out.lines.last().map(text).expect("link line");
    assert!(link_line.contains("site"), "{link_line}");
    assert!(link_line.contains("https://example.com"), "{link_line}");
}

#[test]
fn test_markdown_table_holdback_unclosed_off_screen_214() {
    test_markdown_table_holdback_unclosed_off_screen();
}

#[test]
fn test_markdown_table_holdback_unclosed_off_screen_167() {
    test_markdown_table_holdback_unclosed_off_screen();
}

#[test]
fn test_markdown_table_holdback_unclosed_off_screen() {
    // Contract 131: a source ending inside a table marks `table_open`
    // so the streaming caller keeps the half table off screen; a
    // closed table does not.
    let closed = render_markdown("| a | b |\n|---|---|\n| 1 | 2 |\n");
    assert!(!closed.table_open, "a complete table is not held back");
    assert!(
        text(&closed.lines[0]).starts_with('┌'),
        "the closed table drew its grid"
    );

    let truncated = render_markdown("| a | b |\n|---|---|\n| 1 | 2");
    assert!(
        truncated.table_open,
        "a table whose last data row is still streaming is held back"
    );
    let mid_separator = render_markdown("| a | b |\n|---");
    assert!(
        mid_separator.table_open,
        "a table whose separator row is incomplete is held back"
    );
    // A header row streamed before its separator never enters table
    // mode: pulldown-cmark renders it as a plain paragraph, but the
    // raw `|`-prefixed line must still be withheld (the header-only
    // half table). Without this the streaming screen flashes
    // `| half | table` before the separator and data rows arrive.
    let header_only = render_markdown("Here is the table:\n| half | table");
    assert!(
        header_only.table_open,
        "the header-only half table is a table in progress"
    );
    assert!(
        header_only
            .lines
            .iter()
            .all(|line| !text(line).contains("| half | table")),
        "the raw header row is withheld until the table closes"
    );

    // An unterminated fenced code block whose last line starts with `|`
    // is code, not a table: the predicate is fence-aware, so the code
    // line is neither reported as a table nor truncated away.
    let open_fence = render_markdown("run:\n```\n| grep foo\n");
    assert!(
        !open_fence.table_open,
        "a line inside an open code fence is not a streamed table"
    );
    assert!(
        open_fence
            .lines
            .iter()
            .any(|line| text(line).contains("grep foo")),
        "the code line survives: {open_fence:?}"
    );
}

#[test]
fn test_markdown_table_cells_share_a_row() {
    // Contract 167 (grid form): cells share one drawn row — never the
    // pre-167 shape where every cell collapsed onto its own stacked
    // line. Inline formatting inside a cell folds to plain text.
    let out = render_markdown("| a`x`b | c |\n|---|---|\n| **bold** | d |\n");
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    assert!(
        joined.iter().any(|l| l.contains("axb") && l.contains('│')),
        "code inside a cell folds into the drawn row: {joined:?}"
    );
    assert!(
        joined.iter().any(|l| l.contains("bold") && l.contains('│')),
        "strong inside a cell folds into the drawn row: {joined:?}"
    );
    assert!(
        !joined.iter().any(|l| l.contains('*')),
        "no markup asterisks leak: {joined:?}"
    );
}

#[test]
fn test_markdown_ordered_list_increments_item_numbers() {
    // The bug.md field report: `1. ... \n 2. ...` rendered every item
    // with the constant `1. ` prefix. An ordered list numbers each
    // item from the list's start number, incrementing per item.
    let out = render_markdown("1. 头部\n2. 尾部\n3. 其他\n");
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    assert_eq!(joined.len(), 3, "one line per item: {joined:?}");
    assert_eq!(
        joined[0], "1. 头部",
        "first item keeps start number: {joined:?}"
    );
    assert_eq!(joined[1], "2. 尾部", "second item increments: {joined:?}");
    assert_eq!(joined[2], "3. 其他", "third item increments: {joined:?}");
}

#[test]
fn test_markdown_ordered_list_start_number_and_nesting() {
    // pulldown-cmark carries the list's start number in
    // `Tag::List(Some(n))`; a list starting at 3 must render 3, 4.
    // An unordered list stays bullets, and a nested list pushes its
    // own numbering level.
    let out = render_markdown("3. 三\n4. 四\n");
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    assert_eq!(joined[0], "3. 三", "start number is honored: {joined:?}");
    assert_eq!(
        joined[1], "4. 四",
        "counting continues from start: {joined:?}"
    );

    let nested = render_markdown("1. 外\n   - 内一\n   - 内二\n2. 外二\n");
    let joined: Vec<String> = nested.lines.iter().map(text).collect();
    assert!(
        joined.iter().any(|l| l.starts_with("1. 外")),
        "outer item keeps its number: {joined:?}"
    );
    assert!(
        joined
            .iter()
            .filter(|l| l.contains("内"))
            .all(|l| l.contains('•')),
        "inner unordered items are bullets: {joined:?}"
    );
    assert!(
        joined.iter().any(|l| l.starts_with("2. 外二")),
        "outer numbering resumes after the nested list: {joined:?}"
    );
}

/// Display width of a line (spans concatenated, CJK counts 2).
fn display_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| super::markdown::cell_width(&span.content))
        .sum()
}

/// A three-column source whose intrinsic grid is 51 display cells.
const WIDE_TABLE: &str = "| 工具 | 作用 | 说明 |\n\
                          | --- | --- | --- |\n\
                          | exec | 远程执行命令 | 在目标机器上执行 shell 指令 |\n\
                          | write | 写入内容 | 覆盖或新建目标路径下的文件 |\n";

/// The per-column content widths the rendered grid declares: the run
/// lengths of the top rule minus the junction padding.
fn rule_widths(line: &Line<'_>) -> Vec<usize> {
    text(line)
        .split(['┌', '┬', '┐', '├', '┼', '┤', '└', '┴', '┘'])
        .filter(|run| !run.is_empty())
        .map(|run| run.chars().count() - 1)
        .collect()
}

#[test]
fn test_markdown_table_wide_width_byte_identical() {
    // Contract 214: with the content width at least the intrinsic grid,
    // the width-aware pass must not move a single byte — the legacy
    // entry (no width) and the width entry render identically.
    let legacy = render_markdown(WIDE_TABLE);
    let widthed = render_markdown_with(WIDE_TABLE, MdColors::default(), 200);
    assert_eq!(legacy.lines, widthed.lines, "wide render is byte-identical");
}

#[test]
fn test_markdown_table_narrow_rows_all_bordered() {
    let out = render_markdown_with(WIDE_TABLE, MdColors::default(), 40);
    assert!(out.lines.iter().any(|l| text(l).starts_with('│')));
    for line in &out.lines {
        let plain = text(line);
        assert!(
            display_width(line) <= 40,
            "every line fits the width: {plain:?}"
        );
        if plain.starts_with('│') {
            assert!(
                plain.ends_with('│'),
                "data rows close their grid: {plain:?}"
            );
        }
    }
}

#[test]
fn test_markdown_table_narrow_borders_align() {
    let out = render_markdown_with(WIDE_TABLE, MdColors::default(), 40);
    // Every line of the reflowed grid shares one border geometry: the
    // display offsets of the border glyphs must be identical across the
    // whole table (a wrapped row's continuation lines included).
    let borders_of = |line: &Line<'_>| -> Vec<usize> {
        let mut offsets = Vec::new();
        let mut cells = 0usize;
        for ch in text(line).chars() {
            if matches!(
                ch,
                '│' | '┌' | '┐' | '┬' | '├' | '┼' | '┤' | '└' | '┴' | '┘'
            ) {
                offsets.push(cells);
            }
            cells += super::markdown::char_width(ch);
        }
        offsets
    };
    let first = borders_of(&out.lines[0]);
    assert!(first.len() > 2, "grid has interior borders: {first:?}");
    for line in &out.lines {
        assert_eq!(
            borders_of(line),
            first,
            "border columns align: {:?}",
            text(line)
        );
    }
}

#[test]
fn test_markdown_table_narrow_cell_content_preserved() {
    // Zero loss under hard wrapping: every content glyph the source
    // carries lands in the grid exactly once — the squashed render
    // (whitespace and borders removed) has exactly the same length as
    // the squashed source cells.
    let out = render_markdown_with(WIDE_TABLE, MdColors::default(), 30);
    let joined: String = out.lines.iter().map(text).collect();
    let squash = |s: &str| {
        s.chars()
            .filter(|ch| {
                !matches!(
                    ch,
                    ' ' | '│' | '┌' | '┬' | '┐' | '├' | '┼' | '┤' | '└' | '┴' | '┘' | '─'
                )
            })
            .collect::<String>()
    };
    let rendered = squash(&joined);
    let cells = [
        "工具",
        "作用",
        "说明",
        "exec",
        "远程执行命令",
        "在目标机器上执行 shell 指令",
        "write",
        "写入内容",
        "覆盖或新建目标路径下的文件",
    ];
    let source: usize = cells.iter().map(|cell| squash(cell).chars().count()).sum();
    assert_eq!(rendered.chars().count(), source, "every glyph lands once");
    assert!(rendered.contains("作用"), "short cells stay whole");
}

#[test]
fn test_markdown_table_narrow_row_height_max_fills_blanks() {
    // Column 0 wraps to three physical lines while column 1 needs one:
    // the logical row is three lines tall and column 1's continuation
    // fields are blank.
    let source = "| left | right |\n| --- | --- |\n| abcdef ghijkl mnopqr | s |\n";
    let out = render_markdown_with(source, MdColors::default(), 16);
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    let divider = joined
        .iter()
        .position(|line| line.starts_with('├'))
        .expect("divider row");
    let data = &joined[divider + 1..joined.len() - 1];
    assert_eq!(data.len(), 3, "tall row spans 3 physical lines: {joined:?}");
    for (field, continuation) in data.iter().enumerate() {
        let fields: Vec<&str> = continuation.split('│').collect();
        if field == 0 {
            assert!(
                fields[1].contains("abcdef"),
                "first segment: {continuation:?}"
            );
        } else {
            assert!(
                fields[2].trim().is_empty(),
                "short cell continuation is blank: {continuation:?}"
            );
        }
    }
}

#[test]
fn test_markdown_table_shrink_proportional() {
    // Intrinsic (40, 6) at width 30: the wide column gives up far more
    // than the narrow one, both keep at least one cell.
    let long = "a".repeat(40);
    let source = format!("| {long} | bbbbbb |\n| --- | --- |\n| {long} | bbbbbb |\n");
    let out = render_markdown_with(&source, MdColors::default(), 30);
    let widths = rule_widths(&out.lines[0]);
    assert_eq!(widths.len(), 2, "two columns: {widths:?}");
    assert!(
        40 - widths[0] > 6 - widths[1],
        "wide column shrinks more: {widths:?}"
    );
    assert!(
        widths.iter().all(|width| *width >= 1),
        "one-cell floor: {widths:?}"
    );
    for line in &out.lines {
        assert_eq!(
            display_width(line),
            30,
            "grid spans the width: {:?}",
            text(line)
        );
    }
}

#[test]
fn test_markdown_table_shrink_floor_one_cell() {
    // Four narrow columns at width 20: the shrink keeps every column at
    // least one display cell and the grid inside the width.
    let source = "| aaaa | bbbb | cccc | dddd |\n| --- | --- | --- | --- |\n";
    let out = render_markdown_with(source, MdColors::default(), 20);
    let widths = rule_widths(&out.lines[0]);
    assert_eq!(widths.len(), 4, "four columns: {widths:?}");
    assert!(
        widths.iter().all(|width| *width >= 1),
        "one-cell floor: {widths:?}"
    );
    for line in &out.lines {
        assert!(
            display_width(line) <= 20,
            "grid fits the width: {:?}",
            text(line)
        );
    }
}

#[test]
fn test_markdown_table_shrink_cjk_display_width() {
    // A 44-cell single-column CJK grid at width 16: measured and cut by
    // display width, so every line lands exactly on the width and no
    // double-width glyph is ever split across segments.
    let cell = "思维链在终端里按词边界换行估算必须与渲染同源";
    let source = format!("| {cell} |\n| --- |\n| {cell} |\n");
    let out = render_markdown_with(&source, MdColors::default(), 16);
    for line in &out.lines {
        assert_eq!(
            display_width(line),
            16,
            "grid spans the width: {:?}",
            text(line)
        );
    }
    let divider = out
        .lines
        .iter()
        .position(|line| text(line).starts_with('├'))
        .expect("divider row");
    for line in &out.lines[divider + 1..out.lines.len() - 1] {
        let plain = text(line);
        let fields: Vec<&str> = plain.split('│').collect();
        let segment = fields[1].trim();
        let width = segment
            .chars()
            .map(super::markdown::char_width)
            .sum::<usize>();
        assert_eq!(width % 2, 0, "no half glyph: {segment:?}");
    }
    // The 22-cell cell wraps into 6-glyph segments at this width; assert
    // a within-segment fragment instead of the whole string.
    let joined: String = out.lines.iter().map(text).collect();
    assert!(
        joined.contains("思维链在终端"),
        "cell content preserved: {joined:?}"
    );
}

#[test]
fn test_markdown_table_cell_wrap_word_boundary() {
    // "alpha beta" in a 7-cell column folds at the space: whole words,
    // never a mid-word split.
    let source = "| alpha beta |\n| --- |\n| alpha beta |\n";
    let out = render_markdown_with(source, MdColors::default(), 9);
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    assert!(
        joined.iter().any(|line| line.contains("│alpha")),
        "first word on its own segment: {joined:?}"
    );
    assert!(
        joined.iter().any(|line| line.contains("│beta")),
        "second word on its own segment: {joined:?}"
    );
    assert!(
        joined.iter().all(|line| !line.contains("alpha b")),
        "no mid-word split: {joined:?}"
    );
}

#[test]
fn test_markdown_table_cell_wrap_long_word_hard_break() {
    // A 40-cell unbroken word in a column shrunk to 7: hard-broken at
    // the display-width boundary into 6 whole segments.
    let long = "a".repeat(40);
    let source = format!("| {long} |\n| --- |\n| {long} |\n");
    let out = render_markdown_with(&source, MdColors::default(), 10);
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    let divider = joined
        .iter()
        .position(|line| line.starts_with('├'))
        .expect("divider row");
    let data = &joined[divider + 1..joined.len() - 1];
    assert_eq!(data.len(), 6, "40 cells at width 7 fold to 6: {joined:?}");
    for line in &out.lines {
        assert!(
            display_width(line) <= 10,
            "every line fits: {:?}",
            text(line)
        );
    }
}

#[test]
fn test_markdown_table_ragged_row_blank_cells() {
    // A data row with fewer cells than the header: the missing columns
    // render as blank fields and the row stays as wide as the rules
    // (the legacy grid let ragged rows run narrow).
    let source = "| left | right |\n| --- | --- |\n| only |\n";
    let out = render_markdown_with(source, MdColors::default(), 60);
    let joined: Vec<String> = out.lines.iter().map(text).collect();
    let row = &joined[3];
    assert_eq!(
        row.chars().map(super::markdown::char_width).sum::<usize>(),
        joined[0]
            .chars()
            .map(super::markdown::char_width)
            .sum::<usize>(),
        "ragged row is rule-wide: {row:?}"
    );
    let fields: Vec<&str> = row.split('│').collect();
    assert!(
        fields[2].trim().is_empty(),
        "missing column renders blank: {row:?}"
    );
}

#[test]
fn test_markdown_table_floor_grid_beyond_limit() {
    // Six columns at width 16: below the 3-per-column viability bound,
    // the grid holds its one-cell-per-column floor (contract 214
    // decision: no key-value fallback).
    let source = "| a | b | c | d | e | f |\n| --- | --- | --- | --- | --- | --- |\n";
    let out = render_markdown_with(source, MdColors::default(), 16);
    let widths = rule_widths(&out.lines[0]);
    assert_eq!(widths, vec![1; 6], "every column at the floor: {widths:?}");
    assert!(text(out.lines.last().expect("bottom rule")).starts_with('└'));
}

#[test]
fn test_markdown_table_emoji_presentation_width() {
    // A ⚠️ cell (U+26A0 + VS16) renders TWO terminal cells while
    // unicode-width counts one: the column measure must count the pair
    // as 2, or every border after the emoji row shifts on a real
    // terminal (the field-report misalignment).
    assert_eq!(super::markdown::cell_width("⚠️"), 2);
    assert_eq!(super::markdown::cell_width("⚠"), 1);
    assert_eq!(super::markdown::cell_width("✅"), 2);
    let source = "| 状态 | 说明 |\n| --- | --- |\n| ⚠️ | 短 |\n| ✅ | 长一些的内容 |\n";
    let out = render_markdown_with(source, MdColors::default(), 30);
    let widths: Vec<usize> = out.lines.iter().map(display_width).collect();
    assert!(
        widths.iter().all(|width| *width == widths[0]),
        "emoji row aligns with the rest: {widths:?}"
    );
}

#[test]
fn test_markdown_table_empty_rows_no_output() {
    let mut builder = LineBuilder::new(MdColors::default(), 40);
    builder.draw_table(&[]);
    assert!(builder.finish().lines.is_empty());
}

#[test]
fn test_markdown_table_zero_width_no_panic() {
    // Combining marks and zero-width spaces measure 0: the grid stays
    // aligned and rendering never fails on the degenerate input.
    let source = "| e\u{0301}toile\u{200B} | 星辰 |\n| --- | --- |\n| combined | 联合 |\n";
    let out = render_markdown_with(source, MdColors::default(), 12);
    let joined: String = out.lines.iter().map(text).collect();
    for line in &out.lines {
        assert!(
            display_width(line) <= 12,
            "grid fits the width: {:?}",
            text(line)
        );
    }
    // Both columns shrink hard at this width, so the assertions are per
    // segment: no glyph is split, but longer content does fold.
    for cell in [
        "e\u{0301}toil",
        "e\u{200B}",
        "combi",
        "ned",
        "星",
        "辰",
        "联",
        "合",
    ] {
        assert!(joined.contains(cell), "cell survives: {cell:?}");
    }
}
