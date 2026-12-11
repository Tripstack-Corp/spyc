//! What a tab says once a start in its place has refused, or once a kill
//! has gone to its program (#1792, the last refuter's RL1, RL3 and RL4): a
//! kill line that leaves the tab unstartable says so and gives `^a x`;
//! nothing says the tab restarted or started when nothing did; and once a
//! kill has gone, nothing says its program still runs.

use super::*;

/// A restart of a live tab whose program ignores the hangup, its jar
/// stopped and then killed while the restart waits on it: nothing starts,
/// and the refusal's kill line says the kill ends what still runs but
/// doesn't make the tab startable, and gives `^a x`, since the start has
/// made the tab forget its program (option 1). Nothing in the flash or the
/// session's log says the tab restarted or started (the last refuter's RL1).
#[test]
fn a_kill_line_beside_a_lost_jar_says_it_leaves_the_tab_unstartable() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        // The first start's own note.
        app.state.events.take_pending();
        app.state.flash = None;
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        stop(jar);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to wait on its jar", || {
            app.apply_pane_starts();
            held_text(&mut app).contains("Ending its program in its jar first")
        });
        killed(&socket, jar);
        let said = settled_shows(&mut app, dir.path());
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "premise: nothing started: {said}"
        );
        let flat: String = said.split_whitespace().collect();
        let kill_line = flat.contains(&format!("kill{first}"))
            && flat.contains("doesn'tmakethistabstartable")
            && flat.contains("can'tberestarted")
            && flat.contains("^ax");
        let noted_a_start = said.contains("pane: restarted") || said.contains("tab started:");
        assert!(
            kill_line && !noted_a_start,
            "the kill line says it doesn't make the tab startable, with ^a x ({kill_line}), \
             and nothing says the tab restarted or started (said so: {noted_a_start}): {said}"
        );
    });
}
