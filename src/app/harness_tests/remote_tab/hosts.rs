//! A host's connection as the user ends it and makes it again, and what the
//! picker says of a real one (`Space h`, #2182).

use super::super::jar_orphans::run;
use super::super::projects_open::leader;
use super::stall::turn;
use super::*;

/// Go round the loop until `host`'s row in `:remote list` says `words`.
fn row_says(app: &mut App, host: &str, words: &str) {
    let mut patience = crate::patience::Patience::new(format!("{host}'s row to say {words:?}"));
    loop {
        turn(app);
        app.apply_remote_outcomes();
        app.clear_pager();
        app.dispatch_command("remote list");
        let row = row(app, host);
        app.clear_pager();
        if row.contains(words) {
            return;
        }
        patience.tick(|| format!("it says {row:?}, and spyc {:?}", app.flash_text()));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `host`'s row in the list in view.
fn row(app: &App, host: &str) -> String {
    let pager = app.view.project().pager.as_ref();
    let lines = pager.map(|p| p.lines.iter().map(ToString::to_string));
    let mut lines = lines.into_iter().flatten();
    lines.find(|l| l.contains(host)).unwrap_or_default()
}

/// `:remote disconnect` on a host with a tab, as far as its question.
fn asked(app: &mut App, name: &str) -> String {
    let fx = app.dispatch_command(&format!("remote disconnect {name}"));
    assert!(fx.is_empty(), "it was cut unasked: {fx:?}");
    let Mode::Prompting(asked) = &mut app.state.mode else {
        panic!("it didn't ask: {:?}", app.flash_text());
    };
    asked.answered_by = crate::app::unseen_ends::AnsweredBy::Any;
    asked.prefix.clone()
}

/// The key `c`, its effects run.
fn answer(app: &mut App, c: char) {
    let fx = app.handle_key(key(c)).expect("a key");
    run(app, fx);
}

/// Go round the loop until the active tab says that its host is disconnected.
fn says_disconnected(app: &mut App, host: &str) {
    let words = format!("You disconnected {host}");
    let mut patience = crate::patience::Patience::new("the tab to say it is disconnected");
    while !shown(app).contains(&words) {
        turn(app);
        let said = shown(app);
        patience.tick(|| format!("it says {said:?}"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A disconnect asks, saying what it cuts, and the tab stays, saying so. Its
/// program runs on, and nothing connects the host again until the user does:
/// then the same program is back.
#[test]
fn a_disconnected_host_stays_so_until_the_user_connects_it() {
    let Some(scene) = Scene::new("rt-cut") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        row_says(&mut app, "rt-cut", "connected");
        row_says(&mut app, "rt-cut", "1 tab");

        let words = asked(&mut app, "rt-cut");
        assert!(words.contains("1 tab"), "{words}");
        answer(&mut app, 'n');
        assert!(crate::remote::ssh::hosts().connected("rt-cut").is_some());

        asked(&mut app, "rt-cut");
        answer(&mut app, 'y');
        says_disconnected(&mut app, "rt-cut");
        row_says(&mut app, "rt-cut", "not connected");
        assert!(alive(pid), "a disconnect ended the program");
        // Longer than the pause before a second try at a host that is away, and
        // past a try that others ask for.
        for turns in 0..125 {
            if turns == 60 {
                crate::remote::ssh::hosts().hurry("rt-cut");
            }
            turn(&mut app);
            assert!(tabs(&mut app).active().starting(), "it came back by itself");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(crate::remote::ssh::hosts().connected("rt-cut").is_none());

        // `^a R` on the tab is one way to connect it; the program is the same.
        assert!(!restart(&mut app), "it asked to start another");
        lands_jarred(&mut app);
        assert_eq!(scene.start(1), pid);
        scene.close(&mut app);
    });
}

/// A disconnect of a host with nothing on it asks nothing.
#[test]
fn a_host_with_nothing_on_it_is_disconnected_unasked() {
    let Some(scene) = Scene::new("rt-cut-bare") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.tab(&mut app);
        scene.close(&mut app);
        row_says(&mut app, "rt-cut-bare", "connected");
        leader(&mut app, 'h');
        let fx = app.handle_key(key('D')).expect("D");
        assert!(matches!(app.state.mode, Mode::Normal), "it asked");
        run(&mut app, fx);
        row_says(&mut app, "rt-cut-bare", "not connected");
    });
}

/// A new tab there puts the host on the project's list, and is the user's word
/// for connecting it again.
#[test]
fn a_new_tab_connects_a_disconnected_host() {
    let Some(scene) = Scene::new("rt-cut-new") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        asked(&mut app, "rt-cut-new");
        answer(&mut app, 'y');
        says_disconnected(&mut app, "rt-cut-new");
        app.dispatch_command("tab @rt-cut-new exec cat");
        land(&mut app);
        assert!(tabs(&mut app).active().jarred(), "{}", shown(&mut app));
        app.close_active_tab_now();
        // The first tab is back too.
        lands_jarred(&mut app);
        assert_eq!(scene.start(1), pid);
        app.dispatch_command("remote list");
        let pager = app.view.project().pager.as_ref().expect("a list");
        assert_eq!(pager.lines[0].to_string(), "This project's hosts");
        app.clear_pager();
        scene.close(&mut app);
    });
}
