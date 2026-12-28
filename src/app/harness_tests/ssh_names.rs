//! `Tab` on `:remote add <host>` offers the names in the user's ssh
//! configuration (`app::remote_hosts::ssh_names`). The home is the test's.

use std::path::Path;

use super::claude_home::tick;
use super::many_agents::{Many, with_projects};
use super::projects_open::leader;
use super::*;

fn with_ssh(files: &[(&str, &str)], test: impl FnOnce(&mut Many, &Path)) {
    with_projects(&["web"], 0, |t| {
        let ssh = t.homes[0].parent().unwrap().join("home/.ssh");
        for (name, text) in files {
            let path = ssh.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        super::process_cwd::stay_in_the_crate(&mut t.app);
        test(t, &ssh);
    });
}

/// `typed` after `a`'s own `:remote add `, then `Tab`: the line once the names
/// are in.
fn completed(t: &mut Many, typed: &str) -> String {
    t.app.clear_pager();
    t.app.state.mode = Mode::Normal;
    // The line before is gone, and what was read for it.
    tick(&mut t.app, &mut RunCtx::for_test());
    leader(&mut t.app, 'h');
    let mut fx = t.app.handle_key(key('a')).unwrap();
    for c in typed.chars() {
        fx.extend(t.app.handle_key(key(c)).unwrap());
    }
    super::jar_orphans::run(&mut t.app, fx);
    // Whether or not they are read by now, they aren't in till the loop takes them.
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    let fx = t.app.handle_key(tab).unwrap();
    super::jar_orphans::run(&mut t.app, fx);
    super::jar_start::eventually("the names to be in", || {
        t.app.apply_remote_ends();
        !t.app.names_awaited()
    });
    let Mode::Prompting(prompt) = &t.app.state.mode else {
        panic!("Tab closed the prompt");
    };
    prompt.buffer.clone()
}

/// The names of the file and of what it includes, patterns left out.
#[test]
fn the_hosts_of_the_users_configuration_complete_the_alias() {
    let config = "Include conf.d/*.conf\nHost buildbox gpu-1 gpu-2\n  HostName 10.0.0.9\n\
                  Host * *.corp !secret web?\n  User me\nMatch host matched\n";
    let more = "host=\"included\"\n";
    with_ssh(&[("config", config), ("conf.d/a.conf", more)], |t, _| {
        assert_eq!(completed(t, "b bu"), "remote add b buildbox");
        assert_eq!(completed(t, "b inc"), "remote add b included");
        assert_eq!(completed(t, "b g"), "remote add b gpu-");
        for typed in ["b sec", "b we", "b *", "b mat", "b 10", "b HostN"] {
            assert_eq!(completed(t, typed), format!("remote add {typed}"));
        }
        // The name is the user's to choose, and a file here isn't one.
        assert!(
            super::process_cwd::crate_dir("build.rs").exists(),
            "premise"
        );
        assert_eq!(completed(t, "bu"), "remote add bu");
        assert_eq!(completed(t, "b g bu"), "remote add b g bu");
    });
}

/// No configuration, or one that can't be read, gives no names and no error.
#[test]
fn a_configuration_that_cant_be_read_gives_no_names() {
    with_ssh(&[], |t, ssh| {
        assert_eq!(completed(t, "b bu"), "remote add b bu");
        assert_eq!(t.app.flash_text(), None);
        assert!(!ssh.exists(), "something was written there");
        std::fs::create_dir_all(ssh.join("config")).unwrap();
        assert_eq!(completed(t, "b bu"), "remote add b bu");
        assert_eq!(t.app.flash_text(), None);
    });
}

/// A line typed by hand has its names read at the first `Tab`, which is done
/// once they are in, if the line is still the one it was pressed on.
#[test]
fn a_line_typed_by_hand_is_completed_once_the_names_are_in() {
    with_ssh(&[("config", "Host buildbox\n")], |t, _| {
        for typed_on in [false, true] {
            t.app.state.mode = Mode::Normal;
            tick(&mut t.app, &mut RunCtx::for_test());
            t.app.handle_key(key(':')).unwrap();
            for c in "remote add b bu".chars() {
                t.app.handle_key(key(c)).unwrap();
            }
            let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
            let fx = t.app.handle_key(tab).unwrap();
            assert!(t.app.names_awaited(), "nobody reads them");
            super::jar_orphans::run(&mut t.app, fx);
            if typed_on {
                t.app.handle_key(key('z')).unwrap();
            }
            super::jar_start::eventually("the names to be in", || {
                t.app.apply_remote_ends();
                !t.app.names_awaited()
            });
            let Mode::Prompting(prompt) = &t.app.state.mode else {
                panic!("the prompt closed");
            };
            let line = if typed_on {
                "remote add b buz"
            } else {
                "remote add b buildbox"
            };
            assert_eq!(prompt.buffer, line);
        }
    });
}
