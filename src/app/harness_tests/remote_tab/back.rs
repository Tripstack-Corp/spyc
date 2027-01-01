//! A tab whose link to its host dropped comes back by itself (#2350): the same
//! program, taken from the same jar, with no key pressed. Whatever keeps it
//! away or has ended the program is said, and nothing is started.

use spyc_jar::proto::Msg;

use super::stall::{far_socket, keeping_in_the_loop, lines_in, taken_by_a_terminal, turn};
use super::*;

/// Go round the loop until the active tab's screen says `words`.
pub(super) fn says_on_screen(app: &mut App, words: &str) {
    let mut patience = crate::patience::Patience::new(format!("the tab to say {words:?}"));
    loop {
        turn(app);
        let said = shown(app);
        // A row may end in the middle of a word.
        if squeezed(&said).contains(&squeezed(words)) {
            return;
        }
        patience.tick(|| format!("it says {said:?}"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `text` with no spaces.
fn squeezed(text: &str) -> String {
    text.split_whitespace().collect()
}

/// Go round the loop until the active tab has its program again.
fn is_back(app: &mut App) {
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

/// Whether `shown` says that the tab's link went, or what came of a try at it since.
pub(super) fn says_its_link_went(shown: &str) -> bool {
    shown.contains("Disconnected from") || shown.contains("dropped, and it")
}

/// Go round the loop until the active tab shows no program, its link gone.
fn is_away(app: &mut App) {
    eventually("the tab to say its link went", || {
        turn(app);
        says_its_link_went(&shown(app))
    });
    assert!(!tabs(app).active().jarred(), "it still shows its program");
}

/// The program has `lines`, once each, and is the one copy there is.
fn has_typed(scene: &Scene, app: &mut App, (pid, typed): &(i32, PathBuf), lines: &[&str]) {
    eventually("the program to have what was typed", || {
        turn(app);
        lines_in(typed).last().map(String::as_str) == lines.last().copied()
    });
    assert_eq!(lines_in(typed), lines);
    assert_eq!(scene.start(1), *pid, "another copy was started");
    assert!(alive(*pid));
}

/// An `ssh` that notes each connection it is asked to make, a line each: the
/// second it was asked in.
fn noting_each_try(scene: &Scene) -> (PathBuf, PathBuf) {
    let dir = scene.dir.path();
    let (path, noted) = (dir.join("noting-ssh"), dir.join("tries"));
    let body = format!(
        "#!/bin/sh\ncase \"$*\" in *ControlMaster=yes*) date +%s >> '{}';; esac\nexec '{}' \"$@\"\n",
        noted.display(),
        scene.ssh.client().program.display()
    );
    crate::fork_lock::write_program(&path, body).expect("write the noting ssh");
    (path, noted)
}

fn tries(noted: &std::path::Path) -> usize {
    lines_in(noted).len()
}

/// The host closes every connection, as one whose sshd restarts does: the tab
/// is live again with no key pressed, its screen whole, the program the same.
/// What was typed while it was away is sent once.
#[test]
fn a_tab_whose_link_dropped_comes_back_by_itself() {
    let Some(scene) = Scene::new("rt-back-self") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let program = keeping_in_the_loop(scene, &mut app);
        eventually("the jar to have what was typed", || {
            !tabs(&mut app).active().host.input_writing()
        });
        scene.ssh.drop_link();
        eventually("the tab to show no program, or another take of it", || {
            turn(&mut app);
            tabs(&mut app).active().starting()
        });
        type_into(&mut app, b"meanwhile\r");
        assert!(app.unread_input().is_some(), "^d doesn't ask meanwhile");
        is_back(&mut app);
        shows(&mut app, "before");
        shows(&mut app, "meanwhile");
        type_into(&mut app, b"after\r");
        has_typed(scene, &mut app, &program, &["before", "meanwhile", "after"]);
        assert_eq!(app.unread_input(), None, "^d asks about what went");
        scene.close(&mut app);
    });
}

/// The network goes and comes back, as over a laptop's sleep or a VPN's
/// login, its jar having let spyc go long since: each tab is live again by
/// itself, one nobody looks at too, with one try at a time for the host.
#[test]
fn every_tab_of_a_host_comes_back_once_its_network_does() {
    let Some(scene) = Scene::through_a_relay("rt-back-net").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (ssh, noted) = noting_each_try(scene);
        scene.note_way(Some(ssh), &[]);
        let program = keeping_in_the_loop(scene, &mut app);
        app.dispatch_command("tab @rt-back-net exec cat");
        land(&mut app);
        type_into(&mut app, b"second\r");
        shows(&mut app, "second");
        assert_eq!(tries(&noted), 1, "premise: one connection for both");
        assert_eq!(tabs(&mut app).active_index(), 1);

        scene.ssh.relay().drop_link();
        is_away(&mut app);
        let first = tries(&noted);
        // Each pause is twice the last, from a second: so many tries take
        // so long at least, however slow the machine.
        eventually("a few tries", || {
            turn(&mut app);
            tries(&noted) >= 5
        });
        let made: Vec<u64> = (lines_in(&noted)[first..].iter())
            .map(|at| at.parse().expect("a second"))
            .collect();
        for (n, pair) in made.windows(2).enumerate() {
            assert!(
                pair[1] - pair[0] >= (1 << n) - 1,
                "{made:?}: each tab makes its own, or the pauses don't grow"
            );
        }
        // Between them nothing is drawn and nothing lands.
        eventually("the last try to have been said", || {
            !(0..10).any(|_| {
                std::thread::sleep(Duration::from_millis(10));
                stirs(&mut app)
            })
        });
        let before = tries(&noted);
        let stirred = (0..50).filter(|_| {
            std::thread::sleep(Duration::from_millis(20));
            stirs(&mut app)
        });
        assert_eq!(stirred.count(), 0, "it draws between its tries");
        assert_eq!(tries(&noted), before, "premise: between two tries");

        scene.ssh.relay().restore_link();
        is_back(&mut app);
        shows(&mut app, "second");
        tabs(&mut app).switch_to(0);
        is_back(&mut app);
        shows(&mut app, "before");
        type_into(&mut app, b"after\r");
        has_typed(scene, &mut app, &program, &["before", "after"]);
        scene.close(&mut app);
        app.close_active_tab_now();
        app.see_closes_out("test");
    });
}

/// Whether a pass of the loop has something to draw or to take in.
fn stirs(app: &mut App) -> bool {
    let (draws, _) = app.drain_pane_output();
    let (retakes, lands) = (app.retake_lapsed_tabs(), app.apply_pane_starts());
    draws || retakes || lands
}

/// What keeps `ssh` from logging in without the user.
#[derive(Clone, Copy)]
enum Asks {
    /// The host takes the key no longer: it would ask for a password.
    Password,
    /// The host's key isn't the one known.
    HostKey,
}

/// Where `ssh` would ask, the tab says so and tries no more: `^a R` has it try
/// again, and takes the same program back unasked. What was typed is kept.
fn waits_for_the_user(name: &'static str, asks: Asks) {
    let Some(scene) = Scene::new(name) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (ssh, noted) = noting_each_try(scene);
        scene.note_way(Some(ssh), &[]);
        let program = keeping_in_the_loop(scene, &mut app);
        let file = scene.ssh.remote_dir().with_file_name(match asks {
            Asks::Password => "authorized_keys",
            Asks::HostKey => "known_hosts",
        });
        let was = std::fs::read_to_string(&file).expect("the host's file");
        std::fs::write(&file, "").expect("the host's file, emptied");
        scene.ssh.drop_link();
        says_on_screen(
            &mut app,
            match asks {
                Asks::Password => "ssh can't log in without you",
                Asks::HostKey => "ssh doesn't know its host key",
            },
        );
        assert!(shown(&mut app).contains("^a R"), "{}", shown(&mut app));
        type_into(&mut app, b"meanwhile\r");
        let made = tries(&noted);
        for _ in 0..150 {
            turn(&mut app);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(tries(&noted), made, "it goes on trying");
        assert!(app.unread_input().is_some(), "^d doesn't ask meanwhile");

        std::fs::write(&file, was).expect("the host's file, as it was");
        // Pressed again while the first press has it tried, too.
        for _ in 0..3 {
            assert!(!restart(&mut app), "it asked to end the program");
        }
        is_back(&mut app);
        has_typed(scene, &mut app, &program, &["before", "meanwhile"]);
        scene.close(&mut app);
    });
}

#[test]
fn a_host_that_would_ask_for_a_password_waits_for_the_user() {
    waits_for_the_user("rt-back-pass", Asks::Password);
}

#[test]
fn a_host_whose_key_isnt_known_waits_for_the_user() {
    waits_for_the_user("rt-back-key", Asks::HostKey);
}

/// The program ended while its host was away: the tab has its end from its jar
/// there once the host is back, and starts nothing until `^a R`.
#[test]
fn a_program_that_ended_while_its_host_was_away_isnt_started_again() {
    let Some(scene) = Scene::new("rt-back-ended") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        scene.unreachable();
        is_away(&mut app);
        says_on_screen(&mut app, "can't reach it");
        let pid = rustix::process::Pid::from_raw(first).expect("a pid");
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).expect("end it");
        eventually("the program to end", || !alive(first));
        scene.note_way(None, &[]);
        eventually("the tab to have its program's end from the jar", || {
            turn(&mut app);
            tabs(&mut app).active().host.saw_program_end()
        });
        assert!(!tabs(&mut app).active().starting());
        assert_eq!(scene.starts().len(), 1, "started again unasked");
        assert!(!restart(&mut app), "it asked to end an ended program");
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// Another has the program by the time the host is back, a terminal or
/// another spyc by its own word: it keeps it, and this spyc never takes it back
/// by itself, not even once it is let go.
fn left_to_its_owner(name: &'static str, word: Option<&str>) {
    let Some(scene) = Scene::new(name) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, typed) = keeping_in_the_loop(scene, &mut app);
        let socket = far_socket(&mut app);
        scene.unreachable();
        is_away(&mut app);
        eventually("the jar to have let this spyc go", || {
            super::stall::jar_says(&socket, spyc_jar::state::OWNER_LEFT).is_some()
        });
        let (reads, other) = taken_by_a_terminal(&mut app, &socket);
        if let Some(word) = word {
            let (key, value) = ("owner_spyc".into(), word.into());
            other.send(&Msg::SetInfo { key, value }).expect("its word");
            eventually("the jar to have its word", || {
                super::stall::jar_says(&socket, "owner_spyc").as_deref() == Some(word)
            });
        }
        scene.note_way(None, &[]);
        let whose = if word.is_some() {
            format!("Another spyc is using this tab's program on {name}")
        } else {
            format!("program on {name} is open in another terminal")
        };
        says_on_screen(&mut app, &whose);
        assert!(!tabs(&mut app).active().jarred());
        let bytes = b"theirs\r".to_vec();
        other.send(&Msg::Input { bytes }).expect("typed there");
        eventually("the other's typing to arrive", || {
            lines_in(&typed) == ["before", "theirs"]
        });
        drop((reads, other));
        eventually("the jar to have let the other go", || {
            super::stall::jar_says(&socket, spyc_jar::state::OWNER_LEFT).is_some()
        });
        for _ in 0..50 {
            turn(&mut app);
            assert!(!tabs(&mut app).active().starting(), "it took it back");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!tabs(&mut app).active().jarred());
        assert_eq!(scene.start(1), pid);
        assert!(alive(pid));
        // The host's word is all this spyc has, so its close may end it.
        app.close_active_tab_now();
        app.see_closes_out("test");
        scene.all_ended();
    });
}

#[test]
fn a_program_a_terminal_took_while_its_host_was_away_is_left_to_it() {
    left_to_its_owner("rt-back-term", None);
}

#[test]
fn a_program_another_spyc_took_while_its_host_was_away_is_left_to_it() {
    left_to_its_owner("rt-back-other", Some("1#00000000000000ab@another-host"));
}

/// A tab away with what was typed since, its host out of reach.
fn typed_while_away(scene: &Scene, app: &mut App) -> (i32, PathBuf) {
    let program = keeping_in_the_loop(scene, app);
    eventually("the jar to have what was typed", || {
        !tabs(app).active().host.input_writing()
    });
    scene.unreachable();
    is_away(app);
    says_on_screen(app, "can't reach it");
    type_into(app, b"never sent\r");
    program
}

/// The next spyc, by `manifest`, has the program and none of what was typed
/// into the first as its host was away.
fn goes_to(scene: &Scene, manifest: &Manifest, program: &(i32, PathBuf)) {
    let mut next = scene.app();
    next.restore_session(manifest);
    is_back(&mut next);
    type_into(&mut next, b"after\r");
    has_typed(scene, &mut next, program, &["before", "after"]);
    scene.close(&mut next);
}

/// `^d` and `:upgrade` while the host is away ask about what was typed, let
/// the tab go, and the next spyc alone takes the program back.
#[test]
fn a_tab_handed_over_while_its_host_is_away_is_the_next_spycs() {
    let Some(scene) = Scene::new("rt-back-over") else {
        return;
    };
    scene.run(|scene| {
        use crate::handover_fault::Point;
        let mut app = scene.app();
        let program = typed_while_away(scene, &mut app);
        let asks = app.unread_input().unwrap_or_default();
        assert!(asks.contains("echo@"), "^d doesn't ask: {asks:?}");
        let done = app.save_released(Point::DetachSaved).expect("saved");
        let mut manifest = app.build_manifest();
        manifest.pid = None;
        manifest.process_started = None;
        app.release_jars(done, Point::DetachReleased);
        app.see_closes_out("test");
        goes_to(scene, &manifest, &program);
        std::mem::forget(app);
    });
}

/// spyc ends as a crash does while the host is away: `spyc -r` has it back.
#[test]
fn a_tab_of_a_spyc_that_crashed_while_its_host_was_away_is_restored() {
    let Some(scene) = Scene::new("rt-back-crash") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let program = typed_while_away(scene, &mut app);
        let (manifest, tab) = saved(&mut app);
        assert_eq!(tab.program_state, SavedProgramState::Running, "{tab:?}");
        app.end_loop(&Err(crate::app::proc::lost_on_write(anyhow::anyhow!(
            "gone"
        ))));
        drop(app);
        goes_to(scene, &manifest, &program);
    });
}

/// `:q` while the host is away asks, names the host and what it leaves there,
/// and doesn't wait for the host; `spyc -r` takes the program back.
#[test]
fn a_quit_while_the_host_is_away_names_it_and_leaves_its_program() {
    let Some(scene) = Scene::new("rt-back-quit") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let program = typed_while_away(scene, &mut app);
        let asks = app.what_quitting_ends().unwrap_or_default();
        assert!(
            asks.contains("remote host rt-back-quit was unavailable"),
            "{asks}"
        );
        let (manifest, _) = saved(&mut app);
        app.run_teardown();
        let events: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
        let events = events.join("\n");
        assert!(
            events.contains("remote host rt-back-quit was unavailable"),
            "{events}"
        );
        assert!(alive(program.0), "premise: its host couldn't be asked");
        drop(app);
        goes_to(scene, &manifest, &program);
    });
}

/// `^a x` while the host is away: the tab goes, and its take-back with it. It
/// makes no connection for the tab once the host is back.
#[test]
fn a_tab_closed_while_its_host_is_away_isnt_taken_back() {
    let Some(scene) = Scene::new("rt-back-close") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = typed_while_away(scene, &mut app);
        let socket = far_socket(&mut app);
        let far = tabs(&mut app).active_info().far.clone();
        let token = far.expect("a remote tab").token();
        app.close_active_tab_now();
        app.see_closes_out("test");
        let (ssh, noted) = noting_each_try(scene);
        scene.note_way(Some(ssh), &[]);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(tries(&noted), 0, "the closed tab's take-back goes on");
        assert!(alive(pid), "premise: its host couldn't be asked to end it");
        // Its program is the test's to end.
        let kill = spyc_jar::proto::JarSignal::Kill as i32;
        let wait = Duration::from_secs(20);
        let role = spyc_jar::proto::Role::Owner;
        let (client, _) =
            spyc_jar::client::Client::connect(&socket, role, wait, &token).expect("its jar");
        let (_reads, other) = client.split_queued(Duration::from_secs(1), wait).unwrap();
        other.send(&Msg::Signal { signal: kill }).expect("its end");
        scene.all_ended();
    });
}

/// An install puts another spyc where this one runs from, and then the link
/// drops: this build is on the host already, so the tab comes back.
#[test]
fn a_tab_comes_back_to_a_spyc_whose_file_was_replaced() {
    let Some(scene) = Scene::new("rt-back-inst") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let program = keeping_in_the_loop(scene, &mut app);
        let mut way = scene.way(None, &[]);
        way.sources = Arc::new(|_| {
            Err(Failure::Replaced {
                at: "/opt/spyc".into(),
                gone: false,
            })
        });
        crate::remote::ssh::hosts().note_way(scene.name, way);
        scene.ssh.drop_link();
        is_away(&mut app);
        type_into(&mut app, b"meanwhile\r");
        is_back(&mut app);
        has_typed(scene, &mut app, &program, &["before", "meanwhile"]);
        scene.close(&mut app);
    });
}
