//! Whose an opening is: a script's, a chord's or an agent's, and what that
//! changes as it lands (#60).

use super::meanwhile::opens;
use super::*;

/// A script's move lands as the script's, with nothing after it in the script:
/// `dir_changed` isn't fired back at the handler that moved.
#[test]
fn a_folder_a_script_opened_lands_as_the_scripts() {
    use crate::lua::LuaRequest;
    with_loop(|on| {
        for scripts in [true, false] {
            let sub = on.sub.clone();
            on.on(&sub);
            on.app.runtime.lua_events.applying_requests = false;
            if scripts {
                let effects = on.app.apply_lua_requests(vec![LuaRequest::Action {
                    name: "enter_or_display".into(),
                    count: None,
                }]);
                on.run(effects);
            } else {
                on.keys("\n");
            }
            on.app.runtime.lua_events.applying_requests = false;
            on.land();
            assert_eq!(on.dir(), sub);
            assert_eq!(on.app.runtime.lua_events.applying_requests, scripts);
            on.keys("u");
            on.land();
        }
    });
}

/// A chord under way as the folder lands goes first. When it opens another
/// folder, the keys typed before it were for the one just opened, so they are
/// dropped and not run in the other.
#[test]
fn a_chord_that_opens_another_folder_takes_no_held_key_there() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        on.keys("\ndd");
        on.ctrl('a');
        on.land();
        assert_eq!(on.dir(), on.sub, "premise");
        assert!(on.app.state.resolver.is_pending(), "premise: a chord");

        // The chord's own effect.
        on.app.state.resolver.cancel();
        on.run(vec![Effect::ChangeDir {
            path: other.clone(),
            focus: None,
            on_ok: None,
            err_prefix: "chdir",
        }]);
        on.settle();
        assert!(on.said().contains("wasn't done"), "{:?}", on.said());
        on.land();
        assert_eq!(on.dir(), other);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// `J` offers the folders the user goes to. One an agent opens in a project
/// out of view isn't theirs, even if they come to look before it lands.
#[test]
fn a_folder_an_agent_opens_out_of_view_is_no_visit_of_the_users() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let deep = other.join("0deep");
        std::fs::create_dir(&deep).unwrap();
        let y = on.app.add_test_project(&other);
        let to = deep.clone();
        on.app.as_project(y, |app| {
            let op = app.ask_for_folder(opens(to)).unwrap();
            app.spawn_file_op(op);
        });
        on.app.make_active(y);
        on.land();
        assert_eq!(on.dir(), deep);
        assert_eq!(on.app.state.frecency.search("0deep"), Vec::<PathBuf>::new());

        on.keys("u");
        on.land();
        on.on(&deep);
        on.keys("\n");
        on.land();
        assert!(!on.app.state.frecency.search("0deep").is_empty(), "theirs");
    });
}
