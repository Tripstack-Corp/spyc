//! What a list's columns are called, and the help `H` opens over it
//! (`ui::pager::column_names`, `ui::pager::list_help`).

use super::*;
use crate::ui::pager::PAGER_HELP_TITLE;

/// The row of the frame that has each of `names`, in order.
fn names_row(shown: &Drawn, names: &[&str]) -> Option<u16> {
    let has = |y: &u16| {
        let row = shown.row(*y);
        let mut rest = row.as_str();
        names.iter().all(|name| match rest.split_once(name) {
            Some((_, after)) => {
                rest = after;
                true
            }
            None => false,
        })
    };
    (shown.area.top()..shown.area.bottom()).find(has)
}

const HOST_NAMES: [&str; 6] = [
    "host",
    "address",
    "state",
    "tabs",
    "other programs",
    "system",
];

/// Where the hosts' columns fit, a row names them, each over its own; where they
/// don't, a row says in words what the number is of.
#[test]
fn the_hosts_columns_have_names() {
    for (width, columns) in [(60, false), (100, true), (140, true)] {
        opened(&HOSTS, (width, 24), |t| {
            let shown = draw(&mut t.app);
            let frame = shown.rows().join("\n");
            let named = names_row(&shown, &HOST_NAMES);
            assert_eq!(named.is_some(), columns, "{width} columns:\n{frame}");
            let studio = names_row(&shown, &["studio"]).expect("its row");
            let row = shown.row(studio);
            let Some(names) = named.map(|y| shown.row(y)) else {
                assert!(
                    row.contains("without a tab"),
                    "{width} columns: {row:?}\n{frame}"
                );
                return;
            };
            for (name, cell) in [
                ("host", "studio"),
                ("address", "192.0.2.7"),
                ("state", "connected"),
                ("other programs", "1 "),
                ("system", "macos-aarch64"),
            ] {
                let at = names.find(name).expect("a name");
                let at = names[..at].chars().count();
                let under: String = row.chars().skip(at).collect();
                assert!(
                    under.starts_with(cell),
                    "{width}: {name:?} over {under:?}\n{frame}"
                );
            }
        });
    }
}

/// `:remote list` has the same names over the same rows.
#[test]
fn remote_list_names_its_columns_too() {
    with_hosts(&["build", "gpu"], |t| {
        t.app.view.term_size = (140, 24);
        t.app.dispatch_command("remote list");
        let shown = draw(&mut t.app);
        let frame = shown.rows().join("\n");
        let y = names_row(&shown, &["host", "state"]);
        assert!(y.is_some_and(|y| y == shown.area.y + 1), "{frame}");
    });
}

/// The names are no row of the list: the highlight never comes on them and a
/// search doesn't find them.
#[test]
fn a_columns_name_is_no_row() {
    opened(&HOSTS, (140, 24), |t| {
        assert!(names_row(&draw(&mut t.app), &HOST_NAMES).is_some());
        for key in ['k', 'k', 'k', 'g', 'g'] {
            press(t, KeyCode::Char(key));
        }
        let view = pager(&mut t.app);
        let on = view.picker_cursor.expect("a highlight");
        assert!(!view.lines[on].to_string().contains("other programs"));
        for key in "/other programs".chars() {
            press(t, KeyCode::Char(key));
        }
        press(t, KeyCode::Enter);
        assert!(pager(&mut t.app).current_match_line().is_none());
    });
}

/// The other lists whose columns don't say what they are.
#[test]
fn the_other_lists_columns_have_names() {
    for (list, names) in [
        (
            "programs",
            &["program", "who has it", "project", "directory"][..],
        ),
        ("worktrees", &["branch", "commit", "updated", "folder"][..]),
        ("sessions", &["session", "saved", "project"][..]),
        ("agents", &["agent", "tab", "for", "state"][..]),
        (
            "agents_on_a_thread",
            &["age", "by", "kind", "title", "answers"][..],
        ),
    ] {
        let list = LISTS.iter().find(|l| l.name == list).expect("a list");
        opened(list, (140, 24), |t| {
            let shown = draw(&mut t.app);
            let frame = shown.rows().join("\n");
            assert!(names_row(&shown, names).is_some(), "{frame}");
        });
    }
}

/// Every list shows its `H`, next to the way out.
#[test]
fn each_list_shows_the_key_of_its_help() {
    for list in LISTS {
        opened(&list, (100, 24), |t| {
            let keys = pager(&mut t.app).list_keys.expect("its keys").shown();
            let before_the_last = &keys[keys.len() - 2];
            let said = (before_the_last.key, before_the_last.words);
            assert_eq!(said, ("H", "help"), "{}", list.name);
        });
    }
}

/// `H` and `F1` open a list's own help, which has each key the list shows. `H`
/// again has the pager's, and back; `Esc` and `q` give the list back as it was.
#[test]
fn each_list_has_its_own_help() {
    for list in LISTS {
        for (opens, turns, closes) in [
            (KeyCode::Char('H'), 0, KeyCode::Esc),
            (KeyCode::F(1), 1, KeyCode::Char('q')),
            (KeyCode::Char('H'), 2, KeyCode::Char('q')),
        ] {
            opened(&list, (100, 24), |t| {
                let what = format!("{}: {opens:?}, {turns} turns", list.name);
                draw(&mut t.app);
                // Another row than the first, where the list has one.
                if !matches!(list.name, "agents" | "agents_on_a_thread") {
                    press(t, KeyCode::Char('j'));
                }
                let view = pager(&mut t.app);
                let keys = view.list_keys.expect("its keys").shown();
                let before = (view.title.clone(), view.picker_cursor, view.lines.clone());
                press(t, opens);
                for turn in 0..=turns {
                    if turn > 0 {
                        press(t, KeyCode::Char('H'));
                    }
                    let help = pager(&mut t.app);
                    assert!(help.is_help(), "{what}: {}", help.title);
                    let general = help.title == PAGER_HELP_TITLE;
                    assert_eq!(general, turn % 2 == 1, "{what}: {}", help.title);
                    if !general {
                        let text: Vec<String> =
                            help.lines.iter().map(ToString::to_string).collect();
                        for key in keys {
                            let start = format!("  {} ", key.key);
                            assert!(
                                text.iter().any(|line| line.starts_with(&start)),
                                "{what}: no {:?} in\n{}",
                                key.key,
                                text.join("\n")
                            );
                        }
                    }
                }
                press(t, closes);
                let view = pager(&mut t.app);
                let after = (view.title.clone(), view.picker_cursor, view.lines.clone());
                assert_eq!(after, before, "{what}");
                assert!(view.list_keys.is_some(), "{what}");
            });
        }
    }
}

/// What a session's jars say while the help is open is on its row once the help
/// is closed.
#[test]
fn a_sessions_row_is_brought_up_to_date_under_the_help() {
    let sessions = LISTS.iter().find(|l| l.name == "sessions").expect("a list");
    opened(sessions, (140, 24), |t| {
        let rows = |t: &mut Many| {
            let lines = pager(&mut t.app).lines.iter().map(ToString::to_string);
            lines.collect::<Vec<_>>().join("\n")
        };
        t.app.state.session_verdicts.fill(None);
        press(t, KeyCode::Char('H'));
        t.app.redraw_session_picker();
        press(t, KeyCode::Esc);
        assert!(rows(t).contains("checking"), "{}", rows(t));
    });
}

/// The hosts' help as it is drawn, in a narrow window and in a wide one.
#[test]
fn the_hosts_help_as_it_is_drawn() {
    let mut frames = Vec::new();
    for (w, h) in [(60, 60), (100, 44), (140, 44)] {
        opened(&HOSTS, (w, h), |t| {
            frames.push(draw(&mut t.app).rows().join("\n"));
            press(t, KeyCode::Char('H'));
            let help = draw(&mut t.app).rows().join("\n");
            frames.push(format!("{w} by {h}\n{help}"));
        });
    }
    println!("{}", frames.join("\n\n"));
    let helps: Vec<String> = frames.into_iter().skip(1).step_by(2).collect();
    insta::assert_snapshot!("hosts_help", helps.join("\n\n"));
}

/// A window that changes under a list's help has the help laid out for it, and
/// the list under it comes back with its highlight in view.
#[test]
fn a_help_is_laid_out_again_for_another_window() {
    opened(&HOSTS, (140, 40), |t| {
        draw(&mut t.app);
        press(t, KeyCode::Char('H'));
        assert_ne!(pager(&mut t.app).title, PAGER_HELP_TITLE);
        let mut heights = Vec::new();
        for width in [60, 140] {
            t.app.handle_resize(width, 40);
            let help = pager(&mut t.app);
            assert!(help.is_help());
            let room = usize::from(width) * 9 / 10 - 2;
            for line in &help.lines {
                assert!(line.width() <= room, "{width}: {line}");
            }
            heights.push(help.lines.len());
        }
        assert!(heights[0] > heights[1], "{heights:?}");
        press(t, KeyCode::Esc);
        let on = pager(&mut t.app).picker_cursor.expect("a highlight");
        assert!(pager(&mut t.app).lines[on].to_string().contains("studio"));
    });
}

/// A row that runs past the edge ends in `…`, in every window and with the line
/// numbers on, which take some of its cells.
#[test]
fn a_row_cut_at_the_edge_says_so() {
    let mut cut = 0;
    for list in [HOSTS, WORKTREES, AGENTS] {
        for (width, numbers) in (60..=110).step_by(5).flat_map(|w| [(w, false), (w, true)]) {
            opened(&list, (width, 24), |t| {
                if numbers {
                    press(t, KeyCode::Char('l'));
                }
                let shown = draw(&mut t.app);
                let gutter = if numbers { 2 } else { 0 };
                let room = usize::from(shown.area.width) - 2 - gutter;
                let view = pager(&mut t.app);
                for (y, line) in shown.list_rows().zip(view.lines.iter()) {
                    let row = shown.row(y);
                    let row = row.trim_matches('\u{2502}');
                    let over = line.width() > room;
                    let what = format!("{} at {width}, numbers {numbers}: {row:?}", list.name);
                    assert!(!over || row.trim_end().ends_with('…'), "{what}");
                    cut += usize::from(over);
                }
            });
        }
    }
    assert!(cut > 10, "premise: {cut} rows are cut");
}

/// The cells before `part` in `row`.
fn cells_before(row: &str, part: &str) -> usize {
    let (before, _) = row
        .split_once(part)
        .unwrap_or_else(|| panic!("{part:?} in {row:?}"));
    crate::ui::display_width(before)
}

/// The names stand over their columns with names of wide characters, and ones
/// longer than a column is at the least.
#[test]
fn the_names_are_over_columns_of_wide_and_long_names() {
    let named = |t: &mut Many, name: &str| {
        let view = pager(&mut t.app);
        let names = view.column_names.as_ref().expect("its names");
        let names = names.line(0, 200).to_string();
        let rows: Vec<String> = view.lines.iter().map(ToString::to_string).collect();
        (cells_before(&names, name), rows)
    };
    with_hosts(&[], |t| {
        t.app.view.term_size = (160, 24);
        let now = crate::sysinfo::epoch_secs();
        for (id, name) in [
            (1, "SAFFRON"),
            (2, "日本語の名前"),
            (3, "a name of more than twenty-two columns"),
        ] {
            let mut saved = Manifest::one_project(id, now - 7_200, name, "/src/web", Vec::new());
            left_by_a_gone_spyc(&mut saved);
            crate::state::sessions::save_session(&saved).unwrap();
        }
        t.app.show_session_picker();
        let (at, rows) = named(t, "saved");
        assert_eq!(rows.len(), 4, "premise: {rows:#?}");
        for row in &rows[1..] {
            assert_eq!(cells_before(row, "2 hours ago"), at, "{rows:#?}");
        }
        t.app.clear_pager();
        let trees = [
            ("/src/web", "main", 4_000),
            ("/src/web.worktrees/ja", "機能/日本語", 3),
            ("/src/web.worktrees/menu", "fix/menu", 95),
        ];
        t.app.open_dated_worktrees("/src/web", &trees, true);
        let (at, rows) = named(t, "commit");
        for row in &rows {
            assert_eq!(cells_before(row, "abc1234"), at, "{rows:#?}");
        }
    });
}

/// The session a restore shows while it waits has the columns of every session, and
/// its help explains them.
#[test]
fn the_help_of_a_session_on_its_way_explains_its_columns() {
    let list = LISTS.iter().find(|l| l.name == "session_to_restore");
    opened(list.expect("a list"), (140, 40), |t| {
        press(t, KeyCode::Char('H'));
        let help = pager(&mut t.app).lines.iter().map(ToString::to_string);
        let help: Vec<String> = help.collect();
        for name in crate::ui::pager::list_help::SESSION_NAMES {
            let start = format!("  {name} ");
            assert!(
                help.iter().any(|l| l.starts_with(&start)),
                "{name}: {help:#?}"
            );
        }
    });
}
