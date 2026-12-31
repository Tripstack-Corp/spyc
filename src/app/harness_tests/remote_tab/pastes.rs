//! Lines pasted into a tab on another host wait as a local tab's do
//! (`app::held_lines`), whichever way they come and whoever is in front there.

use super::super::held_lines::{ctrl_a, flash, tab_line};
use super::super::jar_paste::{deliver, paste};
use super::super::jar_start::script;
use super::*;
use crate::app::{PaneInput, PaneTarget};

/// A shell on the host that has its terminal raw, does `first`, says `ready`
/// and keeps what it is sent.
struct Shell<'a>(&'a Scene);

impl Shell<'_> {
    fn open(&self, app: &mut App, first: &str) {
        let dir = self.0.dir.path();
        let body = format!(
            "set -m\nstty raw -echo\n{first}\nprintf ready\nexec cat > '{}'\n",
            dir.join("got").display()
        );
        let shell = script(dir, "bash", &body);
        app.dispatch_command(&format!("tab @{} {}", self.0.name, shell.display()));
        lands_jarred(app);
    }

    fn got(&self) -> String {
        let got = std::fs::read(self.0.dir.path().join("got")).unwrap_or_default();
        String::from_utf8(got).expect("text")
    }

    /// What it was sent, once that ends with `last`. The loop goes round
    /// meanwhile, so a tab whose connection ends is taken back.
    fn got_up_to(&self, app: &mut App, last: char) -> String {
        let mut patience = crate::patience::Patience::new("the shell to read what was sent");
        while !self.got().ends_with(last) {
            super::stall::turn(app);
            patience.tick(|| {
                let pane = tabs(app).active();
                let (up, held) = (pane.jarred() && !pane.is_closed(), pane.lines_held());
                let (said, shows) = (flash(app), shown(app));
                format!(
                    "it got {:?}; connected {up}, held {held:?}, spyc says {said:?}, the tab {shows:?}",
                    self.got()
                )
            });
            std::thread::sleep(Duration::from_millis(20));
        }
        self.got()
    }
}

/// Open a shell on a host named `name`, wait till it is up, then `test`.
fn at_a_shell(name: &'static str, test: impl FnOnce(&mut App, &Shell)) {
    let Some(scene) = Scene::new(name) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let shell = Shell(scene);
        shell.open(&mut app, "");
        shows(&mut app, "ready");
        // Until then no line counts as held.
        eventually("the jar's replay to be over", || {
            app.drain_pane_output();
            tabs(&mut app).active().host.replay_ended()
        });
        test(&mut app, &shell);
        app.close_active_tab_now();
        app.see_closes_out("test");
    });
}

/// The lines the active tab holds.
fn held(app: &mut App) -> Option<usize> {
    app.drain_pane_output();
    tabs(app).active().lines_held().map(|held| held.lines)
}

/// The terminal's own paste: the tab's line says that it waits, nothing goes
/// till the chord, and what is typed meanwhile goes behind it.
#[test]
fn a_paste_into_a_remote_shell_waits_for_the_chord() {
    at_a_shell("rt-paste", |app, shell| {
        paste(app, "one\ntwo\n");
        let line = tab_line(app, 160);
        assert!(line.contains("2 lines held"), "{line:?}");
        type_into(app, b"k");
        assert_eq!(shell.got(), "", "sent at once");
        ctrl_a(app, KeyCode::Char('>'));
        assert!(flash(app).contains("sent 2 lines"), "{:?}", flash(app));
        assert_eq!(shell.got_up_to(app, 'k'), "one\ntwo\nk");
    });
}

/// A template of the user's own.
#[test]
fn a_prompt_of_several_lines_waits_in_a_remote_shell() {
    at_a_shell("rt-paste-prompt", |app, shell| {
        let prompts = &mut app.state.active_project_mut().config.prompts;
        prompts.insert("two".into(), "one\ntwo\n".into());
        let effects = app.dispatch_command("prompt two");
        deliver(app, effects);
        assert_eq!(held(app), Some(2), "sent: {:?}", shell.got());
    });
}

/// `^a P`: what a chord sends goes behind the lines that wait, not ahead.
#[test]
fn a_files_lines_go_behind_those_that_wait_in_a_remote_shell() {
    at_a_shell("rt-paste-file", |app, shell| {
        paste(app, "one\ntwo\n");
        let file = b"\x1b[200~three\nfour\n\x1b[201~".to_vec();
        let effect = Effect::SendToPane {
            target: PaneTarget::Active,
            input: PaneInput::Bytes(file),
            on_ok: None,
            err_prefix: None,
        };
        deliver(app, vec![effect]);
        assert!(held(app) > Some(2), "sent: {:?}", shell.got());
        assert_eq!(shell.got(), "");
    });
}

/// Marks that an editor asked for and left on are not the shell's.
#[test]
fn marks_another_program_left_on_dont_let_lines_into_a_remote_shell() {
    let Some(scene) = Scene::new("rt-paste-marks") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let shell = Shell(scene);
        let go = scene.dir.path().join("go");
        let editor = format!(
            "mkfifo '{go}'\nsh -c \"printf '\\\\033[?2004hediting'; : < '{go}'\"",
            go = go.display()
        );
        shell.open(&mut app, &editor);
        shows(&mut app, "editing");
        // The jar says who is in front ahead of what that printed.
        app.drain_pane_output();
        assert!(tabs(&mut app).active().bracketed_paste_enabled());
        let front = tabs(&mut app).active().foreground_pgrp();
        std::fs::write(&go, "").unwrap();
        shows(&mut app, "ready");
        eventually("the shell to be in front again", || {
            app.drain_pane_output();
            tabs(&mut app).active().foreground_pgrp() != front
        });
        paste(&mut app, "one\ntwo\n");
        assert_eq!(held(&mut app), Some(2), "sent: {:?}", shell.got());
        app.close_active_tab_now();
        app.see_closes_out("test");
    });
}

/// The connection ends with lines waiting, and they wait on once the tab is
/// back; so does what is pasted then.
#[test]
fn lines_wait_on_as_a_remote_shell_is_taken_back() {
    at_a_shell("rt-paste-back", |app, shell| {
        paste(app, "one\ntwo\n");
        crate::remote::ssh::hosts().end("rt-paste-back");
        eventually("the tab to be taken back", || {
            super::stall::turn(app);
            tabs(app).active().starting()
        });
        lands_jarred(app);
        shows(app, "ready");
        eventually("the lines to be said to wait", || held(app) == Some(2));
        paste(app, "three\n");
        assert_eq!(held(app), Some(3), "sent: {:?}", shell.got());
        assert_eq!(shell.got(), "");
    });
}

/// Lines pasted as the connection has just gone, before spyc says so, go in
/// marked once the tab is back by itself.
#[test]
fn lines_pasted_as_the_link_goes_reach_a_remote_shell_that_asked() {
    let Some(scene) = Scene::new("rt-paste-gone") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let shell = Shell(scene);
        shell.open(&mut app, "printf '\\033[?2004h'");
        shows(&mut app, "ready");
        crate::remote::ssh::hosts().end("rt-paste-gone");
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        let got = shell.got_up_to(&mut app, 'k');
        assert_eq!(got, "\x1b[200~one\ntwo\n\x1b[201~k");
        app.close_active_tab_now();
        app.see_closes_out("test");
    });
}

/// A shell there that asked for marks gets its lines at once, marked.
#[test]
fn a_remote_shell_that_asks_for_marks_gets_its_lines_at_once() {
    let Some(scene) = Scene::new("rt-paste-asks") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let shell = Shell(scene);
        shell.open(&mut app, "printf '\\033[?2004h'");
        shows(&mut app, "ready");
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        let got = shell.got_up_to(&mut app, 'k');
        assert_eq!(got, "\x1b[200~one\ntwo\n\x1b[201~k");
        app.close_active_tab_now();
        app.see_closes_out("test");
    });
}
