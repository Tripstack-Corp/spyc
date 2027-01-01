//! A host's name moved to another machine while connected (#2861): a new tab,
//! a mark and a listing each reach the machine the name has come to stand for, and
//! the tab open on the first runs on, spyc saying where.

use super::column::with_column;
use super::marks::by_hand;
use super::stall::turn;
use super::*;

/// The way to `next` by another alias than the one every test host has: its
/// own `ssh_config`, the alias in place of the `Host` line's.
pub(super) fn by_another_alias(next: &Scene, alias: &str) -> Way {
    let mut way = next.way(None, &[]);
    let config = PathBuf::from(&way.ssh.args[1]);
    let text = std::fs::read_to_string(&config).unwrap();
    let host = next.ssh.client().host;
    let text = text.replacen(&format!("Host {host}\n"), &format!("Host {alias}\n"), 1);
    assert!(
        text.starts_with(&format!("Host {alias}\n")),
        "premise: {text}"
    );
    let copy = next.dir.path().join("another_alias_config");
    std::fs::write(&copy, text).unwrap();
    way.ssh.args[1] = copy.into();
    way.alias = alias.into();
    way
}

/// How many commands `next` has run. Both machines are this one, so a path
/// says nothing of which ran a command: `next` counts each in its
/// `~/start-up`.
fn ran_on(next: &Scene) -> usize {
    let counted = std::fs::read_to_string(next.dir.path().join("ran")).unwrap_or_default();
    counted.lines().count()
}

#[test]
fn a_name_moved_to_another_machine_while_connected_reaches_the_new_one() {
    let Some(next) = Scene::with_a_start_up_file("mh-next") else {
        return;
    };
    let counts = format!("echo ran >> '{}'\n", next.dir.path().join("ran").display());
    std::fs::write(next.ssh.remote_dir().join("start-up"), counts).unwrap();
    with_column("mh-name", |on| {
        let name = on.scene.name;
        let there = next.ssh.remote_dir().join("srv");
        std::fs::create_dir_all(&there).unwrap();
        std::fs::write(there.join("only-next.txt"), "next\n").unwrap();
        let there = there.canonicalize().unwrap();
        on.far();
        let first = on.scene.tab(&mut on.app);
        // The keys that follow are the file list's, not the tab's.
        on.app.set_pane_focus(false);
        let old = on.scene.ssh.client().host.to_string();

        // The name moves, as a reload of `[remote.hosts]` has it.
        let way = by_another_alias(&next, "spyc-test-second");
        let projects = &mut on.app.state.active_project_mut().config.remote.hosts;
        projects.insert(name.into(), way.alias.clone());
        on.app.note_moved_hosts([name.to_string()]);
        let said = on.said();
        crate::remote::ssh::hosts().note_way(name, way);

        // A listing, by a path from the home there, from a folder here: one
        // typed in a column on the host would be from the folder in view.
        on.go(&format!(":cd :{}\n", on.here.display()));
        let before = ran_on(&next);
        on.go(&format!(":cd {name}:~/srv\n"));
        let connected = crate::remote::ssh::hosts().connected(name);
        let connected = connected.map(|(link, ready)| (link.alias, link.control, ready.home));
        assert_eq!(
            on.title(),
            format!("{name}:{}", there.display()),
            "{}; the move said {said:?}; connected {connected:?}; ran {before} then {}",
            on.said(),
            ran_on(&next)
        );
        assert!(
            ran_on(&next) > before,
            "the listing didn't reach the second"
        );

        // A mark, on a folder not listed yet.
        on.go(&format!(":cd :{}\n", on.here.display()));
        let marked = there.join("kept");
        std::fs::create_dir(&marked).unwrap();
        std::fs::write(marked.join("in-kept.txt"), "kept\n").unwrap();
        by_hand(
            on,
            &[(
                'n',
                &format!("/dev/null/spyc-remote/{name}{}", marked.display()),
            )],
        );
        let before = ran_on(&next);
        on.go("'n");
        assert_eq!(
            on.title(),
            format!("{name}:{}", marked.display()),
            "{}",
            on.said()
        );
        assert!(on.rows().contains(&"in-kept.txt".into()), "{:?}", on.rows());
        assert!(ran_on(&next) > before, "the mark didn't reach the second");

        let effects = on
            .app
            .dispatch_command(&format!("tab @{name} {}", next.noting()));
        assert!(effects.is_empty(), "{effects:?}");
        land(&mut on.app);
        next.start(1);

        assert!(alive(first), "the tab on the first machine was ended");
        assert_eq!(on.scene.starts().len(), 1, "{:?}", on.scene.starts());
        assert!(said.contains(&old) && said.contains("1 tab"), "{said}");
        next.close(&mut on.app);
        on.scene.close(&mut on.app);
    });
}

/// The scene's name comes to stand for an address where nothing answers, as
/// `:remote add` has it: what reaches its first machine from here on went by
/// the way its tab came.
pub(super) fn moves_to_nowhere(scene: &Scene, app: &mut App) {
    let way = Way {
        alias: "spyc-test-nowhere".into(),
        ..scene.way(None, &["-o", "HostName=127.0.0.1", "-o", "Port=1"])
    };
    let named = &mut app.state.active_project_mut().config.remote.hosts;
    named.insert(scene.name.into(), way.alias.clone());
    app.note_moved_hosts([scene.name.to_string()]);
    crate::remote::ssh::hosts().note_way(scene.name, way);
}

/// A tab on the machine its host's name stood for is that machine's still: once
/// its link drops it is taken back from there, and its close ends its program.
#[test]
fn a_tab_left_on_the_first_machine_is_taken_back_from_there() {
    let Some(scene) = Scene::new("mh-back") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        moves_to_nowhere(scene, &mut app);
        crate::remote::ssh::hosts().end(scene.name);
        eventually("the tab to see its link gone", || {
            turn(&mut app);
            tabs(&mut app).active().starting()
        });
        eventually("the tab to be taken back", || {
            turn(&mut app);
            tabs(&mut app).active().jarred()
        });
        assert_eq!(scene.start(1), pid);
        type_into(&mut app, b"typed there\r");
        shows(&mut app, "typed there");
        scene.close(&mut app);
    });
}

/// The same tab closed while its link is down: its program is ended there, not
/// left running where nothing here names it.
#[test]
fn a_tab_left_on_the_first_machine_is_ended_there_once_its_link_dropped() {
    let Some(scene) = Scene::new("mh-end") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        moves_to_nowhere(scene, &mut app);
        crate::remote::ssh::hosts().end(scene.name);
        eventually("the tab to see its link gone", || {
            app.drain_pane_output();
            !tabs(&mut app).active().jarred() || tabs(&mut app).active().is_closed()
        });
        app.close_active_tab_now();
        let unseen = app.closes().wait();
        assert!(!alive(pid), "its program was left there: {unseen:?}");
        assert_eq!(unseen, [], "it was said to run on");
    });
}

/// An image pasted at an agent left there goes to the agent's own machine.
#[test]
fn an_image_pasted_into_a_tab_left_on_the_first_machine_goes_there() {
    let Some(scene) = Scene::new("mh-image") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.tab(&mut app);
        moves_to_nowhere(scene, &mut app);
        let far = tabs(&mut app)
            .active_info()
            .far
            .clone()
            .expect("a remote tab");
        let number = far.image_begins().expect("none is on its way");
        assert!(far.image_goes(number, 5));
        let path = far.put_image(number, b"image").expect("it goes there");
        assert_eq!(std::fs::read(&path).expect("the image there"), b"image");
        assert!(far.image_is_there(&path));
        scene.close(&mut app);
        eventually("the image to go with its tab", || {
            !Path::new(&path).exists()
        });
    });
}

/// The same by a reload of the configuration: what it says of the files leaves
/// the user told where the tab runs, which may be a tab of a project out of
/// view.
#[test]
fn a_reload_that_moves_a_host_still_says_where_its_tab_runs() {
    for (name, out_of_view) in [("mh-told", false), ("mh-told-out", true)] {
        let Some(scene) = Scene::new(name) else {
            return;
        };
        scene.run(|scene| {
            let home = scene.dir.path().join("rc");
            let other = scene.dir.path().join("other");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::create_dir_all(home.join("config")).unwrap();
            let names = |alias: &str| {
                let text = format!("[remote.hosts]\n{} = \"{alias}\"\n", scene.name);
                std::fs::write(home.join(".spycrc.toml"), text).unwrap();
            };
            let first = scene.ssh.client().host.to_string();
            names(&first);
            let mut app = scene.app();
            scene.tab(&mut app);
            app.set_pane_focus(false);
            let tabs_project = app.state.active;
            let next = "spyc-test-nowhere".to_string();
            let said = crate::state::with_config_root(&home.join("config"), || {
                crate::config::with_home_root(&home, || {
                    if out_of_view {
                        super::super::projects_open::open(&mut app, &other);
                        assert_ne!(app.state.active, tabs_project, "premise");
                    }
                    names(&next);
                    app.reload_config();
                    app.flash_text().unwrap_or_default().to_owned()
                })
            });
            let way = Way {
                alias: next,
                ..scene.way(None, &["-o", "HostName=127.0.0.1", "-o", "Port=1"])
            };
            crate::remote::ssh::hosts().note_way(scene.name, way);
            app.switch_project(tabs_project);
            scene.close(&mut app);
            assert!(said.contains("reloaded"), "{said}");
            assert!(said.contains(&first) && said.contains("1 tab"), "{said}");
        });
    }
}

/// The name moves twice, a tab opened at each address: the second time, the
/// tab on the first machine isn't counted among those on the second.
#[test]
fn a_name_moved_twice_counts_the_tabs_on_the_machine_it_left() {
    let Some(scene) = Scene::new("mh-twice") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.tab(&mut app);
        let second = by_another_alias(scene, "spyc-test-second");
        let named = &mut app.state.active_project_mut().config.remote.hosts;
        named.insert(scene.name.into(), second.alias.clone());
        app.note_moved_hosts([scene.name.to_string()]);
        crate::remote::ssh::hosts().note_way(scene.name, second);
        app.dispatch_command(&format!("tab @{} {}", scene.name, scene.noting()));
        land(&mut app);
        assert!(tabs(&mut app).active().jarred(), "{}", shown(&mut app));
        scene.start(2);

        moves_to_nowhere(scene, &mut app);
        let said = app.flash_text().unwrap_or_default().to_owned();
        lands_jarred(&mut app);
        app.close_active_tab_now();
        scene.close(&mut app);
        assert!(
            said.contains("1 tab open there still runs on spyc-test-second"),
            "{said}"
        );
    });
}

/// `:remote disconnect` disconnects the name's every connection, the one its
/// tabs were left on too, and a connect of the name has them back.
#[test]
fn a_disconnect_and_a_connect_are_of_the_first_machine_too() {
    let Some(scene) = Scene::new("mh-cut") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        moves_to_nowhere(scene, &mut app);
        let hosts = crate::remote::ssh::hosts();
        hosts.cut_off(scene.name);
        assert!(hosts.end_cut_off(scene.name));
        let mut patience = crate::patience::Patience::new("the tab to say it was disconnected");
        while !shown(&mut app).contains("You disconnected") {
            turn(&mut app);
            patience.tick(|| shown(&mut app));
            std::thread::sleep(Duration::from_millis(20));
        }
        hosts.ask_for(scene.name);
        eventually("the tab to be taken back", || {
            turn(&mut app);
            tabs(&mut app).active().jarred()
        });
        assert_eq!(scene.start(1), pid);
        scene.close(&mut app);
    });
}
