//! #2018: `:start-held` starts no tab whose program may still run without
//! this spyc. It is counted, and keeps its own `^a R`.

use super::*;

/// A tab whose jar another spyc owns, its program running there, marked as
/// one a copy held: it isn't asked about or started, and is counted.
#[test]
fn start_held_leaves_a_tab_whose_program_may_still_run_and_counts_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _socket, other) = detached_for_another(&mut app, dir.path());
        tabs(&mut app).active_info_mut().copy_of = Some("elsewhere".into());
        let _ = app.dispatch_command("start-held");
        let asked = matches!(app.state.mode, Mode::Prompting(_));
        if asked {
            app.note_frame_drawn(app.runtime.inputs_handled);
            app.runtime.inputs_handled += 1;
            app.handle_key(key('y')).unwrap();
        }
        let said = app.flash_text().unwrap_or_default().to_owned();
        let still = tabs(&mut app).active().detached();
        let started = starts(dir.path());
        drop(other);
        assert!(!asked, "it asks to start a second copy");
        assert!(still, "it was started here");
        assert_eq!(started, [first], "a second copy ran");
        assert!(
            said.contains("1 tab's program may still run") && said.contains("^a R"),
            "{said:?}"
        );
    });
}

/// A detached tab, nothing of it running here, holds no `^d` up. One asked for
/// as the tab lands, before its stand-in's end is read, goes at the loop's pass
/// that reads it.
#[test]
fn a_detached_tab_holds_no_detach_up() {
    use super::super::detach_waits::{asked, flash, notice, settle};
    let end_read = |app: &mut App| {
        eventually("the stand-in's end to be read", || {
            app.drain_pane_output();
            tabs(app).active().is_closed()
        });
    };
    for as_it_lands in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (_first, _socket, other) = landed_detached(&mut app, dir.path());
            app.state.session_name = Some("ANISE".into());
            if !as_it_lands {
                end_read(&mut app);
            }
            app.detach();
            let at_once = asked(&app);
            if as_it_lands {
                end_read(&mut app);
                settle(&mut app);
            }
            let (went, row, said) = (asked(&app), notice(&app), flash(&app));
            drop(other);
            assert_eq!(at_once, !as_it_lands, "row {row:?}, said {said:?}");
            assert!(went && row.is_empty(), "row {row:?}, said {said:?}");
        });
    }
}
