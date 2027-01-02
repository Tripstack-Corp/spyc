//! A tab whose program ran, on a host that has no record of it or no longer
//! holds it: nothing starts unasked, and the program is never forgotten.

use rustix::process::{Pid, Signal, kill_process};

use super::*;

/// The far side's records of the starts sent to it.
fn records(scene: &Scene) -> PathBuf {
    scene.ssh.remote_dir().join(".local/state/spyc/jar-starts")
}

/// The pid of the one jar the far side has a record of.
fn jar_of(scene: &Scene) -> i32 {
    let said: Vec<String> = std::fs::read_dir(records(scene))
        .expect("the far side's records")
        .filter_map(|e| std::fs::read_to_string(e.ok()?.path().join("said")).ok())
        .collect();
    let [said] = said.as_slice() else {
        panic!("not one start: {said:?}");
    };
    let pid = said.split_whitespace().nth(1).and_then(|p| p.parse().ok());
    pid.unwrap_or_else(|| panic!("no pid in {said:?}"))
}

fn kill(pid: i32) {
    let pid = Pid::from_raw(pid).expect("a pid");
    let _ = kill_process(pid, Signal::KILL);
}

/// The programs noted end with the test, whatever it found.
struct EndsAll<'a>(&'a Scene);

impl Drop for EndsAll<'_> {
    fn drop(&mut self) {
        for (pid, _, _) in self.0.starts() {
            if alive(pid) {
                kill(pid);
            }
        }
    }
}

/// Spyc goes as a crash does, its tab's program running on.
fn crashes(scene: &Scene, mut app: App) {
    crate::remote::ssh::hosts().end(scene.name);
    tabs(&mut app).active().host.sever_jar();
    std::mem::forget(app);
}

/// Another machine answers by the host's name from here on.
fn answers_by_its_name(scene: &Scene, other: &SshHost) {
    let client = other.client();
    crate::remote::ssh::hosts().note_way(
        scene.name,
        Way {
            ssh: Ssh {
                program: client.program,
                args: client.args,
                env: client.env,
                control_dir: scene.dir.path().join("ctl"),
                alive: Alive::default(),
                compression: true,
                waits: crate::remote::Waits::default(),
            },
            alias: client.host.to_string(),
            sources: Arc::new(this_build),
        },
    );
    crate::remote::ssh::hosts().end(scene.name);
}

/// A scene whose jars never look whether their files are still there. A jar does so
/// each minute, and makes them again: past that, "another" machine has the first's.
fn whose_jars_dont_look(name: &'static str) -> Option<Scene> {
    let never = "3600000";
    let far_env = &[
        ("SPYC_JAR_SOCKET_FIRST_CHECK_MS", never),
        ("SPYC_JAR_SOCKET_CHECK_MS", never),
    ];
    let setup = Setup {
        far_env,
        ..Setup::default()
    };
    Scene::set_up(name, &setup)
}

/// What only the machine the tab ran on has goes from where another would
/// look: the jar's socket and its lock. For [`whose_jars_dont_look`].
fn only_there(socket: &str) {
    for file in [socket.to_string(), format!("{socket}.lock")] {
        std::fs::rename(&file, format!("{file}.there")).expect("the jar's file");
    }
}

fn back_again(socket: &str) {
    for file in [socket.to_string(), format!("{socket}.lock")] {
        std::fs::rename(format!("{file}.there"), &file).expect("the jar's file, back");
    }
}

/// Wait for the tab's start to come to an end, whatever it is.
fn settles(app: &mut App) {
    eventually("the tab's start to settle", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
}

/// The tab has settled on nothing running here and one program there, which a
/// save still names, and says `why`.
fn left_alone(scene: &Scene, app: &mut App, why: &str) {
    settles(app);
    // What a stand-in says goes through its screen's own thread.
    eventually(&format!("the tab to say {why:?}"), || {
        shown(app).contains(why)
    });
    let said = shown(app);
    assert_eq!(scene.starts().len(), 1, "a second program: {said}");
    assert!(said.contains("^a R"), "no way on: {said}");
    let (_, tab) = saved(app);
    let remote = tab.remote.expect("a remote tab");
    assert!(!remote.socket.is_empty(), "the save forgot its program");
    assert_ne!(tab.program_state, SavedProgramState::Ended, "{said}");
}

/// Go round the loop until the tab, its link or its jar gone, says `why`.
fn comes_to(app: &mut App, why: &str) {
    let mut patience = crate::patience::Patience::new(format!("the tab to say {why:?}"));
    while !shown(app).contains(why) {
        patience.tick(|| {
            let starting = tabs(app).active().starting();
            format!("starting: {starting}; it shows {:?}", shown(app))
        });
        super::stall::turn(app);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `^a R` as pressed: the question it asks.
fn asked(app: &mut App) -> String {
    tabs(app).active_mut().try_harvest_exit_status();
    app.restart_active_tab();
    match &app.state.mode {
        Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane) => p.prefix.clone(),
        _ => panic!("nothing asked: {}", shown(app)),
    }
}

/// `^a R` asks, naming the risk with `why`: no leaves all as it is, and yes
/// starts another.
fn starts_another_only_when_asked(scene: &Scene, app: &mut App, why: &str) {
    let question = asked(app);
    assert!(question.contains(why), "{question}");
    assert!(question.contains("Start another copy"), "{question}");
    app.handle_key(key('n')).expect("answer n");
    assert!(!tabs(app).active().starting());
    left_alone(scene, app, "^a R");
    asked(app);
    app.handle_key(key('y')).expect("answer y");
    lands_jarred(app);
    scene.start(2);
    app.close_active_tab_now();
    app.see_closes_out("test");
}

/// The name reaches another machine, which has no record of the start: what
/// ran on the first is neither started again nor forgotten, and is taken back
/// once the name reaches the first again.
#[test]
fn a_restore_on_another_machine_of_that_name_starts_nothing() {
    let Some(scene) = whose_jars_dont_look("rt-another") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, tab) = saved(&mut app);
        crashes(scene, app);
        let socket = tab.remote.expect("a remote tab").socket;
        only_there(&socket);
        let other = SshHost::start().expect("another host");
        let mut app = scene.app();
        answers_by_its_name(scene, &other);
        app.restore_session(&manifest);
        left_alone(scene, &mut app, "has no record of this tab's program");
        let (manifest, _) = saved(&mut app);
        drop(app);

        back_again(&socket);
        let mut app = scene.app();
        crate::remote::ssh::hosts().end(scene.name);
        app.restore_session(&manifest);
        lands_jarred(&mut app);
        assert_eq!(scene.start(1), first, "not taken back");
        // And once more on the other, where the user says yes.
        let (manifest, _) = saved(&mut app);
        crashes(scene, app);
        only_there(&socket);
        let mut app = scene.app();
        answers_by_its_name(scene, &other);
        app.restore_session(&manifest);
        left_alone(scene, &mut app, "has no record");
        // Its program would note another home, so it is counted, not read.
        asked(&mut app);
        app.handle_key(key('y')).expect("answer y");
        lands_jarred(&mut app);
        eventually("the second copy", || scene.starts().len() == 2);
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(alive(first));
    });
}

/// The link drops and the name reaches another machine as the tab is taken
/// back: it stops there, naming the first copy, and nothing starts until the
/// user has said yes to the risk.
#[test]
fn a_take_back_on_another_machine_of_that_name_starts_nothing() {
    let Some(scene) = whose_jars_dont_look("rt-another-r") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let socket = saved(&mut app).1.remote.expect("a remote tab").socket;
        let other = SshHost::start().expect("another host");
        answers_by_its_name(scene, &other);
        only_there(&socket);
        comes_to(&mut app, "has no record of this tab's program");
        left_alone(scene, &mut app, "has no record of this tab's program");
        assert!(alive(first));
        assert!(asked(&mut app).contains("Start another copy"));
        app.handle_key(key('n')).expect("answer n");
        // Closed, what it may have left is said.
        app.close_active_tab_now();
        app.see_closes_out("test");
        app.flush_events();
        let events: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
        let events = events.join("\n");
        assert!(events.contains("no record of it"), "{events}");
    });
}

/// Have the one start's record say that it ran on another boot, of `machine`,
/// or of this one, which a stand-in for macOS's `ioreg` names where the test's
/// machine has no name of its own.
fn elsewhere(scene: &Scene, machine: Option<&str>) {
    let mut found = std::fs::read_dir(records(scene)).expect("the records");
    let record = found.next().expect("one").expect("read").path();
    assert!(found.next().is_none(), "premise: one start");
    let put = |file: &str, said: &str| {
        crate::fork_lock::write_file(record.join(file), format!("{said}\n")).expect("the record");
    };
    put("boot", "00000000-another-boot pid:[1]");
    if let Some(machine) = machine {
        put("machine", machine);
    }
}

/// Two machines behind one name that share a home: the other has the start's
/// record, its pids being the first's, and says nothing of what they are.
#[test]
fn a_restore_on_a_machine_sharing_the_home_starts_nothing() {
    let Some(scene) = whose_jars_dont_look("rt-nodes") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        scene.tab(&mut app);
        let (manifest, tab) = saved(&mut app);
        crashes(scene, app);
        only_there(&tab.remote.expect("a remote tab").socket);
        elsewhere(scene, Some("another machine"));

        let mut app = scene.app();
        app.restore_session(&manifest);
        left_alone(
            scene,
            &mut app,
            "isn't the machine this tab's program ran on",
        );
        starts_another_only_when_asked(scene, &mut app, "isn't the machine");
    });
}

/// The host restarted, its files kept: every program it had has gone with that
/// boot, so its command is left ended as after any crash, and `^a R` runs it.
#[test]
fn a_restarted_hosts_command_is_left_ended() {
    let Some(scene) = whose_jars_dont_look("rt-reboot") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        scene.ssh.put_far("ioreg", "IOPlatformUUID = this machine");
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, tab) = saved(&mut app);
        crashes(scene, app);
        kill(jar_of(scene));
        eventually("the program to end with its jar", || !alive(first));
        only_there(&tab.remote.expect("a remote tab").socket);
        elsewhere(scene, None);
        let mut app = scene.app();
        app.restore_session(&manifest);
        let says = "has ended. Its output and exit";
        super::ended_away::lands(&mut app);
        super::ended_away::left_ended(scene, &mut app, "(exit unknown)", says);
        app.restart_tab_now(0);
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// The same machine with its record gone, a wiped state directory's: that the
/// start was heard is enough to know the program ran.
#[test]
fn a_host_that_lost_its_record_starts_nothing() {
    let Some(scene) = whose_jars_dont_look("rt-wiped") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        scene.tab(&mut app);
        let (mut manifest, tab) = saved(&mut app);
        crashes(scene, app);
        only_there(&tab.remote.expect("a remote tab").socket);
        std::fs::remove_dir_all(records(scene)).expect("the far side's records");
        // Its running state alone says it ran, with no answer ever heard.
        let remote = manifest.projects[0].tabs[0].remote.as_mut();
        remote.expect("a remote tab").instance = String::new();
        let mut app = scene.app();
        app.restore_session(&manifest);
        left_alone(scene, &mut app, "has no record of this tab's program");
        starts_another_only_when_asked(scene, &mut app, "no record");
    });
}

/// The host has the jar after all by the time the user says yes to another
/// copy: that was no word to end the first, which is taken back.
#[test]
fn a_yes_to_another_copy_takes_back_one_found_running() {
    let Some(scene) = whose_jars_dont_look("rt-found") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, tab) = saved(&mut app);
        crashes(scene, app);
        let socket = tab.remote.expect("a remote tab").socket;
        only_there(&socket);
        let aside = scene.dir.path().join("records-aside");
        std::fs::rename(records(scene), &aside).expect("the far side's records");
        let mut app = scene.app();
        app.restore_session(&manifest);
        left_alone(scene, &mut app, "has no record of this tab's program");
        std::fs::remove_dir_all(records(scene)).expect("what the question left");
        std::fs::rename(&aside, records(scene)).expect("the records, back");
        back_again(&socket);
        assert!(asked(&mut app).contains("Start another copy"));
        app.handle_key(key('y')).expect("answer y");
        lands_jarred(&mut app);
        assert_eq!(scene.start(1), first, "not taken back");
        assert!(alive(first), "ended on a yes to another copy");
        scene.close(&mut app);
    });
}

/// A start sent and never answered, its host asked again by a name that now
/// reaches another machine, or another boot: no record there says nothing of
/// the first.
#[test]
fn an_unanswered_start_isnt_sent_again_to_another_machine() {
    let Some(scene) = whose_jars_dont_look("rt-unheard-b") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        scene.tab(&mut app);
        let (mut manifest, tab) = saved(&mut app);
        crashes(scene, app);
        let socket = tab.remote.expect("a remote tab").socket;
        only_there(&socket);
        std::fs::remove_dir_all(records(scene)).expect("the far side's records");
        std::fs::remove_dir_all(scene.dir.path().join("remote-tabs")).expect("the mark");
        // As a save made before any answer has it, its name another boot's.
        let (dir, name) = socket.rsplit_once('/').expect("a path");
        let boot = if name.starts_with("000000") {
            "111111"
        } else {
            "000000"
        };
        let tab = &mut manifest.projects[0].tabs[0];
        tab.program_state = SavedProgramState::Starting;
        let remote = tab.remote.as_mut().expect("a remote tab");
        remote.instance = String::new();
        remote.socket = format!("{dir}/{boot}{}", &name[6..]);
        let mut app = scene.app();
        app.restore_session(&manifest);
        left_alone(scene, &mut app, "has no record of this tab's program");
    });
}

/// A program whose end the tab saw is in no doubt, whatever its host has kept:
/// `^a R` starts it again unasked.
#[test]
fn a_program_seen_to_end_restarts_unasked() {
    let Some(scene) = Scene::new("rt-seen-end") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        type_into(&mut app, b"\x04");
        eventually("the program to end", || {
            app.drain_pane_output();
            tabs(&mut app).active_mut().try_harvest_exit_status();
            !alive(first) && tabs(&mut app).active().exit_status().is_some()
        });
        std::fs::remove_dir_all(records(scene)).expect("the far side's records");
        assert!(!restart(&mut app), "asked about a program it saw end");
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// A program that notes itself as `noting` does and takes no hangup.
fn stubborn(scene: &Scene) -> String {
    format!(
        "trap \"\" HUP; echo \"$$ $HOME $PWD\" >> {}; exec tail -f /dev/null",
        scene.noted().display()
    )
}

/// The far jar killed while its program lives on: `^a R` says that it runs
/// there and starts another only when told to, and so does `spyc -r`.
#[test]
fn a_killed_jars_program_that_lives_isnt_doubled() {
    let Some(scene) = Scene::new("rt-jarless") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        app.dispatch_command(&format!("tab @rt-jarless {}", stubborn(scene)));
        lands_jarred(&mut app);
        let first = scene.start(1);
        let (manifest, _) = saved(&mut app);
        kill(jar_of(scene));
        comes_to(&mut app, &format!("pid {first}"));
        assert!(alive(first), "premise: it takes no hangup");
        left_alone(scene, &mut app, &format!("pid {first}"));
        assert!(asked(&mut app).contains(&format!("pid {first}")));
        app.handle_key(key('n')).expect("answer n");
        std::mem::forget(app);

        let mut app = scene.app();
        app.restore_session(&manifest);
        left_alone(scene, &mut app, &format!("pid {first}"));
        starts_another_only_when_asked(scene, &mut app, &format!("pid {first}"));
        assert!(alive(first), "it isn't spyc's to signal");
    });
}

/// The question the user has before them.
fn standing(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(p) => Some(p.prefix.clone()),
        Mode::Normal => None,
    }
}

/// A question asked while the tab's start was on its way says nothing of what
/// that start then found: `^a R`'s and `^a x`'s go, and a yes that came before
/// that starts nothing.
#[test]
fn a_question_older_than_what_the_start_found_starts_nothing() {
    let Some(scene) = Scene::new("rt-old-ask") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        app.dispatch_command(&format!("tab @rt-old-ask {}", stubborn(scene)));
        lands_jarred(&mut app);
        let first = scene.start(1);
        let (manifest, _) = saved(&mut app);
        kill(jar_of(scene));
        crashes(scene, app);
        let pid = format!("pid {first}");
        let restored = || {
            let mut app = scene.app();
            app.restore_session(&manifest);
            app
        };

        for (key, press) in [
            ("^a R", App::restart_active_tab as fn(&mut App)),
            ("^a x", App::close_active_tab),
        ] {
            let mut app = restored();
            press(&mut app);
            assert!(standing(&app).is_some(), "premise: {key} asks");
            settles(&mut app);
            assert_eq!(standing(&app), None, "{key} asks of a tab that has changed");
            let said = app.flash_text().unwrap_or_default();
            assert!(said.contains(key), "no word of the question: {said}");
            left_alone(scene, &mut app, &pid);
            assert!(asked(&mut app).contains("Start another copy"));
            std::mem::forget(app);
        }

        let mut app = restored();
        app.restart_active_tab();
        eventually("the start to find it", || {
            let far = tabs(&mut app).active_info().far.as_ref();
            far.expect("a remote tab").jar().doubt.is_some()
        });
        app.handle_key(key('y')).expect("answer y");
        left_alone(scene, &mut app, &pid);
        assert!(alive(first));
        std::mem::forget(app);
    });
}

/// What a killed jar's program left running in its session counts as it does
/// for a local tab, its own process gone.
#[test]
fn what_a_killed_jars_program_left_isnt_doubled() {
    let Some(scene) = Scene::new("rt-leaves") else {
        return;
    };
    scene.run(|scene| {
        let _ends = EndsAll(scene);
        let mut app = scene.app();
        // The one noted is the child, which the shell leaves behind.
        app.dispatch_command(&format!(
            "tab @rt-leaves sh -c '{}' & wait",
            stubborn(scene)
        ));
        lands_jarred(&mut app);
        eventually("the child noted", || !scene.starts().is_empty());
        kill(jar_of(scene));
        comes_to(&mut app, "has gone, but left pid");
        left_alone(scene, &mut app, "has gone, but left pid");
    });
}

/// A killed jar whose program ended with it: the tab says so on the host's
/// word, and `^a R` starts it again with nothing to ask about.
#[test]
fn a_killed_jars_program_that_ended_starts_again() {
    let Some(scene) = Scene::new("rt-hungup") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        kill(jar_of(scene));
        eventually("the program to end with its jar", || !alive(first));
        comes_to(&mut app, "ended while disconnected");
        assert_eq!(scene.starts().len(), 1, "started again unasked");
        assert!(!restart(&mut app), "asked about a program that has gone");
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// A quit saves that its remote programs ended, so `spyc -r` starts them
/// again though the host has restarted since and has no record of them.
#[test]
fn a_quit_saves_that_its_remote_programs_ended() {
    let Some(scene) = Scene::new("rt-quit-end") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        app.state.session_id = Some(crate::state::sessions::new_id());
        app.save_session();
        let id = app.state.session_id.expect("a session");
        app.run_teardown();
        assert!(!alive(first));
        let manifest = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == id)
            .expect("the quit's save");
        let remote = manifest.projects[0].tabs[0].remote.as_ref();
        assert_eq!(remote.expect("a remote tab").socket, "");
        std::fs::remove_dir_all(records(scene)).expect("the far side's records");
        let mut manifest = manifest;
        left_by_a_gone_spyc(&mut manifest);
        let mut app = scene.app();
        app.restore_session(&manifest);
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}
