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
