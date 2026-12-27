//! A dropped tab's take-back, pressed on: each way out in the middle of an
//! `ssh` login or just as the jar is taken, and drops at random with typing
//! going on (#2350).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use spyc_jar::proto::{self, Msg, Role};

use super::stall::{keeping, let_go, lines_in, turn};
use super::*;
use crate::handover_fault::Point;

/// An `ssh` whose logins are noted and then wait for `go`, as at a host that
/// answers nothing: what it says of a login begun, and `go`.
pub(super) struct HeldLogin {
    pub(super) ssh: PathBuf,
    began: PathBuf,
    pids: PathBuf,
    pub(super) go: PathBuf,
}

impl HeldLogin {
    pub(super) fn at(scene: &Scene) -> Self {
        let dir = scene.dir.path();
        let held = Self {
            ssh: dir.join("login-ssh"),
            began: dir.join("logins"),
            pids: dir.join("login-pids"),
            go: dir.join("login-go"),
        };
        let body = format!(
            "#!/bin/sh\ncase \"$*\" in *ControlMaster=yes*) echo $$ >> '{pids}'; \
             date +%s >> '{began}'\n\
             while [ ! -e '{go}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; \
             sleep 0.05; done;; esac\nexec '{ssh}' \"$@\"\n",
            pids = held.pids.display(),
            began = held.began.display(),
            go = held.go.display(),
            dir = dir.display(),
            test = std::process::id(),
            ssh = scene.ssh.client().program.display(),
        );
        crate::fork_lock::write_program(&held.ssh, body).expect("write the held ssh");
        held
    }

    pub(super) fn logins(&self) -> usize {
        lines_in(&self.began).len()
    }

    /// Whether an `ssh` of its logins runs.
    pub(super) fn runs(&self) -> bool {
        let pids = lines_in(&self.pids);
        pids.iter().any(|pid| alive(pid.parse().expect("a pid")))
    }

    pub(super) fn go(&self) {
        crate::fork_lock::write_file(&self.go, b"").expect("let the logins go");
    }

    /// Have the link of `scene` drop, and its tab's take-back stand in a login.
    pub(super) fn dropped_into(scene: &Scene, app: &mut App) -> Self {
        let held = Self::at(scene);
        scene.note_way(Some(held.ssh.clone()), &[]);
        scene.ssh.drop_link();
        eventually("the take-back to log in", || {
            turn(app);
            held.logins() > 0 && tabs(app).active().starting()
        });
        held
    }
}

pub(super) fn events(app: &mut App) -> String {
    app.settle_events();
    let said: Vec<&str> = app.state.events.iter().map(|e| e.text.as_str()).collect();
    said.join("\n")
}

/// Go round the loop until the active tab has its program.
pub(super) fn is_back(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the tab to be back with its program");
    loop {
        turn(app);
        if tabs(app).active().jarred() && !tabs(app).active().is_closed() {
            return;
        }
        let said = shown(app);
        patience.tick(|| format!("it says {said:?}"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A save as a spyc that has let its session go leaves it.
fn released(app: &mut App) -> Manifest {
    let mut manifest = app.build_manifest();
    manifest.pid = None;
    manifest.process_started = None;
    manifest
}

/// The next spyc by `manifest` has the one program there is.
pub(super) fn goes_on(scene: &Scene, manifest: &Manifest, pid: i32) {
    let mut next = scene.app();
    next.restore_session(manifest);
    is_back(&mut next);
    assert_eq!(scene.start(1), pid, "another copy was started");
    assert!(alive(pid));
    scene.close(&mut next);
}

/// How long the test's login stands before it is let go, whatever spyc does.
pub(super) const HELD_FOR: Duration = Duration::from_secs(15);

/// `:q` while the take-back stands in a login: `^c` leaves what runs there, as
/// the docs say, and doesn't wait the login out.
#[test]
fn a_quit_in_a_login_is_left_by_ctrl_c() {
    let Some(scene) = Scene::new("rt-pq") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = keeping(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        let (manifest, _) = saved(&mut app);
        let interrupts = Arc::clone(&app.runtime.handover_state.interrupts);
        let go = held.go;
        let keys = std::thread::spawn(move || {
            // Pressed each second, as someone waiting does.
            let since = Instant::now();
            while since.elapsed() < HELD_FOR {
                std::thread::sleep(Duration::from_secs(1));
                interrupts.fetch_add(1, Ordering::SeqCst);
            }
            crate::fork_lock::write_file(&go, b"").expect("let the logins go");
        });
        let began = Instant::now();
        app.run_teardown();
        let took = began.elapsed();
        let said = events(&mut app);
        keys.join().expect("the keys");
        eprintln!("the quit took {took:?}; it said:\n{said}");
        assert!(
            took < HELD_FOR / 2,
            "the quit waited {took:?} for a login, whatever ^c was pressed: {said}"
        );
        drop(app);
        goes_on(scene, &manifest, pid);
    });
}

/// `^d` and `:upgrade` while the take-back stands in a login: neither waits
/// for it, and the next spyc alone takes the program back.
#[test]
fn a_handover_in_a_login_goes_at_once_and_leaves_one_program() {
    let Some(scene) = Scene::new("rt-pd") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = keeping(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        let began = Instant::now();
        let done = app.save_released(Point::DetachSaved).expect("saved");
        let manifest = released(&mut app);
        app.release_jars(done, Point::DetachReleased);
        app.see_closes_out("test");
        assert!(began.elapsed() < HELD_FOR / 2, "{:?}", began.elapsed());
        held.go();
        let mut next = scene.app();
        next.restore_session(&manifest);
        is_back(&mut next);
        eventually("the first spyc's take-back to end", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        assert!(!tabs(&mut app).active().jarred(), "both have the tab");
        assert_eq!(scene.start(1), pid);
        type_into(&mut next, b"next\r");
        shows(&mut next, "next");
        scene.close(&mut next);
        std::mem::forget(app);
    });
}

/// `^a x` while the take-back stands in a login: the tab's program is ended
/// once the login is through, and nothing takes it back or starts it.
#[test]
fn a_tab_closed_in_a_login_ends_its_program() {
    let Some(scene) = Scene::new("rt-px") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = keeping(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        app.close_active_tab_now();
        held.go();
        app.see_closes_out("test");
        assert!(!alive(pid), "it runs on: {}", events(&mut app));
        assert_eq!(scene.starts().len(), 1);
        assert_eq!(held.logins(), 1, "the close logged in beside the take-back");
    });
}

/// `Space x` while a tab of the project stands in a login ends its program
/// alone: the other project's tab on that host comes back, typing and all.
#[test]
fn a_project_closed_in_a_login_leaves_the_others_tab() {
    let Some(scene) = Scene::new("rt-pp") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, typed) = keeping(scene, &mut app);
        let first = app.state.active;
        second_project(scene, &mut app);
        app.dispatch_command("tab @rt-pp exec cat");
        land(&mut app);
        type_into(&mut app, b"second\r");
        shows(&mut app, "second");
        let second = app.state.active;
        let held = HeldLogin::dropped_into(scene, &mut app);
        app.switch_project(first);
        eventually("the first project's tab to wait too", || {
            turn(&mut app);
            tabs(&mut app).active().starting()
        });
        type_into(&mut app, b"meanwhile\r");
        app.close_project_now(second);
        held.go();
        is_back(&mut app);
        eventually("what was typed to arrive", || {
            turn(&mut app);
            lines_in(&typed) == ["before", "meanwhile"]
        });
        app.see_closes_out("test");
        assert_eq!(scene.start(1), pid);
        assert_eq!(held.logins(), 1, "more than one login for the host");
        scene.close(&mut app);
    });
}

/// Another project in `app`, in view, that knows `scene`'s host.
fn second_project(scene: &Scene, app: &mut App) {
    let there = scene.dir.path().join("another-project");
    std::fs::create_dir_all(&there).expect("another project");
    let places = crate::config::ConfigPlaces::here();
    let (id, _) = app.add_project(crate::app::state::folder::NewProject::read(
        &there, &there, &places,
    ));
    app.switch_project(id);
    let config = &mut app.state.active_project_mut().config;
    config.pane.jars = true;
    (config.remote.hosts).insert(scene.name.into(), scene.ssh.client().host.to_string());
}

/// Which way out is taken as the worker has just taken the jar back, its pane
/// not yet the tab's.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Out {
    Closed,
    Quit,
    HandedOver,
    Crashed,
}

fn just_as_it_is_taken(name: &'static str, out: Out) {
    let Some(scene) = Scene::new(name) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = keeping(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        held.go();
        eventually("the pane, for the loop to take in", || {
            app.runtime.pane_starts.wait(Duration::from_millis(50))
        });
        assert!(tabs(&mut app).active().starting(), "premise: not taken in");
        match out {
            Out::Closed | Out::Quit => {
                if out == Out::Quit {
                    app.run_teardown();
                } else {
                    app.close_active_tab_now();
                    app.apply_pane_starts();
                    app.see_closes_out("test");
                }
                assert!(!alive(pid), "it runs on: {}", events(&mut app));
                assert_eq!(scene.starts().len(), 1);
            }
            Out::HandedOver => {
                let done = app.save_released(Point::DetachSaved).expect("saved");
                let manifest = released(&mut app);
                app.release_jars(done, Point::DetachReleased);
                app.apply_pane_starts();
                app.see_closes_out("test");
                goes_on(scene, &manifest, pid);
                std::mem::forget(app);
            }
            Out::Crashed => {
                let (manifest, _) = saved(&mut app);
                app.end_loop(&Err(crate::app::proc::lost_on_write(anyhow::anyhow!(
                    "gone"
                ))));
                drop(app);
                assert!(alive(pid), "the crash ended it");
                // The process, and its connections, would be gone.
                crate::remote::ssh::hosts().end(scene.name);
                goes_on(scene, &manifest, pid);
            }
        }
    });
}

#[test]
fn a_tab_closed_just_as_it_is_taken_back_ends_its_program() {
    just_as_it_is_taken("rt-jx", Out::Closed);
}

#[test]
fn a_quit_just_as_a_tab_is_taken_back_ends_its_program() {
    just_as_it_is_taken("rt-jq", Out::Quit);
}

#[test]
fn a_handover_just_as_a_tab_is_taken_back_leaves_it_to_the_next() {
    just_as_it_is_taken("rt-jd", Out::HandedOver);
}

#[test]
fn a_crash_just_as_a_tab_is_taken_back_leaves_it_to_the_next() {
    just_as_it_is_taken("rt-jc", Out::Crashed);
}

/// The link goes again right after the jar took spyc back and before the jar
/// has its name: no terminal is there, so the tab says none has its program,
/// and it comes back.
#[test]
fn a_link_that_drops_before_the_jar_has_spycs_name_is_no_terminals() {
    let Some(mut scene) = Scene::new("rt-noname") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = keeping(scene, &mut app);
        let link = scene.ssh.stall_link();
        let_go(&mut app);
        let cut = cuts_after_the_welcome(&mut app);
        drop(link);
        let mut said = String::new();
        let mut back: Option<Instant> = None;
        eventually("the tab to be back, or given up", || {
            turn(&mut app);
            let now = shown(&mut app);
            if now != said {
                eprintln!("the tab says: {now}");
                said = now;
            }
            let tab = tabs(&mut app).active();
            // Back for good: three seconds after the cut, not in its moment.
            if cut.load(Ordering::SeqCst) && tab.jarred() && !tab.is_closed() {
                back.get_or_insert_with(Instant::now);
            } else {
                back = None;
            }
            back.is_some_and(|since| since.elapsed() > Duration::from_secs(3))
                || said.contains("has this tab's program")
        });
        assert!(
            !said.contains("A terminal"),
            "nobody else had it, and the tab stopped: {said}"
        );
        assert_eq!(scene.start(1), pid);
        scene.close(&mut app);
    });
}

/// A listener in the place of the active tab's forward: the first owner's
/// connection is cut here once it has its welcome, the jar hearing neither its
/// name nor its end. The rest goes to the jar. It says when it has cut.
fn cuts_after_the_welcome(app: &mut App) -> Arc<AtomicBool> {
    use std::os::unix::net::{UnixListener, UnixStream};
    let far = tabs(app).active_info().far.clone().expect("a remote tab");
    let (here, there) = (far.listens(), PathBuf::from(far.jar().socket));
    std::fs::remove_file(&here).expect("ssh's own socket");
    let listener = UnixListener::bind(&here).expect("the gate");
    let done = Arc::new(AtomicBool::new(false));
    let cut = Arc::clone(&done);
    std::thread::spawn(move || {
        for near in listener.incoming().map_while(Result::ok) {
            let Ok(Some(hello @ Msg::Hello { role, .. })) = proto::read_msg(&mut &near) else {
                continue;
            };
            let Ok(jar) = UnixStream::connect(&there) else {
                continue;
            };
            let _ = proto::write_msg(&mut &jar, &hello);
            if role == Role::Owner && !cut.load(Ordering::SeqCst) {
                if let Ok(Some(welcome @ Msg::Welcome { .. })) = proto::read_msg(&mut &jar) {
                    let _ = proto::write_msg(&mut &near, &welcome);
                    std::thread::sleep(Duration::from_millis(200));
                    let _ = near.shutdown(std::net::Shutdown::Both);
                    cut.store(true, Ordering::SeqCst);
                    std::mem::forget(jar);
                }
                continue;
            }
            super::dropped::carry_both(near, jar);
        }
    });
    done
}

/// Numbers in an order nobody chose, the same for a seed.
struct Dice(u64);

impl Dice {
    const fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}

/// A tab of the random run: where it is, what its program has, and what was
/// typed into it.
struct Typed {
    project: crate::app::state::ProjectId,
    index: usize,
    file: PathBuf,
    sent: Vec<String>,
}

/// Open a tab on `scene`'s host in the project in view.
fn opens(app: &mut App, scene: &Scene, file: PathBuf) -> Typed {
    let command = format!("tab @{} exec tee {}", scene.name, file.display());
    app.dispatch_command(&command);
    land(app);
    type_into(app, b"first\r");
    eventually("the program to have its first line", || {
        turn(app);
        lines_in(&file) == ["first"]
    });
    Typed {
        project: app.state.active,
        index: tabs(app).active_index(),
        file,
        sent: vec!["first".into()],
    }
}

/// Type the line `line` into the active tab: by `kind`, key by key, as a paste
/// and its Enter, or whole.
fn types(app: &mut App, kind: u64, line: &str) {
    let pane = tabs(app).active_mut();
    match kind {
        3 => {
            for key in line.bytes().chain(*b"\r") {
                pane.send_bytes(&[key]).expect("a key");
            }
        }
        4 => {
            pane.send_paste(line).expect("a paste");
            pane.send_bytes(b"\r").expect("its Enter");
        }
        _ => pane
            .send_bytes(format!("{line}\r").as_bytes())
            .expect("a line"),
    }
}

/// How many bytes `said`, a session's log, says may not have come.
fn said_lost(said: &str) -> usize {
    said.lines()
        .filter_map(|line| line.split_once(" of input may not have reached"))
        .filter_map(|(count, _)| count.split(' ').next()?.parse::<usize>().ok())
        .sum()
}

/// Two hosts, three tabs, one of them hidden and one of another project: links
/// drop at random between keys, lines and pastes. No byte comes twice, and the
/// ones that never came were said to be lost.
fn drops_at_random(names: [&'static str; 2], seed: u64) {
    let (Some(near), Some(other)) = (Scene::new(names[0]), Scene::new(names[1])) else {
        return;
    };
    other.run(|other| {
        near.run(|scene| {
            let mut app = scene.app();
            other.note_way(None, &[]);
            let dir = scene.dir.path().to_path_buf();
            let mut all = vec![
                opens(&mut app, scene, dir.join("one")),
                opens(&mut app, scene, dir.join("two")),
            ];
            second_project(other, &mut app);
            all.push(opens(&mut app, other, dir.join("three")));
            let mut dice = Dice(seed);
            let mut drops = 0;
            for n in 0..160 {
                match dice.roll(8) {
                    0 => {
                        let scene = if dice.roll(3) == 0 { &*other } else { &*scene };
                        // Half of them once the host is back, its tabs taken
                        // or not; the others as it is.
                        if dice.roll(2) == 0 {
                            eventually("the host to be connected again", || {
                                turn(&mut app);
                                scene.ssh.connections() > 0
                            });
                        }
                        if scene.ssh.connections() > 0 {
                            scene.ssh.drop_link();
                            drops += 1;
                        }
                    }
                    1 | 2 => {
                        for _ in 0..dice.roll(30) {
                            turn(&mut app);
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                    kind => {
                        let which = usize::try_from(dice.roll(3)).expect("small");
                        let tab = &mut all[which];
                        if app.state.active != tab.project {
                            app.switch_project(tab.project);
                        }
                        tabs(&mut app).switch_to(tab.index);
                        let line = format!("{n}-{kind}");
                        types(&mut app, kind, &line);
                        tab.sent.push(line);
                    }
                }
                turn(&mut app);
                // The log keeps the same words said twice in a row once.
                app.state.note_event(&format!("step {n}"));
            }
            assert!(drops > 5, "premise: {drops} drops");
            for tab in &mut all {
                app.switch_project(tab.project);
                tabs(&mut app).switch_to(tab.index);
                type_into(&mut app, b"\rlast\r");
                eventually("the last line to come", || {
                    turn(&mut app);
                    lines_in(&tab.file).last().is_some_and(|l| l == "last")
                });
            }
            let lost = said_lost(&events(&mut app));
            let (mut typed, mut came) = (0, 0);
            for tab in &all {
                let had = std::fs::read_to_string(&tab.file).expect("what it had");
                typed += tab.sent.iter().map(|l| l.len() + 1).sum::<usize>() + "\nlast\n".len();
                came += had.len();
                let lines: Vec<&str> = had.lines().filter(|l| !l.is_empty()).collect();
                eprintln!(
                    "{}: {} lines typed, {} came: {lines:?}",
                    tab.file.display(),
                    tab.sent.len() + 1,
                    lines.len()
                );
                let mut once = lines.clone();
                once.sort_unstable();
                once.dedup();
                assert_eq!(once.len(), lines.len(), "a line came twice: {lines:?}");
            }
            eprintln!("{drops} drops; {typed} bytes typed, {came} came, {lost} said lost");
            assert!(came <= typed, "more came than was typed");
            assert!(
                typed - came <= lost,
                "{} bytes never came, {lost} said: {}",
                typed - came,
                events(&mut app)
            );
            app.run_teardown();
        });
    });
}

#[test]
fn drops_at_random_lose_no_byte_unsaid() {
    drops_at_random(["rt-ra1", "rt-rb1"], 0x9e37_79b9);
}

#[test]
fn drops_at_random_lose_no_byte_unsaid_again() {
    drops_at_random(["rt-ra2", "rt-rb2"], 0x51ed_270b);
}

/// How often a host is tried whose login nobody answers, as with a key that
/// waits for a touch or an agent for its owner: it judges nothing.
#[test]
#[ignore = "a measurement of four minutes: run it alone, with --nocapture"]
fn how_often_an_unanswered_login_is_tried() {
    let Some(scene) = Scene::new("rt-often") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        keeping(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(240) {
            turn(&mut app);
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("logins at {:?}", lines_in(&held.began));
        eprintln!("the tab says {}", shown(&mut app));
        held.go();
        is_back(&mut app);
        scene.close(&mut app);
    });
}
