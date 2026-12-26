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
                alive: Alive {
                    interval_secs: 1,
                    count: 2,
                },
            },
            alias: client.host.to_string(),
            sources: Arc::new(this_build),
        },
    );
    crate::remote::ssh::hosts().end(scene.name);
}

/// What only the machine the tab ran on has goes from where another would
/// look: the jar's socket and its lock.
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
    let said = shown(app);
    assert_eq!(scene.starts().len(), 1, "a second program: {said}");
    assert!(said.contains(why), "it doesn't say {why:?}: {said}");
    assert!(said.contains("^a R"), "no way on: {said}");
    let (_, tab) = saved(app);
    let remote = tab.remote.expect("a remote tab");
    assert!(!remote.socket.is_empty(), "the save forgot its program");
    assert_ne!(tab.program_state, SavedProgramState::Ended, "{said}");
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
    assert!(question.contains("another copy"), "{question}");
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
    let Some(scene) = Scene::new("rt-another") else {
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

/// The link drops, the name reaches another machine, and `y` to `^a R`'s
/// usual question meant ending the first copy: that can't be done, so nothing
/// starts until the user has said yes to the risk.
#[test]
fn a_restart_on_another_machine_of_that_name_asks_again() {
    let Some(scene) = Scene::new("rt-another-r") else {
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
        eventually("the tab to say its link dropped", || {
            shown(&mut app).contains("dropped")
        });
        assert!(restart(&mut app), "a live program ended unasked");
        left_alone(scene, &mut app, "has no record of this tab's program");
        assert!(alive(first));
        assert!(asked(&mut app).contains("another copy"));
        app.handle_key(key('n')).expect("answer n");
        // Closed, what it may have left is said.
        app.close_active_tab_now();
        app.see_closes_out("test");
        let events: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
        let events = events.join("\n");
        assert!(events.contains("no record of it"), "{events}");
    });
}

/// Two machines behind one name that share a home: the other has the start's
/// record, its pids being the first's, and says nothing of what they are.
#[test]
fn a_restore_on_a_machine_sharing_the_home_starts_nothing() {
    let Some(scene) = Scene::new("rt-nodes") else {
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
        // The start as another machine's name for it has it: the record is
        // there, and no process here is one it names.
        let (dir, name) = socket.rsplit_once('/').expect("a path");
        let name = name.trim_end_matches(".sock");
        let first = if name.starts_with("000000") { "111111" } else { "000000" };
        let theirs = format!("{first}{}", &name[6..]);
        let record = records(scene).join(&theirs);
        std::fs::rename(records(scene).join(name), &record).expect("its record");
        for file in ["said", "program"] {
            let Ok(was) = std::fs::read_to_string(record.join(file)) else {
                continue;
            };
            let words = was.split_whitespace().map(|w| match w.parse::<i32>() {
                Ok(pid) if pid > 1 => "4190001",
                _ => w,
            });
            let now = words.collect::<Vec<_>>().join(" ");
            crate::fork_lock::write_file(record.join(file), now).expect("the record");
        }
        let remote = manifest.projects[0].tabs[0].remote.as_mut();
        remote.expect("a remote tab").socket = format!("{dir}/{theirs}.sock");
        std::fs::remove_dir_all(scene.dir.path().join("remote-tabs")).expect("the mark");

        let mut app = scene.app();
        app.restore_session(&manifest);
        left_alone(scene, &mut app, "isn't the machine this tab's program ran on");
        starts_another_only_when_asked(scene, &mut app, "isn't the machine");
    });
}

/// The same machine with its record gone, a wiped state directory's: that the
/// start was heard is enough to know the program ran.
#[test]
fn a_host_that_lost_its_record_starts_nothing() {
    let Some(scene) = Scene::new("rt-wiped") else {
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

/// A program that takes no hangup, its jar killed: `noting`, then a wait.
fn stubborn(scene: &Scene) -> String {
    format!(
        "trap \"\" HUP; echo \"$$ $HOME $PWD\" >> {}; while :; do sleep 1; done",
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
        eventually("the tab to say its link dropped", || {
            shown(&mut app).contains("dropped")
        });
        assert!(alive(first), "premise: it takes no hangup");
        restart(&mut app);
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
        app.dispatch_command(&format!("tab @rt-leaves sh -c '{}' & wait", stubborn(scene)));
        lands_jarred(&mut app);
        eventually("the child noted", || !scene.starts().is_empty());
        kill(jar_of(scene));
        eventually("the tab to say its link dropped", || {
            shown(&mut app).contains("dropped")
        });
        restart(&mut app);
        left_alone(scene, &mut app, "still runs there");
    });
}

/// A killed jar whose program ended with it leaves nothing to ask about.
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
        eventually("the tab to say its link dropped", || {
            shown(&mut app).contains("dropped")
        });
        restart(&mut app);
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
