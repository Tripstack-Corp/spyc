//! A screen too short for all a menu says of the claims on its entry: those
//! lines give way, and the menu's own rows are all there.

use super::*;

/// The lines in the open pop-up's box, their padding gone.
fn lines(t: &mut Many) -> Vec<String> {
    let drawn = popup(t);
    let inside = drawn.get(1..drawn.len().max(2) - 1).unwrap_or_default();
    let trim = |row: &String| row.trim_matches(['│', ' ']).to_owned();
    inside.iter().map(trim).collect()
}

/// The menu of the cursor's entry, as [`lines`], on each screen from 8 to 40
/// rows high.
fn at_each_height(t: &mut Many) -> Vec<(u16, Vec<String>)> {
    open_menu(t);
    let all = (8..=40).map(|h| {
        t.app.view.term_size = (80, h);
        (h, lines(t))
    });
    let all = all.collect();
    t.app.clear_chord_hint();
    all
}

/// What is wrong with the menu `with` the claims, by the one without them.
fn wrong(with: &[(u16, Vec<String>)], without: &[(u16, Vec<String>)]) -> Vec<String> {
    let whole = without.last().unwrap().1.len();
    assert!((10..21).contains(&whole), "premise: {without:?}");
    let mut wrong = Vec::new();
    for ((h, with), (_, plain)) in with.iter().zip(without) {
        let room = usize::from(*h) - 2;
        let head = with.len() - plain.len().min(with.len());
        if !with.ends_with(plain) {
            wrong.push(format!("{h} rows high: a row is gone"));
        }
        if (head > 0) != (whole < room) {
            wrong.push(format!("{h} rows high: {head} lines of claims"));
        }
    }
    wrong
}

/// Check the menu of `on_row` in `dir` with one, two, three and seven agents,
/// each of which claims `paths`.
fn every_row_is_there(dir: &str, on_row: &str, paths: &[&str]) {
    let mut all = Vec::new();
    for agents in [1, 2, 3, 7] {
        files(|t| {
            for _ in 0..agents {
                t.agent(0);
            }
            go(t, &t.home(0).join(dir));
            on(t, on_row);
            let without = at_each_height(t);
            for tab in 0..agents {
                claims(t, 0, tab, paths);
            }
            let with = at_each_height(t);
            let wrong = wrong(&with, &without);
            all.extend(
                wrong
                    .iter()
                    .map(|wrong| format!("{agents} agents, {wrong}")),
            );
        });
    }
    assert!(all.is_empty(), "{}", all.join("\n"));
}

#[test]
fn a_files_menu_has_all_its_rows() {
    every_row_is_there("src", "a.rs", &["src/a.rs"]);
}

#[test]
fn a_directorys_menu_has_all_its_rows() {
    every_row_is_there("", "src", &["src/a.rs", "src/b.rs"]);
}

/// With two headings: the directory is claimed itself too.
#[test]
fn a_claimed_directorys_menu_has_all_its_rows() {
    every_row_is_there("", "src", &["src", "src/a.rs", "src/b.rs"]);
}

/// At 80x24, a file's menu has room for one line and the rule, which names the
/// first agent and counts the others.
#[test]
fn one_line_names_the_first_agent_and_counts_the_rest() {
    files(|t| {
        for tab in 0..7 {
            t.agent(0);
            if tab == 0 {
                call(t, 0, "jar_campaign");
            }
            claims(t, 0, tab, &["src/a.rs"]);
            t.app.view.term_size = (80, 24);
            if ![0, 1, 2, 6].contains(&tab) {
                continue;
            }
            let head = menu_head(t);
            println!("{}", popup(t).join("\n"));
            let more = match tab {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            let line = format!("│ Claimed by: ^a 1 jar_campaign{more} ");
            assert!(head[1].starts_with(&line), "{head:?}");
            assert_eq!(head.len(), 3, "{head:?}");
            t.app.clear_chord_hint();
        }
    });
}

/// The paths go first, then the agents after the first are counted, and then
/// one line stays.
#[test]
fn the_paths_go_first_and_then_the_agents_after_the_first() {
    files(|t| {
        for tab in 0..3 {
            t.agent(0);
            claims(t, 0, tab, &["src/a.rs"]);
        }
        go(t, &t.home(0));
        on(t, "src");
        let mut seen: Vec<String> = Vec::new();
        for (_, lines) in at_each_height(t).iter().rev() {
            let head = lines.iter().take_while(|line| !line.starts_with('─'));
            let words = head.map(|line| {
                let words = [
                    "Claimed inside by: ^a 1 claude and 2 more",
                    "Claimed inside by:",
                ];
                let words = words.into_iter().find(|words| line.starts_with(words));
                words.unwrap_or(match line.as_str() {
                    "a.rs" => "path",
                    line if line.starts_with("and 2 more") => "and 2 more",
                    line if line.starts_with("^a ") => "agent",
                    _ => "row",
                })
            });
            let words = words.filter(|words| *words != "row").collect::<Vec<_>>();
            let words = words.join(", ");
            if seen.last() != Some(&words) {
                seen.push(words);
            }
        }
        // The menu has other rows that start with `^a`, so the last is cut short.
        let agents = "agent, path, agent, path, agent, path";
        assert_eq!(
            seen[..4],
            [
                format!("Claimed inside by:, {agents}"),
                "Claimed inside by:, agent, agent, agent".to_owned(),
                "Claimed inside by:, agent, and 2 more".to_owned(),
                "Claimed inside by: ^a 1 claude and 2 more".to_owned(),
            ],
            "{seen:?}"
        );
    });
}

/// The keys pass over the agents that have no line, and the count opens the
/// list of every claim, by the arrows and by a click.
#[test]
fn the_keys_and_a_click_reach_what_is_drawn() {
    let registry = |t: &Many| {
        let pager = t.app.view.project().pager.as_ref();
        pager.is_some_and(|pager| pager.title.contains("registry"))
    };
    pointed(|t| {
        for tab in 0..3 {
            t.agent(0);
            claims(t, 0, tab, &["src/a.rs"]);
        }
        t.app.view.term_size = (80, 24);
        let was = whereabouts(t);
        let selected = |t: &mut Many| {
            let area = drawn(&mut t.app);
            let lit = |x, y| {
                let cell: &ratatui::buffer::Cell = &area[(x, y)];
                cell.modifier.contains(ratatui::style::Modifier::REVERSED)
            };
            let (_, y) = drawn_at(&mut t.app, "Claimed by:");
            let row = (0..80).filter(|x| lit(*x, y));
            let row: String = row.map(|x| area[(x, y)].symbol()).collect();
            row.trim().to_owned()
        };
        open_menu(t);
        key(t, KeyCode::Down);
        assert_eq!(selected(t), "^a 1 claude");
        key(t, KeyCode::Down);
        assert_eq!(selected(t), "and 2 more");
        key(t, KeyCode::Down);
        assert_eq!(selected(t), "", "the file's first");
        key(t, KeyCode::Up);
        key(t, KeyCode::Enter);
        assert!(registry(t), "the count opens the list");
        t.app.view.project_mut().pager = None;

        open_menu(t);
        let (x, y) = drawn_at(&mut t.app, "and 2 more");
        click(&mut t.app, (x + 5, y));
        assert!(registry(t), "so does a click on it");
        t.app.view.project_mut().pager = None;

        open_menu(t);
        let (x, y) = drawn_at(&mut t.app, "Claimed by:");
        assert!(click(&mut t.app, (x + 1, y)).is_empty());
        assert!(!popup(t).is_empty(), "the words are no row");
        assert_eq!(whereabouts(t), was);
        let (x, y) = drawn_at(&mut t.app, "claude and");
        click(&mut t.app, (x + 1, y));
        assert_eq!(whereabouts(t), (0, 0));
        assert!(t.app.state.pane_focused(), "the agent's part goes to it");
    });
}

/// An agent chosen before the screen shrank has no line now, and `Enter`
/// doesn't go to it.
#[test]
fn an_agent_chosen_before_its_line_went_is_no_longer() {
    pointed(|t| {
        for tab in 0..3 {
            t.agent(0);
            claims(t, 0, tab, &["src/a.rs"]);
        }
        t.app.view.term_size = (80, 40);
        let was = whereabouts(t);
        assert_ne!(was.1, 1, "premise");
        open_menu(t);
        key(t, KeyCode::Down);
        key(t, KeyCode::Down);
        t.app.view.term_size = (80, 24);
        key(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), was);
    });
}

/// The pop-up of a mark has no rows of its own, so on the shortest screen each
/// heading still has its agents, by name or counted.
#[test]
fn a_marks_pop_up_never_loses_its_last_line() {
    pointed(|t| {
        for tab in 0..7 {
            t.agent(0);
            claims(t, 0, tab, &["src", "src/a.rs"]);
        }
        go(t, &t.home(0));
        let at = mark_of(t, "src/");
        click(&mut t.app, at);
        for h in 8..=40 {
            t.app.view.term_size = (80, h);
            let lines = lines(t);
            assert!(lines[0].starts_with("Claimed by:"), "{h}: {lines:?}");
            assert!(lines.len() <= usize::from(h) - 2, "{h}: {lines:?}");
            let inside = lines.iter().any(|line| line.starts_with("Claimed inside"));
            assert!(inside, "{h}: {lines:?}");
            let counted = lines.iter().filter(|line| line.contains("more")).count();
            assert_eq!(counted, 2, "{h}: {lines:?}");
        }
    });
}

/// On a narrow screen the one line is cut, its heading being the longer. An
/// arrow never chooses a part that is cut to nothing, so what `Enter` would do
/// is always on the screen.
#[test]
fn what_the_arrows_choose_is_always_drawn() {
    files(|t| {
        for tab in 0..3 {
            t.agent(0);
            claims(t, 0, tab, &["src/a.rs"]);
        }
        go(t, &t.home(0));
        on(t, "src");
        let (mut unseen, mut short) = (Vec::new(), 0);
        for (w, h) in (24..46).flat_map(|w| (8..41).map(move |h| (w, h))) {
            t.app.view.term_size = (w, h);
            open_menu(t);
            let drawn = lines(t);
            if !drawn[0].starts_with("Claimed inside by: ") {
                continue;
            }
            short += 1;
            let frame = ratatui::layout::Rect::new(0, 0, w, h);
            let menu = t.app.chord_hint_drawn(&t.app.frame_layout(frame), frame);
            let menu = menu.expect("a menu").rect;
            // The agent, those counted and the directory's first row, or the
            // rows after it.
            for step in 1..4 {
                key(t, KeyCode::Down);
                let buf = super::drawn(&mut t.app);
                let mut cells = menu.rows().flat_map(ratatui::layout::Rect::columns);
                let is_lit = cells.any(|at| {
                    let cell = &buf[(at.x, at.y)];
                    let on = cell.modifier.contains(ratatui::style::Modifier::REVERSED);
                    on && !cell.symbol().trim().is_empty()
                });
                if !is_lit {
                    unseen.push(format!("{w}x{h}, {step} down: {}", drawn[0]));
                }
            }
        }
        assert!(short > 20, "premise: {short}");
        assert!(unseen.is_empty(), "{}", unseen.join("\n"));
    });
}
