//! `^a c` and what else means "a new tab", in a column on another host (#2182):
//! the tab opens there, in the folder shown, and never on this machine.

use crossterm::event::{KeyCode, KeyModifiers};

use super::column::{Column, with_column};
use super::*;
use crate::config::remote_map::PathMap;
use crate::lua::LuaRequest;

/// `^a`, then `key`.
pub(super) fn chord(on: &mut Column, key: char) {
    on.press_with(KeyCode::Char('a'), KeyModifiers::CONTROL);
    on.press(KeyCode::Char(key));
}

/// The question on the prompt row and what stands in its answer.
pub(super) fn asked(on: &Column) -> (String, String) {
    match &on.app.state.mode {
        Mode::Prompting(p) => (p.prefix.clone(), p.buffer.clone()),
        Mode::Normal => panic!("nothing is asked: {}", on.said()),
    }
}

/// Give `text` as the whole answer.
pub(super) fn answer(on: &mut Column, text: &str) {
    on.app.set_prompt_text(text.to_string());
    on.press(KeyCode::Enter);
}

/// The folder start `nth` ran in, once the host has it.
pub(super) fn ran_in(on: &mut Column, nth: usize) -> PathBuf {
    lands_jarred(&mut on.app);
    on.scene.start(nth);
    let (_, _, folder) = on.scene.starts().remove(nth - 1);
    folder.canonicalize().unwrap()
}

pub(super) fn close_all(on: &mut Column) {
    while on.app.runtime.project().pane_tabs.is_some() {
        on.app.close_active_tab_now();
    }
    on.app.see_closes_out("test");
    on.scene.all_ended();
}

pub(super) fn no_tab(on: &Column) -> bool {
    on.app.runtime.project().pane_tabs.is_none()
}

/// `^a c` names the host and the folder before `Enter`, and the tab runs in
/// that folder there. From the pane it goes by the column last worked in.
#[test]
fn a_new_tab_opens_in_the_folder_shown_on_its_host() {
    with_column("nt-open", |on| {
        on.far();
        chord(on, 'c');
        let (question, _) = asked(on);
        assert!(question.contains("nt-open:"), "{question}");
        assert!(question.contains("srv"), "{question}");
        answer(on, &on.scene.noting());
        assert_eq!(ran_in(on, 1), on.srv);
        assert_eq!(host_of(&mut on.app).as_deref(), Some("nt-open"));
        let info = tabs(&mut on.app).active_info();
        assert_eq!(info.shown_label(), "echo@nt-open");
        assert_eq!(info.cwd, on.srv, "the divider names another folder");

        assert!(
            on.app.state.pane_focused(),
            "premise: the keys are the tab's"
        );
        chord(on, 'c');
        assert!(asked(on).0.contains("nt-open:"), "{:?}", asked(on));
        answer(on, &on.scene.noting());
        assert_eq!(ran_in(on, 2), on.srv);
        close_all(on);
    });
}

/// What is typed as the tab starts waits for its program, as for `:tab @`.
#[test]
fn keys_typed_ahead_go_to_the_new_tab() {
    with_column("nt-ahead", |on| {
        on.far();
        chord(on, 'c');
        answer(on, &on.scene.noting());
        on.keys("typed ahead\n");
        assert_eq!(ran_in(on, 1), on.srv);
        shows(&mut on.app, "typed ahead");
        close_all(on);
    });
}

/// The folder is the one the question named, though the list goes elsewhere
/// before the answer.
#[test]
fn a_new_tab_opens_where_its_question_said() {
    with_column("nt-moved", |on| {
        on.far();
        chord(on, 'c');
        let here = on.here.clone();
        on.app.state.chdir(&here).unwrap();
        answer(on, &on.scene.noting());
        assert_eq!(ran_in(on, 1), on.srv);
        close_all(on);
    });
}

/// An empty answer opens nothing, as here, and says how to have a shell.
#[test]
fn an_empty_command_opens_nothing_there_as_here() {
    with_column("nt-empty", |on| {
        for far in [false, true] {
            if far {
                on.far();
            }
            for key in ['c', 'C'] {
                on.app.state.flash = None;
                chord(on, key);
                answer(on, "");
                assert!(matches!(on.app.state.mode, Mode::Normal), "{key} asks on");
                assert!(no_tab(on), "{key} opened a tab");
                assert_eq!(on.said().contains(":tab"), far, "{key}: {}", on.said());
            }
        }
    });
}

/// `^a C` offers the folder shown. A path typed is the host's, `~` its home
/// there, and a leading colon says that it is one of this machine's.
#[test]
fn a_new_tab_asks_for_a_folder_of_its_host() {
    with_column("nt-ask", |on| {
        on.far();
        let home = on.srv.parent().unwrap().to_path_buf();
        for (nth, (typed, there)) in [
            (None, on.srv.clone()),
            (Some("~"), home.clone()),
            (Some("~/srv/sub"), on.srv.join("sub")),
            (Some("sub"), on.srv.join("sub")),
            (Some(home.to_str().unwrap()), home.clone()),
        ]
        .into_iter()
        .enumerate()
        {
            on.app.set_pane_focus(false);
            chord(on, 'C');
            answer(on, &on.scene.noting());
            let (question, offered) = asked(on);
            assert!(question.contains("nt-ask"), "{question}");
            assert_eq!(offered, on.srv.display().to_string());
            match typed {
                Some(typed) => answer(on, typed),
                None => on.press(KeyCode::Enter),
            }
            assert_eq!(ran_in(on, nth + 1), there, "{typed:?}");
            assert_eq!(host_of(&mut on.app).as_deref(), Some("nt-ask"));
        }

        for refused in ["$HOME/x", "~other/x"] {
            chord(on, 'C');
            answer(on, "cat");
            on.app.state.flash = None;
            answer(on, refused);
            assert!(on.said().contains("nt-ask"), "{refused}: {}", on.said());
            assert_eq!(tabs(&mut on.app).tabs().len(), 5, "{refused} opened one");
        }

        for (typed, dir) in [
            (format!(":{}", on.here.display()), on.here.clone()),
            (":.".to_string(), on.here.clone()),
        ] {
            chord(on, 'C');
            answer(on, "cat");
            answer(on, &typed);
            land(&mut on.app);
            assert_eq!(host_of(&mut on.app), None, "{typed} opened there");
            let cwd = tabs(&mut on.app).active_info().cwd.clone();
            assert_eq!(cwd.canonicalize().unwrap(), dir, "{typed}");
        }
        close_all(on);
    });
}

/// `%` is the file under the cursor, by its name on the host. A tab here can't
/// have one of its files.
#[test]
fn the_file_under_the_cursor_is_named_as_it_is_there() {
    with_column("nt-percent", |on| {
        on.far();
        on.on("a.rs");
        chord(on, 'c');
        answer(on, "cat %; cat");
        lands_jarred(&mut on.app);
        shows(&mut on.app, "two");
        // Whole, as the tab may start in another folder that has an `a.rs` too.
        let named = format!("cat {}; cat", on.srv.join("a.rs").display());
        assert_eq!(tabs(&mut on.app).active_info().command, named);

        chord(on, 'C');
        answer(on, "cat %; cat");
        answer(on, "~");
        lands_jarred(&mut on.app);
        shows(&mut on.app, "two");

        chord(on, 'C');
        answer(on, "cat %");
        on.app.state.flash = None;
        answer(on, &format!(":{}", on.here.display()));
        assert!(on.said().contains("nt-percent"), "{}", on.said());
        assert_eq!(tabs(&mut on.app).tabs().len(), 2);
        close_all(on);
    });
}

/// `:tab` with no host, alone or with a command, and `F9` open there too, in
/// the folder shown. In a column that is here `:tab` still wants a host.
#[test]
fn each_way_to_a_new_tab_opens_it_there() {
    with_column("nt-ways", |on| {
        on.go(":tab cat\n");
        assert!(on.said().contains("usage: :tab @<host>"), "{}", on.said());
        assert!(no_tab(on));
        crate::fork_lock::write_program(
            on.scene.ssh.far_bin().join("claude"),
            format!("#!/bin/sh\n{}\n", on.scene.noting()),
        )
        .unwrap();

        on.far();
        let command = on.scene.noting();
        on.go(&format!(":tab {command}\n"));
        assert_eq!(ran_in(on, 1), on.srv);
        assert_eq!(host_of(&mut on.app).as_deref(), Some("nt-ways"));

        on.app.set_pane_focus(false);
        on.press(KeyCode::F(9));
        assert_eq!(ran_in(on, 2), on.srv, "F9");
        let info = tabs(&mut on.app).active_info();
        assert_eq!(info.command, "claude --resume");
        assert_eq!(host_of(&mut on.app).as_deref(), Some("nt-ways"));

        on.app.set_pane_focus(false);
        on.go(":tab\n");
        land(&mut on.app);
        type_into(&mut on.app, b"echo in-$(basename \"$PWD\")\r");
        shows(&mut on.app, "in-srv");
        assert_eq!(host_of(&mut on.app).as_deref(), Some("nt-ways"));
        close_all(on);
    });
}

/// A script's start names its host, or it isn't one there: `:tab` with none
/// opens nothing, and `resume_pane` starts here, as ever.
#[test]
fn a_scripts_start_stays_on_this_machine() {
    with_column("nt-lua", |on| {
        on.far();
        let command = format!("tab {}", on.scene.noting());
        on.app
            .apply_lua_requests(vec![LuaRequest::Command(command)]);
        assert!(on.said().contains("usage: :tab @<host>"), "{}", on.said());
        assert!(no_tab(on));

        let agent = fake_agent(on.scene.dir.path(), "claude");
        let bin = agent.parent().unwrap().display();
        (on.app).dispatch_command(&format!("setenv PATH={bin}:/usr/bin:/bin"));
        on.app.apply_lua_requests(vec![LuaRequest::Action {
            name: "resume_pane".into(),
            count: None,
        }]);
        land(&mut on.app);
        assert_eq!(host_of(&mut on.app), None, "a script's start went there");
        assert_eq!(on.scene.starts().len(), 0);
        close_all(on);
    });
}

/// A folder that has gone, or that can't be entered, gives way to the
/// project's own there, by the `map`, then to the home, and the tab says so.
#[test]
fn a_folder_that_is_gone_gives_way_and_the_tab_says_so() {
    with_column("nt-gone", |on| {
        let home = on.srv.parent().unwrap().to_path_buf();
        let project = home.join("app");
        for (nth, mapped) in [false, true].into_iter().enumerate() {
            let gone = on.srv.join("gone");
            std::fs::create_dir(&gone).unwrap();
            on.go(&format!(":cd nt-gone:{}\n", gone.display()));
            assert_eq!(on.title(), on.named("srv/gone"), "{}", on.said());
            let instead = if mapped {
                std::fs::create_dir(&project).unwrap();
                let here = on.app.state.active_project().start_dir.clone();
                let here = on.app.state.active_project().home.clone().unwrap_or(here);
                let map = PathMap::new(vec![(project.display().to_string(), here)]);
                let remote = &mut on.app.state.active_project_mut().config.remote;
                remote.maps.insert("nt-gone".into(), map);
                &project
            } else {
                &home
            };
            if mapped {
                let shut = std::os::unix::fs::PermissionsExt::from_mode(0o0);
                std::fs::set_permissions(&gone, shut).unwrap();
            } else {
                std::fs::remove_dir(&gone).unwrap();
            }
            chord(on, 'c');
            answer(on, &on.scene.noting());
            assert_eq!(ran_in(on, nth + 1), *instead, "mapped: {mapped}");
            shows(&mut on.app, "can't enter");
            assert!(on.said().contains("can't enter"), "{}", on.said());
            let cwd = tabs(&mut on.app).active_info().cwd.clone();
            assert_eq!(cwd.canonicalize().unwrap(), *instead, "the divider");
            on.app.set_pane_focus(false);
        }
        let open = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(on.srv.join("gone"), open).unwrap();
        close_all(on);
    });
}

/// A spyc killed before that start has landed saved the folder it asked for. The
/// next takes the program back in the one it is in.
#[test]
fn a_tab_taken_back_is_in_the_folder_its_program_was_put_in() {
    with_column("nt-kept", |on| {
        let home = on.srv.parent().unwrap().to_path_buf();
        let gone = on.srv.join("gone");
        std::fs::create_dir(&gone).unwrap();
        on.go(&format!(":cd nt-kept:{}\n", gone.display()));
        std::fs::remove_dir(&gone).unwrap();
        chord(on, 'c');
        answer(on, &on.scene.noting());
        assert_eq!(ran_in(on, 1), home);
        let (mut manifest, _) = saved(&mut on.app);
        manifest.projects[0].tabs[0].cwd.clone_from(&gone);
        crate::remote::ssh::hosts().end(on.scene.name);
        tabs(&mut on.app).active().host.sever_jar();

        let mut app = on.scene.app();
        app.restore_session(&manifest);
        lands_jarred(&mut app);
        let cwd = tabs(&mut app).active_info().cwd.clone();
        assert_eq!(cwd.canonicalize().unwrap(), home);
        on.scene.start(1);
        on.scene.close(&mut app);
    });
}

/// With no link there the tab waits for its host and then starts in its folder.
#[test]
fn a_new_tab_waits_for_a_host_that_cant_be_reached() {
    with_column("nt-away", |on| {
        on.far();
        on.scene.unreachable();
        chord(on, 'c');
        answer(on, &on.scene.noting());
        assert_eq!(host_of(&mut on.app).as_deref(), Some("nt-away"));
        assert_eq!(on.scene.starts().len(), 0);
        on.scene.note_way(None, &[]);
        land(&mut on.app);
        if !tabs(&mut on.app).active().jarred() {
            restart(&mut on.app);
        }
        assert_eq!(ran_in(on, 1), on.srv);
        close_all(on);
    });
}

/// `^a R`, `^a F` and a session's restore start it in that folder again.
#[test]
fn a_new_tab_comes_back_in_its_folder() {
    with_column("nt-back", |on| {
        on.far();
        chord(on, 'c');
        answer(on, &on.scene.noting());
        assert_eq!(ran_in(on, 1), on.srv);
        assert!(restart(&mut on.app));
        assert_eq!(ran_in(on, 2), on.srv, "^a R");
        let (mut manifest, tab) = saved(&mut on.app);
        assert_eq!(tab.cwd, on.srv);
        chord(on, 'F');
        assert_eq!(ran_in(on, 3), on.srv, "^a F");
        close_all(on);

        manifest.projects[0].tabs[0].program_state = SavedProgramState::ToldToEnd;
        let text = serde_json::to_string(&manifest).unwrap();
        let manifest: Manifest = serde_json::from_str(&text).unwrap();
        let mut app = on.scene.app();
        app.restore_session(&manifest);
        land(&mut app);
        on.scene.start(4);
        let (_, _, folder) = on.scene.starts().remove(3);
        assert_eq!(folder.canonicalize().unwrap(), on.srv, "a restore");
        on.scene.close(&mut app);
    });
}

/// A folder's name reaches the host as it is, whatever is in it, and comes back
/// in a restart.
#[test]
fn a_folder_of_any_name_is_the_one_the_tab_opens_in() {
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
    with_column("nt-names", |on| {
        let mut names: Vec<std::ffi::OsString> = [
            "two words",
            "it's \"so\"",
            "two\nlines",
            "ends\n",
            "-rf",
            "$(touch ran)",
            "50%d\\n",
            " led and trailed ",
        ]
        .map(Into::into)
        .into();
        // macOS's file system takes no other.
        if cfg!(target_os = "linux") {
            names.push(std::ffi::OsString::from_vec(b"caf\xe9".to_vec()));
        }
        on.far();
        for (at, name) in names.iter().enumerate() {
            let dir = on.srv.join(name);
            std::fs::create_dir(&dir).unwrap();
            on.go(":cd .\n");
            let mut rows = on.app.state.cur().rows.iter();
            let row = rows.position(|r| r.path.ends_with(name));
            let row = row.unwrap_or_else(|| panic!("no row for {name:?}"));
            on.app.state.cur_mut().cursor.index = row;
            on.go("\n");
            let told = on.scene.dir.path().join(format!("told{at}"));
            let command = format!(
                "pwd -P >> {0}; echo ran > {0}.done; exec cat",
                told.display()
            );
            for (key, asks) in [('c', false), ('C', true)] {
                on.app.state.flash = None;
                chord(on, key);
                answer(on, &command);
                if asks {
                    on.press(KeyCode::Enter);
                }
                lands_jarred(&mut on.app);
                on.app.set_pane_focus(false);
            }
            let mut line = dir.as_os_str().as_bytes().to_vec();
            line.push(b'\n');
            let ran = |times: usize| {
                let want = line.repeat(times);
                let long = || std::fs::read(&told).is_ok_and(|got| got.len() >= want.len());
                eventually(&format!("{times} starts in {name:?}"), long);
                assert_eq!(std::fs::read(&told).unwrap(), want, "{name:?}");
            };
            // A tab lands before its program has written, and a restart ends it.
            ran(2);
            restart(&mut on.app);
            lands_jarred(&mut on.app);
            ran(3);
            while on.app.runtime.project().pane_tabs.is_some() {
                on.app.close_active_tab_now();
            }
            on.app.set_pane_focus(false);
            on.go("u");
        }
        assert!(!on.srv.join("ran").exists(), "a shell there read a name");
        on.app.see_closes_out("test");
    });
}

/// `Tab` in `^a C`'s folder offers the folders of the list in view, and never
/// this machine's; after a colon it offers this machine's.
#[test]
fn completion_offers_no_folder_of_another_machine() {
    with_column("nt-tab", |on| {
        std::fs::create_dir(on.here.join("nearby")).unwrap();
        on.far();
        for (typed, then) in [
            ("su".to_string(), "sub/".to_string()),
            (
                format!("{}/su", on.srv.display()),
                format!("{}/sub/", on.srv.display()),
            ),
            (
                format!("{}/near", on.here.display()),
                format!("{}/near", on.here.display()),
            ),
            (
                format!(":{}/nearb", on.here.display()),
                format!(":{}/nearby/", on.here.display()),
            ),
        ] {
            chord(on, 'C');
            answer(on, "cat");
            on.app.set_prompt_text(typed.clone());
            on.press(KeyCode::Tab);
            assert_eq!(asked(on).1, then, "{typed}: {}", on.said());
            on.app.cancel_prompt();
        }
        let line = format!("tab cat {}/nearb", on.here.display());
        on.keys(":");
        on.app.set_prompt_text(line.clone());
        on.press(KeyCode::Tab);
        assert_eq!(asked(on).1, line, "a file here was offered");
        on.app.cancel_prompt();
        assert!(no_tab(on));
    });
}
