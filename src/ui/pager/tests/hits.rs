//! What a search holds: a file can have millions of places a query is at.

use super::*;

/// A search for a character that is all over a long line holds a few bytes for
/// each place, still counts and visits them all, and holds nothing once it is
/// given up.
#[test]
fn a_search_with_very_many_hits_holds_little_and_counts_them_all() {
    const HITS: usize = 200_000;
    let mut view = PagerView::new_plain("one line", vec!["ab 7 ".repeat(HITS)]);
    view.last_body_w.set(80);
    let before = view.held();
    view.begin_search();
    view.search_push_char('7');
    assert!(view.commit_search(20));
    assert_eq!(view.status_text(), Some(format!("/7  1/{HITS}")));
    view.search_repeat_opposite(20);
    assert_eq!(view.status_text(), Some(format!("/7  {HITS}/{HITS}")));
    view.search_repeat(20);
    assert_eq!(view.status_text(), Some(format!("/7  1/{HITS}")));
    let holds = view.held() - before;
    assert!(holds <= HITS * 6, "{holds} bytes for {HITS} hits");
    view.cancel_search();
    assert_eq!(view.held(), before);
}

/// The list answers as a plain one of the same hits does, however it was put
/// together: hits of a line and of many, near each other and far, added one at
/// a time, cut and joined.
#[test]
fn a_list_of_hits_is_the_plain_list_of_them() {
    use super::super::hits::Hits;
    let mut seed = 7_u64;
    let mut next = |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        ((seed >> 33) % below) as usize
    };
    let mut some = |n: usize| {
        let (mut line, mut from) = (0, 0);
        let hit = |_| {
            if next(3) == 0 {
                line += next(400);
                from = 0;
            }
            from += [0, 1, 200, 70_000][next(4)];
            let bytes = (from, from + [0, 1, 5, 300][next(4)]);
            Hit { line, bytes }
        };
        let mut hits: Vec<Hit> = (0..n).map(hit).collect();
        hits.sort_by_key(|hit| (hit.line, hit.bytes.0));
        hits
    };
    let same = |hits: &Hits, plain: &[Hit]| {
        assert_eq!(hits.len(), plain.len());
        assert_eq!(hits.is_empty(), plain.is_empty());
        assert_eq!(hits.last(), plain.last().copied());
        assert!(hits.iter().eq(plain.iter().copied()));
        assert_eq!(hits.get(plain.len()), None);
        for i in (0..plain.len()).step_by(37).chain([255, 256, 257]) {
            assert_eq!(hits.get(i), plain.get(i).copied(), "{i}");
            assert!(hits.from(i).eq(plain.iter().skip(i).copied()), "{i}");
            let Some((line, byte)) = plain.get(i).map(Hit::place) else {
                continue;
            };
            for place in [(line, byte), (line, byte + 1), (line + 1, 0), (0, 0)] {
                let at = plain.partition_point(|hit| hit.place() < place);
                assert_eq!(hits.first_from(place), at, "{place:?}");
                let ahead = plain.iter().position(|hit| hit.place() >= place);
                assert_eq!(hits.nearest(place, false), ahead.unwrap_or(0));
                let behind = plain.iter().rposition(|hit| hit.place() <= place);
                assert_eq!(hits.nearest(place, true), behind.unwrap_or(plain.len() - 1));
            }
        }
    };
    for n in [0, 1, 2, 255, 256, 257, 512, 1500] {
        for cut in [0, 1, 200, 256, 300, 512, 1499, 9999] {
            let mut plain = some(n);
            let mut hits: Hits = plain.iter().copied().collect();
            same(&hits, &plain);
            plain.truncate(cut);
            hits.truncate(cut);
            same(&hits, &plain);
            let lines = plain.last().map_or(0, |hit| hit.line + 1);
            let later = some(cut.min(700));
            hits.append(later.iter().copied().collect(), lines);
            plain.extend(later.into_iter().map(|hit| Hit {
                line: hit.line + lines,
                ..hit
            }));
            same(&hits, &plain);
            let end = Hit {
                line: plain.last().map_or(3, |hit| hit.line + 200),
                bytes: (9, 12),
            };
            hits.push(end);
            plain.push(end);
            same(&hits, &plain);
        }
    }
}

/// A search finds the lines whose lowercase, taken whole as the query's is,
/// holds the query's: a last sigma's is `ς` in both.
#[test]
fn a_search_lowercases_a_line_as_it_does_the_query() {
    use super::super::scroll_search::hits_in;
    let texts = [
        "ΟΔΟΣ",
        "ΟΔΟΣ ΑΘΗΝΑΣ",
        "οδος",
        "οδοσ",
        "Σ",
        "aΣ b",
        "ΑΣΑ",
        "İstanbul",
        "ISTANBUL",
        "\u{212a}elvin",
        "KELVIN k",
        "STRASSE",
        "Straße ẞ",
        "日本語 Fn",
        "FN main()",
        "",
        " ",
    ];
    let lines: Vec<Line<'static>> = texts.iter().map(|text| Line::from(*text)).collect();
    let rule = PagerView::new_plain("a", Vec::<String>::new()).tab_rule();
    for query in texts {
        let mut found: Vec<usize> = hits_in(&lines, query, rule)
            .iter()
            .map(|h| h.line)
            .collect();
        // A line can hold the query several times.
        found.dedup();
        let holds = |text: &&str| text.to_lowercase().contains(&query.to_lowercase());
        let want: Vec<usize> = (0..texts.len()).filter(|i| holds(&texts[*i])).collect();
        assert_eq!(found, want, "{query:?}");
    }
}

/// Each place a search finds is a hit of its own, several in a short line too:
/// the count has them all, `n` goes to each and each is marked (#2794).
#[test]
fn each_match_in_a_short_line_is_a_hit() {
    let lines = ["a cat and a cat", "none", "Cat"].map(str::to_owned);
    let mut view = PagerView::new_plain("a", lines.to_vec());
    view.last_body_w.set(40);
    view.begin_search();
    "cat".chars().for_each(|c| view.search_push_char(c));
    assert!(view.commit_search(12));
    assert_eq!(view.status_text().as_deref(), Some("/cat  1/3"));
    let place = |view: &PagerView| match &view.search {
        Search::Active {
            matches, cursor, ..
        } => matches.get(*cursor).map(|hit| hit.place()),
        _ => None,
    };
    let mut went = vec![place(&view)];
    for _ in 0..3 {
        view.search_repeat(12);
        went.push(place(&view));
    }
    let want = [(0, 2), (0, 12), (2, 0), (0, 2)].map(Some);
    assert_eq!(went, want);
    let marked = view.hits_shown(0, 0..lines[0].len());
    let marked: Vec<_> = marked.unwrap_or_default().iter().map(|m| m.0).collect();
    assert_eq!(marked, [(2, 5), (12, 15)]);
}

/// `n` to a hit whose line has been replaced by a shorter one since, as while a
/// git view's new layout lands.
#[test]
fn n_to_a_line_replaced_by_a_shorter_one_goes_to_the_line() {
    let lines = vec!["some words".to_owned(), "more words".to_owned()];
    let mut view = PagerView::new_plain("a", lines);
    view.last_body_w.set(40);
    view.begin_search();
    "words".chars().for_each(|c| view.search_push_char(c));
    assert!(view.commit_search(12));
    view.lines[1] = Line::from("}");
    view.search_repeat(12);
    assert_eq!(view.current_match_line(), Some(1));
}

/// In a short line with several hits, the one `n` is on is drawn apart from
/// the others, with colour and with none: `n` that only turned the count
/// would look as if it stood still.
#[test]
fn n_in_a_short_line_marks_the_hit_it_is_on() {
    use ratatui::style::Modifier;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, layout::Rect};
    let text = "a cat and a cat";
    let at = |i: usize| u16::try_from(i).unwrap();
    let cats = [
        at(text.find("cat").unwrap()),
        at(text.rfind("cat").unwrap()),
    ];
    for theme in [Theme::default(), Theme::default().toggled()] {
        let drawn = |view: &PagerView| -> Buffer {
            let mut terminal = Terminal::new(TestBackend::new(40, 6)).unwrap();
            terminal
                .draw(|f| super::super::render(f, Rect::new(0, 0, 40, 6), view, &theme))
                .unwrap();
            terminal.backend().buffer().clone()
        };
        // The current hit's look. With no colour its bold and underline are
        // what tells it apart (`color_depth::strip_buffer`).
        let current = |buf: &Buffer| {
            cats.map(|x| {
                let cell = buf.cell((x, 0)).unwrap();
                let marked = Modifier::BOLD | theme.mono_underline();
                cell.bg == theme.cursor_bg && cell.modifier.contains(marked)
            })
        };
        let mut view = PagerView::new_plain("a", vec![text.to_owned(), "none".to_owned()]);
        // No border and no gutter: a column is a cell.
        view.full_width = true;
        view.show_line_numbers = false;
        view.last_body_w.set(40);
        view.begin_search();
        "cat".chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(6));
        assert_eq!(view.status_text().as_deref(), Some("/cat  1/2"));
        let buf = drawn(&view);
        assert_eq!(buf.cell((cats[0], 0)).unwrap().symbol(), "c", "premise");
        assert_eq!(current(&buf), [true, false], "mono {}", theme.mono);
        view.search_repeat(6);
        assert_eq!(view.status_text().as_deref(), Some("/cat  2/2"));
        assert_eq!(current(&drawn(&view)), [false, true], "mono {}", theme.mono);
    }
}

/// With wrap off, a line is cut at the screen's edge. `n` to a hit past it
/// still shows which line it is on: something of that line is marked current.
#[test]
fn n_to_a_hit_past_the_edge_still_marks_its_line() {
    use ratatui::style::Modifier;
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};
    let text = format!("foo{}foo", "x".repeat(200));
    for theme in [Theme::default(), Theme::default().toggled()] {
        let mut view = PagerView::new_plain("a", vec![text.clone(), "foo".to_owned()]);
        view.full_width = true;
        view.show_line_numbers = false;
        view.wrap = false;
        view.last_body_w.set(40);
        view.begin_search();
        "foo".chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(6));
        view.search_repeat(6);
        assert_eq!(view.status_text().as_deref(), Some("/foo  2/3"));
        let mut terminal = Terminal::new(TestBackend::new(40, 6)).unwrap();
        terminal
            .draw(|f| super::super::render(f, Rect::new(0, 0, 40, 6), &view, &theme))
            .unwrap();
        let buf = terminal.backend().buffer();
        let marked = Modifier::BOLD | theme.mono_underline();
        let current = (0..40).any(|x| {
            let cell = buf.cell((x, 0)).unwrap();
            cell.bg == theme.cursor_bg && cell.modifier.contains(marked)
        });
        assert!(current, "mono {}", theme.mono);
    }
}

/// A line whose text changes under a search, as each line of a git view's
/// loading screen does at every frame, is still drawn: the hits it was given
/// can end inside a character it has now.
#[test]
fn a_line_that_changed_under_its_hits_is_drawn() {
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};
    // Characters of one byte to four, one that is drawn in no cell of its own,
    // and the space, which every text here has several of.
    const CHARS: [&str; 7] = [
        " ",
        "a",
        "\u{b7}",
        "\u{2d9}",
        "\u{4e2d}",
        "\u{1f336}",
        "e\u{301}",
    ];
    let mut seed = 11_u64;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % below
    };
    // A text of a few characters, and one of more than a long line's bytes.
    let mut text = |long: bool| -> String {
        let n = if long { 1200 } else { 8 + next(12) };
        (0..n).map(|_| CHARS[next(CHARS.len())]).collect()
    };
    let theme = Theme::default();
    for round in 0..300 {
        let (long, wrap) = (round % 10 == 0, round % 3 == 0);
        let mut view = PagerView::new_plain("a", vec![format!("  {}", text(long))]);
        view.full_width = true;
        view.show_line_numbers = false;
        view.wrap = wrap;
        view.last_body_w.set(40);
        view.begin_search();
        view.search_push_char(' ');
        assert!(view.commit_search(6));
        for _ in 0..4 {
            view.lines[0] = Line::from(text(long));
            view.search_repeat(6);
            let mut terminal = Terminal::new(TestBackend::new(40, 6)).unwrap();
            terminal
                .draw(|f| super::super::render(f, Rect::new(0, 0, 40, 6), &view, &theme))
                .unwrap();
        }
    }
}

/// `?` lands on the line the reader is at if it has the word, wherever in it
/// that is, and `n` goes on up from there. In a long line only what is before
/// the reader is that way.
#[test]
fn a_backward_search_begins_with_the_line_at_the_top() {
    let committed = |lines: Vec<String>| {
        let mut view = PagerView::new_plain("a", lines);
        view.last_body_w.set(40);
        view.begin_search_backward();
        "foo".chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(6));
        view
    };
    let mut view = committed(vec!["x foo".into(), "foo".into()]);
    assert_eq!(view.current_match_line(), Some(0));
    view.search_repeat(6);
    assert_eq!(view.current_match_line(), Some(1));

    let mut view = committed(vec!["x foo foo".into(), "foo".into()]);
    assert_eq!(view.status_text().as_deref(), Some("?foo  2/3"));
    view.search_repeat(6);
    assert_eq!(view.status_text().as_deref(), Some("?foo  1/3"));

    let long = format!("{} foo", "x".repeat(1024));
    let view = committed(vec![long, "foo".into()]);
    assert_eq!(view.current_match_line(), Some(1));
}

/// Whether `?` takes the hits further on in the top line goes by whether that
/// line fits the screen, not by its length: those of one that fits are in view,
/// and those of a taller one can be below it.
#[test]
fn a_backward_search_takes_the_top_line_as_a_whole_if_it_fits() {
    let lands = |bytes: usize, width: u16| {
        let long = format!("{} foo", "x".repeat(bytes));
        let mut lines = vec!["foo".to_owned(), long];
        lines.extend(vec!["end".to_owned(); 30]);
        let mut view = PagerView::new_plain("a", lines);
        view.last_body_w.set(width);
        view.last_viewport_h.set(12);
        view.go_to_line(1);
        assert_eq!(view.top_place(), (1, 0), "premise");
        view.begin_search_backward();
        "foo".chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(12));
        view.current_match_line()
    };
    let landed = [lands(1100, 200), lands(900, 40)];
    assert_eq!(
        landed,
        [Some(1), Some(0)],
        "one that fits, and a taller one"
    );
}

/// From every row, `/` and `?` land on a hit, and `n` and `N` then come by each
/// hit once before they are back at it.
#[test]
fn n_and_its_opposite_come_by_each_hit_once_a_round() {
    let long = "foo and more text ".repeat(40);
    let texts = [
        "foo",
        "",
        "a foo foo",
        "none",
        &long,
        "x foo",
        "foofoo foo b",
        "foo",
    ];
    let lines: Vec<String> = texts.iter().map(ToString::to_string).collect();
    let hits: usize = texts.iter().map(|text| text.matches("foo").count()).sum();
    assert_eq!(hits % 6, 0, "premise: a step of two or three misses some");
    let mut tops = Vec::new();
    let mut walk = PagerView::new_plain("a", lines.clone());
    walk.last_body_w.set(30);
    while !tops.contains(&walk.top_place()) {
        tops.push(walk.top_place());
        walk.scroll_by(1, 6);
    }
    assert!(tops.len() > 20, "premise: {tops:?}");
    for (at, top) in tops.iter().cycle().take(tops.len() * 4).enumerate() {
        let way = at / tops.len();
        let (backward, opposite) = (way & 1 == 1, way & 2 == 2);
        let mut view = PagerView::new_plain("a", lines.clone());
        view.last_body_w.set(30);
        view.put_on_top(*top);
        if backward {
            view.begin_search_backward();
        } else {
            view.begin_search();
        }
        "foo".chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(6));
        let landed = view.current_hit();
        let mut seen = Vec::new();
        for _ in 0..hits {
            if opposite {
                view.search_repeat_opposite(6);
            } else {
                view.search_repeat(6);
            }
            let (hit, of) = view.current_hit().expect("a hit");
            assert_eq!(of, hits);
            seen.push(hit);
        }
        let case = format!("{top:?}, backward {backward}, `N` {opposite}: {seen:?}");
        assert_eq!(view.current_hit(), landed, "{case}");
        seen.sort_unstable();
        assert!(seen.into_iter().eq(0..hits), "{case}");
    }
}
