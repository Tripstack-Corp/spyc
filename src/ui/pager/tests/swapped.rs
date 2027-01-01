//! Lines replaced under what the reader has open in them: a search, a
//! selection, a place inside a tall line. Each was found in the text before, and
//! can end inside a character of the one there now, or past its end.

use ratatui::{Terminal, backend::TestBackend};

use super::*;

/// What a view that draws itself again does once it has its new lines.
#[derive(Debug, Clone, Copy)]
enum Then {
    /// A git view's loading screen, the session picker, closed projects that join
    /// the switcher, the file finder, a scrollback's first part.
    Nothing,
    /// A project moved in the switcher and a folder deleted from the jump history.
    Replaces,
    /// `:events` and `:stderr`.
    ReplacesClampsAndScrolls,
    /// `:pane-info`, and a task's output that is over.
    Clamps,
    /// The worktree picker.
    FindsAgain,
    /// The board, its threads, the hosts and their programs, a list's help.
    FindsAgainAndClamps,
    /// The disk tree, a folded page, a diff laid out again.
    FindsAmongFolds,
}

const THEN: [Then; 7] = [
    Then::Nothing,
    Then::Replaces,
    Then::ReplacesClampsAndScrolls,
    Then::Clamps,
    Then::FindsAgain,
    Then::FindsAgainAndClamps,
    Then::FindsAmongFolds,
];

impl Then {
    /// Put `new` in `view` as the views do.
    fn run(self, view: &mut PagerView, new: Vec<Line<'static>>) {
        if matches!(self, Self::Replaces | Self::ReplacesClampsAndScrolls) {
            view.replace_lines(new.into());
        } else {
            view.lines = new.into();
        }
        match self {
            Self::Nothing | Self::Replaces => {}
            Self::ReplacesClampsAndScrolls => {
                view.clamp_state_to_lines();
                view.clamp_scroll_auto();
            }
            Self::Clamps => view.clamp_state_to_lines(),
            Self::FindsAgain => view.find_matches_again(),
            Self::FindsAgainAndClamps => {
                view.find_matches_again();
                view.clamp_state_to_lines();
            }
            Self::FindsAmongFolds => {
                view.clamp_scroll_auto();
                view.find_matches_among_folds(true);
            }
        }
    }
}

/// `n` to a hit in a line taller than the screen, whose text has changed since
/// the search: the hit's place can be inside a character.
#[test]
fn n_in_a_tall_line_that_changed_goes_to_a_whole_character() {
    let mut view = PagerView::new_plain("a", vec!["a b ".repeat(600)]);
    view.last_body_w.set(40);
    view.begin_search();
    view.search_push_char('b');
    assert!(view.commit_search(6));
    for lead in ["", "a", "aa"] {
        view.lines[0] = Line::from(format!("{lead}{}", "\u{4e2d}".repeat(800)));
        for _ in 0..8 {
            view.search_repeat(6);
        }
    }
    assert_eq!(view.current_match_line(), Some(0));
}

/// The same place can be a mark on the letter before it, or the joiner of an
/// emoji: the top row starts with the whole of what is drawn there.
#[test]
fn n_in_a_tall_line_that_changed_goes_to_the_start_of_a_cluster() {
    let rest = "a".repeat(400);
    let accent = format!("\u{e9}aaaaaaaae\u{301}{rest}");
    let family = format!("\u{e9}aaaaaa\u{1F468}\u{200D}\u{1F469}{rest}");
    let (letter, mark) = accent.split_at(11);
    let parted = Line::from(vec![
        Span::raw(letter.to_owned()),
        Span::raw(mark.to_owned()),
    ]);
    let shown = [Line::from(accent.clone()), Line::from(family), parted].map(|line| {
        let mut view = PagerView::new_plain("a", vec![format!("{}b{rest}", "a".repeat(12))]);
        view.full_width = true;
        view.show_line_numbers = false;
        view.last_body_w.set(40);
        view.begin_search();
        view.search_push_char('b');
        assert!(view.commit_search(2));
        view.lines[0] = line;
        view.search_repeat(2);
        let mut terminal = Terminal::new(TestBackend::new(40, 2)).unwrap();
        terminal
            .draw(|f| super::super::render(f, Rect::new(0, 0, 40, 2), &view, &Theme::default()))
            .unwrap();
        let first = terminal.backend().buffer().cell((0, 0)).unwrap();
        (view.top_place(), first.symbol().to_owned())
    });
    let family = "\u{1F468}\u{200D}\u{1F469}";
    let whole = [((0, 10), "e\u{301}"), ((0, 8), family), ((0, 10), "e")];
    assert_eq!(shown, whole.map(|(place, drawn)| (place, drawn.to_owned())));
}

/// So does a reader's place in it, whatever the view does once it has its new text:
/// the place was byte 40, which is now a mark, or inside a character.
#[test]
fn a_place_in_a_tall_line_that_changed_is_the_start_of_a_cluster() {
    let rest = "a".repeat(4000);
    let accent = format!("{}e\u{301}{rest}", "a".repeat(39));
    let wide = format!("{}\u{4e2d}{rest}", "a".repeat(38));
    let family = format!("{}\u{1F468}\u{200D}\u{1F469}{rest}", "a".repeat(36));
    let (letter, mark) = accent.split_at(40);
    let parted = vec![Span::raw(letter.to_owned()), Span::raw(mark.to_owned())];
    let cases = [
        (Line::from(accent.clone()), 39, "e\u{301}"),
        (Line::from(parted), 39, "e"),
        (Line::from(wide), 38, "\u{4e2d}"),
        (Line::from(family), 36, "\u{1F468}\u{200D}\u{1F469}"),
    ];
    for then in THEN {
        for (line, byte, drawn) in &cases {
            let mut view = PagerView::new_plain("a", vec!["b".repeat(4000)]);
            view.full_width = true;
            view.show_line_numbers = false;
            view.last_body_w.set(40);
            view.last_viewport_h.set(4);
            view.scroll_by(1, 4);
            assert_eq!(view.top_place(), (0, 40), "premise");
            then.run(&mut view, vec![line.clone()]);
            assert_eq!(view.top_place(), (0, *byte), "{then:?} {drawn}");
            view.clamp_state_to_lines();
            // As many as its bytes, all of them ASCII.
            assert_eq!(view.inside_top(), (*byte, *byte), "{then:?} {drawn}");
            let mut terminal = Terminal::new(TestBackend::new(40, 4)).unwrap();
            terminal
                .draw(|f| {
                    super::super::render(f, Rect::new(0, 0, 40, 4), &view, &Theme::default());
                })
                .unwrap();
            let first = terminal.backend().buffer().cell((0, 0)).unwrap();
            assert_eq!(first.symbol(), *drawn, "{then:?}");
        }
    }
}

/// The colour of a hit from the text before cuts no cluster in two: a letter
/// keeps its accent, and a family stays one emoji.
#[test]
fn a_hit_of_the_text_before_colours_whole_clusters() {
    for cluster in ["e\u{301}", "\u{1F468}\u{200D}\u{1F469}"] {
        let mut view = PagerView::new_plain("a", vec!["ab".repeat(1200)]);
        view.full_width = true;
        view.show_line_numbers = false;
        view.last_body_w.set(40);
        view.begin_search();
        view.search_push_char('b');
        assert!(view.commit_search(6));
        view.lines[0] = Line::from(cluster.repeat(600));
        let mut terminal = Terminal::new(TestBackend::new(40, 6)).unwrap();
        terminal
            .draw(|f| super::super::render(f, Rect::new(0, 0, 40, 6), &view, &Theme::default()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let wide = unicode_width::UnicodeWidthStr::width(cluster);
        for x in (0..40).step_by(wide) {
            assert_eq!(buf.cell((x as u16, 0)).unwrap().symbol(), cluster, "at {x}");
        }
    }
}

/// Whatever a view does once its lines are replaced, `n`, `N`, a copy, a click
/// and the next frame cut no character and reach no line that isn't there.
#[test]
fn lines_replaced_under_a_search_or_a_selection_are_drawn_and_read() {
    // Characters of one byte to four, a tab, a letter with an accent, an emoji
    // of several with a joiner to mark, and the space, which is searched for.
    const CHARS: [&str; 9] = [
        " ",
        " ",
        "a",
        "\u{b7}",
        "\u{4e2d}",
        "\u{1f336}",
        "e\u{301}",
        "\t",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}",
    ];
    let mut seed = 5_u64;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % below
    };
    let theme = Theme::default();
    let area = Rect::new(0, 0, 40, 8);
    for round in 0..1200 {
        // Each line a few characters, one taller than the screen, or one of more
        // than a long line's bytes, in two spans: colouring can part a cluster.
        let mut lines = || -> Vec<Line<'static>> {
            let count = 1 + next(12);
            let mut all = Vec::new();
            for _ in 0..count {
                let most = [12, 12, 12, 60, 400, 900][next(6)];
                let long = next(most);
                let text: String = (0..long).map(|_| CHARS[next(9)]).collect();
                let half = text.char_indices().nth(next(8)).map_or(0, |(at, _)| at);
                let (one, two) = text.split_at(half);
                all.push(Line::from(vec![
                    Span::raw(one.to_owned()),
                    Span::raw(two.to_owned()),
                ]));
            }
            all
        };
        let first = lines();
        let later: Vec<_> = (0..3).map(|_| lines()).collect();
        let mut view = PagerView::new_styled("a", first);
        view.wrap = next(3) != 0;
        view.show_whitespace = next(4) == 0;
        view.streaming = next(2) == 0;
        view.last_body_w.set(36);
        view.last_viewport_h.set(6);
        if next(4) == 0 {
            view.picker_cursor = Some(next(view.lines.len()));
        }
        if next(2) == 0 {
            view.begin_search();
        } else {
            view.begin_search_backward();
        }
        view.search_push_char(' ');
        view.commit_search(6);
        for _ in 0..next(6) {
            view.search_repeat(6);
        }
        match next(5) {
            0 => view.begin_char_selection(next(view.lines.len()), next(50)),
            1 => view.enter_placement(),
            2 => view.enter_visual(),
            3 => view.enter_visual_block(),
            _ => {}
        }
        view.extend_char_selection(next(view.lines.len()), next(50));
        let then = THEN[round % THEN.len()];
        for new in later {
            then.run(&mut view, new);
            for step in [next(8), next(8)] {
                match step {
                    0 => view.search_repeat(6),
                    1 => view.search_repeat_opposite(6),
                    2 => view.scroll_by(1, 6),
                    3 => view.scroll_by(-1, 6),
                    4 => view.scroll_to_bottom(6),
                    5 => view.placement_move(1, 3, 6),
                    6 => view.visual_move(1, 6),
                    _ => _ = view.visual_yank_text(false),
                }
                let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
                terminal
                    .draw(|f| super::super::render(f, area, &view, &theme))
                    .unwrap();
                view.hit_test(next(40) as u16, next(8) as u16);
                view.position_indicator(6);
            }
        }
    }
}
