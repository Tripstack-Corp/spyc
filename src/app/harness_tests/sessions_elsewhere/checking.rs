//! #2228, #2238: the jars of a session a spyc is taking over, while the
//! take-over checks them, once it is dropped, and once another spyc's take
//! of the same session is refused: none is a jar no spyc owns, to offer.

use super::super::jar_orphans::{look, offering};
use super::super::jar_start::{built_jar, eventually, jar_app, jar_says, short_dir};
use super::*;

/// The jars session 1 names, both saying they have no owner, as a look made
/// now reads them.
fn jars_with_no_owner() -> Vec<std::path::PathBuf> {
    let sockets = named_by(1, "after the take-over");
    assert_eq!(sockets.len(), 2, "premise: session 1 names two jars");
    for socket in &sockets {
        eventually("the jar answers, with no owner", || {
            jar_says(socket, "owner").is_some_and(|o| o.starts_with("none"))
        });
    }
    sockets
}

/// Whether each program in the jars at `sockets` still runs, as its jar says.
fn programs_run(sockets: &[std::path::PathBuf]) -> bool {
    sockets
        .iter()
        .all(|s| jar_says(s, "pid").is_some() && jar_says(s, "exit").is_none())
}

/// #2228: a take-over dropped while it checks its jars says `spyc -r`
/// restores the session later, its jars running on for it: the look for jars
/// no spyc owns then offers none of them, to restore or to discard.
#[test]
fn a_dropped_take_overs_jars_are_never_offered() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, _first, stopped) = taking_over_a_stopped_jar(dir.path());
        press(&mut app, KeyCode::Esc);
        let said = app.flash_text().map_or_default(str::to_string);
        send_signal(stopped, rustix::process::Signal::CONT);
        assert!(
            said.contains("take-over of") && said.contains("stopped"),
            "premise: the take-over is dropped: {said:?}"
        );
        let sockets = jars_with_no_owner();
        look(&mut app);
        assert!(
            !offering(&app),
            "spyc offered the jars of the take-over it dropped, which it said `spyc -r` restores"
        );
        assert_eq!(
            app.holds_jars(&sockets),
            [true, true],
            "asked, it says it doesn't hold them, so another spyc offers them"
        );
        assert!(programs_run(&sockets), "a program of the session ended");
    });
}

/// #2238: while a take-over checks its jars, no tab of the taker's holds
/// them yet and its session is saved as its own. Another spyc's look finds
/// them listed there and asks: the taker says it holds them.
#[test]
fn a_take_over_checking_its_jars_says_it_holds_them() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (app, _first, stopped) = taking_over_a_stopped_jar(dir.path());
        let sockets = named_by(1, "while the take-over checks its jars");
        let holds = app.holds_jars(&sockets);
        send_signal(stopped, rustix::process::Signal::CONT);
        assert_eq!(
            holds,
            [true, true],
            "asked while it takes the session over, it says it doesn't hold its jars"
        );
    });
}

/// #2238: two spycs ask whether to take one session over, and both are told
/// to. The one refused then looks for jars no spyc owns, the winner still
/// checking the session's: it offers none of them. Nor does it say that it
/// holds them, which the winner does.
#[test]
fn a_refused_take_over_never_offers_the_winners_jars() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 2);
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        let [mut winner, mut loser] =
            [(); 2].map(|()| jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD));
        for app in [&mut winner, &mut loser] {
            app.show_session_picker();
            press(app, KeyCode::Enter);
        }
        send_signal(jars[0].2, rustix::process::Signal::STOP);
        press(&mut winner, KeyCode::Char('t'));
        let waits = winner.state.session_pick.is_some() && !restored(&winner);
        press(&mut loser, KeyCode::Char('t'));
        let refused = refused_naming_the_taker(&loser);
        send_signal(jars[0].2, rustix::process::Signal::CONT);
        assert!(waits, "premise: the winner waits on the stopped jar");
        assert!(refused, "premise: the loser is refused");
        let sockets = jars_with_no_owner();
        look(&mut loser);
        assert!(
            !offering(&loser),
            "the spyc refused the session offered the jars of the spyc taking it over"
        );
        assert_eq!(
            loser.holds_jars(&sockets),
            [false, false],
            "the spyc refused the session says it holds its jars"
        );
    });
}

/// Once a take-over has restored its session, its jars are held by the tabs
/// that have them and no longer by the take-over: a jar this spyc has no tab
/// for any more isn't said to be its.
#[test]
fn a_restored_take_over_holds_only_what_its_tabs_do() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, _first, stopped) = taking_over_a_stopped_jar(dir.path());
        let sockets = named_by(1, "while the take-over checks its jars");
        send_signal(stopped, rustix::process::Signal::CONT);
        settle_pick(&mut app);
        settle_tabs(&mut app);
        assert_eq!(
            app.holds_jars(&sockets),
            [true, true],
            "premise: its tabs took both jars back"
        );
        let tabs = app.runtime.project_mut().pane_tabs.take().expect("tabs");
        for t in tabs.tabs() {
            t.pane.host.sever_jar();
        }
        drop(tabs);
        assert_eq!(
            app.holds_jars(&sockets),
            [false, false],
            "it says it holds jars none of its tabs has"
        );
    });
}
