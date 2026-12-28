//! What the pager leaves unread changes nothing: a line cut to what shows is
//! drawn as the whole line, and the walk that stops at one screen finds the
//! bottom a full count finds.

use super::super::layout::shown_part;
use super::super::render::line_rows;
use super::*;
use ratatui::widgets::Widget as _;
use ratatui::{buffer::Buffer, layout::Alignment, style::Color, widgets::Paragraph};

/// Lines whose cut is hard to place, each far longer than what is shown.
fn long_lines() -> Vec<(&'static str, Line<'static>)> {
    let coloured = |parts: &[&'static str]| {
        let colours = [Color::Red, Color::Green, Color::Blue];
        let spans = parts.iter().cycle().zip(colours.iter().cycle());
        Line::from(
            spans
                .take(600)
                .map(|(s, c)| Span::styled(*s, Style::default().fg(*c)))
                .collect::<Vec<_>>(),
        )
    };
    // Spans of one style, which restyling joins, clusters and all.
    let one_style = |parts: &[&'static str]| {
        let red = Style::default().fg(Color::Red);
        let spans = parts.iter().cycle().take(600);
        Line::from(spans.map(|s| Span::styled(*s, red)).collect::<Vec<_>>())
    };
    let raw = |s: String| Line::from(s);
    vec![
        ("ascii", raw("let a = 1; ".repeat(90))),
        ("many spans", coloured(&["a", " ", "bc", "d  "])),
        ("wide", raw("漢字".repeat(300))),
        ("wide off by one", raw(format!("a{}", "漢b字".repeat(200)))),
        ("wide spans", coloured(&["a", "漢", "bc漢", "字"])),
        ("emoji", raw("👩‍❤️‍👨❤️🇨🇦a".repeat(80))),
        ("combining", raw("e\u{301}a\u{301}\u{302} ".repeat(200))),
        ("sound marks", raw("ｶﾞ".repeat(300))),
        ("tabs", raw("\ta\t\tb".repeat(120))),
        ("tab spans", coloured(&["\t", "x\t", " "])),
        ("hidden", raw("a\u{202e}b\u{200b}\u{200b}".repeat(150))),
        (
            "hidden over spans",
            coloured(&["a", "\u{202e}", "b\r", "\u{200d}c"]),
        ),
        ("windows breaks", raw(format!("{}\r", "xy ".repeat(200)))),
        ("controls", raw("\u{7}a\u{7}\u{7}\r".repeat(150))),
        ("mostly controls", raw(format!("{}ab", "\u{7}".repeat(500)))),
        ("trailing spaces", raw(format!("ab{}", " ".repeat(700)))),
        (
            "trailing mix",
            raw(format!("ab{}", " \t\u{a0}\u{3000}".repeat(150))),
        ),
        ("blank", raw(" ".repeat(700))),
        ("spaces then text", raw(format!("a{}b", " ".repeat(700)))),
        (
            "styled line",
            raw("xyz ".repeat(200)).style(Style::default().bg(Color::Red)),
        ),
        (
            "centred",
            raw("xyz ".repeat(200)).alignment(Alignment::Right),
        ),
        (
            "styled with a far tab",
            raw(format!("{}\tz", "xyz ".repeat(200))).style(Style::default().bg(Color::Red)),
        ),
        (
            "aligned with a far tab",
            raw(format!("{}\tz", "漢z".repeat(200))).alignment(Alignment::Right),
        ),
        (
            "a family over spans",
            one_style(&["👩", "\u{200d}👩", "\u{200d}👧"]),
        ),
        ("a flag over spans", one_style(&["xxxx🇨", "🇦yyy"])),
        (
            "aligned, wide",
            raw("漢z".repeat(200)).alignment(Alignment::Right),
        ),
        ("keycaps", raw("1\u{fe0f}\u{20e3}ab".repeat(100))),
        ("widest", raw("\u{17d8}ab".repeat(100))),
        ("flags in one", raw("🇨🇦🇫".repeat(100))),
        ("as text", raw("⌚\u{fe0e}abc".repeat(100))),
        (
            "a tall stack",
            raw(format!("e{}", "\u{301}".repeat(40)).repeat(20)),
        ),
        ("short", raw("ab ".into())),
        ("empty", Line::default()),
    ]
}

/// Each way a view can restyle its first line, at column `c`.
fn setups(c: usize) -> Vec<(&'static str, PagerView)> {
    use crate::ui::line_edit::Mode;
    let view = |set: &dyn Fn(&mut PagerView)| {
        let mut v = PagerView::new_plain("t", vec!["x".into(); 3]);
        set(&mut v);
        v
    };
    let place = |kind| {
        Some(PlacementCursor {
            row: 0,
            col: c,
            kind,
        })
    };
    vec![
        ("plain", view(&|_| {})),
        ("whitespace", view(&|v| v.show_whitespace = true)),
        ("unwrapped", view(&|v| v.wrap = false)),
        (
            "unwrapped whitespace",
            view(&|v| {
                v.wrap = false;
                v.show_whitespace = true;
            }),
        ),
        (
            "chars from",
            view(&|v| {
                v.begin_char_selection(0, c);
                v.extend_char_selection(2, 0);
                v.show_whitespace = true;
            }),
        ),
        (
            "chars to",
            view(&|v| {
                v.begin_char_selection(0, 1);
                v.extend_char_selection(0, c);
            }),
        ),
        ("line", view(&|v| v.enter_visual())),
        (
            "block",
            view(&|v| {
                v.enter_visual_block();
                v.visual_col_move(c as isize);
            }),
        ),
        ("placed", view(&|v| v.placement = place(VisualKind::Block))),
        (
            "placed line",
            view(&|v| v.placement = place(VisualKind::Line)),
        ),
        ("picked", view(&|v| v.picker_cursor = Some(0))),
        (
            "edited",
            view(&|v| {
                v.picker_cursor = Some(0);
                v.picker_edit_cursor = Some((c, Mode::Normal));
                v.show_whitespace = true;
            }),
        ),
        (
            "found",
            view(&|v| {
                v.begin_search();
                v.search_push_char('x');
                assert!(v.commit_search(1));
            }),
        ),
    ]
}

#[test]
fn a_line_cut_to_what_shows_is_drawn_as_the_whole_line() {
    let theme = Theme::default();
    let cells = |rows: Vec<Line<'static>>, w: usize, h: usize| {
        let area = Rect::new(0, 0, w as u16, h as u16);
        let mut buf = Buffer::empty(area);
        Paragraph::new(rows).render(area, &mut buf);
        buf
    };
    let (mut cut, mut uncut) = (0, 0);
    for (name, line) in long_lines() {
        for col in [0, 3, 9, 100_000] {
            for (how, mut view) in setups(col) {
                for (tab, stops) in [(1, None), (4, None), (9, None), (4, Some(8))] {
                    view.tab_width = tab;
                    view.tab_stops = stops.map(TabStops::Line);
                    for (w, h) in [(1, 1), (1, 3), (2, 2), (3, 1), (5, 4), (13, 1), (13, 3)] {
                        let budget = if view.wrap && how != "block" { h } else { 1 };
                        let tabs = view.tabs(&line);
                        let part = shown_part(&line, w, budget, tabs, view.show_whitespace);
                        if part.width() < line.width() {
                            cut += 1;
                        } else {
                            uncut += 1;
                        }
                        let drawn = |l| cells(line_rows(l, &view, 0, w, budget, &theme), w, h);
                        assert_eq!(
                            drawn(&part),
                            drawn(&line),
                            "{name}, {how} at {col}, tab {tab}, stops {stops:?}, {w}x{h}"
                        );
                    }
                }
            }
        }
    }
    assert!(cut > uncut, "cut {cut} times and left whole {uncut}");
}

#[test]
fn the_walk_that_stops_at_a_screen_finds_the_bottom_of_a_full_count() {
    let text = |n: usize| match n % 9 {
        0 => String::new(),
        1 => "x".repeat(n * 9),
        2 => "漢".repeat(n * 3),
        3 => "\t".repeat(n),
        4 => "ab ".into(),
        5 => "x".repeat(400),
        6 => "a\u{200b}".repeat(n * 2),
        7 => format!("{}\r", "x".repeat(n)),
        _ => format!("a{}", "漢b".repeat(n)),
    };
    for count in [0, 1, 2, 5, 14, 40] {
        let mut view = PagerView::new_plain("t", (0..count).map(text).collect());
        for (w, wrap) in [(0u16, true), (1, true), (7, true), (30, true), (30, false)] {
            view.wrap = wrap;
            view.last_body_w.set(w);
            for vh in [0u16, 1, 2, 3, 10, 14, 24, 200] {
                let by_rows = wrap && w > 0 && vh > 0;
                let rows = |l: &Line<'static>| {
                    if by_rows {
                        visual_rows(l, w.into(), 4)
                    } else {
                        1
                    }
                };
                let below = |i: usize| view.lines.range(i..).map(rows).sum::<usize>();
                let h = usize::from(vh);
                let content = (0..=count).rev().find(|&i| below(i) >= h).unwrap_or(0);
                let marker = usize::from(h > 0 && below(0) >= h);
                // A line taller than the screen is left a row at a time: with
                // a row of it still above the end marker, it stays the top one.
                let tall = by_rows
                    && marker > 0
                    && (view.lines[content].width() > usize::from(w) * h
                        || view.lines[content].to_string().len() > usize::from(w) * h
                        || rows(&view.lines[content]) > h);
                let marker = if tall && below(content + 1) + 1 < h {
                    0
                } else {
                    marker
                };
                let case = format!("{count} lines, {w} wide, wrap {wrap}, {vh} rows");
                assert_eq!(view.scroll_max(vh), content + marker, "{case}");

                view.eof_in_content = true;
                assert_eq!(view.scroll_max(vh), content, "{case}, its own marker");
                view.eof_in_content = false;

                for scroll in 0..=content + marker {
                    view.scroll = scroll;
                    if tall {
                        let says = view.position_indicator(vh);
                        match scroll {
                            0 if below(0) <= h => assert_eq!(says, "All", "{case}"),
                            0 => assert_eq!(says, "Top", "{case}"),
                            s if s > content => assert_eq!(says, "Bot", "{case}"),
                            _ => assert!(says.ends_with('%'), "{case} at {scroll}: {says}"),
                        }
                        continue;
                    }
                    let says = match scroll {
                        0 if content == 0 => "All".to_owned(),
                        0 => "Top".to_owned(),
                        s if s == content + marker => "Bot".to_owned(),
                        s => format!("{}%", s * 100 / (content + marker)),
                    };
                    assert_eq!(view.position_indicator(vh), says, "{case} at {scroll}");
                }
            }
        }
    }
}

/// What the cut counts on for a character it can't place.
#[test]
fn no_character_is_wider_than_three_cells() {
    use ratatui::buffer::CellWidth as _;
    let widest = (' '..=char::MAX)
        .filter(|c| !c.is_control())
        .max_by_key(|c| c.to_string().cell_width());
    assert!(
        widest.is_some_and(|c| c.to_string().cell_width() == 3),
        "{widest:?}"
    );
}
