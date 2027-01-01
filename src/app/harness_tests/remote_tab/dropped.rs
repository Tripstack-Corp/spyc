//! A link to the host that drops, with keys typed as it does, and a stall that
//! ends in a drop or is followed by another: no key is lost unsaid or sent
//! twice, and no program that may run there is ended unasked (#2182).

use std::io::{Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};

use spyc_jar::proto::{self, Msg, Role};

use super::stall::{keeping_in_the_loop, let_go, lines_in, turn};
use super::*;

/// What a gate does with the owner's hellos.
#[derive(Clone, Copy, PartialEq)]
enum Hellos {
    /// The first of each role gets the jar's answer to one a stall cut short.
    CutShort,
    /// An owner's is read, and never answered.
    OwnersHeld,
}

/// Put a listener of the test's in the place of the one spyc's ssh keeps here
/// for the active tab's jar, so that what the jar hears of a hello is the test's to
/// say. The rest goes to the jar, which runs on this machine.
fn gate(app: &mut App, hellos: Hellos) {
    let far = tabs(app).active_info().far.clone().expect("a remote tab");
    let (here, there) = (far.listens(), PathBuf::from(far.jar().socket));
    std::fs::remove_file(&here).expect("ssh's own socket");
    let listener = UnixListener::bind(&here).expect("the gate");
    std::thread::spawn(move || {
        let mut cut = Vec::new();
        for near in listener.incoming().map_while(Result::ok) {
            // A look that says no hello isn't one.
            let Ok(Some(hello @ Msg::Hello { role, .. })) = proto::read_msg(&mut &near) else {
                continue;
            };
            match hellos {
                Hellos::CutShort if !cut.contains(&role) => {
                    cut.push(role);
                    let why = "expected a hello".to_string();
                    let reason = proto::reason::INVALID;
                    let _ = proto::write_msg(&mut &near, &Msg::Refused { reason, why });
                }
                Hellos::OwnersHeld if role == Role::Owner => std::mem::forget(near),
                _ => pass_on(near, &there, &hello),
            }
        }
    });
}

/// Carry `near` to the jar at `there` and back, its `hello` read already.
fn pass_on(near: UnixStream, there: &std::path::Path, hello: &Msg) {
    let Ok(far) = UnixStream::connect(there) else {
        return;
    };
    let _ = proto::write_msg(&mut &far, hello);
    carry_both(near, far);
}

/// Carry what `near` and `far` say to each other.
pub(super) fn carry_both(near: UnixStream, far: UnixStream) {
    let ends = (near.try_clone(), far.try_clone());
    let (Ok(near_too), Ok(far_too)) = ends else {
        return;
    };
    for (mut from, mut to) in [(near, far), (far_too, near_too)] {
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = from.read(&mut buf) {
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            let _ = to.shutdown(std::net::Shutdown::Both);
        });
    }
}

/// Go round the loop until the tab says that its link dropped.
fn says_dropped(app: &mut App) {
    eventually("the tab to say that its link dropped", || {
        turn(app);
        super::back::says_its_link_went(&shown(app)) && !tabs(app).active().jarred()
    });
}

/// Go round the loop until the status line says `words`.
fn says(app: &mut App, words: &str) {
    let mut patience = crate::patience::Patience::new(format!("spyc to say {words:?}"));
    while !app.flash_text().is_some_and(|said| said.contains(words)) {
        patience.tick(|| format!("it says {:?}", app.flash_text()));
        turn(app);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `:q` says that `host` was unavailable, and doesn't say it ends what it
/// can't reach.
fn asks_as_out_of_reach(app: &mut App, host: &str) {
    app.dispatch_command("q");
    let Mode::Prompting(asked) = std::mem::replace(&mut app.state.mode, Mode::Normal) else {
        panic!(":q doesn't ask");
    };
    let words = format!(
        "remote host {host} was unavailable and likely still has running jars: 'echo@{host}'"
    );
    let asked = asked.prefix;
    assert!(asked.contains(&words), "{asked}");
    assert!(!asked.to_lowercase().contains("this ends"), "{asked}");
}

/// `^d` and `:upgrade` ask, naming the tab, and `:detach project` says so
/// before it goes ahead at a second try.
fn asked_about(app: &mut App) {
    let asks = app.unread_input().unwrap_or_default();
    assert!(asks.contains("echo@"), "^d doesn't ask: {asks:?}");
    let active = app.state.active;
    let refused = app.what_cant_move(active).unwrap_or_default();
    assert!(refused.contains("echo@"), "it moves unasked: {refused:?}");
    assert_eq!(app.what_cant_move(active), None, "it can never move");
    assert!(app.unread_input().is_some(), "^d no longer asks");
}

/// Go round the loop until the program's last line is `line`: what it had
/// after `before`.
fn has_come(scene: &Scene, app: &mut App, (pid, typed): &(i32, PathBuf), line: &str) -> String {
    let mut patience = crate::patience::Patience::new(format!("the program to have {line:?}"));
    while lines_in(typed).last().is_none_or(|l| l != line) {
        turn(app);
        let said = shown(app);
        patience.tick(|| format!("it has {:?}, and the tab says {said:?}", lines_in(typed)));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(scene.start(1), *pid, "another copy was started");
    lines_in(typed)[1..].join("\n")
}

/// A link that drops as keys are typed: the tab is taken back by itself, and
/// says how many bytes may not have come, those sent and not answered for. The
/// ones behind them never went, and go once.
#[test]
fn keys_typed_as_the_link_drops_are_said_or_sent_once() {
    let Some(mut scene) = Scene::new("rt-drop") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let program = keeping_in_the_loop(scene, &mut app);
        // Nothing of what is typed now gets there.
        let link = scene.ssh.stall_link();
        // An Enter goes alone, so what follows waits behind it.
        type_into(&mut app, b"\r");
        eventually("the first to be on its way", || {
            tabs(&mut app).active().host.input_writing()
        });
        type_into(&mut app, b"two\r");
        type_into(&mut app, b"x\r");
        scene.ssh.drop_link();
        // No process is left to let run again.
        std::mem::forget(link);
        says(&mut app, "1 byte of input may not have reached");
        assert_eq!(has_come(scene, &mut app, &program, "x"), "two\nx");
        scene.close(&mut app);
    });
}

/// A link that stands still until ssh gives it up drops: each byte typed
/// meanwhile is said to be lost or comes once, in order, though the old link
/// moves again later.
#[test]
fn keys_typed_in_a_stall_that_ends_in_a_drop_are_said_or_sent_once() {
    let Some(scene) = Scene::new("rt-stall-drop").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let program = keeping_in_the_loop(scene, &mut app);
        let link = scene.ssh.stall_link();
        for key in [b"o", b"n", b"e", b"\r"] {
            type_into(&mut app, key);
        }
        says(&mut app, "of input may not have reached");
        let said = app.flash_text().unwrap_or_default().to_string();
        // "3 bytes …", or "web tab 1: 3 of 4 bytes …".
        let count = said.split(" byte").next().unwrap_or_default();
        let count = count.rsplit(": ").next().unwrap_or_default();
        let lost: usize = (count.split(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no count in {said:?}"));
        type_into(&mut app, b"after\r");
        let had = has_come(scene, &mut app, &program, "after");
        assert_eq!(had, "one\nafter"[lost..], "{lost} said to be lost");
        drop(link);
        type_into(&mut app, b"last\r");
        let had = has_come(scene, &mut app, &program, "last");
        assert_eq!(had, "one\nafter\nlast"[lost..], "sent twice");
        scene.close(&mut app);
    });
}

/// The link drops while a tab is being taken back after a stall: what was
/// typed meanwhile is asked about while it waits, and goes once.
#[test]
fn a_link_that_drops_as_its_tab_is_taken_back_loses_no_key() {
    let Some(mut scene) = Scene::new("rt-back-drop") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let program = keeping_in_the_loop(scene, &mut app);
        let link = scene.ssh.stall_link();
        let_go(&mut app);
        gate(&mut app, Hellos::OwnersHeld);
        drop(link);
        eventually("the tab to be on its way back", || {
            turn(&mut app);
            tabs(&mut app).active().starting()
        });
        type_into(&mut app, b"held\r");
        assert!(app.unread_input().is_some(), "^d doesn't ask meanwhile");
        assert_eq!(app.tab_to_move(""), None, ":detach tab doesn't say");
        assert_eq!(app.tab_to_move(""), Some(0), "it can never move");
        scene.ssh.drop_link();
        assert_eq!(has_come(scene, &mut app, &program, "held"), "held");
        scene.close(&mut app);
    });
}

/// A key typed into a tab whose host is away waits for it, `^d` and
/// `:detach project` asking about it, and goes once the tab is back.
#[test]
fn a_key_typed_into_a_tab_whose_host_is_away_is_kept() {
    let Some(scene) = Scene::new("rt-drop-key") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let program = keeping_in_the_loop(scene, &mut app);
        eventually("the jar to have what was typed", || {
            !tabs(&mut app).active().host.input_writing()
        });
        scene.unreachable();
        says_dropped(&mut app);
        assert_eq!(app.unread_input(), None, "nothing was typed since");
        app.set_pane_focus(true);
        app.snapshot_pane_routing();
        let effects = app.handle_key(key('k')).expect("a key");
        super::super::process_cwd::run(&mut app, effects);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(!said.contains("not sent"), "{said:?}");
        asked_about(&mut app);
        scene.note_way(None, &[]);
        type_into(&mut app, b"\r");
        assert_eq!(has_come(scene, &mut app, &program, "k"), "k");
        scene.close(&mut app);
    });
}

/// The link drops before a tab's program has had what was typed as it started:
/// that isn't said to be lost, is asked about, and wakes the loop for nothing
/// meanwhile. It goes to the same program, once, after the tab is back.
#[test]
fn what_a_started_tab_holds_as_its_link_drops_goes_once_it_is_back() {
    let Some(scene) = Scene::new("rt-drop-early") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let typed = scene.dir.path().join("typed");
        let tee = format!("exec tee {}", typed.display());
        let program = scene.noting().replace("exec cat", &tee);
        let effects = app.dispatch_command(&format!("tab @{} {program}", scene.name));
        assert!(effects.is_empty(), "{effects:?}");
        // Lines wait until the program asks for marks, which `tee` never does.
        crate::app::harness_tests::jar_paste::paste(&mut app, "a\nb\n");
        land(&mut app);
        assert!(tabs(&mut app).active().holds_input(), "premise: it waits");
        let program = (scene.start(1), typed);
        app.state.flash = None;
        scene.unreachable();
        says_dropped(&mut app);
        let said = app.flash_text().unwrap_or_default();
        assert!(!said.contains("wasn't sent"), "{said:?}");
        assert_eq!(tabs(&mut app).active().held_until(), None, "a wake");
        asked_about(&mut app);
        scene.note_way(None, &[]);
        lands_jarred(&mut app);
        assert!(tabs(&mut app).active().holds_input(), "it waits no more");
        tabs(&mut app).active_mut().early_wait_ends();
        type_into(&mut app, b"after\r");
        assert_eq!(has_come(scene, &mut app, &program, "after"), "b\nafter");
        assert_eq!(lines_in(&program.1)[0], "a");
        scene.close(&mut app);
    });
}

/// A second stall that cuts short the hello of the look, then of the
/// take-back: the jar's answer to that is no refusal of this spyc, and the tab
/// comes back by itself.
#[test]
fn a_take_back_whose_hello_was_cut_short_is_made_again() {
    let Some(mut scene) = Scene::new("rt-cut-hello") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, typed) = keeping_in_the_loop(scene, &mut app);
        let link = scene.ssh.stall_link();
        type_into(&mut app, b"on its way\r");
        let_go(&mut app);
        gate(&mut app, Hellos::CutShort);
        type_into(&mut app, b"waiting\r");
        drop(link);
        let mut said = String::new();
        let what = "the tab to be back with its program, or given up";
        let mut patience = crate::patience::Patience::new(what);
        while !(lines_in(&typed).last().is_some_and(|l| l == "waiting") || said.contains("^a x")) {
            patience.tick(|| {
                let flash = app.flash_text().map(str::to_string);
                let tab = tabs(&mut app).active();
                format!(
                    "connected: {}, starting: {}, holds input: {}; it shows {said:?}, spyc says \
                     {flash:?}, the program had {:?}",
                    tab.jarred(),
                    tab.starting(),
                    tab.holds_input(),
                    lines_in(&typed)
                )
            });
            turn(&mut app);
            said = shown(&mut app);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            lines_in(&typed).last().map(String::as_str),
            Some("waiting"),
            "given up: {said}"
        );
        assert_eq!(scene.start(1), pid, "another copy was started");
        scene.close(&mut app);
    });
}

/// `^a x`, `Space x` and `:q` ask about a tab whose program may run on its
/// host, whatever the tab shows, and end nothing without a yes.
#[test]
fn closing_a_dropped_tab_asks_as_its_program_may_run() {
    let Some(scene) = Scene::new("rt-drop-close") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        scene.unreachable();
        says_dropped(&mut app);
        app.close_active_tab();
        let Mode::Prompting(asked) = &app.state.mode else {
            panic!("it closed the tab unasked");
        };
        assert!(
            matches!(asked.kind, PromptKind::ClosePane) && asked.prefix.contains("rt-drop-close"),
            "{:?}",
            asked.prefix
        );
        let answer = |app: &mut App, with| {
            let read = &app.runtime.inputs_read;
            app.note_frame_drawn(read.load(std::sync::atomic::Ordering::SeqCst));
            app.runtime.inputs_handled += 1;
            app.handle_key(key(with)).expect("answer");
        };
        answer(&mut app, 'n');
        app.see_closes_out("test");
        assert!(matches!(app.state.mode, Mode::Normal), "`n` didn't answer");
        assert!(alive(pid));
        assert!(app.unseen_in_view().is_some(), "Space x doesn't ask");
        asks_as_out_of_reach(&mut app, "rt-drop-close");
        app.close_active_tab();
        scene.note_way(None, &[]);
        eventually("the host to be connected", || {
            crate::remote::ssh::hosts()
                .connected("rt-drop-close")
                .is_some()
        });
        answer(&mut app, 'y');
        let closed = app.runtime.project().pane_tabs.is_none();
        assert!(closed, "`y` closed nothing: {:?}", app.flash_text());
        app.see_closes_out("test");
        assert_eq!(app.unseen_everywhere(), None);
        scene.all_ended();
    });
}

/// A quit while the link stands still says that it waits for the host, and
/// `^c` leaves what runs there: named, and the next spyc's to take back.
#[test]
fn a_quit_in_a_stall_is_left_by_ctrl_c() {
    let Some(mut scene) = Scene::new("rt-quit-stall") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        let link = scene.ssh.stall_link();
        let closes = app.closes().clone();
        let interrupts = Arc::clone(&app.runtime.handover_state.interrupts);
        let ctrl_c = std::thread::spawn(move || {
            eventually("the quit to wait for the host", || {
                !closes.hosts().is_empty()
            });
            interrupts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        app.run_teardown();
        ctrl_c.join().expect("the ^c");
        let events: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
        let events = events.join("\n");
        for words in [
            "^c leaves",
            "remote host rt-quit-stall was unavailable and likely still has running jars",
            "not waited for after ^c",
        ] {
            assert!(events.contains(words), "no {words:?}: {events}");
        }
        // The quit's process would be gone by now: its last ask goes nowhere.
        scene.note_way(None, &["-o", "Port=1"]);
        scene.ssh.drop_link();
        std::mem::forget(link);
        eventually("the ask to come to nothing", || {
            !app.closes().wait().is_empty()
        });
        assert!(alive(pid), "a quit left with ^c ended its program");
        drop(app);

        let mut next = scene.app();
        next.restore_session(&manifest);
        lands_jarred(&mut next);
        assert_eq!(scene.start(1), pid, "another copy was started");
        scene.close(&mut next);
    });
}
