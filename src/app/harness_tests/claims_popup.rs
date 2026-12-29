//! Who claimed what a mark is on (#2819), as drawn: the status bar on a marked
//! directory, the lines at the head of a menu, and the pop-up a click on the
//! mark opens. Each test reads the screen and gives the app keys and clicks.

mod border;
mod in_between;
mod many_claims;
mod short_screen;

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};

use super::claim_marks::{go, list, release};
use super::claimed_files::{bar, claims, files, on, settle};
use super::clicks::{change_dirs, click, click_at, drawn, drawn_at, mouse};
use super::many_agents::{Many, whereabouts};
use super::project_tabs::agent_tab_in;
use crate::app::Effect;
use crate::app::effect::ClipMsg;
use crate::git::test_support::run_git;

const MIN: u64 = 60;
const HOUR: u64 = 60 * MIN;
const WEEK: u64 = 7 * 24 * HOUR;

/// [`popup`] with none open.
const CLOSED: [&str; 0] = [];

/// The last claim was made `secs` ago, with `intent`.
fn made(t: &mut Many, intent: &str, secs: u64) {
    let claim = t.app.state.scope_registry.last_mut().expect("a claim");
    claim.claimed_at_secs = crate::sysinfo::epoch_secs() - secs;
    claim.intent = crate::state::scope_registry::ScopeIntent::parse(intent).expect("an intent");
}

fn call(t: &mut Many, tab: usize, name: &str) {
    t.edit(0, tab, |info| {
        info.label = crate::pane::tabs::TabLabel::new(name.to_owned());
    });
}

/// The open pop-up as drawn, its border too; none when none is open. By the
/// frame's cells: one may hold several characters, as the title's does.
fn popup(t: &mut Many) -> Vec<String> {
    settle(t);
    let buf = drawn(&mut t.app);
    let area = buf.area;
    let find = |corner| {
        let mut cells = area.rows().flat_map(ratatui::layout::Rect::columns);
        cells.find(|cell| buf[(cell.x, cell.y)].symbol() == corner)
    };
    let (Some(from), Some(to)) = (find("┌"), find("┘")) else {
        return Vec::new();
    };
    let row = |y| (from.x..=to.x).map(|x| buf[(x, y)].symbol()).collect();
    (from.y..=to.y).map(row).collect()
}

/// Open the cursor's menu, once all is read.
fn open_menu(t: &mut Many) {
    settle(t);
    t.app.open_entry_menu();
}

/// The menu `.` opens, down to its rule.
fn menu_head(t: &mut Many) -> Vec<String> {
    open_menu(t);
    let mut rows = popup(t);
    let rule = rows.iter().position(|row| row.starts_with("│ ─"));
    rows.truncate(rule.unwrap_or_else(|| panic!("no rule in\n{}", rows.join("\n"))) + 1);
    rows
}

fn press(t: &mut Many, code: KeyCode, modifiers: KeyModifiers) -> Vec<Effect> {
    t.app.handle_key(KeyEvent::new(code, modifiers)).unwrap()
}

fn key(t: &mut Many, code: KeyCode) -> Vec<Effect> {
    press(t, code, KeyModifiers::NONE)
}

/// Run `test` with the mouse on.
fn pointed(test: impl FnOnce(&mut Many)) {
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    files(test);
    crate::set_mouse_capture_for_test(false);
}

/// Where the mark of the row `name` is.
fn mark_of(t: &mut Many, name: &str) -> (u16, u16) {
    settle(t);
    let (x, y) = drawn_at(&mut t.app, name);
    (x - 3, y)
}

fn copied(effects: &[Effect]) -> Option<&str> {
    effects.iter().find_map(|effect| match effect {
        Effect::CopyToClipboard {
            text,
            ok: ClipMsg::ListNames { .. },
        } => Some(text.as_str()),
        _ => None,
    })
}

/// What the bar says of claims, from the first word of it.
fn said(t: &mut Many) -> String {
    settle(t);
    let bar = bar(t, 200);
    let from = [bar.find("claimed:"), bar.find("claims inside:")];
    let from = from.into_iter().flatten().min();
    let said = from.map_or("", |from| &bar[from..]);
    said.split([']', '│']).next().unwrap().trim_end().to_owned()
}

/// On a directory the bar names who claimed something in it and says so; a
/// claim on the directory itself is `claimed:` as on a file, and both show.
#[test]
fn the_bar_on_a_marked_directory_says_who_is_inside() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        go(t, &t.home(0));
        on(t, "src");
        assert_eq!(said(t), "");
        let file = claims(t, 0, 1, &["src/a.rs"]);
        assert_eq!(said(t), "claims inside: claude@2");
        on(t, "top.md");
        assert_eq!(said(t), "");
        on(t, "src");
        claims(t, 0, 0, &["src"]);
        assert_eq!(said(t), "claimed:claude@1 claims inside: claude@2");
        claims(t, 0, 0, &["src/b.rs"]);
        assert_eq!(said(t), "claimed:claude@1 claims inside: claude@2,claude@1");
        release(t, file);
        assert_eq!(said(t), "claimed:claude@1 claims inside: claude@1");
    });
}

/// With less room the words shorten, and then go before the path is lost.
#[test]
fn a_narrow_bar_says_who_is_inside_in_short() {
    files(|t| {
        t.agent(0);
        go(t, &t.home(0));
        on(t, "src");
        claims(t, 0, 0, &["src/a.rs"]);
        settle(t);
        assert!(bar(t, 200).contains("claims inside: claude@1"));
        let mut narrower = (40..200).rev().map(|w| bar(t, w));
        let short = narrower.find(|bar| !bar.contains("claims inside:"));
        let short = short.expect("a width with no room for the words");
        assert!(short.contains("ci:claude@1"), "{short:?}");
    });
}

/// On every row, whatever is claimed: a mark has its agents named, `=` one and
/// `#` several, and a row without one names nobody inside.
#[test]
fn a_mark_never_goes_unexplained() {
    files(|t| {
        let home = t.home(0);
        let feat = home.with_file_name("feat-tree");
        let nested = home.join("trees/own");
        for (branch, at) in [("feat", &feat), ("own", &nested)] {
            let at = at.to_str().unwrap();
            run_git(&home, &["worktree", "add", "-q", "-b", branch, at]);
        }
        for dir in [&feat, &nested] {
            std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        }
        std::fs::create_dir_all(home.join("src/deep")).unwrap();
        std::fs::write(home.join("src/deep/c.rs"), "x\n").unwrap();
        for (to, at) in [
            ("src", "link"),
            ("../feat-tree/src", "theirs"),
            ("src/a.rs", "l.rs"),
        ] {
            std::os::unix::fs::symlink(to, home.join(at)).unwrap();
        }
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &home, "claude");
        agent_tab_in(&mut t.app, id, &feat, "codex");
        agent_tab_in(&mut t.app, id, &home, "agy");
        let sets: [&[(usize, &[&str])]; 11] = [
            &[(0, &["src/a.rs"])],
            &[(0, &["src/a.rs"]), (2, &["src/*.rs"])],
            &[(0, &["src/a.rs"]), (2, &["src/b*"])],
            &[(2, &["src/*.rs", "**"])],
            &[(1, &["src/deep/c.rs"])],
            &[(1, &["src/a.rs"]), (0, &["src"])],
            &[(0, &["src/deep"]), (2, &["src/deep/c.rs"]), (1, &["src"])],
            &[(0, &["trees/own/src"]), (1, &["src/deep/c.rs"])],
            &[(0, &["."]), (2, &["top.md"])],
            &[(0, &["trees/own"]), (2, &["trees"])],
            &[(0, &["l.rs"]), (2, &["link"]), (1, &["src"])],
        ];
        let (mut marked, mut inside) = (0, 0);
        for set in sets {
            let held: Vec<u64> = set
                .iter()
                .map(|(tab, paths)| claims(t, 0, *tab, paths))
                .collect();
            for dir in [
                home.clone(),
                home.join("src"),
                home.join("trees"),
                feat.clone(),
            ] {
                go(t, &dir);
                let rows = list(t);
                for (index, row) in rows.iter().enumerate() {
                    t.app.state.cur_mut().cursor.index = index;
                    let said = said(t);
                    let names: HashSet<String> = said
                        .split([' ', ',', ':'])
                        .filter(|word| word.contains('@'))
                        .map(str::to_owned)
                        .collect();
                    let at = format!("{set:?} {} {row:?}: {said:?}", dir.display());
                    match row.chars().next() {
                        Some('=') => assert_eq!(names.len(), 1, "{at}"),
                        Some('#') => assert!(names.len() > 1, "{at}"),
                        _ => assert!(!said.contains("inside"), "{at}"),
                    }
                    marked += usize::from(row.starts_with(['=', '#']));
                    inside += usize::from(said.contains("inside"));
                }
            }
            for id in held {
                release(t, id);
            }
        }
        assert!(marked > 40 && inside > 15, "premise: {marked}, {inside}");
    });
}

/// Three agents on `src/a.rs`: two of this project, and one of the other, whose
/// tab opened and whose claim was made first.
fn three(t: &mut Many) {
    let (id, home) = (t.ids[1], t.home(0));
    agent_tab_in(&mut t.app, id, &home, "codex");
    claims(t, 1, 0, &["src/a.rs"]);
    made(t, "editing", HOUR);
    t.agent(0);
    t.agent(0);
    call(t, 0, "jar_campaign");
    claims(t, 0, 0, &["src/a.rs"]);
    made(t, "editing", 2 * WEEK);
    claims(t, 0, 1, &["src/*.rs"]);
    made(t, "merging", 3 * MIN);
}

/// The menu starts with a heading, a line for each agent with the key to its
/// tab, this project's first, and a rule.
#[test]
fn a_files_menu_starts_with_who_claimed_it() {
    files(|t| {
        three(t);
        let want = [
            "┌ a.rs · ? all keys ─────────────────────────────────┐",
            "│ Claimed by:                                        │",
            "│    ^a 1  jar_campaign    editing · 2 weeks ago     │",
            "│    ^a 2  claude          merging · 3 min ago       │",
            "│          bproj › codex   editing · 1 h ago         │",
        ];
        for w in [60, 100, 200] {
            t.app.view.term_size = (w, 40);
            let head = menu_head(t);
            println!("{w} columns:\n{}", popup(t).join("\n"));
            let trim = |row: &str| row.trim_end_matches(['│', '┐', '─', ' ']).to_owned();
            let drawn: Vec<String> = head.iter().map(|row| trim(row)).collect();
            assert_eq!(drawn[..5], want.map(trim), "{w}");
            assert_eq!(head.len(), 6, "{w}: one line each");
        }
    });
}

/// A narrow box never wraps a line: the long name is cut, and in a narrower one
/// the times go.
#[test]
fn a_long_name_is_cut_and_never_wrapped() {
    files(|t| {
        three(t);
        call(t, 1, "a_campaign_with_a_long_name");
        for (w, line) in [
            (50, "│    ^a 2  a_campaign_w…   merging · 3 min ago   │"),
            (44, "│    ^a 2  a_campaign_with_a_lo…   merging │"),
        ] {
            t.app.view.term_size = (w, 40);
            let head = menu_head(t);
            assert_eq!(head.len(), 6, "{head:?}");
            assert_eq!(head[3], line);
        }
    });
}

/// A directory's menu says who claimed what in it, by its path from there; one
/// in another worktree is shown where it is.
#[test]
fn a_directorys_menu_says_what_is_claimed_inside() {
    files(|t| {
        let home = t.home(0);
        std::fs::create_dir(home.join("src/deep")).unwrap();
        let tree = home.with_file_name("feat-tree");
        let at = tree.to_str().unwrap();
        run_git(&home, &["worktree", "add", "-q", "-b", "feat", at]);
        t.agent(0);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &tree, "codex");
        claims(
            t,
            0,
            0,
            &["src/b.rs", "src/a.rs", "src/deep/c.rs", "src/deep"],
        );
        made(t, "editing", 2 * HOUR);
        claims(t, 0, 1, &["src/a.rs"]);
        made(t, "editing", 3 * WEEK);
        go(t, &home);
        on(t, "src");
        for w in [60, 100, 200] {
            t.app.view.term_size = (w, 40);
            let head = menu_head(t);
            println!("{w} columns:\n{}", popup(t).join("\n"));
            let starts = [
                "│ Claimed inside by:",
                "│    ^a 1  claude   3 files, 1 folder · editing · 2 h ago",
                "│          a.rs, b.rs, deep/ and 1 more",
                "│    ^a 2  codex    1 file · editing · 3 weeks ago",
                "│          ",
                "│ ─",
            ];
            assert_eq!(head.len(), 1 + starts.len(), "{w}: {head:?}");
            for (row, start) in head[1..].iter().zip(starts) {
                assert!(row.starts_with(start), "{w}: {start:?} in {row:?}");
            }
            assert!(head[5].contains("feat-tree/src/a.rs"), "{w}: {head:?}");
        }
        claims(t, 0, 1, &["src"]);
        let both = menu_head(t).join("\n");
        let (on, inside) = (both.find("Claimed by:"), both.find("Claimed inside by:"));
        assert!(on.is_some() && on < inside, "{both}");
    });
}

/// The key a line shows goes to that tab, as does the one the user bound; a tab
/// past the ninth has none.
#[test]
fn a_line_shows_the_key_that_goes_to_its_tab() {
    files(|t| {
        for _ in 0..10 {
            t.agent(0);
        }
        claims(t, 0, 1, &["src/a.rs"]);
        claims(t, 0, 9, &["src/a.rs"]);
        let head = menu_head(t);
        assert!(head[2].contains("^a 2  claude"), "{head:?}");
        assert!(head[3].starts_with("│          claude"), "{head:?}");
        assert_ne!(whereabouts(t).1, 1, "premise");
        press(t, KeyCode::Char('a'), KeyModifiers::CONTROL);
        key(t, KeyCode::Char('2'));
        assert_eq!(whereabouts(t), (0, 1));

        let taken = crate::config::dsl::parse("map ^a up").unwrap().unwrap();
        t.app.state.active_project_mut().user_keymap =
            crate::keymap::UserKeymap::from_bindings(vec![taken]);
        t.app.set_pane_focus(false);
        let head = menu_head(t);
        assert!(
            !head.concat().contains("^a 2"),
            "its prefix is gone: {head:?}"
        );
        assert!(head[2].contains("claude"), "{head:?}");
    });
}

/// From either side an agent of the other project is named with it, its line
/// goes there, and a tab that closed meanwhile is said to have.
#[test]
fn an_agent_of_another_project_is_named_and_gone_to() {
    files(|t| {
        three(t);
        open_menu(t);
        let menu = popup(t).join("\n");
        assert!(menu.contains("bproj › codex"), "{menu}");
        for _ in 0..3 {
            key(t, KeyCode::Down);
        }
        key(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (1, 0));

        t.app.set_pane_focus(false);
        go(t, &t.home(0).join("src"));
        on(t, "a.rs");
        let head = menu_head(t);
        assert!(head[2].contains("^a 1  codex"), "its own first: {head:?}");
        assert!(head[3].contains("aproj › jar_campaign"), "{head:?}");
        assert!(head[4].contains("aproj › claude"), "{head:?}");
        for _ in 0..3 {
            key(t, KeyCode::Down);
        }
        key(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (0, 1), "and back");

        t.app.set_pane_focus(false);
        open_menu(t);
        for _ in 0..2 {
            key(t, KeyCode::Down);
        }
        t.close(0, 1);
        key(t, KeyCode::Enter);
        let flash = t.app.state.flash.as_ref().map(|f| f.text.clone());
        assert_eq!(flash.as_deref(), Some("that tab has closed"));
        assert_eq!(whereabouts(t), (0, 0), "no other tab");
    });
}

/// Of more than five agents four are named, and the last line lists every claim.
#[test]
fn more_than_five_agents_are_counted() {
    files(|t| {
        for tab in 0..7 {
            t.agent(0);
            claims(t, 0, tab, &["src/a.rs"]);
        }
        let head = menu_head(t);
        assert_eq!(head.len(), 8, "{head:?}");
        assert!(head[5].contains("^a 4"), "{head:?}");
        assert!(head[6].contains("and 3 more"), "{head:?}");
        for _ in 0..5 {
            key(t, KeyCode::Down);
        }
        key(t, KeyCode::Enter);
        let pager = t.app.view.project().pager.as_ref();
        assert!(pager.expect("the registry").title.contains("registry"));
    });
}

/// The arrows pass over the heading and the rule, and a click on either does
/// nothing at all.
#[test]
fn the_heading_and_the_rule_are_no_rows() {
    pointed(|t| {
        t.agent(0);
        claims(t, 0, 0, &["src/a.rs"]);
        t.app.view.term_size = (100, 40);
        menu_head(t);
        let was = whereabouts(t);
        let (x, y) = drawn_at(&mut t.app, "Claimed by:");
        for row in [y, y + 2] {
            assert!(click(&mut t.app, (x, row)).is_empty());
            assert!(!popup(t).is_empty(), "the menu stays open");
        }
        let selected = |t: &Many| {
            let hint = t.app.view.chord_hint.as_ref().expect("a menu");
            hint.menu.as_ref().and_then(|menu| menu.selected)
        };
        key(t, KeyCode::Down);
        assert_eq!(selected(t), Some(0), "the agent");
        key(t, KeyCode::Down);
        assert_eq!(selected(t), Some(1), "the file's first");
        key(t, KeyCode::Up);
        key(t, KeyCode::Up);
        let last = t.app.view.chord_hint.as_ref().unwrap().rows.len() - 1;
        assert_eq!(selected(t), Some(last));
        assert_eq!(whereabouts(t), was);
        click(&mut t.app, (x + 6, y + 1));
        assert_eq!(whereabouts(t), (0, 0));
        assert!(t.app.state.pane_focused(), "the agent's line goes to it");
    });
}

/// A click on the mark opens who claimed the row, and that alone; one on the
/// cells beside it, on a blank cell or on the name only goes to the row.
#[test]
fn a_click_on_the_mark_says_who_claimed_it() {
    pointed(|t| {
        t.agent(0);
        t.agent(0);
        claims(t, 0, 1, &["src/b.rs"]);
        made(t, "editing", 2 * HOUR);
        let (x, y) = mark_of(t, "b.rs");
        for dx in 1..5 {
            t.app.state.cur_mut().cursor.index = 0;
            let effects = click(&mut t.app, (x + dx, y));
            assert_eq!(copied(&effects), None, "{dx}");
            assert_eq!(t.app.state.cur().cursor.index, 1, "{dx}");
            assert_eq!(popup(t), CLOSED, "{dx}");
            // The next is no double-click.
            t.app.view.last_list_click = None;
        }
        assert_eq!(copied(&click(&mut t.app, (x, y - 1))), None);
        assert_eq!(t.app.state.cur().cursor.index, 0, "no mark");
        assert_eq!(popup(t), CLOSED);

        assert!(copied(&click(&mut t.app, (x, y))).is_none());
        assert_eq!(t.app.state.cur().cursor.index, 1);
        for w in [60, 100, 200] {
            t.app.view.term_size = (w, 30);
            let drawn = popup(t);
            println!("{w} columns:\n{}", drawn.join("\n"));
            assert_eq!(drawn.len(), 4, "{drawn:?}");
            assert!(drawn[0].starts_with("┌ b.rs"), "{drawn:?}");
            assert!(drawn[1].starts_with("│ Claimed by:"), "{drawn:?}");
            assert!(
                drawn[2].contains("^a 2  claude   editing · 2 h ago"),
                "{drawn:?}"
            );
        }
        key(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (0, 1), "the first is chosen");
    });
}

/// On a directory too, in either column and each of a list's own columns.
#[test]
fn the_mark_is_clicked_where_it_is_drawn() {
    pointed(|t| {
        t.agent(0);
        let many = t.home(0).join("many");
        std::fs::create_dir(&many).unwrap();
        for n in 0..60 {
            std::fs::write(many.join(format!("row{n:03}")), "").unwrap();
        }
        claims(
            t,
            0,
            0,
            &["src/a.rs", "src/b.rs", "many/row002", "many/row040"],
        );
        go(t, &many);
        t.app.open_second_commander_at(&t.home(0));
        for (name, title) in [("row002", "row002"), ("row040", "row040"), ("src/", "src")] {
            let at = mark_of(t, name);
            click(&mut t.app, at);
            let drawn = popup(t);
            assert!(drawn[0].starts_with(&format!("┌ {title}")), "{drawn:?}");
            if title == "src" {
                println!("{}", drawn.join("\n"));
                assert!(drawn[1].contains("Claimed inside by:"), "{drawn:?}");
                assert!(drawn[2].contains("2 files · editing"), "{drawn:?}");
                assert!(drawn[3].contains("a.rs, b.rs"), "{drawn:?}");
            }
            key(t, KeyCode::Esc);
            assert_eq!(popup(t), CLOSED, "Esc closes it");
        }
    });
}

/// `j` and `k` move in the pop-up, which has no row of theirs; in the menu `.`
/// they are the list's as ever.
#[test]
fn j_and_k_move_in_the_marks_pop_up() {
    pointed(|t| {
        three(t);
        let at = mark_of(t, "a.rs");
        click(&mut t.app, at);
        key(t, KeyCode::Char('j'));
        key(t, KeyCode::Char('j'));
        key(t, KeyCode::Char('k'));
        key(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (0, 1), "the second");
        t.app.set_pane_focus(false);
        on(t, "a.rs");
        open_menu(t);
        key(t, KeyCode::Char('j'));
        assert_eq!(popup(t), CLOSED);
        assert_eq!(t.app.state.cur().cursor.index, 1);
    });
}

/// From the mark a drag still selects rows and a double click still opens the
/// row, though the first click's pop-up may lie over it.
#[test]
fn a_drag_and_a_double_click_work_from_the_mark() {
    pointed(|t| {
        t.agent(0);
        claims(t, 0, 0, &["src/a.rs", "src/b.rs"]);
        let (x, y) = mark_of(t, "a.rs");
        let left = MouseButton::Left;
        mouse(&mut t.app, MouseEventKind::Down(left), (x, y));
        mouse(&mut t.app, MouseEventKind::Drag(left), (x, y + 1));
        let effects = mouse(&mut t.app, MouseEventKind::Up(left), (x, y + 1));
        assert_eq!(copied(&effects), Some("a.rs\nb.rs"));
        assert_eq!(popup(t), CLOSED);
        // The next is no double-click.
        t.app.view.last_list_click = None;
        mouse(&mut t.app, MouseEventKind::Down(left), (x, y));
        mouse(&mut t.app, MouseEventKind::Drag(left), (x, y + 1));
        mouse(&mut t.app, MouseEventKind::Drag(left), (x, y));
        let effects = mouse(&mut t.app, MouseEventKind::Up(left), (x, y));
        assert_eq!(copied(&effects), None, "a drag that came back");
        assert_eq!(popup(t), CLOSED);

        go(t, &t.home(0));
        // A pop-up is centred, so this row is under it.
        t.app.view.term_size = (60, 9);
        let at = mark_of(t, "src/");
        let now = t.at(0);
        click_at(&mut t.app, at, now);
        assert!(!popup(t).is_empty(), "premise: the first opens it");
        let effects = click_at(&mut t.app, at, now);
        change_dirs(&mut t.app, effects);
        assert_eq!(t.app.state.cur().listing.dir, t.home(0).join("src"));
        assert_eq!(popup(t), CLOSED);
    });
}

/// A label and a path are text of others: no control character of theirs is
/// drawn, and a name that turns the text round is spelled out.
#[test]
fn a_hostile_name_and_path_are_drawn_cleaned() {
    files(|t| {
        t.agent(0);
        call(t, 0, "a\u{202e}b\x1b[31m");
        claims(t, 0, 0, &["src/x\u{202e}\x1b]0;y\x07.rs"]);
        go(t, &t.home(0));
        on(t, "src");
        let head = menu_head(t).join("\n");
        assert!(!head.contains(['\u{202e}', '\x1b', '\x07']), "{head:?}");
        assert!(head.contains("x\\u{202e}"), "{head:?}");
    });
}

/// A claim that ended as its mark was clicked is said to have.
#[test]
fn a_mark_whose_claim_has_ended_says_so() {
    pointed(|t| {
        t.agent(0);
        let claim = claims(t, 0, 0, &["src/a.rs"]);
        let at = mark_of(t, "a.rs");
        release(t, claim);
        t.app.settle_claimed_files();
        click(&mut t.app, at);
        let flash = t.app.state.flash.as_ref().map(|f| f.text.clone());
        assert_eq!(flash.as_deref(), Some("no agent has it claimed any more"));
        assert_eq!(popup(t), CLOSED);
    });
}
