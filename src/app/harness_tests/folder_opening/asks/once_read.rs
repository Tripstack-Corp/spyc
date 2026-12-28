//! What a no does besides: nothing once the question was read, but for a key that begins
//! something longer, and at no time a thing that takes something of the user's away.

use super::elsewhere::up_with;
use super::*;
use crate::keymap::UserKeymap;
use crate::state::graveyard::Graveyard;

/// A question comes up, in whatever view the column shows.
fn raise(on: &mut Loop, to: &Path) {
    on.run(vec![Effect::FileOp(crate::app::file_ops::FileOp::Copy {
        paths: vec![on.here.join("notes")],
        dest: to.to_path_buf(),
    })]);
    counted(on);
    assert!(question(on).is_some(), "premise: it asks in this view");
}

/// `view` is open, with an item in the inventory and an entry in the graveyard. The entry's
/// archive can't be read, so that no failure here brings a file to the system trash.
fn in_view(on: &mut Loop, view: View) -> PathBuf {
    let to = two_of_one_name(on);
    let (kept, gone) = (on.other().join("o.txt"), on.here.join("z.txt"));
    on.app.state.inventory.yank(&kept).unwrap();
    let entry = Graveyard::write_entry(&gone).unwrap();
    let graves = crate::state::state_root().unwrap().join("graveyard");
    for file in std::fs::read_dir(graves).unwrap().flatten() {
        if file.path().extension().is_none_or(|kind| kind != "json") {
            std::fs::write(file.path(), "no archive").unwrap();
        }
    }
    match view {
        View::Dir => {}
        View::Inventory => on.app.state.toggle_inventory_view(),
        View::Graveyard => on.app.state.open_graveyard_view(),
    }
    let col = on.app.state.cur();
    assert_eq!(col.view, view, "premise");
    let first = col.rows[0].entry_id.as_ref();
    assert!(view != View::Graveyard || first == Some(&entry.id));
    to
}

/// Each key a terminal sends, bare and with `Ctrl`.
fn every_key() -> Vec<KeyEvent> {
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let mut keys: Vec<_> = ('!'..='~').map(KeyCode::Char).map(plain).collect();
    keys.push(plain(KeyCode::Char(' ')));
    keys.extend(('a'..='z').chain(['\\']).map(ctrl));
    keys.extend(
        [
            KeyCode::Enter,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Insert,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
        ]
        .map(plain),
    );
    keys.extend((1..=12).map(|n| plain(KeyCode::F(n))));
    keys
}

/// Whether `key` begins something longer in `view`: a prompt, a chord for elsewhere, or the
/// way out. `Space` tags in the inventory.
fn begins_more(key: KeyEvent, view: View) -> bool {
    match key.code {
        KeyCode::Char(':' | '/' | '=') => key.modifiers.is_empty(),
        KeyCode::Char('a' | 'w' | 'd') => key.modifiers == KeyModifiers::CONTROL,
        KeyCode::Char(' ') => view != View::Inventory,
        _ => false,
    }
}

/// Each key at a question that was read: what the user sees after it is what they see after
/// an `n`. It stops at the first that does more, as some start a program.
fn only_an_answer_in(view: View) {
    with_loop(|on| {
        let to = in_view(on, view);
        raise(on, &to);
        answer(on, KeyCode::Char('n'));
        assert_eq!(on.said(), "nothing copied");
        let has = |on: &Loop| {
            let buried = Graveyard::load().entries.len();
            (on.app.state.inventory.len(), buried)
        };
        let (after_a_no, had) = (drawn(&mut on.app), has(on));
        let is_yes = |key: &KeyEvent| {
            key.modifiers.is_empty() && matches!(key.code, KeyCode::Char('y' | 'Y'))
        };
        let mut tried = 0;
        for key in every_key() {
            if is_yes(&key) || begins_more(key, view) {
                continue;
            }
            raise(on, &to);
            seen(on);
            while a_wait_ends(on) {}
            on.send(Event::Key(key));
            assert_eq!(question(on), None, "{view:?}, {key:?}");
            assert_eq!(on.said(), "nothing copied", "{view:?}, {key:?}");
            assert_eq!(drawn(&mut on.app), after_a_no, "{view:?}, {key:?}");
            assert_eq!(has(on), had, "{view:?}, {key:?}");
            assert!(!on.app.state.resolver.is_pending(), "{view:?}, {key:?}");
            tried += 1;
        }
        assert!(tried > 130, "only {tried} keys");
    });
}

#[test]
fn a_key_at_a_question_that_was_read_only_answers_in_the_list() {
    only_an_answer_in(View::Dir);
}

#[test]
fn a_key_at_a_question_that_was_read_only_answers_in_the_inventory() {
    only_an_answer_in(View::Inventory);
}

#[test]
fn a_key_at_a_question_that_was_read_only_answers_in_the_graveyard() {
    only_an_answer_in(View::Graveyard);
}

/// A key left over from what the user was at, before the question was read: it is a no, and
/// what it would take away stays. `still.rs` goes through the whole keymap for which.
#[test]
fn a_key_typed_on_takes_nothing_away() {
    let mut does_more = Vec::new();
    for (view, keys) in [
        (View::Dir, "pzRM"),
        (View::Inventory, "xdpzRM"),
        (View::Graveyard, "pPxdZ"),
    ] {
        for key in keys.chars() {
            with_loop(|on| {
                let to = in_view(on, view);
                raise(on, &to);
                seen(on);
                let had = all_in(&on.here);
                on.press(KeyCode::Char(key));
                let half_purged = on.app.view.graveyard_pending_d.is_some();
                let stays = question(on).is_none()
                    && on.said() == "nothing copied"
                    && !half_purged
                    && on.app.state.inventory.len() == 1
                    && Graveyard::load().entries.len() == 1
                    && all_in(&on.here) == had;
                if !stays {
                    does_more.push((view, key, on.said().to_owned()));
                }
            });
        }
    }
    assert!(does_more.is_empty(), "{does_more:?}");
}

/// The files were picked and are picked again as the question comes, under a `dd` typed for
/// the row the cursor is on: it doesn't ask to remove those.
#[test]
fn a_removal_half_typed_is_not_for_the_picks_put_back() {
    for late in [false, true] {
        with_loop(|on| {
            two_of_one_name(on);
            on.keys("t");
            let slow = ReadWatch::holding(&on.here.join("notes"));
            on.keys("c../to\n");
            slow.until_held();
            let z = on.here.join("z.txt");
            on.on(&z);
            on.keys("d");
            slow.let_go();
            counted(on);
            seen(on);
            while late && a_wait_ends(on) {}
            assert_eq!(on.app.state.cur().picks.iter().count(), 1, "premise");
            on.keys("d");
            assert_eq!(on.asked_to_delete(), None, "late: {late}");
            assert_eq!(question(on), None, "late: {late}");
            assert_eq!(on.said(), "nothing copied", "late: {late}");
        });
    }
}

/// `^a` is a no to the first of two questions, and the second comes before the `j`. Typed
/// on, `^a j` goes to the pane and is a no to both. Once the second was read, `j` answers it.
#[test]
fn a_chord_goes_on_under_the_next_question_until_that_is_read() {
    for late in [false, true] {
        with_loop(|on| {
            up_with(on, "", false);
            let to = on.other();
            write(&to.join("z.txt"), "old z");
            on.run(vec![Effect::FileOp(crate::app::file_ops::FileOp::Copy {
                paths: vec![on.here.join("z.txt")],
                dest: to.clone(),
            })]);
            counted(on);
            on.ctrl('a');
            on.pass();
            let second = question(on).expect("the second asks");
            assert!(second.contains("z.txt"), "premise: {second}");
            seen(on);
            while late && a_wait_ends(on) {}
            on.keys("j");
            assert_eq!(question(on), None, "late: {late}");
            assert_eq!(on.app.state.pane_focused(), !late, "late: {late}");
            let said = on.said();
            assert!(said.starts_with("nothing copied"), "late: {late}: {said}");
            assert_eq!(read(to.join("z.txt")), "old z");
        });
    }
}

fn bind(on: &mut Loop, lines: &[&str]) {
    let parse = |line: &&str| crate::config::dsl::parse(line).unwrap().unwrap();
    let keymap = UserKeymap::from_bindings(lines.iter().map(parse).collect());
    on.app.state.active_project_mut().user_keymap = keymap;
}

/// A `y` or a `g` of the user's own begins no chord, so the key after it does its own work,
/// though the question came between the two or left the first out.
#[test]
fn a_users_own_y_or_g_begins_no_chord() {
    for first in ["y", "g"] {
        for (ahead, at_it) in [(first, ""), ("", first)] {
            with_loop(|on| {
                bind(on, &["map y down", "map g down"]);
                up_with(on, ahead, false);
                on.keys(at_it);
                assert!(question(on).is_some(), "{first} is no answer");
                on.keys("t");
                assert_eq!(question(on), None);
                assert_eq!(on.app.state.cur().picks.iter().count(), 1, "{first}");
            });
        }
    }
}

/// What a key of the user's own does counts, not which key it is. What a command of theirs
/// does isn't known, so it waits for the user to type it again.
#[test]
fn a_users_own_key_goes_by_what_it_does() {
    let lines = [
        "map x empty_inventory",
        "map : empty_inventory",
        "map K unix touch ran",
        "map ; command_prompt",
    ];
    for (key, late) in [
        ("x", false),
        (":", false),
        (":", true),
        ("K", false),
        ("K", true),
    ] {
        with_loop(|on| {
            let to = in_view(on, View::Dir);
            bind(on, &lines);
            raise(on, &to);
            seen(on);
            while late && a_wait_ends(on) {}
            on.keys(key);
            let how = format!("{key}, late: {late}");
            assert_eq!(question(on), None, "{how}");
            assert_eq!(on.said(), "nothing copied", "{how}");
            assert_eq!(on.app.state.inventory.len(), 1, "{how}");
        });
    }
    with_loop(|on| {
        let to = in_view(on, View::Dir);
        bind(on, &lines);
        raise(on, &to);
        answer(on, KeyCode::Char(';'));
        on.keys("tdy");
        let Mode::Prompting(prompt) = &on.app.state.mode else {
            panic!("no prompt");
        };
        assert_eq!(prompt.buffer, "tdy");
    });
}
