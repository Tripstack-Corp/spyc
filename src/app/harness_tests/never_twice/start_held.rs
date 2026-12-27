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

/// A detached tab, nothing of it running here, holds no `^d` up.
#[test]
fn a_detached_tab_holds_no_detach_up() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (_first, _socket, other) = detached_for_another(&mut app, dir.path());
        app.state.session_name = Some("ANISE".into());
        app.detach();
        let (asked, row, said) = (
            app.runtime.handover_state.asked,
            app.start_wait_notice(),
            app.flash_text().map(str::to_owned),
        );
        drop(other);
        assert!(
            asked && row.is_none(),
            "asked {asked}, row {row:?}, said {said:?}"
        );
    });
}
