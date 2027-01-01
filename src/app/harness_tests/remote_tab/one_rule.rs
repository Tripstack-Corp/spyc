//! What a path typed in a column on a host names is one rule (#2182), whichever
//! prompt it is typed at: `:cd`, `J`, `^a C`, and for `Tab` the command of `^a c`
//! and `:tab` too.

use super::column::{Column, with_column};
use super::far_home::{own_home, tabbed};
use super::new_tab::{answer, asked, chord, close_all, no_tab, ran_in};
use super::*;

/// `^a C` with a command that notes where it runs, `path` its folder.
fn tab_in(on: &mut Column, command: &str, path: &str) {
    on.app.set_pane_focus(false);
    on.app.state.flash = None;
    chord(on, 'C');
    answer(on, command);
    answer(on, path);
}

/// The folder of the newest tab, which is on this machine.
fn tab_here(on: &mut Column, typed: &str) -> PathBuf {
    land(&mut on.app);
    assert!(!no_tab(on), "{typed} opened none: {}", on.said());
    assert_eq!(host_of(&mut on.app), None, "{typed} opened there");
    let cwd = tabs(&mut on.app).active_info().cwd.clone();
    cwd.canonicalize().unwrap()
}

fn back_here(on: &mut Column) {
    let here = on.here.clone();
    on.app.set_pane_focus(false);
    on.app.state.chdir(&here).unwrap();
}

/// A colon in front is this machine at each prompt, from a list on a host and
/// from one here, and what follows it is read in the same way.
#[test]
fn a_colon_is_this_machine_at_each_prompt() {
    with_column("or-colon", |on| {
        let home = own_home(on);
        let near = on.here.join("near");
        std::fs::create_dir(&near).unwrap();
        for far in [true, false] {
            for (typed, dir) in [
                (":", home.clone()),
                (":~/own", home.join("own")),
                (":$HOME/own", home.join("own")),
                (":near", near.clone()),
            ] {
                if !far && typed == ":near" {
                    continue;
                }
                for prompt in [":cd ", "J"] {
                    back_here(on);
                    if far {
                        on.far();
                    }
                    on.go(&format!("{prompt}{typed}\n"));
                    let at = &on.app.state.cur().listing.dir;
                    assert_eq!(*at, dir, "{prompt}{typed}: {}", on.said());
                }
                back_here(on);
                if far {
                    on.far();
                }
                tab_in(on, "cat", typed);
                assert_eq!(tab_here(on, typed), dir, "^a C {typed}, far: {far}");
            }
        }
        close_all(on);
    });
}

/// A path that a host isn't asked for is refused in the same words at each
/// prompt, and `./` in front makes it a name at each.
#[test]
fn a_refusal_has_the_same_words_at_each_prompt() {
    with_column("or-words", |on| {
        own_home(on);
        for path in ["$HOME", "/srv/$HOME/x", "~/$HOME", "~root/x"] {
            let mut words = Vec::new();
            for prompt in [":cd ", "J"] {
                on.far();
                on.go(&format!("{prompt}{path}\n"));
                words.push(on.said());
            }
            tab_in(on, "cat", path);
            words.push(on.said());
            assert!(no_tab(on), "{path} opened a tab");
            let said: Vec<&str> = words
                .iter()
                .map(|said| said.split_once(": ").map_or("", |(_, why)| why))
                .collect();
            assert!(said[0].contains("in full"), "{path}: {words:?}");
            assert!(said.iter().all(|why| *why == said[0]), "{words:?}");
        }

        on.far();
        // After the list was read, so that it doesn't show it.
        std::fs::create_dir_all(on.srv.join("$HOME/in")).unwrap();
        for prompt in [":cd ", "J"] {
            on.go(&format!("{prompt}./$HOME/in\n"));
            assert_eq!(on.title(), on.named("srv/$HOME/in"), "{}", on.said());
            on.go(&format!(":cd {}\n", on.srv.display()));
        }
        tab_in(on, &on.scene.noting(), "./$HOME/in");
        assert_eq!(ran_in(on, 1), on.srv.join("$HOME/in"));
        close_all(on);
    });
}

/// The folder in view may have a name that looks like a variable: a path typed on
/// from it is a path in it.
#[test]
fn a_path_from_the_folder_in_view_keeps_its_name() {
    with_column("or-odd", |on| {
        own_home(on);
        let odd = on.srv.join("$HOME");
        std::fs::create_dir_all(odd.join("in")).unwrap();
        on.far();
        on.go(":cd $HOME\n");
        assert_eq!(on.title(), on.named("srv/$HOME"), "{}", on.said());
        tab_in(on, &on.scene.noting(), &format!("{}/in", odd.display()));
        assert_eq!(ran_in(on, 1), odd.join("in"));
        on.app.set_pane_focus(false);
        on.go(&format!(":cd {}/in\n", odd.display()));
        assert_eq!(on.title(), on.named("srv/$HOME/in"), "{}", on.said());
        close_all(on);
    });
}

/// `host:/path` in `^a C` is on that host, as at `:cd`, from a list here and
/// from one on a host. It is never a folder of the machine in view.
#[test]
fn a_hosts_name_in_front_is_that_host_at_each_prompt() {
    with_column("or-host", |on| {
        own_home(on);
        let sub = on.srv.join("sub");
        let mut nth = 0;
        for far in [false, true] {
            for path in ["srv/sub", "~/srv/sub", &sub.display().to_string()] {
                back_here(on);
                if far {
                    on.far();
                }
                tab_in(on, &on.scene.noting(), &format!("or-host:{path}"));
                nth += 1;
                assert_eq!(ran_in(on, nth), sub, "{path}, far: {far}");
                assert_eq!(host_of(&mut on.app).as_deref(), Some("or-host"));
            }
        }
        for (path, says) in [("nowhere:/srv", "nowhere"), ("or-host:$HOME/x", "$HOME")] {
            tab_in(on, "cat", path);
            assert!(on.said().contains(says), "{path}: {}", on.said());
            assert_eq!(tabs(&mut on.app).tabs().len(), nth, "{path} opened one");
        }
        // The file under the cursor is another machine's.
        back_here(on);
        tab_in(on, "cat %", "or-host:srv");
        assert!(on.said().contains('%'), "{}", on.said());
        assert_eq!(tabs(&mut on.app).tabs().len(), nth);
        // A folder here that has the name comes first.
        let named = on.here.join("or-host:");
        std::fs::create_dir(&named).unwrap();
        tab_in(on, "cat", "or-host:");
        assert_eq!(tab_here(on, "or-host:"), named);
        close_all(on);
    });
}

/// The line that `Tab` makes of `line` at `^a c`, or of `^a C`'s folder.
fn tabbed_at(on: &mut Column, key: char, line: &str) -> String {
    on.app.set_pane_focus(false);
    on.app.state.flash = None;
    chord(on, key);
    if key == 'C' {
        answer(on, "cat");
    }
    on.app.set_prompt_text(line.to_string());
    on.press(crossterm::event::KeyCode::Tab);
    let line = asked(on).1;
    on.app.cancel_prompt();
    line
}

/// `Tab` completes the names of the folder in view, however the path to it is
/// written, and offers none of this machine's for a path or a command there.
#[test]
fn tab_completes_the_same_names_at_each_prompt() {
    with_column("or-tab", |on| {
        own_home(on);
        std::fs::write(on.srv.join("two words"), "").unwrap();
        std::fs::create_dir(on.srv.join("~bob")).unwrap();
        std::fs::create_dir(on.srv.join("$data")).unwrap();
        std::fs::create_dir(on.here.join("nearby")).unwrap();
        on.far();
        let srv = on.srv.display().to_string();
        let here = on.here.join("nearb").display().to_string();
        for (typed, then) in [
            ("su", "sub/".to_string()),
            ("./su", "./sub/".to_string()),
            ("~/srv/su", "~/srv/sub/".to_string()),
            (&format!("{srv}/su"), format!("{srv}/sub/")),
            (&format!("{srv}/$d"), format!("{srv}/$data/")),
            ("~b", "./~bob/".to_string()),
            ("a", "a.rs".to_string()),
            // It would be refused.
            ("~/srv/$d", "~/srv/$d".to_string()),
            (&here, here.clone()),
        ] {
            assert_eq!(tabbed(on, "J", typed), then, "J: {}", on.said());
            let line = tabbed(on, ":", &format!("cd {typed}"));
            assert_eq!(line, format!("cd {then}"), "{}", on.said());
            assert_eq!(tabbed_at(on, 'C', typed), then, "^a C: {}", on.said());
        }
        let knows = "Tab only knows the names in this folder, not or-tab";
        for (typed, then) in [
            ("cat a", "cat a.rs"),
            ("cat two", r"cat two\ words"),
            ("cat ./two", r"cat ./two\ words"),
            ("cd ~/srv/su", "cd ~/srv/sub/"),
            ("cat $d", r"cat \$data/"),
        ] {
            assert_eq!(tabbed_at(on, 'c', typed), then, "^a c: {}", on.said());
            let line = tabbed(on, ":", &format!("tab {typed}"));
            assert_eq!(line, format!("tab {then}"), "{}", on.said());
        }
        for typed in [here.clone(), format!("cat {here}"), "cat ~/ow".into()] {
            assert_eq!(tabbed_at(on, 'c', &typed), typed);
            assert_eq!(on.said(), knows, "^a c {typed}");
            let line = format!("tab {typed}");
            assert_eq!(tabbed(on, ":", &line), line);
            assert_eq!(on.said(), knows, "{line}");
        }
        for far in [true, false] {
            if !far {
                back_here(on);
            }
            let line = format!("tab @or-tab cat {here}");
            assert_eq!(tabbed(on, ":", &line), line, "far: {far}");
        }
        // The colon completes from a list here too.
        assert_eq!(tabbed_at(on, 'C', ":~/ow"), ":~/own/");
        assert!(no_tab(on));
    });
}

/// What `kind`'s prompt does with `typed`. Its effects aren't run: a new file's
/// is an editor.
fn dispatched(on: &mut Column, kind: PromptKind, typed: &str) -> Vec<Effect> {
    on.app.state.flash = None;
    let mut prompt = Prompt::simple(kind, "test: ");
    prompt.buffer = typed.to_string();
    on.app.dispatch_prompt(prompt)
}

/// What is in the folder here.
fn names_here(on: &Column) -> Vec<String> {
    let entries = std::fs::read_dir(&on.here).unwrap();
    let mut names: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The prompts that make something, in a list here, make nothing on this machine
/// for a path of a host's.
#[test]
fn what_is_typed_for_a_host_isnt_made_here() {
    with_column("or-make", |on| {
        for typed in ["or-make:x", "or-make:/srv/x", "or-make:srv/x", "or-make:"] {
            for (what, kind) in [
                ("K", PromptKind::MakeDir),
                ("N", PromptKind::NewFile),
                ("c", PromptKind::CopyTo),
                ("m", PromptKind::MoveTo),
            ] {
                let effects = dispatched(on, kind, typed);
                assert!(effects.is_empty(), "{what} {typed}: {effects:?}");
                assert!(
                    on.said()
                        .contains("on or-make: spyc only looks at files there"),
                    "{what} {typed}: {}",
                    on.said()
                );
                assert_eq!(names_here(on), ["near.txt"], "{what} {typed}");
            }
        }
        // `./` says that it is a name, and what is no host's needs none.
        dispatched(on, PromptKind::MakeDir, "./or-make:x");
        dispatched(on, PromptKind::MakeDir, "a:b");
        assert_eq!(names_here(on), ["a:b", "near.txt", "or-make:x"]);
        let hosts = crate::remote::ssh::hosts();
        assert!(hosts.connected("or-make").is_none(), "it was connected");
    });
}

/// The colon is this machine at the other prompts that take a path too, and
/// `Tab` completes after it.
#[test]
fn a_colon_is_this_machine_where_something_is_made() {
    use crate::app::file_ops::FileOp;
    with_column("or-made", |on| {
        let home = own_home(on);
        dispatched(on, PromptKind::MakeDir, ":~/own/made");
        assert!(home.join("own/made").is_dir(), "{}", on.said());
        dispatched(on, PromptKind::NewFile, ":~/own/new.txt");
        assert!(home.join("own/new.txt").is_file(), "{}", on.said());
        for (kind, typed, dest) in [
            (PromptKind::CopyTo, ":~/own", home.join("own")),
            (PromptKind::MoveTo, ":", home.clone()),
            (
                PromptKind::CopyTo,
                ":~/own/%.bak",
                home.join("own/near.txt.bak"),
            ),
        ] {
            let effects = dispatched(on, kind, typed);
            let [Effect::FileOp(FileOp::Copy { dest: to, .. } | FileOp::Move { dest: to, .. })] =
                &effects[..]
            else {
                panic!("{typed}: {effects:?} {}", on.said());
            };
            assert_eq!(*to, dest, "{typed}");
        }
        assert_eq!(names_here(on), ["near.txt"]);
        for far in [false, true] {
            if far {
                on.far();
            }
            for (action, typed, then) in [
                (Action::MakeDirPrompt, ":~/ow", ":~/own/"),
                (Action::CopyPrompt, ":~/ow", ":~/own/"),
                (
                    Action::Project(crate::keymap::ProjectAction::Open),
                    ":~/ow",
                    ":~/own/",
                ),
            ] {
                if far && !matches!(action, Action::Project(_)) {
                    continue;
                }
                let effects = on.app.apply(&action).unwrap();
                on.run(effects);
                on.app.set_prompt_text(typed.to_string());
                on.press(crossterm::event::KeyCode::Tab);
                assert_eq!(asked(on).1, then, "{action:?}, far: {far}");
                on.app.cancel_prompt();
            }
            for line in ["project", "startdir"] {
                let typed = format!("{line} :~/ow");
                assert_eq!(tabbed(on, ":", &typed), format!("{line} :~/own/"));
            }
            on.go(":startdir :~/own\n");
            assert_eq!(on.app.state.active_project().start_dir, home.join("own"));
            on.go(":project :~/own\n");
            let project = on.app.state.active_project();
            assert_eq!(project.home, Some(home.join("own")), "{}", on.said());
            on.app.state.active_project_mut().home = None;
        }
    });
}

/// Two columns on two hosts, by the name each goes by: a path typed in either is
/// its own host's, and `Tab` completes from its own list.
#[test]
fn two_columns_on_two_hosts_have_a_rule_each() {
    use crate::app::state::Side;
    with_column("or-left", |on| {
        let home = own_home(on);
        let hosts = crate::remote::ssh::hosts();
        let _master = std::mem::DropGuard::new((), |()| {
            crate::remote::ssh::hosts().end("or-right");
        });
        hosts.note_way("or-right", on.scene.way(None, &[]));
        let alias = on.scene.ssh.client().host.to_string();
        (on.app.state.active_project_mut().config.remote.hosts).insert("or-right".into(), alias);
        std::fs::create_dir(on.srv.join("sub/inner")).unwrap();
        on.far();
        super::marks::two_columns(on);
        on.go(":cd or-right:srv/sub\n");
        let mut nth = 0;
        for (side, host, other, folder, start, name) in [
            (Side::Left, "or-left", "or-right", "srv", "su", "sub/"),
            (
                Side::Right,
                "or-right",
                "or-left",
                "srv/sub",
                "inner/",
                "inner/",
            ),
        ] {
            on.app.set_pane_focus(false);
            on.app.vsplit_focus(side);
            let dir = on.srv.parent().unwrap().join(folder);
            let title = format!("{host}:{}", dir.display());
            assert_eq!(on.title(), title, "{}", on.said());
            assert_eq!(
                tabbed(on, ":", &format!("cd {start}")),
                format!("cd {name}")
            );
            assert_eq!(tabbed_at(on, 'C', start), name);
            assert_eq!(
                tabbed_at(on, 'c', &format!("cat {start}")),
                format!("cat {name}")
            );
            let into = dir.join(name.trim_end_matches('/'));
            for (typed, on_host, runs) in [
                (name.to_string(), host, &into),
                ("~/srv".to_string(), host, &on.srv.clone()),
                (format!("{other}:srv"), other, &on.srv.clone()),
                (format!("{host}:srv"), host, &on.srv.clone()),
            ] {
                tab_in(on, &on.scene.noting(), &typed);
                nth += 1;
                assert_eq!(ran_in(on, nth), *runs, "{host}: {typed}");
                assert_eq!(host_of(&mut on.app).as_deref(), Some(on_host), "{typed}");
            }
            // From the pane it is the column last worked in.
            chord(on, 'c');
            assert!(asked(on).0.contains(&format!("{host}:")), "{:?}", asked(on));
            on.app.cancel_prompt();
            tab_in(on, "cat", ":~/own");
            assert_eq!(tab_here(on, ":~/own"), home.join("own"), "from {host}");
            on.app.set_pane_focus(false);
            assert_eq!(on.title(), title, "the column moved");
        }
        close_all(on);
    });
}

/// A name that the list shows is that name at each prompt, though it begins with
/// a host's; and a host's name alone is the home there.
#[test]
fn a_listed_name_comes_before_a_host() {
    with_column("or-listed", |on| {
        std::fs::write(on.here.join("or-listed:x"), "").unwrap();
        std::fs::write(on.here.join("other"), "").unwrap();
        back_here(on);
        on.go("Jor-listed:x\n");
        assert_eq!(on.app.state.cur().listing.dir, on.here, "{}", on.said());
        assert_eq!(on.under(), "or-listed:x", "{}", on.said());
        let hosts = crate::remote::ssh::hosts();
        assert!(hosts.connected("or-listed").is_none(), "it was connected");

        on.far();
        back_here(on);
        on.go("Jor-listed:\n");
        let home = on.named("");
        assert_eq!(on.title(), home.trim_end_matches('/'), "{}", on.said());
    });
}

/// The names that count are those of the folder a prompt was opened in, not of
/// the one the list has gone to since.
#[test]
fn a_list_that_moved_lends_no_name_to_a_prompt() {
    with_column("or-went", |on| {
        let away = on.here.join("away");
        std::fs::create_dir(&away).unwrap();
        std::fs::write(away.join("or-went:x"), "").unwrap();
        let effects = on.app.apply(&Action::MakeDirPrompt).unwrap();
        on.run(effects);
        on.keys("or-went:");
        on.app.state.chdir(&away).unwrap();
        on.go("x\n");
        assert!(on.said().contains("only looks at files"), "{}", on.said());
        assert_eq!(names_here(on), ["away", "near.txt"]);
    });
}

/// `Tab` on a colon alone, in a list here, makes no line that means another
/// thing.
#[test]
fn tab_on_a_colon_alone_is_the_home_here() {
    with_column("or-alone", |on| {
        std::fs::create_dir(on.here.join("src")).unwrap();
        assert_eq!(tabbed(on, ":", "cd :"), "cd :~/");
        assert_eq!(tabbed(on, "J", ":"), ":~/");
        // From a list on a host `:src` is the one in the last folder here.
        std::fs::remove_file(on.here.join("near.txt")).unwrap();
        on.far();
        assert_eq!(tabbed(on, "J", ":"), ":src/");
        // The host that isn't asked is the one named.
        let line = "cd elsewhere:/sr";
        assert_eq!(tabbed(on, ":", line), line);
        assert!(
            on.said().contains("in this folder, not elsewhere"),
            "{}",
            on.said()
        );
    });
}

/// `Space n` takes no name of the host's list for a folder here, as `:project`
/// takes none.
#[test]
fn a_projects_folder_isnt_named_by_a_list_on_a_host() {
    with_column("or-project", |on| {
        std::fs::create_dir(on.here.join("sub")).unwrap();
        on.far();
        let open = on.app.state.open_projects().count();
        for line in [":project sub", " n"] {
            on.keys(line);
            // `Space n` offers the last folder here.
            if line == " n" {
                on.app.set_prompt_text("sub".to_string());
            }
            on.go("\n");
            let refused = "can't have a project's home on or-project";
            assert!(on.said().contains(refused), "{line}: {}", on.said());
            assert_eq!(on.app.state.open_projects().count(), open, "{line}");
        }
    });
}

/// A host that was forgotten while a list still shows it is one yet: a path
/// typed for it in the list beside that makes nothing here.
#[test]
fn a_forgotten_host_that_a_list_shows_is_still_no_folder_here() {
    with_column("or-gone", |on| {
        on.far();
        super::marks::two_columns(on);
        assert_eq!(on.app.state.cur().listing.dir, on.here, "premise");
        let hosts = &mut on.app.state.active_project_mut().config.remote.hosts;
        assert!(hosts.remove("or-gone").is_some(), "premise");
        for (what, kind) in [
            ("+", PromptKind::MakeDir),
            ("O", PromptKind::NewFile),
            ("c", PromptKind::CopyTo),
            ("M", PromptKind::MoveTo),
        ] {
            let effects = dispatched(on, kind, "or-gone:x");
            assert_eq!(names_here(on), ["near.txt"], "{what}");
            assert!(effects.is_empty(), "{what}: {effects:?}");
            let refused = "on or-gone: spyc only looks at files there";
            assert!(on.said().contains(refused), "{what}: {}", on.said());
        }
    });
}

/// `:near` starts from the last folder here that the column was in as the prompt
/// was opened, not from one it has gone to since.
#[test]
fn a_list_that_moved_lends_no_folder_to_a_prompt() {
    with_column("or-last", |on| {
        let (near, away) = (on.here.join("near"), on.here.join("away"));
        std::fs::create_dir(&near).unwrap();
        std::fs::create_dir_all(away.join("near")).unwrap();
        for typed in [":cd :near", "J:near"] {
            back_here(on);
            on.far();
            on.keys(typed);
            on.app.state.chdir(&away).unwrap();
            on.go("\n");
            let at = &on.app.state.cur().listing.dir;
            assert_eq!(*at, near, "{typed}: {}", on.said());
        }
        back_here(on);
        on.far();
        on.keys(":startdir :near");
        on.app.state.chdir(&away).unwrap();
        on.go("\n");
        let start = &on.app.state.active_project().start_dir;
        assert_eq!(*start, near, "{}", on.said());

        back_here(on);
        on.far();
        chord(on, 'C');
        answer(on, "cat");
        on.app.state.chdir(&away).unwrap();
        answer(on, ":near");
        assert_eq!(tab_here(on, ":near"), near);
        close_all(on);
    });
}
