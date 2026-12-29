//! Who claimed a menu's entry, in the box's top border: only where the menu's
//! own rows leave no line for it. By the screen, and by clicks on it.

use super::*;
use crate::app::mouse::chord_hit::entry_at;

/// The cursor on `src/<name>`, committed and then changed, whose menu fills a
/// screen of 80x24, with an agent for each of `calls`.
fn changed(t: &mut Many, name: &str, calls: &[&str]) {
    let home = t.home(0);
    let file = home.join("src").join(name);
    std::fs::write(&file, "one\n").unwrap();
    run_git(&home, &["add", "-A"]);
    run_git(&home, &["commit", "-q", "--allow-empty", "-m", "c2"]);
    std::fs::write(&file, "two\n").unwrap();
    go(t, &home.join("src"));
    t.app.state.refresh_git_state();
    on(t, name);
    for (tab, name_of) in calls.iter().enumerate() {
        t.agent(0);
        call(t, tab, name_of);
    }
    t.app.view.term_size = (80, 24);
}

/// [`changed`], each of the agents having claimed it.
fn claimed(t: &mut Many, name: &str, calls: &[&str]) {
    changed(t, name, calls);
    for tab in 0..calls.len() {
        claims(t, 0, tab, &[&format!("src/{name}")]);
    }
}

/// The top border of the cursor's menu on a screen `w` wide.
fn top(t: &mut Many, w: u16) -> String {
    t.app.view.term_size.0 = w;
    open_menu(t);
    let drawn = popup(t);
    assert!(!drawn[1].contains("Claimed"), "both: {drawn:?}");
    drawn[0].clone()
}

/// The entry that a click on each cell of the drawn box's top border fires.
fn hits(t: &Many) -> Vec<Option<usize>> {
    let (w, h) = t.app.view.term_size;
    let frame = ratatui::layout::Rect::new(0, 0, w, h);
    let menu = t.app.chord_hint_drawn(&t.app.frame_layout(frame), frame);
    let menu = menu.expect("a menu");
    let cells = menu.rect.left()..menu.rect.right();
    cells.map(|x| entry_at(&menu, x, menu.rect.y)).collect()
}

/// The owner's three drawings, and the menu under them has every row it had.
#[test]
fn a_changed_files_border_says_who_claimed_it() {
    for (name, calls, want) in [
        (
            "a.rs",
            &["claude"][..],
            "┌ a.rs · claimed: ^a 1 claude · ? all keys ──────┐",
        ),
        (
            "a.rs",
            &["claude", "codex", "agy"],
            "┌ a.rs · claimed: ^a 1 claude +2 · ? all keys ───┐",
        ),
        (
            "claimed_files.rs",
            &["jar_campaign", "codex", "agy"],
            "┌ claimed_files.rs · claimed: ^a 1 jar_campa… +2 ┐",
        ),
        (
            "a_rather_long_name_of_a_file.rs",
            &["jar_campaign"],
            "┌ a_rather_long_name_of_a_file.rs · claimed ─────┐",
        ),
    ] {
        files(|t| {
            changed(t, name, calls);
            open_menu(t);
            let without = popup(t);
            assert!(
                without.iter().any(|row| row.contains(" gd ")),
                "premise: {without:?}"
            );
            for tab in 0..calls.len() {
                claims(t, 0, tab, &[&format!("src/{name}")]);
            }
            for w in [80, 60] {
                assert_eq!(top(t, w), want, "{w} columns");
                assert_eq!(popup(t)[1..], without[1..], "{w} columns");
            }
        });
    }
}

#[test]
fn a_changed_file_with_three_claims_at_80x24() {
    files(|t| {
        claimed(t, "a.rs", &["claude", "codex", "agy"]);
        open_menu(t);
        insta::assert_snapshot!(popup(t).join("\n"));
    });
}

#[test]
fn a_changed_file_with_three_claims_at_60x24() {
    files(|t| {
        claimed(t, "claimed_files.rs", &["jar_campaign", "codex", "agy"]);
        t.app.view.term_size = (60, 24);
        open_menu(t);
        insta::assert_snapshot!(popup(t).join("\n"));
    });
}

/// `? all keys` goes first, then the agent's name is cut, then it goes with its
/// key, and last the file's name is cut. The count is always there.
#[test]
fn what_gives_way_does_so_in_order() {
    files(|t| {
        claimed(t, "a.rs", &["jar_campaign", "codex", "agy"]);
        for (w, want) in [
            (50, "┌ a.rs · claimed: ^a 1 jar_campaign +2 ──────────┐"),
            (40, "┌ a.rs · claimed: ^a 1 jar_campaign +2 ┐"),
            (39, "┌ a.rs · claimed: ^a 1 jar_campai… +2 ┐"),
            (34, "┌ a.rs · claimed: ^a 1 jar_c… +2 ┐"),
            (33, "┌ a.rs · claimed +2 ────────────┐"),
            (24, "┌ a.rs · claimed +2 ───┐"),
        ] {
            assert_eq!(top(t, w), want, "{w} columns");
        }
    });
    files(|t| {
        claimed(t, "a.rs", &["claude"]);
        let all = "┌ a.rs · claimed: ^a 1 claude · ? all keys ┐";
        assert_eq!(top(t, 44), all);
        assert_eq!(top(t, 43), "┌ a.rs · claimed: ^a 1 claude ────────────┐");
    });
    files(|t| {
        claimed(t, "claimed_files.rs", &["claude", "codex", "agy"]);
        assert_eq!(top(t, 33), "┌ claimed_files.rs · claimed +2 ┐");
        assert_eq!(top(t, 32), "┌ claimed_files.… · claimed +2 ┐");
        assert_eq!(top(t, 24), "┌ claime… · claimed +2 ┐");
    });
}

/// On every screen a claim is said once: in lines, or in the border where those
/// have no room.
#[test]
fn a_claim_is_in_the_lines_or_in_the_border_never_both() {
    files(|t| {
        claimed(t, "a.rs", &["jar_campaign", "codex", "agy"]);
        let (mut wrong, mut seen) = (Vec::new(), [0; 3]);
        for dir in [false, true] {
            if dir {
                go(t, &t.home(0));
                on(t, "src");
            }
            for (w, h) in (24..=130).flat_map(|w| (8..=24).map(move |h| (w, h))) {
                t.app.view.term_size = (w, h);
                open_menu(t);
                let drawn = popup(t);
                let lines = drawn[1].starts_with("│ Claimed");
                let word = if dir { "claimed inside" } else { "claimed" };
                let border = drawn[0].contains(&format!(" · {word}"));
                if lines == border {
                    wrong.push(format!("{w}x{h}: {:?}", &drawn[..2]));
                }
                if border && !drawn[0].contains(" +2 ") {
                    wrong.push(format!("{w}x{h}, no count: {}", drawn[0]));
                }
                seen[usize::from(dir)] += usize::from(border);
                seen[2] += usize::from(lines);
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(seen.iter().all(|n| *n > 100), "premise: {seen:?}");
    });
}

/// A directory with something claimed in it, on a screen its rows fill.
#[test]
fn a_directorys_border_says_what_is_claimed_inside() {
    files(|t| {
        claimed(t, "a.rs", &["jar_campaign", "codex"]);
        go(t, &t.home(0));
        on(t, "src");
        t.app.view.term_size = (80, 24);
        open_menu(t);
        // The least screen that has room for a line, less a row.
        while popup(t)[1].starts_with("│ Claimed") {
            t.app.view.term_size.1 -= 1;
        }
        let drawn = popup(t);
        println!("{:?}\n{}", t.app.view.term_size, drawn.join("\n"));
        let want = "┌ src · claimed inside: ^a 1 jar_campaign +1 ";
        assert!(drawn[0].starts_with(want), "{}", drawn[0]);
        assert_eq!(top(t, 27), "┌ src · claimed inside +1 ┐");
        assert_eq!(top(t, 26), "┌ s… · claimed inside +1 ┐");
        assert_eq!(top(t, 24), "┌ claimed inside +1 ───┐");
        claims(t, 0, 1, &["src"]);
        let itself = top(t, 80);
        assert!(
            itself.starts_with("┌ src · claimed: ^a 2 codex "),
            "{itself}"
        );
    });
}

/// An agent of another project is named with it and has no key, as in the lines.
#[test]
fn another_projects_agent_has_no_key_in_the_border() {
    pointed(|t| {
        changed(t, "a.rs", &["claude"]);
        let (id, home) = (t.ids[1], t.home(0));
        agent_tab_in(&mut t.app, id, &home, "codex");
        claims(t, 1, 0, &["src/a.rs"]);
        let want = "┌ a.rs · claimed: bproj › codex · ? all keys ────┐";
        assert_eq!(top(t, 80), want);
        let (x, y) = drawn_at(&mut t.app, "› codex");
        click(&mut t.app, (x, y));
        assert_eq!(whereabouts(t), (1, 0));
    });
}

/// Each cell of the border, clicked: the agent's part goes to its tab, the
/// count opens the list of every claim, and the rest leaves the menu as it is.
#[test]
fn a_click_on_the_border_does_what_its_line_would() {
    pointed(|t| {
        claimed(t, "a.rs", &["claude", "codex", "agy"]);
        for (w, agent, count) in [(80, "^a 1 claude", "+2"), (30, "claimed", "+2")] {
            let border = top(t, w);
            let said = |part: &str| {
                let from = border[..border.find(part).unwrap()].chars().count();
                from..from + part.chars().count()
            };
            let (agent, count) = (said(agent), said(count));
            for (n, _) in border.chars().enumerate() {
                t.app.set_pane_focus(false);
                open_menu(t);
                let (x, y) = drawn_at(&mut t.app, "┌ a.rs");
                click(&mut t.app, (x + u16::try_from(n).unwrap(), y));
                let is_list = t.app.view.project_mut().pager.take().is_some();
                let did = (t.app.state.pane_focused(), is_list, !popup(t).is_empty());
                let want = if agent.contains(&n) {
                    (true, false, false)
                } else if count.contains(&n) {
                    (false, true, false)
                } else {
                    (false, false, true)
                };
                assert_eq!(did, want, "column {n} of {border}");
                if want.0 {
                    assert_eq!(whereabouts(t), (0, 0));
                }
            }
        }
    });
}

/// The arrows go from the first of the menu's own rows to the last.
#[test]
fn no_arrow_reaches_the_border() {
    files(|t| {
        claimed(t, "a.rs", &["claude", "codex", "agy"]);
        assert!(top(t, 80).contains("claimed: "));
        let said = hits(t).into_iter().flatten().max().expect("a part");
        let rows = t.app.view.chord_hint.as_ref().unwrap().rows.len();
        for step in 0..2 * rows {
            let code = [KeyCode::Down, KeyCode::Up][step / rows];
            key(t, code);
            let hint = t.app.view.chord_hint.as_ref().unwrap();
            let selected = hint.menu.as_ref().unwrap().selected;
            assert!(selected > Some(said), "{selected:?} after {step}");
        }
    });
}

/// Names of wide characters, marks that join the character before them, bidi
/// marks and escapes: the corner stays where it is, nothing unseen is drawn,
/// and a click finds the parts where they are drawn.
#[test]
fn odd_names_keep_the_border_whole() {
    let odd = [
        "数据处理的文件名.rs",
        "\u{202e}sr.a\u{1b}[31m.rs",
        "e\u{301}e\u{301}e\u{301}👩\u{200d}💻❤\u{fe0f}.rs",
        " · claimed.rs",
    ];
    for name in odd {
        files(|t| {
            let agent = name.trim_end_matches(".rs");
            changed(t, name, &[agent, "codex", "agy"]);
            for tab in 0..3 {
                claims(t, 0, tab, &["src"]);
            }
            let mut seen = 0;
            for w in 24..=130 {
                t.app.view.term_size.0 = w;
                open_menu(t);
                let buf = drawn(&mut t.app);
                let hits = hits(t);
                // Two columns of rows leave the claims their lines.
                let cells = buf.content.iter();
                let screen: String = cells.map(ratatui::buffer::Cell::symbol).collect();
                if screen.contains("│ Claimed by:") {
                    assert!(w > 90 && hits.iter().all(Option::is_none), "{w}");
                    continue;
                }
                seen += 1;
                let (x, y) = drawn_at(&mut t.app, "┌ ");
                let cell = |n: usize| buf[(x + u16::try_from(n).unwrap(), y)].symbol();
                let cells: Vec<&str> = (0..hits.len()).map(cell).collect();
                let row = cells.concat();
                assert_eq!(*cells.last().unwrap(), "┐", "{w}: {row}");
                assert!(!row.contains(['\u{202e}', '\u{1b}']), "{w}: {row}");
                let agent = hits.iter().position(Option::is_some);
                let (agent, count) = (hits[agent.expect("a part")], hits.iter().flatten().max());
                let of = |entry: Option<usize>| -> String {
                    let on = hits.iter().zip(&cells).filter(|(hit, _)| **hit == entry);
                    on.map(|(_, cell)| *cell).collect()
                };
                assert_eq!(of(count.copied()), "+2", "{w}: {row}");
                let agent = of(agent);
                let is_said = agent == "claimed" || agent.starts_with("^a 1 ");
                assert!(is_said, "{w}: {agent:?} in {row}");
            }
            assert!(seen > 60, "premise: {seen}");
        });
    }
}

/// Where the box's left edge falls on the second half of a wide character of the
/// list, the edge is drawn, not that character.
#[test]
fn a_box_over_wide_names_has_its_whole_edge() {
    files(|t| {
        let name = "数据处理的文件名".repeat(6) + ".rs";
        claimed(t, &name, &["claude"]);
        let mut wrong = Vec::new();
        for w in 60..=140 {
            t.app.view.term_size.0 = w;
            open_menu(t);
            let frame = ratatui::layout::Rect::new(0, 0, w, 24);
            let menu = t.app.chord_hint_drawn(&t.app.frame_layout(frame), frame);
            let rect = menu.expect("a menu").rect;
            let buf = drawn(&mut t.app);
            let edge = (rect.top()..rect.bottom()).map(|y| buf[(rect.x, y)].symbol());
            let edge: String = edge.collect();
            let whole = "│".repeat(usize::from(rect.height) - 2);
            if edge != format!("┌{whole}└") {
                wrong.push(format!("{w}: {edge}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// A tab that closes or moves with the menu open: the border has the key that
/// goes to the agent now, and none once its tab has closed.
#[test]
fn the_borders_key_follows_its_tab() {
    pointed(|t| {
        t.agent(0);
        changed(t, "a.rs", &["other", "claude"]);
        claims(t, 0, 1, &["src/a.rs"]);
        assert!(top(t, 80).contains("claimed: ^a 2 claude "));
        t.close(0, 0);
        assert!(popup(t)[0].contains("claimed: ^a 1 claude "));
        t.agent(0);
        t.close(0, 0);
        let gone = popup(t);
        assert!(gone[0].contains("claimed: claude "), "{gone:?}");
        let at = drawn_at(&mut t.app, "claude · ?");
        click(&mut t.app, at);
        let flash = t.app.state.flash.as_ref().map(|f| f.text.clone());
        assert_eq!(flash.as_deref(), Some("that tab has closed"));
    });
}

/// The pop-up of a mark is all lines of claims, and has one on the least screen,
/// so its border never says it.
#[test]
fn a_marks_pop_up_says_nothing_in_its_border() {
    pointed(|t| {
        claimed(t, "a.rs", &["claude", "codex", "agy"]);
        let at = mark_of(t, "a.rs");
        click(&mut t.app, at);
        for (w, h) in (24..=130).flat_map(|w| (8..=24).map(move |h| (w, h))) {
            t.app.view.term_size = (w, h);
            let drawn = popup(t);
            assert!(drawn[1].starts_with("│ Claimed by:"), "{w}x{h}: {drawn:?}");
            assert!(!drawn[0].contains("claimed"), "{w}x{h}: {drawn:?}");
        }
    });
}
