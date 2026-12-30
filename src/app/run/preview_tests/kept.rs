//! What the terminal keeps of the previews' images: whose, how many, and that
//! spyc deletes only what it sent.

use super::sent::{KITTY, OTHER, data_of, deleted, terminal_is};
use super::*;

/// The images that the terminal has after `sent`, oldest first. Each that is
/// deleted was sent before.
fn kept(sent: &str) -> Vec<u32> {
    let mut kept = Vec::new();
    for command in sent.split("\x1b_G").skip(1) {
        let command = format!("\x1b_G{command}");
        kept.extend(data_of(&command));
        for id in deleted(&command) {
            let at = kept.iter().position(|&k| k == id);
            kept.remove(at.unwrap_or_else(|| panic!("{id} is no image of spyc's")));
        }
    }
    kept
}

/// A full-screen image is never deleted, and the terminal makes room for more
/// of them by dropping the oldest image it has.
#[test]
fn an_image_shown_full_screen_has_the_previews_sent_again() {
    if ran_on_its_own_terminal("kept::an_image_shown_full_screen_has_the_previews_sent_again") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(KITTY);
        spyc.paste(png(800, 400));
        let first = data_of(&spyc.sent());
        assert_eq!(first.len(), 1);
        assert_eq!(spyc.previewed(), (800, 400));
        let again = data_of(&spyc.sent());
        let again: Vec<u32> = again.into_iter().filter(|id| *id == first[0]).collect();
        assert_eq!(again, first, "once, as the full-screen one goes");
        spyc.popup_opens_and_closes();
        assert_eq!(data_of(&spyc.sent()), [0; 0], "and no more");
    });
}

/// The terminal has both projects' images: going from one to the other sends
/// neither, and a message sent takes its own along.
#[test]
fn each_projects_image_is_kept_till_its_own_message_goes() {
    if ran_on_its_own_terminal("kept::each_projects_image_is_kept_till_its_own_message_goes") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(KITTY);
        let x = spyc.app.state.active;
        spyc.paste(png(800, 400));
        let xs = data_of(&spyc.sent());
        let home = tempfile::tempdir().unwrap();
        let y = spyc.app.add_test_project(home.path());
        spyc.app.make_active(y);
        spyc.app.state.active_project_mut().pane.pane_height_pct = 60;
        spyc.frame();
        spyc.open_tab(home.path(), "claude");
        spyc.app.state.active_project_mut().focus = state::Focus::Pane;
        spyc.frame();
        spyc.says(&[""]);
        spyc.paste(png(300, 600));
        let sent = spyc.sent();
        let ys = data_of(&sent);
        assert_eq!((xs.len(), ys.len()), (1, 1));
        assert_eq!(deleted(&sent), [0; 0]);
        for project in [x, y, x, y] {
            spyc.app.make_active(project);
            spyc.app.view.needs_full_repaint = true;
            spyc.frame();
            assert!(spyc.count(KITTY_CELL) > 0, "{}", spyc.screen());
            assert!(!spyc.sent().contains("\x1b_G"));
        }
        spyc.press(KeyCode::Enter, KeyModifiers::NONE);
        spyc.frame();
        assert_eq!(deleted(&spyc.sent()), ys);
        spyc.app.make_active(x);
        spyc.frame();
        assert!(spyc.count(KITTY_CELL) > 0, "{}", spyc.screen());
        assert!(!spyc.sent().contains("\x1b_G"));
    });
}

/// Of images pasted between two frames only the newest goes, and of the sizes
/// a window is dragged through the terminal keeps the last.
#[test]
fn quick_pastes_and_resizes_leave_the_terminal_one_image() {
    if ran_on_its_own_terminal("kept::quick_pastes_and_resizes_leave_the_terminal_one_image") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(KITTY);
        for clipboard in [png(800, 400), png(300, 600)] {
            let asked = spyc.press_paste();
            spyc.app.file_image_outcome(ImageOutcome::Captured {
                tab_id: asked.tab_id,
                epoch: asked.epoch,
                paste: asked.paste,
                others: asked.others,
                encoded: clipboard,
                dims: (1, 1),
            });
        }
        spyc.frame();
        let mut sent = spyc.sent();
        assert_eq!(data_of(&sent).len(), 1);
        spyc.paste(png(500, 500));
        for size in [(200, 50), WIDE, (400, 60), (44, 30), WIDE] {
            // As `App::handle_resize` asks.
            spyc.app.view.needs_full_repaint = true;
            spyc.resize(size);
            // The agent draws its screen for the new size.
            spyc.says(&[""]);
        }
        sent.push_str(&spyc.sent());
        assert!(spyc.count(KITTY_CELL) > 0, "{}", spyc.screen());
        assert!(
            data_of(&sent).len() >= 5,
            "premise: other sizes, other data"
        );
        assert_eq!(kept(&sent), data_of(&sent)[data_of(&sent).len() - 1..]);
        spyc.press(KeyCode::Enter, KeyModifiers::NONE);
        spyc.frame();
        sent.push_str(&spyc.sent());
        assert_eq!(kept(&sent), [0; 0]);
    });
}

/// An image that can't be seen isn't sent before it can.
#[test]
fn an_image_that_lands_under_a_popup_goes_once_the_popup_has() {
    if ran_on_its_own_terminal("kept::an_image_that_lands_under_a_popup_goes_once_the_popup_has") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(KITTY);
        let asked = spyc.press_paste();
        spyc.press(KeyCode::Char('a'), KeyModifiers::CONTROL);
        let due = spyc.ctx.last_refresh;
        spyc.app.view.chord_hint_due = Some(due);
        spyc.app.settle_chord_hint(due, &mut spyc.ctx);
        spyc.land(asked, png(800, 400));
        assert!(spyc.app.view.chord_hint.is_some(), "premise: a popup");
        assert!(!spyc.sent().contains("\x1b_G"));
        spyc.press(KeyCode::Esc, KeyModifiers::NONE);
        spyc.frame();
        assert_eq!(data_of(&spyc.sent()).len(), 1);
        assert!(spyc.count(KITTY_CELL) > 0, "{}", spyc.screen());
    });
}

/// Turned off, the preview only goes out of sight: it comes back with no data
/// sent, and the terminal is rid of the image with the message all the same.
#[test]
fn a_preview_turned_off_is_still_deleted_with_its_message() {
    if ran_on_its_own_terminal("kept::a_preview_turned_off_is_still_deleted_with_its_message") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(KITTY);
        spyc.paste(png(800, 400));
        let id = data_of(&spyc.sent());
        let turn = |spyc: &mut Spyc, on| {
            let config = &mut spyc.app.state.active_project_mut().config;
            config.pane.preview_pasted_images = on;
            spyc.frame();
            assert_eq!(spyc.count(KITTY_CELL) > 0, on, "{}", spyc.screen());
        };
        turn(spyc, false);
        turn(spyc, true);
        turn(spyc, false);
        assert!(!spyc.sent().contains("\x1b_G"));
        spyc.press(KeyCode::Enter, KeyModifiers::NONE);
        spyc.frame();
        assert_eq!(deleted(&spyc.sent()), id);
    });
}

/// After an outside stop and the shell's `fg`, whatever the shell did to the
/// terminal: the data goes again.
#[test]
fn a_spyc_stopped_and_continued_sends_the_image_again() {
    if ran_on_its_own_terminal("kept::a_spyc_stopped_and_continued_sends_the_image_again") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(KITTY);
        spyc.paste(png(800, 400));
        let id = data_of(&spyc.sent());
        handed_over(|| crate::terminal::continued(&mut spyc.terminal).unwrap());
        spyc.app.view.needs_full_repaint = true;
        spyc.frame();
        assert_eq!(data_of(&spyc.sent()), id);
    });
}

/// In one synchronized update: the clear, then the data, then the cells that
/// name it. A clear after the data would take the image along.
#[test]
fn the_data_goes_after_the_clear_and_before_its_cells() {
    if ran_on_its_own_terminal("kept::the_data_goes_after_the_clear_and_before_its_cells") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(OTHER);
        spyc.paste(png(800, 400));
        spyc.sent();
        spyc.app.view.needs_full_repaint = true;
        spyc.frame();
        let sent = spyc.sent();
        let at = [
            "\x1b[?2026h",
            "\x1b[2J",
            ",a=T,",
            "\u{10EEEE}",
            "\x1b[?2026l",
        ]
        .map(|what| sent.find(what).unwrap_or_else(|| panic!("no {what:?}")));
        assert!(at.is_sorted(), "{at:?}");
        assert_eq!(sent.matches("\x1b[2J").count(), 1);
    });
}

/// A panic that ends spyc: the image goes on the screen that has it, before
/// spyc leaves that for the shell's.
#[test]
fn a_panic_deletes_the_image_before_it_leaves_the_screen() {
    let test = "kept::a_panic_deletes_the_image_before_it_leaves_the_screen";
    if let Some(said) = said_on_its_own_terminal(test) {
        let id = said.split_once("ITS ID ").expect("the copy says it").1;
        let id = id.lines().next().unwrap();
        let deletes = said.find(&format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\"));
        let leaves = said.find("\x1b[?1049l").expect("it leaves the screen");
        assert!(deletes.is_some_and(|at| at < leaves), "{said:?}");
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        terminal_is(KITTY);
        spyc.paste(png(800, 400));
        println!("ITS ID {}", data_of(&spyc.sent())[0]);
        crate::terminal::restore_on_panic();
    });
}
