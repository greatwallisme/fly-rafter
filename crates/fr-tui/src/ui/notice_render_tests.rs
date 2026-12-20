use super::*;
use crate::env::ColorMode;
use crate::model::Block as TimelineBlock;
use crate::model::Level;
use crate::model::Model;
use crate::model::Notice;
use crate::render::markdown::render_markdown_with;
use crate::theme::Palette;
use ratatui::layout::Rect;
use ratatui::text::Line;

/// A multi-line notice (the `/preset` roster) renders one styled line
/// per physical line, so the separators are not collapsed into a single
/// run by the terminal (the 2026-11-29 garbled-roster defect).
#[test]
fn a_multi_line_notice_renders_one_line_per_row() {
    let model = Model::new("session-x", "/work");
    let palette = Palette::default();
    let block = TimelineBlock::Notice(Notice {
        text: "Agent presets (the current session runs one):\n  standard — standard *\n  minimal — minimal\nSelect one with /preset <id>.".to_owned(),
        level: Level::Info,
    });
    let lines = block_lines(0, &block, &model, 80, &palette, ColorMode::Sixteen, 0);
    assert_eq!(lines.len(), 4, "one rendered line per physical notice line");
    let text: Vec<String> = lines
        .iter()
        .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect();
    assert_eq!(text[0], "Agent presets (the current session runs one):");
    assert_eq!(text[1], "  standard — standard *");
    assert_eq!(text[2], "  minimal — minimal");
    assert_eq!(text[3], "Select one with /preset <id>.");
}

/// A single-line notice still renders as exactly one line; the empty
/// case renders nothing (`.lines()` on "" is empty, never a blank row).
#[test]
fn a_single_line_notice_renders_one_line_and_empty_renders_none() {
    let model = Model::new("session-x", "/work");
    let palette = Palette::default();
    let one = TimelineBlock::Notice(Notice {
        text: "Agent preset: minimal".to_owned(),
        level: Level::Info,
    });
    assert_eq!(
        block_lines(0, &one, &model, 80, &palette, ColorMode::Sixteen, 0).len(),
        1
    );
    let empty = TimelineBlock::Notice(Notice {
        text: String::new(),
        level: Level::Info,
    });
    assert_eq!(
        block_lines(0, &empty, &model, 80, &palette, ColorMode::Sixteen, 0).len(),
        0
    );
}

/// Consecutive context cards (the injected context burst at turn start)
/// render as one compact group with no blank row between their headers,
/// while the group still separates from the surrounding prompt/answer.
#[test]
fn consecutive_context_cards_render_without_blank_separators() {
    let mut model = Model::new("session-x", "/work");
    model
        .blocks
        .push(crate::model::Block::User("first prompt".to_owned()));
    for label in ["agent-instructions", "runtime-context", "time-context"] {
        model
            .blocks
            .push(crate::model::Block::Context(crate::model::ContextCard {
                label: label.to_owned(),
                text: "injected body".to_owned(),
                expanded: false,
            }));
    }
    model
        .blocks
        .push(crate::model::Block::Assistant("answer".to_owned()));
    draw_once(&mut model, 80, 24, 0);
    let blocks = &model.timeline_cache.blocks;
    assert_eq!(blocks.len(), 5);
    let line_text = |entry: &crate::model::TimelineCacheEntry, index: usize| -> String {
        entry.lines[index]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    };
    // The first context card still has the separator from the prompt.
    assert_eq!(line_text(&blocks[1], 0), "");
    assert_eq!(line_text(&blocks[1], 1), "Context · agent-instructions");
    // The remaining context cards are packed directly under each other.
    assert_eq!(line_text(&blocks[2], 0), "Context · runtime-context");
    assert_eq!(line_text(&blocks[3], 0), "Context · time-context");
    // The answer after the context group keeps its blank separator.
    assert_eq!(line_text(&blocks[4], 0), "");
}

fn draw_once(model: &mut Model, width: u16, height: u16, now_ms: i64) {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw(frame, model, &Palette::default(), ColorMode::None, now_ms))
        .expect("draw");
}

/// An unchanged stream must reuse its cached tail lines across frames (the
/// running-clock tick and scrolls must not re-parse the tail markdown —
/// bug.md R7). Mutation: re-rendering every frame would allocate a fresh
/// lines vector, breaking the pointer identity assertion.
#[test]
fn the_stream_tail_cache_is_reused_across_unchanged_frames() {
    let mut model = Model::new("session-x", "/work");
    model.stream = Some(crate::model::StreamBuffer {
        attempt_id: "attempt-1".to_owned(),
        text: "streaming answer that keeps growing".to_owned(),
        reasoning: "some reasoning".to_owned(),
    });
    draw_once(&mut model, 80, 24, 1_000);
    let first = model.stream_cache.text_lines.as_ptr();
    assert!(model.stream_cache.key.is_some(), "the tail is cached");
    // A second frame with the same stream and a different clock must reuse
    // the exact same lines allocation.
    draw_once(&mut model, 80, 24, 1_500);
    let second = model.stream_cache.text_lines.as_ptr();
    assert_eq!(first, second, "an unchanged stream reuses its cached lines");
    // Growing the stream must refresh the tail content. The incremental
    // cache mutates its line buffer in place, so pointer identity is no
    // longer the invariant here; the rendered text is.
    if let Some(stream) = model.stream.as_mut() {
        stream.text.push_str(" more");
    }
    draw_once(&mut model, 80, 24, 2_000);
    let rendered: String = model
        .stream_cache
        .text_lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect();
    assert!(
        rendered.contains("more"),
        "a grown stream refreshes the tail: {rendered:?}"
    );
}

/// The incremental stream cache must be byte-for-byte equivalent to a
/// full re-render at every growth step: sealing a completed block must
/// never change its lines, and the live tail (including a half table's
/// holdback) must still render from the unsealed source.
#[test]
fn the_incremental_stream_cache_matches_a_full_render_while_growing() {
    let chunks = [
        "Intro paragraph ",
        "with **bold** text.",
        "\n\nSecond paragraph.",
        "\n\n- one\n- two",
        "\n\n```rust\nfn main() {}\n```",
        "\n\n| a | b |\n| - | - |\n| 1 | 2 |",
        "\n\nTail paragraph",
        "\n| half | table",
    ];
    let mut model = Model::new("session-x", "/work");
    model.stream = Some(crate::model::StreamBuffer {
        attempt_id: "attempt-1".to_owned(),
        text: String::new(),
        reasoning: "first thought".to_owned(),
    });
    let palette = Palette::default();
    let mut text = String::new();
    for chunk in chunks {
        text.push_str(chunk);
        if let Some(stream) = model.stream.as_mut() {
            stream.text.clone_from(&text);
        }
        draw_once(&mut model, 80, 24, 0);
        let expected = render_markdown_with(&text, md_colors(&palette, ColorMode::None), 80).lines;
        assert_eq!(
            model.stream_cache.text_lines, expected,
            "incremental render diverged after {chunk:?}"
        );
        assert_eq!(
            model.stream_cache.text_height,
            wrapped_height(&expected, 80),
            "incremental height diverged after {chunk:?}"
        );
    }
    // A width change invalidates every sealed measurement, not just the
    // live tail.
    draw_once(&mut model, 40, 24, 0);
    let expected = render_markdown_with(&text, md_colors(&palette, ColorMode::None), 40).lines;
    assert_eq!(
        model.stream_cache.text_lines, expected,
        "width change re-renders"
    );
    assert_eq!(
        model.stream_cache.text_height,
        wrapped_height(&expected, 40),
        "width change re-measures"
    );
}

/// The reasoning prefix is plain text, so its completed lines are
/// immutable. The incremental cache must match a full rebuild at every
/// growth step, including newlines split across chunks.
#[test]
fn the_incremental_reasoning_cache_matches_a_full_render_while_growing() {
    let palette = Palette::default();
    let mut cache = crate::model::StreamCache::default();
    let chunks = [
        "first thought",
        " continues",
        "\nsecond line",
        "\n\nthird",
        " line\n",
        "fourth",
        "\n",
    ];
    let mut text = String::new();
    for chunk in chunks {
        text.push_str(chunk);
        refresh_reasoning_cache(&mut cache, &text, 40, &palette, ColorMode::None);
        assert_eq!(
            cache.reasoning_lines,
            reasoning_lines(&text, &palette, ColorMode::None),
            "incremental reasoning diverged after {chunk:?}"
        );
        assert_eq!(
            cache.reasoning_height,
            wrapped_height(&cache.reasoning_lines, 40),
            "incremental reasoning height diverged after {chunk:?}"
        );
    }
}

/// Sealing must be real, not just correct: growing the live last line may
/// not re-render a completed line. Mutation: rebuilding every reasoning
/// line per frame (the pre-fix shape) allocates fresh strings and breaks
/// the pointer identity.
#[test]
fn growing_the_reasoning_tail_reuses_the_sealed_lines() {
    let palette = Palette::default();
    let mut cache = crate::model::StreamCache::default();
    refresh_reasoning_cache(
        &mut cache,
        "first line\nsecond",
        80,
        &palette,
        ColorMode::None,
    );
    let sealed = cache.reasoning_lines[1].spans[0].content.as_ptr();
    refresh_reasoning_cache(
        &mut cache,
        "first line\nsecond grows",
        80,
        &palette,
        ColorMode::None,
    );
    assert_eq!(
        cache.reasoning_lines[1].spans[0].content.as_ptr(),
        sealed,
        "the completed reasoning line keeps its allocation"
    );
}

/// A long thinking stream (past the bounded text window) must keep its
/// incremental reasoning cache: the model thinking for minutes must not
/// re-render the whole window on every token. This also covers the
/// follow-mode windowed text branch (large answer + growing reasoning).
#[test]
fn long_reasoning_streams_stay_incremental_across_frames() {
    let mut model = Model::new("session-x", "/work");
    let reasoning = "reasoning line with enough words to wrap nicely\n".repeat(240);
    model.stream = Some(crate::model::StreamBuffer {
        attempt_id: "attempt-long".to_owned(),
        text: "answer paragraph line\n".repeat(800),
        reasoning: format!("{reasoning}tail"),
    });
    draw_once(&mut model, 80, 24, 0);
    assert!(model.stream_cache.windowed, "the long answer is windowed");
    let sealed = model.stream_cache.reasoning_lines[1].spans[0]
        .content
        .as_ptr();
    if let Some(stream) = model.stream.as_mut() {
        stream.reasoning.push_str(" grows");
    }
    draw_once(&mut model, 80, 24, 100);
    assert_eq!(
        model.stream_cache.reasoning_lines[1].spans[0]
            .content
            .as_ptr(),
        sealed,
        "the sealed reasoning line is reused even while the text is windowed"
    );
}

/// A shorter reasoning buffer is a new attempt or a rewrite: the cache
/// must drop every sealed line and rebuild from the new text.
#[test]
fn a_shorter_reasoning_buffer_rebuilds_the_cache() {
    let palette = Palette::default();
    let mut cache = crate::model::StreamCache::default();
    refresh_reasoning_cache(&mut cache, "aaa\nbbb", 80, &palette, ColorMode::None);
    refresh_reasoning_cache(&mut cache, "x", 80, &palette, ColorMode::None);
    assert_eq!(
        cache.reasoning_lines,
        reasoning_lines("x", &palette, ColorMode::None)
    );
    assert_eq!(
        cache.reasoning_height,
        wrapped_height(&cache.reasoning_lines, 80)
    );
}

/// In follow mode a long stream draws only its bottom viewport. The
/// backend assertion is the behavior the CPU fix preserves: content
/// above the viewport must not be laid out, but the newest lines must
/// still be on screen.
#[test]
fn follow_mode_draws_the_bottom_of_a_long_stream() {
    let text = (0..100)
        .map(|index| format!("stream line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = Model::new("session-x", "/work");
    model.stream = Some(crate::model::StreamBuffer {
        attempt_id: "attempt-1".to_owned(),
        text,
        reasoning: String::new(),
    });
    let backend = ratatui::backend::TestBackend::new(40, 12);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let screen: String = buffer
        .content
        .chunks(usize::from(buffer.area.width))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        screen.contains("stream line 99"),
        "the newest line is visible: {screen:?}"
    );
    assert!(
        !screen.contains("stream line 0"),
        "the oldest line is above the viewport: {screen:?}"
    );
}

#[test]
fn secret_prompt_masks_the_value() {
    let mut model = Model::new("session-x", "/work");
    model.secret_prompt = Some(crate::model::SecretPrompt {
        reference: "DEEPSEEK_API_KEY".to_owned(),
        value: "sk-secret".to_owned(),
    });
    let backend = ratatui::backend::TestBackend::new(60, 20);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let screen: String = buffer
        .content
        .chunks(usize::from(buffer.area.width))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(screen.contains("DEEPSEEK_API_KEY"), "{screen:?}");
    assert!(screen.contains('•'), "{screen:?}");
    assert!(!screen.contains("sk-secret"), "{screen:?}");
}

/// A long-lived transcript can exceed 65,535 wrapped rows. The scroll
/// extent must stay unbounded so follow mode still lands on the newest
/// row instead of saturating at the `u16` ceiling.
#[test]
fn follow_mode_reaches_the_newest_rows_past_u16_height() {
    let mut text = "row\n".repeat(66_000);
    text.push_str("final-line");
    let mut model = Model::new("session-long", "/work");
    model.blocks.push(crate::model::Block::User(text));
    let backend = ratatui::backend::TestBackend::new(40, 20);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let frame: String = buffer
        .content
        .chunks(usize::from(buffer.area.width))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        model.max_scroll > usize::from(u16::MAX),
        "the extent must exceed the u16 ceiling: {}",
        model.max_scroll
    );
    assert!(
        frame.contains("final-line"),
        "follow mode must show the newest row: {frame}"
    );
    assert!(model.follow, "follow stays armed");
    assert_eq!(model.scroll, model.max_scroll);
}

/// One logical line that wraps past 65,535 rows must still land on the
/// correct rows in both follow (bottom) and manual-scroll rendering.
#[test]
fn single_huge_logical_line_reaches_newest_rows_past_u16_height() {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(66_000 * 5);
    for index in 0..66_000 {
        write!(&mut text, "{index:05}").expect("write the row digits");
    }
    let lines = vec![Line::from(text)];
    let screen = |draw: &dyn Fn(&mut ratatui::Frame<'_>, Rect)| {
        let backend = ratatui::backend::TestBackend::new(5, 2);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area);
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        buffer
            .content
            .chunks(usize::from(buffer.area.width))
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
    };
    let bottom = screen(&|frame, area| {
        render_bottom_rows(frame, &lines, area.height, area, area.width);
    });
    assert_eq!(bottom, vec!["65998", "65999"]);
    let scrolled = screen(&|frame, area| {
        render_scrolled_rows(frame, &lines, 65_998, area, area.width);
    });
    assert_eq!(scrolled, vec!["65998", "65999"]);
}

/// The same bottom-viewport rule applies to the reasoning prefix: a long
/// thinking stream must not lay out its whole history per frame, and the
/// newest thought must stay visible.
#[test]
fn follow_mode_draws_the_bottom_of_a_long_reasoning_prefix() {
    let reasoning = (0..100)
        .map(|index| format!("thought {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = Model::new("session-x", "/work");
    model.stream = Some(crate::model::StreamBuffer {
        attempt_id: "attempt-1".to_owned(),
        text: String::new(),
        reasoning,
    });
    let backend = ratatui::backend::TestBackend::new(40, 12);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let screen: String = buffer
        .content
        .chunks(usize::from(buffer.area.width))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        screen.contains("thought 99"),
        "the newest thought is visible: {screen:?}"
    );
    assert!(
        !screen.contains("thought 0"),
        "the oldest thought is above the viewport: {screen:?}"
    );
}

/// Sealing must be real, not just correct: growing the final paragraph
/// may not re-render an earlier block. Mutation: rebuilding the whole
/// tail on every growth (the pre-fix shape) allocates new span strings
/// for the sealed block, breaking the pointer identity.
#[test]
fn growing_the_tail_reuses_sealed_block_allocations() {
    let mut model = Model::new("session-x", "/work");
    model.stream = Some(crate::model::StreamBuffer {
        attempt_id: "attempt-1".to_owned(),
        text: "first paragraph with **bold**\n\nsecond paragraph".to_owned(),
        reasoning: String::new(),
    });
    draw_once(&mut model, 80, 24, 0);
    assert!(
        model.stream_cache.stable_len > 0,
        "the first block is sealed once a second block starts"
    );
    let sealed = model.stream_cache.text_lines[0].spans[0].content.as_ptr();
    if let Some(stream) = model.stream.as_mut() {
        stream.text.push_str(" grows");
    }
    draw_once(&mut model, 80, 24, 1_000);
    assert_eq!(
        model.stream_cache.text_lines[0].spans[0].content.as_ptr(),
        sealed,
        "the sealed block keeps its rendered allocation across tail growth"
    );
}

/// Link reference definitions are cross-block state: sealing the block
/// that carries `[a]: url` would leave a later `[a]` unresolved. The
/// cache must detect one (even when split across chunks) and fall back to
/// the full render.
#[test]
fn a_link_reference_definition_forces_a_full_stream_render() {
    let mut model = Model::new("session-x", "/work");
    model.stream = Some(crate::model::StreamBuffer {
        attempt_id: "attempt-1".to_owned(),
        text: String::new(),
        reasoning: String::new(),
    });
    let palette = Palette::default();
    let mut text = String::new();
    for chunk in ["[a]:", " https://example.com\n\nsee [a]"] {
        text.push_str(chunk);
        if let Some(stream) = model.stream.as_mut() {
            stream.text.clone_from(&text);
        }
        draw_once(&mut model, 80, 24, 0);
        let expected = render_markdown_with(&text, md_colors(&palette, ColorMode::None), 80).lines;
        assert_eq!(
            model.stream_cache.text_lines, expected,
            "reference definition falls back to the full render"
        );
    }
    let rendered: String = model
        .stream_cache
        .text_lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect();
    assert!(
        rendered.contains("see a") && rendered.contains("(https://example.com)"),
        "the definition resolves and the URL is shown as a link suffix: {rendered:?}"
    );
}

/// Appending a block must reuse the unchanged blocks' rendered lines
/// instead of re-rendering the whole transcript (bug.md R6). Mutation:
/// a full rebuild every structure change would allocate fresh line
/// vectors for the untouched blocks, breaking the pointer identity.
#[test]
fn appending_a_block_reuses_the_unchanged_blocks_lines() {
    let mut model = Model::new("session-x", "/work");
    model
        .blocks
        .push(crate::model::Block::User("first".to_owned()));
    model.blocks.push(crate::model::Block::Assistant(
        "an assistant answer".to_owned(),
    ));
    draw_once(&mut model, 80, 24, 0);
    assert_eq!(model.timeline_cache.blocks.len(), 2);
    let first_ptr = model.timeline_cache.blocks[0].lines.as_ptr();
    let second_ptr = model.timeline_cache.blocks[1].lines.as_ptr();
    // Append a third block; the first two must keep their cached lines.
    model.blocks.push(crate::model::Block::Notice(Notice {
        text: "a notice".to_owned(),
        level: Level::Info,
    }));
    draw_once(&mut model, 80, 24, 0);
    assert_eq!(model.timeline_cache.blocks.len(), 3);
    assert_eq!(
        model.timeline_cache.blocks[0].lines.as_ptr(),
        first_ptr,
        "the first block's lines are reused"
    );
    assert_eq!(
        model.timeline_cache.blocks[1].lines.as_ptr(),
        second_ptr,
        "the second block's lines are reused"
    );
}
