//! `^a s` (`send_selection_to_pane`) against a real pane child: what the
//! agent actually receives, not what the effect claims to carry.

use super::jar_start::short_dir;
use super::*;

/// #9: a path under the pane's own cwd goes out relative to THAT cwd, and
/// anything else absolute. The pane here is an agent in its own worktree
/// while PROJECT_HOME is the repo above it, the workflow AGENTS.md
/// prescribes. A PROJECT_HOME-relative `wt/sub/f.txt` resolves against the
/// wrong directory from inside the worktree.
#[test]
fn send_selection_anchors_on_the_panes_cwd_not_project_home() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("proj");
        let wt = home.join("wt");
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        let inside = wt.join("sub/f.txt");
        let outside = home.join("other.txt");
        std::fs::write(&inside, "x").unwrap();
        std::fs::write(&outside, "y").unwrap();
        let got = root.join("got.txt");

        let mut app = App::test_app_in_jars(home.clone(), &tmp);
        app.state.active_project_mut().home = Some(home);
        let cmd = format!(
            "cat > {}",
            crate::shell::shell_quote(&got.to_string_lossy())
        );
        assert!(
            app.open_landed_tab_in(&cmd, &wt),
            "pane spawned in the worktree"
        );
        app.state.active_project_mut().left.picks.insert(&inside);
        app.state.active_project_mut().left.picks.insert(&outside);

        let effects = app.send_selection_to_pane();
        deliver(&mut app, effects);
        let line = received(&mut app, &got);
        let mut sent: Vec<&str> = line.split_whitespace().collect();
        sent.sort_unstable();
        let outside_abs = outside.to_string_lossy();
        let mut want = vec!["sub/f.txt", outside_abs.as_ref()];
        want.sort_unstable();
        assert_eq!(sent, want, "received: {line:?}");
        // What the requirement is about: from the pane's own cwd, every path
        // it was handed names a file that was picked.
        for token in sent {
            let resolved = wt.join(token);
            assert!(
                resolved == inside || resolved == outside,
                "{token} resolves to {} from the pane",
                resolved.display()
            );
        }
    });
}

/// The anchor is read when the paths are delivered, not taken from the tab's
/// cached cwd. A pane that moved since it spawned (a shell after `cd`) gets
/// paths relative to where it is now; the cache would still say the worktree,
/// and `sub/f.txt` would resolve to `sub/sub/f.txt`.
#[test]
fn a_pane_that_changed_directory_gets_paths_from_where_it_is_now() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let wt = root.join("wt");
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        let inside = wt.join("sub/f.txt");
        std::fs::write(&inside, "x").unwrap();
        let got = root.join("got.txt");

        let mut app = App::test_app_in_jars(wt.clone(), &tmp);
        app.state.active_project_mut().home = Some(wt.clone());
        let child = format!(
            "cd sub && exec cat > {}",
            crate::shell::shell_quote(&got.to_string_lossy())
        );
        let cmd = format!("sh -c {}", crate::shell::shell_quote(&child));
        assert!(app.open_landed_tab_in(&cmd, &wt));
        app.state.active_project_mut().left.picks.insert(&inside);

        // Wait until the child has actually moved before sending.
        let pid = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|t| t.active().process_id())
            .expect("pane pid");
        let mut patience = crate::patience::Patience::new(
            "the wait in a_pane_that_changed_directory_gets_paths_from_where_it_is_now",
        );
        while crate::proc_cwd::cwd_for_pid(pid).as_deref() != Some(wt.join("sub").as_path()) {
            patience.tick(|| "child never reached sub/".to_string());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let effects = app.send_selection_to_pane();
        deliver(&mut app, effects);
        assert_eq!(received(&mut app, &got).trim_end(), "f.txt");
    });
}

/// A directory goes out with a trailing `/`, so the agent reads it as one; a
/// symlink to a directory goes out bare, still a link. The listing is read
/// from disk, so the kinds are what `lstat` reports.
#[cfg(unix)]
#[test]
fn a_directory_gets_a_trailing_slash_and_a_symlink_to_one_does_not() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let wt = root.join("wt");
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::os::unix::fs::symlink(wt.join("sub"), wt.join("link")).unwrap();
        std::fs::write(wt.join("f.txt"), "x").unwrap();
        let got = root.join("got.txt");

        let mut app = App::test_app_in_jars(wt.clone(), &tmp);
        app.state.active_project_mut().left.listing = crate::fs::Listing::read(&wt).unwrap();
        app.state.rebuild_rows();
        let cmd = format!(
            "cat > {}",
            crate::shell::shell_quote(&got.to_string_lossy())
        );
        assert!(app.open_landed_tab_in(&cmd, &wt));
        for name in ["sub", "link", "f.txt"] {
            app.state
                .active_project_mut()
                .left
                .picks
                .insert(&wt.join(name));
        }

        let effects = app.send_selection_to_pane();
        deliver(&mut app, effects);
        let line = received(&mut app, &got);
        let mut sent: Vec<&str> = line.split_whitespace().collect();
        sent.sort_unstable();
        assert_eq!(sent, ["f.txt", "link", "sub/"], "received: {line:?}");
    });
}

/// #2498: a tab whose program has ended takes no paths, and `^a s` says so
/// rather than that they were sent.
#[test]
fn a_selection_sent_to_a_tab_whose_program_ended_says_so() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let picked = root.join("f.txt");
        std::fs::write(&picked, "x").unwrap();
        let mut app = App::test_app_in_jars(root.clone(), &tmp);
        assert!(app.open_landed_tab_in("true", &root), "pane spawned");
        crate::patience::until(
            "the tab's program to end",
            std::time::Duration::from_millis(10),
            || {
                let pane = (app.runtime.project_mut().pane_tabs.as_mut())
                    .expect("the tab")
                    .active_mut();
                pane.drain_output();
                pane.try_harvest_exit_status();
                pane.exit_status().is_some()
            },
        );
        app.state.active_project_mut().left.picks.insert(&picked);
        let effects = app.send_selection_to_pane();
        for effect in effects {
            let Effect::SendToPane {
                target,
                input,
                on_ok,
                err_prefix,
            } = effect
            else {
                panic!("expected input for the pane");
            };
            app.execute_pane_input(target, input, on_ok, err_prefix);
        }
        let said = app.state.flash.as_ref().map(|f| f.text.clone());
        assert!(
            said.as_deref().is_some_and(|t| t.contains("has ended")),
            "nothing says the tab's program has ended: {said:?}"
        );
    });
}

/// A selection with a name that holds a control character, or that isn't text, isn't typed,
/// nor are the others picked with it, and the message shows the name escaped. A name whose
/// characters are odd but none of them a key goes as it is.
#[cfg(unix)]
#[test]
fn a_name_with_a_control_character_is_not_typed_nor_what_is_picked_with_it() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let wt = root.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let odd = [
            "Icon\r",
            "a\u{3}touch ran\r",
            "a\nb",
            "a\tb",
            "a\u{1b}b",
            "a\u{7f}b",
            "a\u{85}b",
        ]
        .map(|name| wt.join(name))
        .to_vec();
        for path in &odd {
            std::fs::write(path, "x").unwrap();
        }
        #[cfg(target_os = "linux")]
        let odd = {
            use std::os::unix::ffi::OsStrExt as _;
            let name = std::ffi::OsStr::from_bytes(b"caf\xe9");
            [odd, vec![wt.join(name)]].concat()
        };
        let plain = ["f.txt", "at 3\u{202f}PM.png", "\u{1f469}\u{200d}\u{1f4bb}"];
        let mut app = App::test_app_in_jars(wt.clone(), &tmp);
        let prompts = &mut app.state.active_project_mut().config.prompts;
        prompts.insert("look".into(), "see %".into());
        assert!(app.open_landed_tab_in("sh", &wt), "a shell");
        for path in odd {
            for with_another in [false, true] {
                let picks = &mut app.state.active_project_mut().left.picks;
                picks.clear();
                picks.insert(&path);
                if with_another {
                    picks.insert(&wt.join("f.txt"));
                }
                for by_prompt in [false, true] {
                    app.state.flash = None;
                    let effects = if by_prompt {
                        app.send_prompt("look")
                    } else {
                        app.send_selection_to_pane()
                    };
                    let typed = !effects.is_empty();
                    deliver(&mut app, effects);
                    let said = app.flash_text().unwrap_or_default().to_string();
                    assert!(!typed, "{path:?} was typed: {said}");
                    assert!(!said.is_empty() && !said.contains(char::is_control));
                    let name = path.file_name().unwrap().to_string_lossy();
                    let shown = spyc_jar::clean::seen(&name);
                    assert!(said.contains(&shown), "{said} doesn't name {shown}");
                }
            }
        }
        let picks = &mut app.state.active_project_mut().left.picks;
        picks.clear();
        for name in plain {
            picks.insert(&wt.join(name));
        }
        let got = root.join("got.txt");
        let to = crate::shell::shell_quote(&got.to_string_lossy());
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_mut()
            .send_bytes(format!("echo > {to} ").as_bytes())
            .unwrap();
        let effects = app.send_selection_to_pane();
        deliver(&mut app, effects);
        let line = received(&mut app, &got);
        assert!(plain.iter().all(|name| line.contains(name)), "{line:?}");
        assert!(!wt.join("ran").exists());
    });
}
