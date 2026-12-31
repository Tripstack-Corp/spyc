//! A copy asked for before all of a file is in: it is made of what was selected
//! then, or a line says that it wasn't made, whatever is pressed next.

use super::*;

/// What `y` leaves in a view at rest is what the next key acts on, so a key
/// after a `y` that waits changes nothing of the copy.
#[test]
fn a_key_after_a_copy_that_waits_leaves_it_as_it_was_asked_for() {
    let text = numbered(4_000);
    let whole = text.trim_end();
    let mut wrong = Vec::new();
    for (pressed, from) in [
        ("VVGyj", 1),
        ("VVGyk", 1),
        ("VVGyg", 1),
        ("VVGyVVj", 1),
        ("jjjVVGy/line\n", 4),
        ("VVGyG", 1),
    ] {
        with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
            feed.next(app);
            assert!(keys(app, pressed).is_empty(), "{pressed}: not all is in");
            while feed.next(app) {}
            let start = whole.find(&format!("line {from:08}")).unwrap();
            if due(app).as_deref() != Some(&whole[start..]) {
                wrong.push(pressed);
            }
        });
    }
    assert!(wrong.is_empty(), "not copied after {wrong:?}");
}

/// A copy made meanwhile is the one the clipboard keeps.
#[test]
fn a_later_copy_takes_the_place_of_one_that_waits() {
    let text = numbered(4_000);
    with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
        feed.next(app);
        assert!(keys(app, "VVGy").is_empty());
        let effects = keys(app, "gVVy");
        assert!(copied(&effects).is_some_and(|text| text.ends_with("line 00000001 of a file")));
        while feed.next(app) {}
        assert_eq!(due(app), None);
    });
}

/// A copy that waits is newer than an answer that `:copy-answer` still reads,
/// which would drop it as it lands.
#[test]
fn a_copy_that_waits_gives_up_an_answer_that_is_being_read() {
    let text = numbered(4_000);
    for pressed in ["y", "Y", "VVGy", "a drag"] {
        with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
            feed.next(app);
            app.runtime.copies.answers.await_one(app.state.active);
            let effects = if pressed == "a drag" {
                keys(app, "VVG");
                app.copy_dragged(app.active_pager_slot())
            } else {
                keys(app, pressed)
            };
            assert!(effects.is_empty(), "{pressed}: not all is in");
            assert!(!app.runtime.copies.answers.awaits_one(), "{pressed}");
            while feed.next(app) {}
            assert!(!app.take_due_copy().is_empty(), "{pressed}");
        });
    }
}

/// `q` right after the copy closes the view: the user hears that nothing was
/// copied, at once and where they are.
#[test]
fn a_view_closed_with_a_copy_that_waits_says_nothing_was_copied() {
    let text = numbered(4_000);
    for pressed in ["yq", "Yq", "VVGyq"] {
        with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
            feed.next(app);
            keys(app, pressed);
            assert!(app.view.project().pager.is_none(), "{pressed}");
            assert!(app.take_due_copy().is_empty());
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert!(
                said.starts_with("nothing was copied"),
                "{pressed}: {said:?}"
            );
            while feed.next(app) {}
            assert!(app.take_due_copy().is_empty(), "{pressed}");
        });
    }
}

/// So does one whose file can't be read to its end.
#[test]
fn a_file_that_fails_with_a_copy_that_waits_says_nothing_was_copied() {
    let text = numbered(4_000);
    for pressed in ["y", "VVGy", "VVGyj"] {
        with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
            feed.next(app);
            keys(app, pressed);
            feed.pieces.clear();
            feed.pieces
                .push_back(Piece::Failed("the disk is gone".to_owned()));
            feed.next(app);
            assert!(app.take_due_copy().is_empty());
            let said = flash(app);
            assert!(
                said.contains("the disk is gone") && said.contains("nothing was copied"),
                "{pressed}: {said:?}"
            );
        });
    }
}

/// Nor is a copy lost without a word when its view isn't kept, or another takes
/// its place.
#[test]
fn a_copy_whose_view_is_gone_for_good_is_said_to_be_lost() {
    let text = numbered(4_000);
    type Way = (&'static str, fn(&mut App));
    let ways: [Way; 3] = [
        ("q in a view that isn't kept", |app| {
            app.view.project_mut().pager.as_mut().unwrap().no_history = true;
            keys(app, "q");
        }),
        ("another view", |app| {
            app.set_pager(PagerView::new_plain("b", vec!["b".to_owned()]));
        }),
        ("the split closed", |app| {
            let project = app.view.project_mut();
            project.right_pager = project.pager.take();
            app.close_vsplit();
        }),
    ];
    for (way, leave) in ways {
        with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
            feed.next(app);
            keys(app, "VVGy");
            leave(app);
            assert!(app.take_due_copy().is_empty());
            let pager = app.view.project().pager.as_ref();
            let in_a_view = pager.and_then(|view| view.flash.as_deref());
            let said = in_a_view.or(app.flash_text()).unwrap_or_default();
            assert!(said.starts_with("nothing was copied"), "{way}: {said:?}");
        });
    }
}

/// A `y` held for the line the view goes to says so too, once the user is in
/// another view as that line comes.
#[test]
fn a_held_y_in_a_view_left_behind_says_nothing_was_copied() {
    let text = numbered(4_000);
    with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
        feed.next(app);
        keys(app, ":3000\nVVjjy");
        let project = app.view.project_mut();
        project.right_pager = project.pager.take();
        while feed.next(app) {}
        assert!(app.take_due_copy().is_empty());
        let said = app.flash_text().unwrap_or_default();
        assert!(said.starts_with("nothing was copied"), "{said:?}");
    });
}

/// A copy made elsewhere, as of the pane's text, is newer than one that waits.
#[test]
fn a_copy_made_elsewhere_takes_the_place_of_one_that_waits() {
    let text = numbered(4_000);
    with_feed("a.log", text.as_bytes(), 32 * 1024, BIG, |app, feed| {
        feed.next(app);
        assert!(keys(app, "VVGy").is_empty());
        app.state.active_project_mut().config.clipboard.command = Some("/usr/bin/true".to_owned());
        app.copy_and_say(
            "of the pane".to_owned(),
            "yanked".to_owned(),
            crate::app::clipboard::SaidIn::Status,
        );
        while feed.next(app) {}
        assert_eq!(due(app), None);
    });
}
