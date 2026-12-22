use super::*;

#[test]
fn open_reply_folds_the_snapshot_and_title() {
    let view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "type":"snapshot","sequence":7,"screen":"one\ntwo\n",
            "info":{"title":"bash"},"writable":true
        }}}),
    )
    .expect("open");
    assert_eq!(view.stream_id, "s-1");
    assert_eq!(view.cursor, 7);
    assert_eq!(view.lines(), vec!["one", "two"]);
    assert!(view.writable);
    assert_eq!(view.input_sequence, 1);
}

#[test]
fn poll_folds_output_state_and_cursor() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":""}}}),
    )
    .expect("open");
    view.apply_poll(&json!({
        "frames":[
            {"type":"output","sequence":2,"data":"hello\n"},
            {"type":"state","writable":false,"info":{"title":"zsh","state":"exited"}}
        ],
        "cursor":4,"closed":true
    }))
    .expect("poll");
    assert_eq!(view.text, "hello\n");
    assert_eq!(view.title, "zsh");
    assert!(!view.writable);
    assert!(view.closed);
    assert_eq!(view.cursor, 4);
}

#[test]
fn input_sequence_is_contiguous() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":""}}}),
    )
    .expect("open");
    assert_eq!(view.input_command("a")["sequence"], json!(1));
    assert_eq!(view.input_command("b")["sequence"], json!(2));
    assert_eq!(view.input_sequence, 3);
}

#[test]
fn rows_parse_the_list_shape() {
    let rows = parse_rows(&json!({"terminals":[
        {"id":"term-1","title":"bash","state":"running","cwd":"/w","cols":80,"rows":24},
        {"id":"term-2","title":"zsh","state":"exited","cwd":"/w","cols":100,"rows":30}
    ]}));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].id, "term-2");
    assert_eq!(rows[1].detail(), "exited · 100x30 · /w");
}
#[test]
fn ansi_cursor_positioning_and_erase_render_a_true_screen() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"","writable":true,
            "info":{"cols":20,"rows":5}
        }}}),
    )
    .expect("open");
    view.apply_poll(&json!({
        "frames":[{"type":"output","sequence":2,"data":"hello\u{1b}[2;1Hworld"}],
        "cursor":2,"closed":false
    }))
    .expect("poll");
    assert_eq!(view.lines(), vec!["hello", "world"]);
    view.apply_poll(&json!({
        "frames":[{"type":"output","sequence":3,"data":"\u{1b}[1;1HX\u{1b}[2;2H!\u{1b}[1;2H\u{1b}[K"}],
        "cursor":3,"closed":false
    }))
    .expect("poll");
    assert_eq!(view.lines(), vec!["X", "w!rld"]);
}
#[test]
fn osc_title_and_hyperlinks_parse_without_leaching_text() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"","writable":true,
            "info":{"cols":40,"rows":5}
        }}}),
    )
    .expect("open");
    view.apply_poll(&json!({
        "frames":[{"type":"output","sequence":2,"data":
            "before\u{1b}]0;Build shell\u{7} after\u{1b}]8;;https://example.com\u{1b}\\link\u{1b}]8;;\u{1b}\\ plain"}],
        "cursor":2,"closed":false
    }))
    .expect("poll");
    assert_eq!(view.osc_title(), Some("Build shell"));
    assert_eq!(view.lines(), vec!["before afterlink plain"]);
    let styled = view.styled_lines();
    let row = &styled[0];
    let link_col = row
        .iter()
        .position(|(ch, _)| *ch == 'l')
        .expect("link glyph");
    assert!(row[link_col].1.underline, "OSC 8 cells are underlined");
    assert_eq!(view.link_at(0, link_col), Some("https://example.com"));
    let plain_col = row
        .iter()
        .position(|(ch, _)| *ch == 'p')
        .expect("plain glyph");
    assert!(!row[plain_col].1.underline);
    assert_eq!(view.link_at(0, plain_col), None);
}

#[test]
fn resize_command_changes_dimensions_and_advances_sequence() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"","writable":true,
            "info":{"cols":80,"rows":24}
        }}}),
    )
    .expect("open");
    assert!(view.resize_command(80, 24).is_none());
    let command = view.resize_command(40, 12).expect("resize command");
    assert_eq!(command["type"], json!("resize"));
    assert_eq!(command["sequence"], json!(1));
    assert_eq!(command["cols"], json!(40));
    assert_eq!(command["rows"], json!(12));
    assert!(view.resize_command(40, 12).is_none());
}
#[test]
fn ansi_screen_styles_sgr_and_scroll_regions() {
    let mut screen = AnsiScreen::new(20, 4);
    screen.feed(
        "\x1b[31;1mR\x1b[0m \x1b[32;44;4mG\x1b[0m \x1b[38;5;200mI\x1b[0m \x1b[38;2;10;20;30mT\x1b[0m",
    );
    let lines = screen.styled_lines();
    assert_eq!(lines[0][0].0, 'R');
    assert_eq!(lines[0][0].1.fg, TerminalColor::Named(1));
    assert!(lines[0][0].1.bold);
    assert_eq!(lines[0][2].0, 'G');
    assert_eq!(lines[0][2].1.fg, TerminalColor::Named(2));
    assert_eq!(lines[0][2].1.bg, TerminalColor::Named(4));
    assert!(lines[0][2].1.underline);
    assert_eq!(lines[0][4].0, 'I');
    assert_eq!(lines[0][4].1.fg, TerminalColor::Indexed(200));
    assert_eq!(lines[0][6].0, 'T');
    assert_eq!(lines[0][6].1.fg, TerminalColor::Rgb(10, 20, 30));

    let mut screen = AnsiScreen::new(10, 4);
    screen.feed("\x1b[1;1Hone\x1b[2;1Htwo\x1b[3;1Hthree\x1b[4;1Hfour");
    assert_eq!(screen.lines(), vec!["one", "two", "three", "four"]);
    screen.feed("\x1b[2;3r\x1b[2;1H\x1b[2KA\x1b[L");
    assert_eq!(
        screen.lines(),
        vec!["one", "", "A", "four"],
        "DECSTBM region + IL pushes row 2 into row 3"
    );
    screen.feed("\x1b[2;1H\x1b[M");
    assert_eq!(
        screen.lines(),
        vec!["one", "A", "", "four"],
        "DL pulls row 3 back into row 2"
    );
    screen.feed("\x1b[1;2H\x1b[P");
    assert_eq!(screen.lines()[0], "oe", "DCH deletes one cell");
    screen.feed("\x1b[1;2H\x1b[@");
    assert_eq!(screen.lines()[0], "o e", "ICH inserts one blank cell");
}

#[test]
fn ansi_screen_applies_backspace_overwrite_and_cursor_position() {
    let mut screen = AnsiScreen::new(20, 4);
    screen.feed("fr> echo abc\u{8} \u{8}\u{8} \u{8}XY");
    assert_eq!(screen.lines(), vec!["fr> echo aXY"]);
    assert_eq!(screen.cursor(), (0, 12));
    screen.feed("\u{1b}[1;4H!");
    assert_eq!(screen.lines(), vec!["fr>!echo aXY"]);
}

#[test]
fn ansi_screen_keeps_scrolled_history_and_restores_the_cursor() {
    let mut screen = AnsiScreen::new(10, 2);
    screen.feed("one\r\ntwo\u{1b}7\r\nthree\r\nfour\u{1b}8X");
    assert_eq!(screen.lines(), vec!["one", "two", "three", "fouX"]);
}

#[test]
fn ansi_screen_erase_display_clears_history_on_three_j() {
    let mut screen = AnsiScreen::new(10, 2);
    screen.feed("one\r\ntwo\r\nthree");
    assert_eq!(screen.lines(), vec!["one", "two", "three"]);
    screen.feed("\u{1b}[H\u{1b}[2J\u{1b}[3J");
    assert_eq!(screen.lines(), Vec::<String>::new());
}

#[test]
fn raw_terminal_snapshot_renders_edits_and_tracks_the_cursor() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,
            "screen":"fr> echo abc\u{8} \u{8}\u{8} \u{8}XY",
            "writable":true,
            "info":{"cols":30,"rows":5}
        }}}),
    )
    .expect("open");
    assert_eq!(view.lines(), vec!["fr> echo aXY"]);
    assert_eq!(view.cursor(), Some((0, 12)));
    view.apply_poll(&json!({
        "frames":[{"type":"output","sequence":2,"data":"\u{1b}[D\u{1b}[K"}],
        "cursor":2,"closed":false
    }))
    .expect("poll");
    assert_eq!(view.lines(), vec!["fr> echo aX"]);
    assert_eq!(view.cursor(), Some((0, 11)));
}

#[test]
fn ansi_screen_alternate_buffer_and_private_modes_restore_state() {
    let mut screen = AnsiScreen::new(20, 3);
    screen.feed("fr> normal\u{1b}[?25h");
    assert!(screen.cursor_visible());
    screen.feed("\u{1b}[?1049h\u{1b}[?25l\x1b[Hvim\u{1b}[?1000h");
    assert!(screen.alt_screen());
    assert!(!screen.cursor_visible());
    assert!(screen.mouse_reporting());
    assert_eq!(screen.lines(), vec!["vim"]);
    screen.feed("\u{1b}[?1049l\u{1b}[?25h\u{1b}[?1000l");
    assert!(!screen.alt_screen());
    assert!(screen.cursor_visible());
    assert!(!screen.mouse_reporting());
    assert_eq!(screen.lines(), vec!["fr> normal"]);
}

#[test]
fn ansi_screen_wide_glyphs_occupy_two_cells() {
    let mut screen = AnsiScreen::new(10, 2);
    screen.feed("A鱼B");
    assert_eq!(screen.lines(), vec!["A鱼B"]);
    assert_eq!(screen.cursor(), (0, 4));
    screen.feed("\u{8} \u{8}");
    assert_eq!(screen.lines(), vec!["A鱼"]);
    screen.feed("\u{8} ");
    assert_eq!(screen.lines(), vec!["A"]);
}

#[test]
fn scroll_anchors_when_new_output_arrives_and_counts_unseen_lines() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"one\r\ntwo\r\nthree\r\nfour\r\nfive","writable":true,
            "info":{"cols":20,"rows":3}
        }}}),
    )
    .expect("open");
    view.scroll_to(1);
    let changed = view
        .apply_poll(&json!({
            "frames":[{"type":"output","sequence":2,"data":"\r\nsix"}],
            "cursor":2,"closed":false
        }))
        .expect("poll");
    assert!(changed);
    assert_eq!(view.new_lines(), 1);
    assert_eq!(view.scroll, 2);
    assert_eq!(view.scroll_top(3), 1);
    let unchanged = view
        .apply_poll(&json!({"frames":[],"cursor":2,"closed":false}))
        .expect("quiet poll");
    assert!(!unchanged);
    view.scroll_to(0);
    assert_eq!(view.new_lines(), 0);
}

#[test]
fn local_selection_extracts_text_across_lines_and_columns() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"alpha\r\nbeta","writable":true,
            "info":{"cols":20,"rows":4}
        }}}),
    )
    .expect("open");
    view.start_selection(0, 1);
    view.update_selection(1, 2);
    view.finish_selection();
    assert_eq!(view.selected_text().as_deref(), Some("lpha\nbet"));
    view.clear_selection();
    assert_eq!(view.selected_text(), None);
}

#[test]
fn search_finds_matches_and_navigates() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"alpha\r\nbeta alpha\r\ngamma alpha","writable":true,
            "info":{"cols":30,"rows":3}
        }}}),
    )
    .expect("open");
    view.open_search();
    for ch in "alpha".chars() {
        view.search_push(ch);
    }
    let search = view.search().expect("search");
    assert_eq!(search.matches.len(), 3);
    assert_eq!(search.matches[0].line, 0);
    assert_eq!(
        (search.matches[1].start_col, search.matches[1].end_col),
        (5, 9)
    );
    assert_eq!(search.selected, 2);
    view.search_step(true);
    assert_eq!(view.search().map(|s| s.selected), Some(0));
    view.search_step(false);
    assert_eq!(view.search().map(|s| s.selected), Some(2));
    view.search_backspace();
    assert_eq!(view.search().map(|s| s.matches.len()), Some(3));
    view.close_search();
    assert!(view.search().is_none());
}

#[test]
fn scrollback_limit_is_configurable() {
    use std::fmt::Write as _;
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"first","writable":true,
            "info":{"cols":80,"rows":24}
        }}}),
    )
    .expect("open");
    view.set_scrollback_limit(120);
    let mut data = String::new();
    for index in 0..300 {
        let _ = write!(data, "\r\nline-{index}");
    }
    view.apply_poll(&json!({
        "frames":[{"type":"output","sequence":2,"data":data}],
        "cursor":2,"closed":false
    }))
    .expect("poll");
    let lines = view.lines();
    assert_eq!(
        lines.len(),
        120,
        "the configured ceiling bounds retained lines"
    );
    assert_eq!(lines.last().map(String::as_str), Some("line-299"));
}
#[test]
fn ansi_screen_resize_and_closed_stream_disable_writes() {
    let mut screen = AnsiScreen::new(10, 3);
    screen.feed("\x1b[1;1Hhello");
    screen.resize(20, 5);
    screen.feed("\x1b[1;20HX");
    assert_eq!(screen.lines()[0].len(), 20);
    assert!(screen.lines()[0].ends_with('X'));
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"plain","writable":true,
            "info":{"cols":12,"rows":4}
        }}}),
    )
    .expect("open");
    assert!(view.resize_command(30, 8).is_some());
    view.apply_poll(&json!({"frames":[],"cursor":2,"closed":true}))
        .expect("closed poll");
    assert!(view.closed);
    assert!(!view.writable, "a closed stream is no longer writable");
    assert!(view.resize_command(40, 10).is_none());
}
#[test]
fn terminal_search_handles_multibyte_matches_without_panicking() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"中文鱼鱼\r\nplain","writable":true,
            "info":{"cols":20,"rows":4}
        }}}),
    )
    .expect("open");
    view.open_search();
    for ch in "鱼".chars() {
        view.search_push(ch);
    }
    let search = view.search().expect("search");
    assert_eq!(search.matches.len(), 2);
    assert_eq!(search.matches[0].line, 0);
    assert_eq!(
        (search.matches[0].start_col, search.matches[0].end_col),
        (4, 5)
    );
    view.close_search();
}

#[test]
fn live_viewport_keeps_blank_screen_rows_above_history() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"one\r\ntwo\r\nthree\r\nfour\r\nfive",
            "writable":true,"info":{"cols":10,"rows":3}
        }}}),
    )
    .expect("open");
    view.apply_poll(&json!({
        "frames":[{"type":"output","sequence":2,"data":"\u{1b}[H\u{1b}[2Jx"}],
        "cursor":2,"closed":false
    }))
    .expect("poll");
    assert_eq!(view.cursor(), Some((2, 1)));
    assert_eq!(view.scroll_top(3), 2);
    assert_eq!(view.lines(), vec!["one", "two", "x"]);
}

#[test]
fn ansi_screen_autowrap_origin_app_cursor_and_bracketed_modes() {
    let mut screen = AnsiScreen::new(5, 3);
    assert!(screen.autowrap());
    screen.feed("\u{1b}[?7labcdef");
    assert!(!screen.autowrap());
    assert_eq!(screen.lines(), vec!["abcdf"]);
    screen.feed("\u{1b}[?7h");
    assert!(screen.autowrap());

    screen.feed("\u{1b}[2;3r\u{1b}[?6h\u{1b}[H@");
    assert!(screen.origin_mode());
    assert!(screen.lines()[1].starts_with('@'), "{:?}", screen.lines());
    screen.feed("\u{1b}[?6l\u{1b}[3;1H!");
    assert!(!screen.origin_mode());
    assert!(screen.lines()[1].starts_with('@'), "{:?}", screen.lines());
    assert!(screen.lines()[2].starts_with('!'), "{:?}", screen.lines());

    screen.feed("\u{1b}[?1h\u{1b}[?2004h");
    assert!(screen.application_cursor());
    assert!(screen.bracketed_paste());
    screen.feed("\u{1b}[?1l\u{1b}[?2004l");
    assert!(!screen.application_cursor());
    assert!(!screen.bracketed_paste());

    screen.feed("\u{1b}[2;2H\u{1b}[?1048h\u{1b}[1;1H\u{1b}[?1048l");
    assert_eq!(screen.cursor(), (1, 1));
}

#[test]
fn terminal_hyperlink_click_opens_only_single_cell_click_and_skips_history() {
    let mut view = TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,
            "screen":"one\r\ntwo\r\n\u{1b}[1;1H\u{1b}]8;;https://example.com\u{7}L\u{1b}]8;;\u{7}",
            "writable":true,
            "info":{"cols":20,"rows":2}
        }}}),
    )
    .expect("open");
    assert_eq!(view.lines(), vec!["one", "Lwo"]);
    assert_eq!(view.link_at(1, 0), Some("https://example.com"));
    assert_eq!(
        view.link_at(0, 0),
        None,
        "history rows have no live cell link"
    );

    view.start_selection(1, 0);
    view.finish_selection();
    assert_eq!(view.link_at(1, 0), Some("https://example.com"));
    view.start_selection(1, 0);
    assert_eq!(
        view.finish_selection_with_link().as_deref(),
        Some("https://example.com")
    );
    view.start_selection(1, 0);
    view.update_selection(1, 1);
    assert!(
        view.finish_selection_with_link().is_none(),
        "a drag selection is not a link click"
    );
}

#[test]
fn origin_mode_relative_cursor_moves_stay_in_the_scroll_region() {
    let mut screen = AnsiScreen::new(10, 5);
    screen.feed("\u{1b}[2;4r\u{1b}[?6h\u{1b}[H\u{1b}[10B\u{1b}[10A");
    assert_eq!(screen.cursor(), (1, 0));
    screen.feed("\u{1b}[10B");
    assert_eq!(screen.cursor(), (3, 0));
}
