//! `^a u` opens only where its labels can be drawn: an unseen picker would
//! take the next keys, and one of them could copy or open something.

use super::clicks::drawn;
use super::*;

const URL: &str = "https://example.com/a";

/// An app whose pane shows [`URL`], in the pane.
fn over_a_url(check: impl FnOnce(&mut App)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.view.term_size = (100, 30);
        let wake = app.make_pane_wake();
        let pane = crate::pane::Pane::spawn(
            &format!("/bin/sh -c 'echo {URL}; exec tail -f /dev/null'"),
            12,
            100,
            tmp.path(),
            &app.view.project().context_path,
            wake,
        )
        .unwrap();
        let info = crate::pane::tabs::TabInfo::new("sh", tmp.path());
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(
            crate::pane::tabs::TabEntry::new(pane, info),
        ));
        app.state.active_project_mut().focus = state::Focus::Pane;
        let mut patience = crate::patience::Patience::new("the URL to reach the pane");
        loop {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_mut().drain_output();
            if tabs
                .active()
                .visible_lines()
                .iter()
                .any(|l| l.contains(URL))
            {
                break;
            }
            patience.tick(|| "the URL never reached the pane".to_string());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        check(&mut app);
    });
}

/// `^a u`, as typed.
fn quick_select(app: &mut App) {
    for (code, modifiers) in [
        (KeyCode::Char('a'), KeyModifiers::CONTROL),
        (KeyCode::Char('u'), KeyModifiers::NONE),
    ] {
        app.handle_key(KeyEvent::new(code, modifiers)).unwrap();
    }
}

/// The pane's URL with its first letter under a label.
fn label_drawn(app: &mut App) -> bool {
    let theme = app.view.theme.pick;
    let buf = drawn(app);
    (0..buf.area.height).any(|y| {
        (0..buf.area.width).any(|x| buf[(x, y)].bg == theme && buf[(x, y)].symbol() == "a")
    })
}

#[test]
fn ctrl_a_u_labels_the_live_pane() {
    over_a_url(|app| {
        quick_select(app);
        assert!(app.view.quick_select.is_some(), "{:?}", app.flash_text());
        assert!(label_drawn(app), "the label isn't drawn");
    });
}

/// Under `^a v` the live pane isn't drawn, so nothing opens, and the keys stay
/// the scrollback's. What it says to press leaves the scrollback, from the pane
/// and from the list, where `Esc` alone does nothing to it (#2687).
#[test]
fn over_the_scrollback_ctrl_a_u_says_how_to_leave_it() {
    let ctrl_a_j = [
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
    ];
    for (focus, first) in [
        (state::Focus::Pane, &[][..]),
        (state::Focus::FileList, &ctrl_a_j[..]),
    ] {
        over_a_url(|app| {
            let lines = vec!["an old line".into()];
            app.install_lower_pane_scroll_view("scrollback".into(), lines, None);
            app.state.active_project_mut().focus = focus;
            quick_select(app);
            assert!(app.view.quick_select.is_none(), "an unseen picker opened");
            let flash = app.flash_text().unwrap_or_default().to_owned();
            assert!(flash.contains("needs the live pane"), "{flash}");
            assert!(flash.contains("Esc"), "{flash}");
            assert_eq!(flash.contains("^a j"), !first.is_empty(), "{flash}");
            for key in first {
                app.handle_key(*key).unwrap();
            }
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
                .unwrap();
            let left = app.view.project().scroll_pager.is_none();
            assert!(left, "what it said doesn't leave the scrollback: {flash}");
            quick_select(app);
            assert!(label_drawn(app), "and then ^a u labels the pane");
        });
    }
}

/// The same with the pane off the screen: hidden, or behind a zoomed column.
#[test]
fn with_the_pane_not_shown_ctrl_a_u_opens_nothing() {
    over_a_url(|app| {
        app.state.active_project_mut().pane.pane_hidden = true;
        quick_select(app);
        assert!(app.view.quick_select.is_none(), "opened for a hidden pane");
        app.state.active_project_mut().pane.pane_hidden = false;
        app.state.active_project_mut().pane.zoom = state::ZoomTarget::TopList;
        quick_select(app);
        assert!(app.view.quick_select.is_none(), "opened behind a zoom");
    });
}

/// A pane that isn't shown is said to be so with its scrollback open too,
/// which no `Esc` would leave from there.
#[test]
fn a_hidden_pane_is_said_to_be_so_over_its_scrollback() {
    over_a_url(|app| {
        app.install_lower_pane_scroll_view("scrollback".into(), vec!["an old line".into()], None);
        app.state.active_project_mut().focus = state::Focus::FileList;
        app.state.active_project_mut().pane.pane_hidden = true;
        quick_select(app);
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains("the pane isn't shown"), "{flash}");
    });
}

/// Under a `D` pager the pane is drawn, and its labels with it.
#[test]
fn under_a_d_pager_the_labels_are_drawn() {
    over_a_url(|app| {
        let mut above = PagerView::new_plain("above", vec!["a line".into()]);
        above.mount = crate::ui::pager::Mount::TopPane;
        app.view.project_mut().pager = Some(above);
        quick_select(app);
        assert!(app.view.quick_select.is_some(), "{:?}", app.flash_text());
        assert!(label_drawn(app), "the label isn't drawn");
    });
}

/// And under a `V` editor.
#[test]
fn under_an_editor_the_labels_are_drawn() {
    over_a_url(|app| {
        let wake = app.make_pane_wake();
        let dir = app.state.cur().listing.dir.clone();
        app.runtime.project_mut().top_overlay = Some(
            crate::pane::Pane::spawn("cat", 10, 100, &dir, &app.view.project().context_path, wake)
                .unwrap(),
        );
        quick_select(app);
        assert!(app.view.quick_select.is_some(), "{:?}", app.flash_text());
        assert!(label_drawn(app), "the label isn't drawn");
    });
}

/// An app whose pane, 100 columns wide and 40 rows high, shows `screen` as a
/// tab of `label`'s, once `last` is on it: the last thing `screen` prints.
pub(super) fn over_a_screen(label: &str, screen: &str, last: &str, check: impl FnOnce(&mut App)) {
    over_a_program("exec cat -v", (40, 100), (label, screen, last), check);
}

/// The same in a pane of so many rows and columns, and with `then`, a shell's
/// words, to go on once `screen` is printed.
pub(super) fn over_a_program(
    then: &str,
    (rows, cols): (u16, u16),
    (label, screen, last): (&str, &str, &str),
    check: impl FnOnce(&mut App),
) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.view.term_size = (100, 60);
        std::fs::write(tmp.path().join("screen.txt"), screen).unwrap();
        let wake = app.make_pane_wake();
        let pane = crate::pane::Pane::spawn(
            &format!("/bin/sh -c 'stty raw -echo; cat screen.txt; {then}'"),
            rows,
            cols,
            tmp.path(),
            &app.view.project().context_path,
            wake,
        )
        .unwrap();
        let info = crate::pane::tabs::TabInfo::new(label, tmp.path());
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(
            crate::pane::tabs::TabEntry::new(pane, info),
        ));
        app.state.active_project_mut().focus = state::Focus::Pane;
        shows(&mut app, last);
        check(&mut app);
    });
}

/// Wait until the pane shows `text`.
pub(super) fn shows(app: &mut App, text: &str) {
    let mut patience = crate::patience::Patience::new("the text to reach the pane");
    loop {
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_mut().drain_output();
        let lines = tabs.active().visible_lines();
        if lines.iter().any(|l| l.contains(text)) {
            return;
        }
        patience.tick(|| format!("{text:?} isn't on the screen: {lines:#?}"));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Each match of the open picker: its text, its label, its row and its column.
fn labelled(app: &App) -> Vec<(String, String, usize, usize)> {
    let picker = app.view.quick_select.as_ref().expect("a picker");
    let of = |m: &crate::pane::quick_select::Match| (m.text.clone(), m.label.clone(), m.row, m.col);
    picker.matches.iter().map(of).collect()
}

fn label_of(app: &App, text: &str) -> String {
    let all = labelled(app);
    let found = all.iter().find(|(t, ..)| t == text);
    found
        .unwrap_or_else(|| panic!("no {text} in {all:?}"))
        .1
        .clone()
}

fn texts(app: &App) -> Vec<String> {
    labelled(app).into_iter().map(|(text, ..)| text).collect()
}

/// Thirty addresses, one a row from the top, then `then`.
fn thirty(then: &str) -> String {
    let rows: Vec<String> = (1..=30).map(|n| format!("https://e.com/{n}\r\n")).collect();
    let rows = rows.concat();
    format!("\x1b[2J\x1b[H{rows}{then}")
}

/// Thirty matches keep 22 labels of one letter, the nearest to the cursor's row
/// have them, and none begins another.
#[test]
fn the_nearest_to_the_cursor_have_the_short_labels() {
    // Under the last, on the fifth row and hidden there: then the bottom counts.
    for (then, nearest, farthest) in [
        ("ready", 30, 1),
        ("\x1b[5;20Hready", 5, 30),
        ("\x1b[?25l\x1b[5;20Hready", 30, 1),
    ] {
        over_a_screen("sh", &thirty(then), "ready", |app| {
            quick_select(app);
            let url = |n: i32| format!("https://e.com/{n}");
            assert_eq!(label_of(app, &url(nearest)), "a", "{then:?}");
            assert_eq!(label_of(app, &url(farthest)).len(), 2, "{then:?}");
            let labels: Vec<String> = labelled(app).into_iter().map(|(_, l, ..)| l).collect();
            assert_eq!(labels.len(), 30);
            assert_eq!(labels.iter().filter(|l| l.len() == 1).count(), 22);
            for (i, one) in labels.iter().enumerate() {
                for other in &labels[i + 1..] {
                    let apart = !one.starts_with(other.as_str()) && !other.starts_with(one);
                    assert!(apart, "{one} and {other}");
                }
            }
        });
    }
}

/// A text shown three times has one label, by the place nearest to the cursor,
/// at each of its places.
#[test]
fn a_text_shown_again_has_one_label() {
    let screen = "\x1b[2J\x1b[Hcommit 0691666cafe\r\ncommit 1234567beef\r\nagain 0691666cafe \
                  0691666cafe\r\nready";
    over_a_screen("sh", screen, "ready", |app| {
        quick_select(app);
        let mut at: Vec<_> = (labelled(app).into_iter())
            .map(|(_, label, row, col)| (row, col, label))
            .collect();
        at.sort();
        let place = |row, col, label: &str| (row, col, label.to_owned());
        assert_eq!(
            at,
            [
                place(0, 7, "a"),
                place(1, 7, "b"),
                place(2, 6, "a"),
                place(2, 18, "a")
            ]
        );
    });
}

/// A closing bracket is the address's only when the address opened it.
#[test]
fn a_bracket_around_an_address_is_not_its_own() {
    let wiki = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
    let around = format!("({wiki})");
    for (shown, found) in [
        ("(https://e.com/pull/12)", &["https://e.com/pull/12"][..]),
        ("(https://e.com/pull/12).", &["https://e.com/pull/12"][..]),
        ("[https://e.com/12]", &["https://e.com/12"][..]),
        ("https://e.com/a[1]", &["https://e.com/a[1]"][..]),
        (wiki, &[wiki][..]),
        (around.as_str(), &[wiki][..]),
        (
            "[one](https://e.com/1),[two](https://e.com/2)",
            &["https://e.com/1", "https://e.com/2"][..],
        ),
    ] {
        let screen = format!("\x1b[2J\x1b[H{shown}\r\nready");
        over_a_screen("sh", &screen, "ready", |app| {
            quick_select(app);
            let mut texts = texts(app);
            texts.sort();
            assert_eq!(texts, found, "{shown}");
        });
    }
}

/// An address that the terminal wrapped is found whole, once, where it begins.
/// One that its program broke isn't put together: nothing on the screen tells it
/// from an address with the next line's words after it.
#[test]
fn an_address_the_terminal_wrapped_is_whole() {
    let long = format!("https://e.com/{}/end", "x".repeat(230));
    let screen = format!("\x1b[2J\x1b[H日本 see {long} now\r\nready");
    over_a_screen("sh", &screen, "ready", |app| {
        quick_select(app);
        assert_eq!(labelled(app), [(long, "a".to_owned(), 0, 9)]);
    });
    // A blank at the edge ends the text before it.
    let edge = format!("https://e.com/{}", "x".repeat(85));
    let screen = format!("\x1b[2J\x1b[H{edge} next\r\nready");
    over_a_screen("sh", &screen, "ready", |app| {
        quick_select(app);
        assert_eq!(texts(app), [edge]);
    });
    let edge = format!("https://e.com/{}", "x".repeat(86));
    let screen = format!("\x1b[2J\x1b[H{edge}\r\nnext\r\nready");
    over_a_screen("sh", &screen, "ready", |app| {
        quick_select(app);
        assert_eq!(texts(app), [edge]);
    });
}

/// A label of two letters on a match that begins in the last column is drawn.
#[test]
fn a_label_at_the_right_edge_is_drawn() {
    let edge = format!("{}https://e.com/edge", " ".repeat(99));
    let screen = format!(
        "\x1b[2J\x1b[H{edge}\r\n{}",
        thirty("ready").replace("\x1b[2J\x1b[H", "")
    );
    over_a_screen("sh", &screen, "ready", |app| {
        quick_select(app);
        let label = label_of(app, "https://e.com/edge");
        assert_eq!(label.len(), 2, "premise: a long label");
        let theme = app.view.theme.pick;
        let buf = drawn(app);
        let at_the_edge = (0..buf.area.height).any(|y| {
            let cell = |x| &buf[(x, y)];
            let shown = [cell(98), cell(99)];
            shown.iter().all(|c| c.bg == theme)
                && shown.iter().map(|c| c.symbol()).collect::<String>() == label
        });
        assert!(at_the_edge, "{label} isn't drawn");
    });
}

/// Press `^` and `letter`, and do what comes of it.
fn ctrl(app: &mut App, letter: char) {
    press(
        app,
        KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL),
    );
}

pub(super) fn press(app: &mut App, key: KeyEvent) {
    let effects = app.handle_key(key).unwrap();
    send(app, effects);
}

/// Give the pane what `effects` hold for it, as the executor does.
pub(super) fn send(app: &mut App, effects: Vec<Effect>) {
    for effect in effects {
        // How often a chord was used.
        if matches!(effect, Effect::SaveLearned(_)) {
            continue;
        }
        let Effect::SendToPane {
            target,
            input,
            on_ok,
            err_prefix,
        } = effect
        else {
            panic!("{effect:?}");
        };
        app.execute_pane_input(target, input, on_ok, err_prefix);
    }
}

/// `^` and a label types the match into the tab, marked as a paste and with no
/// line end, and the picker closes.
#[test]
fn ctrl_and_a_label_types_the_match() {
    let screen = format!("\x1b[2J\x1b[H\x1b[?2004h{URL}\r\nready");
    over_a_screen("sh", &screen, "ready", |app| {
        quick_select(app);
        ctrl(app, 'a');
        assert!(app.view.quick_select.is_none(), "the picker stays");
        // `cat -v` shows what it was given; `Z` comes after all of it.
        press(app, KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::NONE));
        shows(app, &format!("^[[200~{URL}^[[201~Z"));
    });
}

/// From the list too, where `^c` alone is said to quit nothing; and for a label
/// of two letters, with `^` held for either.
#[test]
fn ctrl_types_by_any_label() {
    let screen = "\x1b[2J\x1b[H\x1b[?2004h1.1.1.1\r\n2.2.2.2\r\n3.3.3.3\r\nready";
    over_a_screen("sh", screen, "ready", |app| {
        app.state.active_project_mut().focus = state::Focus::FileList;
        quick_select_from_the_list(app);
        assert_eq!(label_of(app, "1.1.1.1"), "c", "premise");
        ctrl(app, 'c');
        shows(app, "^[[200~1.1.1.1^[[201~");
    });
    for held in [[true, false], [false, true], [true, true]] {
        over_a_screen(
            "sh",
            &format!("\x1b[?2004h{}", thirty("ready")),
            "ready",
            |app| {
                quick_select(app);
                let label = label_of(app, "https://e.com/1");
                assert_eq!(label.len(), 2, "premise");
                for (letter, held) in label.chars().zip(held) {
                    let with = if held {
                        KeyModifiers::CONTROL
                    } else {
                        KeyModifiers::NONE
                    };
                    press(app, KeyEvent::new(KeyCode::Char(letter), with));
                }
                shows(app, "^[[200~https://e.com/1^[[201~");
            },
        );
    }
}

fn quick_select_from_the_list(app: &mut App) {
    quick_select(app);
    assert!(app.view.quick_select.is_some(), "{:?}", app.flash_text());
}

/// A terminal with no key reports sends `^i` as Tab and `^m` as Enter.
#[test]
fn tab_and_enter_are_ctrl_i_and_ctrl_m_there() {
    assert!(
        !crate::terminal::keyboard_enhancement_supported(),
        "premise"
    );
    for (code, label) in [(KeyCode::Tab, "i"), (KeyCode::Enter, "m")] {
        over_a_screen(
            "sh",
            &format!("\x1b[?2004h{}", thirty("ready")),
            "ready",
            |app| {
                quick_select(app);
                let all = labelled(app);
                let (text, ..) = all.iter().find(|(_, l, ..)| l == label).unwrap();
                press(app, KeyEvent::new(code, KeyModifiers::NONE));
                shows(app, &format!("^[[200~{text}^[[201~"));
            },
        );
    }
}

/// `^` and the first label in a tab of `agent`'s that shows `screen`: whether the
/// match was typed, and what was said.
fn typed_over(agent: &str, screen: &str, last: &str, set: impl FnOnce(&mut App)) -> (bool, String) {
    let mut out = None;
    over_a_screen(agent, screen, last, |app| {
        set(app);
        quick_select(app);
        let effects =
            (app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))).unwrap();
        let typed = effects.iter().any(|e| {
            matches!(
                e,
                Effect::SendToPane {
                    input: crate::app::PaneInput::Paste { .. },
                    ..
                }
            )
        });
        out = Some((typed, app.flash_text().unwrap_or_default().to_owned()));
    });
    out.unwrap()
}

/// Claude's screen as it waits for a message, `row` typed in its box.
pub(super) fn claude_waiting(row: &str) -> String {
    let rule = "─".repeat(100);
    format!("\x1b[2J\x1b[H\x1b[?2004h⏺ See {URL}\r\n\r\n{rule}\r\n{row}\r\n{rule}\r\n  the end")
}

/// What Claude asks stands in its box's place, or between two rules like it.
pub(super) const CLAUDE_ASKS: [&str; 2] = [
    " Bash command\r\n\r\n   ls\r\n\r\n Do you want to proceed?\r\n ❯ 1. Yes\r\n   2. No",
    " ☐ Colour\r\n\r\nWhich one?\r\n\r\n❯ 1. Red\r\n  2. Blue",
];

/// Claude's screen as it asks `asks`.
pub(super) fn claude_asking(asks: &str) -> String {
    let rule = "─".repeat(100);
    format!("\x1b[2J\x1b[H\x1b[?2004h⏺ See {URL}\r\n\r\n{rule}\r\n{asks}\r\n{rule}\r\n  the end")
}

/// What an agent asks is not answered by a match, whether a hook told of the
/// question or only its screen shows it; and one that waits for a message gets it.
#[test]
fn a_match_never_answers_what_an_agent_asks() {
    let (typed, said) = typed_over("claude", &claude_waiting("❯\u{a0}"), "the end", |_| {});
    assert!(typed, "to Claude's own box: {said}");

    let ready = format!("\x1b[2J\x1b[H\x1b[?2004h{URL}\r\nready");
    let (typed, said) = typed_over("codex", &ready, "ready", |app| {
        super::send_at_a_question::reports_blocked(app, Some("Bash"));
    });
    assert!(!typed, "the question a hook told of was answered");
    assert!(said.contains("is asking something"), "{said}");

    let mut shown: Vec<(&str, String, &str)> = CLAUDE_ASKS
        .iter()
        .map(|asks| ("claude", claude_asking(asks), "the end"))
        .collect();
    let codex = include_str!("../../../tests/fixtures/codex-approval-exec.txt");
    let codex = codex.trim_end().replace('\n', "\r\n");
    shown.push((
        "codex",
        format!("\x1b[2J\x1b[H\x1b[?2004h{URL}\r\n\r\n{codex}"),
        "esc to cancel",
    ));
    for (agent, screen, last) in shown {
        let (typed, said) = typed_over(agent, &screen, last, |_| {});
        assert!(!typed, "{agent}'s question was answered: {screen}");
        assert!(!said.is_empty(), "{agent}: nothing said");
    }
}

/// An agent that takes no paste reads one as keys, so it gets none.
#[test]
fn an_agent_that_takes_no_paste_gets_no_match() {
    let screen = claude_waiting("❯\u{a0}").replace("\x1b[?2004h", "");
    let (typed, said) = typed_over("claude", &screen, "the end", |_| {});
    assert!(!typed);
    assert!(said.contains("can't take a paste"), "{said}");
}

/// `fixture`, a screen of an agent's, under an address and short enough for the pane.
pub(super) fn under_an_address(fixture: &str) -> (String, String) {
    let rows: Vec<&str> = fixture.trim_end().lines().map(str::trim_end).collect();
    let rows = &rows[rows.len().saturating_sub(36)..];
    let last = rows.last().unwrap().trim().to_owned();
    let screen = format!("\x1b[2J\x1b[H\x1b[?2004h{URL}\r\n\r\n{}", rows.join("\r\n"));
    (screen, last)
}

macro_rules! screens {
    ($($path:literal),* $(,)?) => {
        [$(($path, include_str!(concat!("../../../tests/fixtures/", $path)))),*]
    };
}

/// Each question of codex's and agy's that the repository has a screen of.
pub(super) const QUESTIONS: &[(&str, &str)] = &screens![
    "codex-approval-edit.txt",
    "codex-approval-exec.txt",
    "codex-approval-mcp.txt",
    "codex-approval-mcp-session.txt",
    "codex-approval-network.txt",
    "codex-questions/collapsed.txt",
    "codex-questions/expanded-freeform.txt",
    "codex-questions/expanded-options.txt",
    "codex-questions/expanded-wrapped.txt",
    "agy-output/approval-command.txt",
    "agy-output/approval-command-editor.txt",
    "agy-output/approval-edit.txt",
    "agy-output/approval-file.txt",
    "agy-output/approval-file-access.txt",
    "agy-output/approval-mcp.txt",
    "agy-output/approval-question.txt",
];

/// Each screen of theirs with a composer that waits for a message.
pub(super) const COMPOSERS: &[(&str, &str)] = &screens![
    "codex-output/draft.txt",
    "codex-output/shortcuts.txt",
    "codex-output/vim.txt",
    "agy-output/composer-draft.txt",
    "agy-output/composer-empty.txt",
    "agy-output/working.txt",
];

/// Whose screen the fixture at `path` is.
pub(super) fn agent_of(path: &str) -> &'static str {
    if path.starts_with("agy") {
        "agy"
    } else {
        "codex"
    }
}

/// Each question of theirs is refused, and each of their composers is typed into.
#[test]
fn no_question_on_a_captured_screen_is_answered() {
    for (path, fixture) in QUESTIONS {
        let (screen, last) = under_an_address(fixture);
        let (typed, _) = typed_over(agent_of(path), &screen, &last, |_| {});
        assert!(!typed, "{path} was answered");
    }
    for (path, fixture) in COMPOSERS {
        let (screen, last) = under_an_address(fixture);
        let (typed, said) = typed_over(agent_of(path), &screen, &last, |_| {});
        assert!(typed, "{path}: {said}");
    }
}

/// A list of numbered choices with the cursor on one is a question too where no
/// rule knows it, and where spyc doesn't know that the program is an agent.
#[test]
fn a_match_never_answers_a_list_of_choices() {
    let rule = "─".repeat(100);
    let model = "  Select a model\r\n\r\n› 1. one (current)\r\n  2. two\r\n\r\n  enter to confirm";
    let trust = "Do you trust this folder?\r\n\r\n> 1. Yes\r\n  2. No\r\n\r\n  ↑/↓ Navigate";
    let second = " Do you want to proceed?\r\n   1. Yes\r\n ❯ 2. No\r\n\r\n Esc to cancel";
    for (command, asks, last) in [
        ("codex", model, "enter to confirm"),
        ("agy", trust, "Navigate"),
        ("sh -c 'cd api && claude'", CLAUDE_ASKS[0], "2. No"),
        ("sh -c 'cd api && claude'", CLAUDE_ASKS[1], "2. Blue"),
        ("sh", second, "Esc to cancel"),
        ("npx some-agent", model, "enter to confirm"),
    ] {
        let screen = format!("\x1b[2J\x1b[H\x1b[?2004h{URL}\r\n\r\n{rule}\r\n{asks}");
        let (typed, _) = typed_over(command, &screen, last, |_| {});
        assert!(!typed, "{command} was answered: {asks}");
    }
    // One left on the screen above a prompt is over, and a list that is only
    // printed asks nothing.
    for (command, shown) in [
        ("sh", format!("{second}\r\n❯ ")),
        (
            "codex",
            "› 1. do this\r\n  2. and that\r\n\r\n• Done\r\n\r\n› Ask".to_owned(),
        ),
        ("sh", "  1. one\r\n  2. two\r\n$ ".to_owned()),
        ("sh", "> 1. one\r\n$ ".to_owned()),
    ] {
        let screen = format!("\x1b[2J\x1b[H\x1b[?2004h{URL}\r\n\r\n{shown}the end");
        let (typed, said) = typed_over(command, &screen, "the end", |_| {});
        assert!(typed, "{command}, {shown}: {said}");
    }
}

/// A line across Claude's screen with a message sent below it isn't the top of
/// its box: what stands under the next line may ask with no `❯`.
#[test]
fn a_message_sent_under_a_line_is_not_claudes_box() {
    let rule = "─".repeat(100);
    let screen = format!(
        "\x1b[2J\x1b[H\x1b[?2004h{URL}\r\n{rule}\r\n❯ do it\r\n\r\n⏺ Doing it\r\n\r\n{rule}\r\n \
         Allow this server to open a page?\r\n\r\n [y] yes  [n] no"
    );
    let (typed, _) = typed_over("claude", &screen, "[n] no", |_| {});
    assert!(!typed, "the question was answered");
}

/// Once another tab is in front, as when the labelled one closes, the labels go:
/// they are on nothing that is shown.
#[test]
fn the_labels_go_with_their_tab() {
    over_a_url(|app| {
        quick_select(app);
        assert!(label_drawn(app), "premise");
        let wake = app.make_pane_wake();
        let dir = app.state.cur().listing.dir.clone();
        let other =
            crate::pane::Pane::spawn("cat", 10, 100, &dir, &app.view.project().context_path, wake)
                .unwrap();
        let info = crate::pane::tabs::TabInfo::new("cat", &dir);
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.push(crate::pane::tabs::TabEntry::new(other, info));
        drawn(app);
        assert!(app.view.quick_select.is_none(), "labels over another tab");
    });
}

/// #2778: an uppercase label goes to the file whose name ends in the mark that
/// is printed after the path, and with no such file to the one without it. The
/// label is on the path without it, which is what a lowercase one copies.
#[test]
fn a_mark_after_a_path_may_be_the_names_own() {
    for (marked, goes_to) in [(true, "why.md?"), (false, "why.md")] {
        over_a_screen("sh", "shall I open src/why.md?\r\nready", "ready", |app| {
            let tab = app.runtime.project().pane_tabs.as_ref().unwrap();
            let src = tab.active_info().cwd.canonicalize().unwrap().join("src");
            std::fs::create_dir(&src).unwrap();
            std::fs::write(src.join("why.md"), "").unwrap();
            if marked {
                std::fs::write(src.join("why.md?"), "").unwrap();
            }
            quick_select(app);
            assert_eq!(texts(app), ["src/why.md"]);
            app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT))
                .unwrap();
            app.land_open_folders();
            let col = app.state.cur();
            let row = col.rows.get(col.cursor.index).map(|row| row.path.clone());
            assert_eq!(row, Some(src.join(goes_to)), "{:?}", app.flash_text());
        });
    }
}

/// The full stop of a sentence that ends in a path isn't the name's, unless
/// there is such a file.
#[test]
fn a_full_stop_after_a_path_is_the_sentences() {
    for (printed, name) in [
        ("src/a.md.", "a.md"),
        ("src/a.md...", "a.md"),
        ("src/a.md.?", "a.md"),
        ("src/etc.", "etc."),
    ] {
        let shown = format!("I wrote {printed}\r\nready");
        over_a_screen("sh", &shown, "ready", |app| {
            let tab = app.runtime.project().pane_tabs.as_ref().unwrap();
            let src = tab.active_info().cwd.canonicalize().unwrap().join("src");
            std::fs::create_dir(&src).unwrap();
            std::fs::write(src.join(name), "").unwrap();
            quick_select(app);
            app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT))
                .unwrap();
            app.land_open_folders();
            let col = app.state.cur();
            let row = col.rows.get(col.cursor.index).map(|row| row.path.clone());
            let said = app.flash_text();
            assert_eq!(row, Some(src.join(name)), "{printed}: {said:?}");
        });
    }
}

/// #2687: from the list, the labels are drawn and take the next key.
#[test]
fn from_the_list_ctrl_a_u_draws_its_labels() {
    over_a_url(|app| {
        app.state.active_project_mut().focus = state::Focus::FileList;
        quick_select(app);
        assert!(label_drawn(app), "{:?}", app.flash_text());
        assert!(!app.state.pane_focused(), "premise: still in the list");
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
            .unwrap();
        assert!(app.view.quick_select.is_none(), "`q` went to the list");
        assert!(!label_drawn(app), "the label stays");
    });
}

/// A label moved left at the edge can begin on the second half of a wide
/// character, which was drawn before it and hides that half: the character goes.
#[test]
fn a_label_moved_onto_a_wide_character_is_seen_whole() {
    // Few rows, so that the pane's first frame leaves them where they are.
    let edge = format!("{}日https://e.com/edge", " ".repeat(97));
    let row = |n: i32| {
        let ips: Vec<_> = (1..=6).map(|m| format!("{n}.1.1.{m} ")).collect();
        ips.concat() + "\r\n"
    };
    let near: String = (1..=5).map(row).collect();
    let screen = format!("\x1b[2J\x1b[H{edge}\r\n{near}ready");
    over_a_screen("sh", &screen, "ready", |app| {
        let (width, height) = app.view.term_size;
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let row = (0..height)
            .find(|y| terminal.backend().buffer()[(97, *y)].symbol() == "日")
            .expect("premise: the wide character");
        quick_select(app);
        let label = label_of(app, "https://e.com/edge");
        assert_eq!(label.len(), 2, "premise: a long label");
        terminal.draw(|f| app.render(f)).unwrap();
        let shown = terminal.backend().buffer();
        let cells: Vec<_> = (97..100).map(|x| shown[(x, row)].symbol()).collect();
        assert_eq!(cells, [" ", &label[..1], &label[1..]]);
    });
}
