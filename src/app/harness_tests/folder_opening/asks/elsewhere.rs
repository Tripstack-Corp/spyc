//! A key typed at the question that is for something else: left out and said, or a no that
//! then does its own work.

use super::*;

/// Any key left out is said, so that nobody waits for a copy that hasn't begun, nor thinks
/// that the key went to the list.
#[test]
fn a_key_left_out_shows_that_the_question_is_open() {
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let letters = "yYhjklgG".chars().map(KeyCode::Char);
    let mut keys: Vec<_> = letters.map(plain).collect();
    keys.extend([KeyCode::Enter, KeyCode::Up, KeyCode::Down].map(plain));
    keys.extend([KeyCode::Left, KeyCode::Right].map(plain));
    keys.extend([KeyCode::PageUp, KeyCode::PageDown].map(plain));
    keys.extend(['f', 'b', 'u'].map(ctrl));
    for key in keys {
        with_loop(|on| {
            let to = two_of_one_name(on);
            on.keys("c../to\n");
            counted(on);
            assert!(!drawn(&mut on.app).contains("pause,"), "no key yet");
            seen(on);
            on.send(Event::Key(key));
            assert!(question(on).is_some(), "{key:?} answered it");
            // "still open: pause, then y", which the prompt row may wrap.
            let shows = drawn(&mut on.app);
            for word in ["still", "open:", "pause,", "then y"] {
                assert!(shows.contains(word), "{key:?}, {word}: {shows}");
            }
            answer(on, KeyCode::Char('y'));
            said(on);
            assert!(!drawn(&mut on.app).contains("pause,"));
            assert_eq!(read(to.join("notes/a.txt")), "new a");
        });
    }
}

/// The question is up, `ahead` typed before it came, and a frame has shown it. The user
/// types on at once, or has read it (`late`).
pub(super) fn up_with(on: &mut Loop, ahead: &str, late: bool) {
    two_of_one_name(on);
    let here = on.here.clone();
    assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
    on.app.state.active_project_mut().focus = crate::app::state::Focus::FileList;
    on.app.snapshot_pane_routing();
    let slow = ReadWatch::holding(&on.here.join("notes"));
    on.keys("c../to\n");
    slow.until_held();
    match ahead {
        "^a" => on.ctrl('a'),
        "^s" => on.ctrl('s'),
        keys => on.keys(keys),
    }
    slow.let_go();
    counted(on);
    assert!(question(on).is_some(), "premise: it is up");
    seen(on);
    while late && a_wait_ends(on) {}
}

/// `:`, `/` and `=` are a no, and what follows is typed at their prompt: none of it is a key
/// of the list's.
#[test]
fn a_key_that_opens_a_prompt_is_a_no_and_opens_it() {
    // A `y` left out may have been an answer: it takes nothing from the key after it.
    for (ahead, at_it, late) in [
        ("", "", false),
        ("", "", true),
        ("", "y", false),
        ("d", "", true),
    ] {
        for opens in [":", "/", "="] {
            with_loop(|on| {
                up_with(on, ahead, late);
                on.keys(at_it);
                on.keys(opens);
                let how = format!("{ahead:?} ahead, {at_it:?} at it, {opens:?}, late: {late}");
                let said = on.said().to_owned();
                assert!(said.starts_with("nothing copied"), "{how}: {said:?}");
                on.keys("tdy");
                let Mode::Prompting(prompt) = &on.app.state.mode else {
                    panic!("{how}: no prompt");
                };
                assert_eq!(prompt.buffer, "tdy", "{how}: {:?}", prompt.prefix);
                assert_eq!(on.app.state.cur().picks.iter().count(), 0, "{how}: `t`");
            });
        }
    }
}

/// `^a j` goes to the pane and says no. If the question came between its keys and was read,
/// the `j` is an answer and no more.
#[test]
fn a_chord_that_goes_to_the_pane_is_a_no_and_goes_there() {
    for (ahead, late) in [("", false), ("", true), ("^a", false), ("^a", true)] {
        with_loop(|on| {
            up_with(on, ahead, late);
            let how = format!("{ahead:?} typed ahead, late: {late}");
            if ahead.is_empty() {
                on.ctrl('a');
                assert_eq!(question(on), None, "{how}");
                assert_eq!(on.said(), "nothing copied", "{how}");
            }
            on.keys("j");
            assert_eq!(question(on), None, "{how}");
            let goes = ahead.is_empty() || !late;
            assert_eq!(on.app.state.pane_focused(), goes, "{how}");
        });
    }
}

/// The second key of a chord does what the pair does, or nothing: never what it does alone.
/// The first was typed before the question, or at it and left out.
#[test]
fn the_second_key_of_a_chord_does_nothing_of_its_own() {
    // `gt`, `yt` and `dt` are no chords. `t` alone picks.
    let picked = |on: &Loop| on.app.state.cur().picks.iter().count();
    for (ahead, at_it) in [("g", ""), ("", "g"), ("y", ""), ("", "y"), ("d", "")] {
        with_loop(|on| {
            up_with(on, ahead, false);
            on.keys(at_it);
            on.keys("t");
            let how = format!("{ahead:?} ahead, {at_it:?} at it");
            assert_eq!(question(on), None, "{how}");
            assert_eq!(on.said(), "nothing copied", "{how}");
            assert_eq!(picked(on), 0, "{how}: it picked");
        });
    }
    with_loop(|on| {
        up_with(on, "", false);
        on.keys("t");
        assert_eq!(question(on), None);
        assert_eq!(picked(on), 1, "alone, it picks");
    });
    // `3dd`, the question after its `3`.
    with_loop(|on| {
        up_with(on, "3", false);
        on.keys("d");
        let chord = on.app.state.resolver.pending_display();
        assert_eq!(chord.as_deref(), Some("3d-"));
    });
}

/// The copy's files were picked and are picked again as the question comes, which ends a
/// chord half typed in the list. Its second key is still the chord's.
#[test]
fn a_chord_that_the_picks_end_is_still_a_chord() {
    with_loop(|on| {
        two_of_one_name(on);
        on.keys("t");
        let slow = ReadWatch::holding(&on.here.join("notes"));
        on.keys("c../to\n");
        slow.until_held();
        on.keys("d");
        slow.let_go();
        counted(on);
        seen(on);
        let picks = |on: &Loop| on.app.state.cur().picks.iter().count();
        assert_eq!(picks(on), 1, "premise: picked again");
        on.keys("T");
        assert_eq!(question(on), None, "`dT` is no chord, and `T` alone asks");
        assert_eq!(on.said(), "nothing copied");
        assert_eq!(picks(on), 1);
    });
}

/// `n`, `Esc`, `^c` and, once it is read, `Enter` are only answers. In the list `Enter` opens.
#[test]
fn a_plain_no_does_nothing_in_the_list() {
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    for key in [
        plain(KeyCode::Char('n')),
        plain(KeyCode::Esc),
        ctrl_c,
        plain(KeyCode::Enter),
    ] {
        // `^a n` is the next tab, but not once the question has been read.
        for ahead in ["", "^a"] {
            with_loop(|on| {
                up_with(on, ahead, true);
                on.send(Event::Key(key));
                assert_eq!(question(on), None, "{key:?}");
                assert_eq!(on.said(), "nothing copied", "{key:?}");
                assert_eq!(on.dir(), on.here, "{key:?}");
                assert!(on.app.state.cur().opening.is_none(), "{key:?} opened");
            });
        }
    }
}

/// No yes-or-no question takes a paste: `R`'s here.
#[test]
fn a_paste_at_another_question_draws_nothing() {
    with_loop(|on| {
        two_of_one_name(on);
        on.keys("R");
        assert!(question(on).is_some(), "premise: it asks");
        on.send(Event::Paste("y".into()));
        let Mode::Prompting(prompt) = &on.app.state.mode else {
            panic!("a paste answered it");
        };
        assert_eq!(prompt.buffer, "");
    });
}
