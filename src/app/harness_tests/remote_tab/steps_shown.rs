//! What a tab shows as it waits for its host (#2874): the steps its worker is at,
//! the bytes of the copy `ssh` has read, the spyc that still holds the jar; and
//! no timer once the tab has its program.

use std::sync::mpsc;

use spyc_jar::client::Client;
use spyc_jar::proto::{Msg, Role};

use super::super::super::run::RunCtx;
use super::super::super::scheduler::Deadline;
use super::stall::{far_socket, jar_says};
use super::*;
use crate::ui::start_steps::{Bar, Mark, StartSteps};

/// Look, as the loop does, until what the tab shows is as `wanted` says.
fn shows_steps(app: &mut App, what: &str, wanted: impl Fn(&StartSteps) -> bool) -> StartSteps {
    let mut seen = None;
    eventually(what, || {
        let mut ctx = RunCtx::for_test();
        app.settle_start_steps(ctx.last_refresh, &mut ctx);
        assert!(tabs(app).active().starting(), "it landed before: {seen:?}");
        seen.clone_from(&app.view.start_steps);
        let there = seen.as_ref().is_some_and(&wanted);
        let for_the_user = (seen.as_ref()).is_some_and(|start| start.going == "It waits for you.");
        let due = ctx.scheduler.at(Deadline::StartSteps).is_some();
        if for_the_user {
            // A look at a moment when another thread has the hosts shows what the last
            // one did and looks again: none is due once one has seen them.
            return there && !due;
        }
        assert!(
            due,
            "a frame is due while it waits for anything but the user"
        );
        there
    });
    seen.unwrap()
}

/// Once the tab has its program it shows none of this, and no frame is due.
fn lands_with_no_timer(app: &mut App) {
    lands_jarred(app);
    let mut ctx = RunCtx::for_test();
    let now = ctx.last_refresh;
    assert!(app.settle_start_steps(now, &mut ctx), "it was shown");
    assert_eq!(app.view.start_steps, None);
    assert_eq!(ctx.scheduler.at(Deadline::StartSteps), None);
    assert!(!app.settle_start_steps(now, &mut ctx), "drawn again");
}

#[test]
fn a_new_tab_shows_the_copy_of_the_programs_as_ssh_reads_them() {
    let Some(scene) = Scene::through_a_relay("rt-steps-copy") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.ssh.relay().set_round_trip(Duration::from_millis(100));
        let command = format!("tab @{} {}", scene.name, scene.noting());
        assert!(app.dispatch_command(&command).is_empty());
        let part = |start: &StartSteps| matches!(start.bar, Bar::Sent(at) if at > 0.0 && at < 1.0);
        let shown = shows_steps(&mut app, "a part of the copy to be shown", part);
        let steps: Vec<&str> = shown.steps.iter().map(|s| s.text.as_str()).collect();
        assert!(steps.contains(&"logging in with ssh"), "{steps:?}");
        assert!(
            steps.iter().any(|s| s.starts_with("asking what it is: ")),
            "{steps:?}"
        );
        assert!(
            steps.last().is_some_and(|s| s.starts_with("sending spyc")),
            "{steps:?}"
        );
        assert!(shown.going.contains(" MB sent"), "{}", shown.going);
        scene.ssh.relay().set_round_trip(Duration::ZERO);
        lands_with_no_timer(&mut app);
        scene.close(&mut app);
        app.run_teardown();
    });
}

/// How a tab that waited for its host comes to have it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comes {
    /// The user presses `^a R`.
    Restarted,
    /// The next try reaches it.
    ByItself,
    /// `ssh` would have asked for a password: `^a R` has the host tried again.
    LetIn,
}

/// A tab restored by another build while its host was away, once the host answers:
/// it shows its steps from then on, and says no more that the host is away, though
/// that build's programs still go there.
fn shows_its_steps_once_the_host_answers(name: &'static str, comes: Comes) {
    let Some(scene) = Scene::through_a_relay(name) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        for tab in tabs(&mut app).tabs() {
            tab.pane.host.sever_jar();
        }
        std::mem::forget(app);
        let keys = scene.ssh.remote_dir().with_file_name("authorized_keys");
        let was = std::fs::read_to_string(&keys).expect("the host's keys");
        if comes == Comes::LetIn {
            crate::remote::ssh::hosts().end(scene.name);
            std::fs::write(&keys, "").expect("the host's keys, emptied");
        } else {
            scene.unreachable();
        }
        let store = scene.ssh.remote_dir().join(".local/state/spyc/jar-bin");
        std::fs::remove_dir_all(&store).expect("this build goes from the host");

        let mut app = scene.app_as_noted();
        app.restore_session(&manifest);
        let why = format!("Can't reach {name}.");
        let waits = |start: &StartSteps| start.said.starts_with(&why) && start.bar == Bar::None;
        shows_steps(&mut app, "the tab to say its host is away", waits);
        let away = |app: &mut App| tabs(app).tabs()[0].host_away();
        assert!(away(&mut app), "premise: its label says so");

        scene.ssh.relay().set_round_trip(Duration::from_millis(100));
        std::fs::write(&keys, was).expect("the host's keys, as they were");
        if comes != Comes::LetIn {
            scene.note_way(None, &[]);
        }
        if comes == Comes::ByItself {
            crate::remote::ssh::hosts().hurry(scene.name);
        } else {
            restart(&mut app);
        }
        let part = |start: &StartSteps| matches!(start.bar, Bar::Sent(at) if at > 0.0 && at < 1.0);
        let shown = shows_steps(&mut app, "a part of the copy to be shown", part);
        let then = match comes {
            Comes::Restarted => "Ending this tab's program there",
            Comes::ByItself | Comes::LetIn => "Taking this tab's program back",
        };
        let said = format!("{name} answers again. {then}");
        assert!(shown.said.starts_with(&said), "{:?}", shown.said);
        let last = shown.steps.last().map(|step| step.text.as_str());
        assert!(
            last.is_some_and(|step| step.starts_with("sending spyc")),
            "{last:?}"
        );
        assert!(
            !away(&mut app),
            "its label still says that the host is away"
        );
        scene.ssh.relay().set_round_trip(Duration::ZERO);
        lands_with_no_timer(&mut app);
        assert_eq!(alive(first), comes != Comes::Restarted);
        scene.close(&mut app);
        app.run_teardown();
    });
}

#[test]
fn a_restart_of_a_tab_that_waited_for_its_host_shows_its_steps() {
    shows_its_steps_once_the_host_answers("rt-steps-again", Comes::Restarted);
}

#[test]
fn a_tab_whose_host_answers_again_shows_its_steps() {
    shows_its_steps_once_the_host_answers("rt-steps-back", Comes::ByItself);
}

#[test]
fn a_tab_whose_host_lets_the_user_in_again_shows_its_steps() {
    shows_its_steps_once_the_host_answers("rt-steps-let-in", Comes::LetIn);
}

/// A connection of this spyc's from before to a tab's jar. It speaks until it is
/// quiet, so the jar holds it however long the next one takes to ask.
struct Earlier {
    quiet: mpsc::Sender<()>,
    speaks: std::thread::JoinHandle<Client>,
}

impl Earlier {
    /// In the place of `app`'s own to its active tab's jar, by the name that one gave.
    fn in_place_of(mut app: App) -> Self {
        let socket = far_socket(&mut app);
        let far = tabs(&mut app).active_info().far.clone();
        let token = far.expect("a remote tab").token();
        let named = || jar_says(&socket, "owner_spyc").filter(|word| !word.is_empty());
        eventually("the jar to have this spyc's name", || named().is_some());
        let word = named().expect("its owner's name");
        for tab in tabs(&mut app).tabs() {
            tab.pane.host.sever_jar();
        }
        std::mem::forget(app);
        eventually("the jar to have let the tab's own go", || {
            jar_says(&socket, spyc_jar::state::OWNER_LEFT).is_some()
        });
        let wait = Duration::from_secs(20);
        let (client, _) = Client::connect(&socket, Role::Owner, wait, &token).expect("its jar");
        let (key, value) = ("owner_spyc".into(), word.clone());
        client.send(&Msg::SetInfo { key, value }).expect("its name");
        let (quiet, told) = mpsc::channel();
        let speaks = std::thread::spawn(move || {
            while told.recv_timeout(Duration::from_secs(1)) == Err(mpsc::RecvTimeoutError::Timeout)
            {
                client.send(&Msg::Ping { n: 1 }).expect("the jar holds it");
            }
            client
        });
        eventually("the jar to name it", || named().as_ref() == Some(&word));
        Self { quiet, speaks }
    }

    /// It says nothing more, as over a link that stands still: the jar lets it go at
    /// its deadline. The connection, which ends once dropped.
    fn goes_quiet(self) -> Client {
        self.quiet.send(()).expect("it speaks");
        self.speaks.join().expect("the jar held it")
    }
}

/// A jar whose last connection went quiet, as over a link that stands still, lets
/// it go only at its deadline: the tab says which spyc holds it meanwhile.
#[test]
fn a_tab_taken_back_says_which_spyc_still_holds_its_jar() {
    let Some(scene) = Scene::new("rt-steps-held") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        let earlier = Earlier::in_place_of(app);
        crate::remote::ssh::hosts().end(scene.name);
        let mut app = scene.app();
        app.restore_session(&manifest);
        let holder = format!("still held by spyc {} on ", std::process::id());
        let held = |start: &StartSteps| start.steps.iter().any(|s| s.text.starts_with(&holder));
        let shown = shows_steps(&mut app, "the holder to be named", held);
        let step = shown.steps.last().unwrap();
        assert!(step.time.contains("of at most 10 s"), "{step:?}");
        let quiet = earlier.goes_quiet();
        lands_with_no_timer(&mut app);
        drop(quiet);
        assert!(alive(pid));
        scene.close(&mut app);
        app.run_teardown();
    });
}

/// The host goes away while an earlier connection still holds the jar: the tab says
/// when it tries again, not that the jar is held, of which it hears nothing now.
#[test]
fn a_held_jar_whose_host_goes_away_is_no_step_under_way() {
    let Some(scene) = Scene::new("rt-steps-held-away") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        let earlier = Earlier::in_place_of(app);
        crate::remote::ssh::hosts().end(scene.name);
        let mut app = scene.app();
        app.restore_session(&manifest);
        let held = |start: &StartSteps| start.steps.iter().any(|s| s.text.contains("still held"));
        shows_steps(&mut app, "the holder to be named", held);
        scene.unreachable();
        crate::remote::ssh::hosts().end(scene.name);
        let why = "Can't reach rt-steps-held-away.";
        let waits = |start: &StartSteps| {
            start.said.starts_with(why) && start.going.starts_with("Next try in ")
        };
        let shown = shows_steps(&mut app, "the tab to say when it tries again", waits);
        let runs = shown.steps.iter().find(|step| step.mark == Mark::Runs);
        assert_eq!(runs, None);
        drop(earlier.goes_quiet());
        scene.note_way(None, &[]);
        crate::remote::ssh::hosts().hurry(scene.name);
        lands_with_no_timer(&mut app);
        assert!(alive(pid));
        scene.close(&mut app);
        app.run_teardown();
    });
}

/// A tab in view alone arms the clock: none for one behind another, or while the
/// pane is hidden.
#[test]
fn a_start_out_of_view_has_no_timer() {
    let Some(scene) = Scene::new("rt-steps-hidden") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        for tab in tabs(&mut app).tabs() {
            tab.pane.host.sever_jar();
        }
        std::mem::forget(app);
        scene.unreachable();
        let mut app = scene.app_as_noted();
        app.restore_session(&manifest);
        shows_steps(&mut app, "the start to be shown", |_| true);
        let armed = |app: &mut App| {
            let mut ctx = RunCtx::for_test();
            app.settle_start_steps(ctx.last_refresh, &mut ctx);
            ctx.scheduler.at(Deadline::StartSteps).is_some()
        };
        app.state.active_project_mut().pane.pane_hidden = true;
        assert!(!armed(&mut app), "hidden");
        app.state.active_project_mut().pane.pane_hidden = false;
        assert!(armed(&mut app), "premise: it still waits");
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", scene.dir.path()));
        land(&mut app);
        assert!(!armed(&mut app), "behind another tab");

        scene.note_way(None, &[]);
        crate::remote::ssh::hosts().hurry(scene.name);
        tabs(&mut app).switch_to(0);
        scene.close(&mut app);
        app.run_teardown();
    });
}
