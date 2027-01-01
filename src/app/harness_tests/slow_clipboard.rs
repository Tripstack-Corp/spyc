//! "yanked" is said once the clipboard's helper has taken the text, however
//! long that takes, and a helper that never does holds up nothing.
//!
//! Each helper here is a script that waits for a `sleep` the test ends, so no
//! test measures a time.

use super::*;
use crate::proc_group::stopping::{Look, looks};
use std::path::Path;
use std::time::Duration;

/// Reads once its `sleep`, whose pid is in `up`, has ended.
const SLOW: &str = "sleep 1000 & echo $! > up; wait; cat > got";

/// Reads all, and fails once its `sleep` has ended.
const STAYS: &str = "cat > got; sleep 1000 & echo $! > up; wait; exit 3";

/// Larger than any pipe holds, so a helper has all of it only by reading.
const LARGE: usize = 512 * 1024;

pub(super) fn run(app: &mut App, effects: Vec<Effect>) {
    use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend, layout::Rect};
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(crate::term_out::TermOut::default()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
        },
    )
    .unwrap();
    let fg = crate::app::ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    };
    app.run_effects(effects, &mut terminal, &fg);
}

/// Whose the program is that a copy runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The system's, as `pbcopy` is.
    Systems,
    /// The user's: `[clipboard] command` or `$SPYC_CLIPBOARD`.
    Users,
}

/// An app in a folder of its own, whose clipboard helper is `script`, run there.
pub(super) fn with_helper(script: &str, test: impl FnOnce(&mut App, &Path)) {
    with(Whose::Systems, script, test);
}

/// [`with_helper`], as the system's or the user's.
fn with(whose: Whose, script: &str, test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let stub = dir.join("helper.sh");
    let script = format!("cd '{}'\n{script}\n", dir.display());
    crate::fork_lock::write_file(&stub, script).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let users = format!("/bin/sh {}", stub.display());
        let command = (whose == Whose::Users).then_some(users);
        crate::envset::set("SPYC_CLIPBOARD", &command.unwrap_or_default());
        crate::clipboard::with_clipboard_override(&stub, || {
            let mut app = App::test_app(dir.to_path_buf());
            app.view.is_ssh = false;
            test(&mut app, dir);
        });
    });
}

/// `y` in a pager, and `yf` on the list: where each says how it went.
fn copy(app: &mut App, text: &str, in_a_pager: bool) {
    let effect = if in_a_pager {
        app.set_pager(PagerView::new_plain("a.txt", vec!["text".to_owned()]));
        Effect::CopyToPagerClipboard {
            text: text.to_owned(),
            ok_msg: "yanked source to clipboard".to_owned(),
        }
    } else {
        Effect::CopyToClipboard {
            text: text.to_owned(),
            ok: crate::app::effect::ClipMsg::Prompt,
        }
    };
    run(app, vec![effect]);
}

/// What spyc says now, in the pager if one is open.
pub(super) fn said(app: &App) -> String {
    let pager = app.view.project().pager.as_ref();
    let said = match pager {
        Some(view) => view.flash.as_deref(),
        None => app.flash_text(),
    };
    said.unwrap_or_default().to_owned()
}

fn until_said(app: &mut App, what: &str) {
    crate::patience::until(what, Duration::from_millis(2), || {
        app.apply_clipboard_writes();
        said(app).contains(what)
    });
}

fn pid_in(path: &Path) -> u32 {
    let mut pid = None;
    crate::patience::until("the helper's pid", Duration::from_millis(2), || {
        let said = std::fs::read_to_string(path).unwrap_or_default();
        pid = said.trim().parse().ok().filter(|_| said.ends_with('\n'));
        pid.is_some()
    });
    pid.unwrap()
}

/// End the `sleep` a helper waits for, so that it goes on.
fn wake(sleeps: u32) {
    let pid = rustix::process::Pid::from_raw(i32::try_from(sleeps).unwrap()).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
}

/// A helper that is slow to read, as `pbcopy` is on a busy machine, gets all of
/// the text, and only then is it said to be yanked.
#[test]
fn a_slow_helper_gets_the_text_and_yanked_is_said_once_it_has() {
    let mut wrong = Vec::new();
    for in_a_pager in [true, false] {
        for len in [10, LARGE] {
            let text = "x".repeat(len);
            with_helper(SLOW, |app, dir| {
                copy(app, &text, in_a_pager);
                let case = format!("pager {in_a_pager}, {len} bytes");
                if said(app).contains("yanked") {
                    wrong.push(format!("{case}: yanked before the helper was up"));
                }
                let sleeps = pid_in(&dir.join("up"));
                // Longer than a helper was once given.
                std::thread::sleep(Duration::from_millis(400));
                app.apply_clipboard_writes();
                let now = said(app);
                if now.contains("yanked") || now.contains("clipboard:") {
                    wrong.push(format!("{case}: {now:?} before the helper read"));
                }
                wake(sleeps);
                if wrong.is_empty() {
                    until_said(app, "yanked");
                    let got = std::fs::read_to_string(dir.join("got")).unwrap();
                    assert!(got == text, "{case}: {} bytes came", got.len());
                }
            });
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A helper that never reads is never said to have the text. The next copy ends
/// it, and what a script of the user's runs with it, and is the one that comes.
#[test]
fn the_next_copy_ends_a_helper_that_never_reads_and_comes_itself() {
    let stuck = "if [ ! -e first ]; then sleep 1000 & echo $! > first; wait; fi\ncat > got";
    let kinds = [Whose::Systems, Whose::Users];
    for (whose, len) in kinds.into_iter().flat_map(|w| [(w, 10), (w, LARGE)]) {
        with(whose, stuck, |app, dir| {
            copy(app, &"x".repeat(len), true);
            let sleeps = pid_in(&dir.join("first"));
            std::thread::sleep(Duration::from_millis(200));
            app.apply_clipboard_writes();
            assert!(said(app).starts_with("copying"), "{}", said(app));
            copy(app, "the newest", true);
            until_said(app, "yanked");
            assert_eq!(std::fs::read(dir.join("got")).unwrap(), b"the newest");
            crate::patience::until("its program to end", Duration::from_millis(2), || {
                !crate::sysinfo::pid_alive(sleeps)
            });
        });
    }
}

/// A helper that stays, as an X11 one can to serve the text, has it once it has
/// read it all; one that then ends badly takes that back.
#[test]
fn a_helper_that_stays_has_the_text_once_it_has_read_it() {
    for len in [10, LARGE] {
        with_helper(STAYS, |app, dir| {
            copy(app, &"x".repeat(len), false);
            until_said(app, "yanked");
            wake(pid_in(&dir.join("up")));
            until_said(app, "clipboard: /bin/sh exited unsuccessfully");
        });
    }
}

/// The end of spyc ends a helper that hasn't read its text, lest it takes the
/// part it has for the whole, and says that the copy is lost.
#[test]
fn the_end_of_spyc_gives_up_a_text_nobody_reads() {
    for whose in [Whose::Systems, Whose::Users] {
        with(whose, SLOW, |app, dir| {
            copy(app, &"x".repeat(LARGE), false);
            let helper = pid_in(&dir.join("up"));
            assert!(app.runtime.copies.turns.end(), "the text is lost");
            crate::patience::until("the helper to end", Duration::from_millis(2), || {
                !crate::sysinfo::pid_alive(helper)
            });
        });
    }
    // One whose text is all in its pipe can still take it, but hasn't yet.
    with_helper(SLOW, |app, dir| {
        copy(app, "short", false);
        let sleeps = pid_in(&dir.join("up"));
        assert!(app.runtime.copies.turns.end(), "the user hears of it");
        wake(sleeps);
        crate::patience::until("the text", Duration::from_millis(2), || {
            std::fs::read(dir.join("got")).is_ok_and(|got| got == b"short")
        });
    });
}

/// A helper that has read an older text, but not stored it yet, never stores it
/// over a newer one.
#[test]
fn an_older_helper_ends_before_a_newer_copy_is_made() {
    let stores_late = "if [ ! -e up ]; then t=$(cat); sleep 1000 & echo $! > up; wait; \
                       printf %s \"$t\" > got; else cat > got; fi";
    with_helper(stores_late, |app, dir| {
        copy(app, "older", false);
        let sleeps = pid_in(&dir.join("up"));
        until_said(app, "yanked");
        copy(app, "newer", false);
        crate::patience::until("the older helper to end", Duration::from_millis(2), || {
            !crate::sysinfo::pid_alive(sleeps)
        });
        until_said(app, "yanked");
        assert_eq!(std::fs::read(dir.join("got")).unwrap(), b"newer");
    });
}

/// A copy made without a helper, as of an image, is newer than one a helper is
/// still given.
#[test]
fn a_copy_without_a_helper_ends_one_that_is_under_way() {
    with_helper(SLOW, |app, dir| {
        copy(app, "older", false);
        let sleeps = pid_in(&dir.join("up"));
        app.runtime.copies.turns.overtake();
        crate::patience::until("the helper to end", Duration::from_millis(2), || {
            !crate::sysinfo::pid_alive(sleeps)
        });
        assert!(!dir.join("got").exists());
    });
}

/// The system stops a program that sets the terminal's modes (`stty`, `kitten
/// clipboard`) from another process group than the terminal's, which is
/// spyc's. So the user's own command runs in spyc's.
#[test]
fn the_users_command_runs_in_the_group_that_has_the_terminal() {
    let script = "ps -o pgid= -p $$ > group; cat > got";
    with(Whose::Users, script, |app, dir| {
        copy(app, "text", false);
        until_said(app, "yanked");
        let group = std::fs::read_to_string(dir.join("group")).unwrap();
        let ours = rustix::process::getpgrp().as_raw_pid().to_string();
        assert_eq!(group.trim(), ours);
    });
}

/// A helper that is stopped, as the system stops one that sets the terminal's
/// modes while an editor has the terminal, hasn't ended: the next copy ends it
/// and comes itself.
#[test]
fn check_the_next_copy_ends_a_helper_that_is_stopped() {
    /// Ends the stopped helper if the copy after it never comes: spyc hasn't
    /// reaped it then, so the pid is still its own.
    struct Stopped(u32);
    impl Drop for Stopped {
        fn drop(&mut self) {
            if std::thread::panicking() {
                let pid = i32::try_from(self.0).ok();
                let pid = pid.and_then(rustix::process::Pid::from_raw).unwrap();
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
        }
    }
    let stops = "if [ ! -e first ]; then echo $$ > first; kill -STOP $$; fi; cat > got";
    for whose in [Whose::Systems, Whose::Users] {
        with(whose, stops, |app, dir| {
            copy(app, "older", false);
            let first = Stopped(pid_in(&dir.join("first")));
            crate::patience::until("it to stop", Duration::from_millis(2), || {
                crate::proc_group::has_stopped(first.0)
            });
            copy(app, "newer", false);
            let came = format!("{whose:?}: the next copy to come");
            crate::patience::until(&came, Duration::from_millis(2), || {
                std::fs::read(dir.join("got")).is_ok_and(|got| got == b"newer")
            });
        });
    }
}

/// A helper that stays, as `xclip -quiet` does, serves its text on when the
/// next copy fails, and then goes on by itself: how it ends is said.
#[test]
fn a_helper_that_stays_outlives_a_newer_copy_that_fails() {
    outlives_a_newer_copy_that_fails(|_| None);
}

/// A machine that is busy can be slow to stop it.
#[test]
fn a_helper_that_waits_its_turn_to_stop_outlives_a_newer_copy_that_fails() {
    outlives_a_newer_copy_that_fails(|helper| {
        let mut looks = 0;
        let waits = Look {
            holds: false,
            ran: Some(7),
        };
        Some(looks::say(helper, move || {
            looks += 1;
            (looks < 300).then_some(waits)
        }))
    });
}

/// A stop can be lost, as macOS loses one to a program that is just starting.
#[test]
fn a_helper_whose_stop_is_lost_outlives_a_newer_copy_that_fails() {
    outlives_a_newer_copy_that_fails(|helper| {
        let mut is_first = true;
        Some(looks::say(helper, move || {
            if std::mem::take(&mut is_first) {
                let pid = i32::try_from(helper).unwrap();
                let pid = rustix::process::Pid::from_raw(pid).unwrap();
                rustix::process::kill_process(pid, rustix::process::Signal::CONT).unwrap();
            }
            None
        }))
    });
}

/// `slows` has the looks at the older helper, whose pid it is given, say
/// something else than what is there.
fn outlives_a_newer_copy_that_fails(slows: impl Fn(u32) -> Option<looks::Said>) {
    let first_stays = "if [ ! -e first ]; then echo $$ > first; cat > got; \
                       sleep 1000 & echo $! > up; wait; exit 4; else cat > no; exit 3; fi";
    for whose in [Whose::Systems, Whose::Users] {
        with(whose, first_stays, |app, dir| {
            copy(app, "older", false);
            until_said(app, "yanked");
            let sleeps = pid_in(&dir.join("up"));
            let _slowed = slows(pid_in(&dir.join("first")));
            copy(app, "newer", false);
            until_said(app, "exit status: 3");
            assert!(crate::sysinfo::pid_alive(sleeps), "{whose:?}: it was ended");
            wake(sleeps);
            until_said(app, "exit status: 4");
        });
    }
}

/// One that has read its text and doesn't stop, whether it waits for something
/// or runs on, is ended for the next copy, which comes.
#[test]
fn the_next_copy_ends_a_helper_that_never_stops() {
    let first_stays = "if [ ! -e first ]; then echo $$ > first; cat > no; \
                       sleep 1000 & echo $! > up; wait; else cat > got; fi";
    for whose in [Whose::Systems, Whose::Users] {
        for runs in [false, true] {
            with(whose, first_stays, |app, dir| {
                copy(app, "older", false);
                until_said(app, "yanked");
                let sleeps = pid_in(&dir.join("up"));
                let mut ran = 0;
                let _goes_on = looks::say(pid_in(&dir.join("first")), move || {
                    ran += 1;
                    Some(Look {
                        holds: false,
                        ran: runs.then_some(ran),
                    })
                });
                copy(app, "newer", false);
                let came = format!("{whose:?}, runs {runs}: the next copy");
                crate::patience::until(&came, Duration::from_millis(2), || {
                    std::fs::read(dir.join("got")).is_ok_and(|got| got == b"newer")
                });
                let ended = format!("{whose:?}, runs {runs}: the older one's end");
                crate::patience::until(&ended, Duration::from_millis(2), || {
                    !crate::sysinfo::pid_alive(sleeps)
                });
            });
        }
    }
}

/// spyc can end while a helper that serves a text is slow to stop: the copy it
/// was stopped for is lost, and it goes on.
#[test]
fn a_helper_slow_to_stop_goes_on_as_spyc_ends() {
    with_helper(STAYS, |app, dir| {
        copy(app, "older", false);
        until_said(app, "yanked");
        let sleeps = pid_in(&dir.join("up"));
        let (looked, looks_at_it) = std::sync::mpsc::channel();
        let _waits = looks::say(sleeps, move || {
            let _ = looked.send(());
            Some(Look {
                holds: false,
                ran: Some(7),
            })
        });
        copy(app, "newer", false);
        looks_at_it.recv().unwrap();
        assert!(app.runtime.copies.turns.end(), "the newer copy is lost");
        let mut lives = true;
        crate::patience::until("it to go on", Duration::from_millis(2), || {
            lives = crate::sysinfo::pid_alive(sleeps);
            !lives || !crate::proc_group::has_stopped(sleeps)
        });
        assert!(lives, "it was ended");
        wake(sleeps);
    });
}

/// `:upgrade` puts a new spyc in this one's place as soon as the copies are ended,
/// and nothing continues a helper that is stopped then. So a command that can't be
/// stopped, whose copy is lost, is ended in time for the older one to go on.
#[test]
fn an_older_helper_goes_on_before_the_end_of_spyc_is_over() {
    let second_never_reads = "n=1; [ -e first ] && n=2; : > first; [ $n = 1 ] && cat > got; \
                              echo $$ > sh$n; sleep 1000 & echo $! > up$n; wait";
    with(Whose::Users, second_never_reads, |app, dir| {
        copy(app, "older", false);
        until_said(app, "yanked");
        let older = pid_in(&dir.join("up1"));
        copy(app, &"x".repeat(LARGE), false);
        let _never_stops = looks::say(pid_in(&dir.join("sh2")), || {
            // As long as a look can take on a machine that is busy.
            std::thread::sleep(Duration::from_millis(1));
            Some(Look {
                holds: false,
                ran: None,
            })
        });
        pid_in(&dir.join("up2"));
        let is_stopped = || crate::proc_group::has_stopped(older);
        assert!(is_stopped(), "premise: it is stopped for the newer copy");
        assert!(app.runtime.copies.turns.end(), "the newer copy is lost");
        let was_stopped = is_stopped();
        crate::patience::until("it to go on", Duration::from_millis(2), || !is_stopped());
        assert!(crate::sysinfo::pid_alive(older), "it was ended");
        wake(older);
        assert!(!was_stopped, "it was still stopped as spyc ended");
    });
}

/// With `via = "both"` the terminal has the newer text as soon as it is sent it,
/// so an older helper ends, whatever becomes of the newer one's.
#[test]
fn a_copy_the_terminal_has_ends_an_older_helper() {
    let first_stays = "if [ ! -e up ]; then cat > got; sleep 1000 & echo $! > up; wait; \
                       else cat > no; exit 3; fi";
    with_helper(first_stays, |app, dir| {
        copy(app, "older", false);
        until_said(app, "yanked");
        let sleeps = pid_in(&dir.join("up"));
        app.state.active_project_mut().config.clipboard.via = crate::config::ClipboardVia::Both;
        copy(app, "newer", false);
        crate::patience::until("the older helper to end", Duration::from_millis(2), || {
            !crate::sysinfo::pid_alive(sleeps)
        });
    });
}

/// While a newer copy is under way, an older helper that has read its text
/// but not stored it can't store it.
#[test]
fn an_older_helper_stores_nothing_while_a_newer_copy_is_under_way() {
    let each_waits = "n=1; [ -e up1 ] && n=2; t=$(cat); sleep 1000 & echo $! > up$n; wait; \
                      printf %s \"$t\" >> got";
    for whose in [Whose::Systems, Whose::Users] {
        with(whose, each_waits, |app, dir| {
            copy(app, "older", false);
            let older = pid_in(&dir.join("up1"));
            until_said(app, "yanked");
            copy(app, "newer", false);
            let newer = pid_in(&dir.join("up2"));
            // One that was ended already has no `sleep` left to end.
            let pid = rustix::process::Pid::from_raw(i32::try_from(older).unwrap()).unwrap();
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
            std::thread::sleep(Duration::from_millis(100));
            wake(newer);
            crate::patience::until("the newer text", Duration::from_millis(2), || {
                dir.join("got").exists()
            });
            crate::patience::until("the older to end", Duration::from_millis(2), || {
                !crate::sysinfo::pid_alive(older)
            });
            assert_eq!(
                std::fs::read(dir.join("got")).unwrap(),
                b"newer",
                "{whose:?}"
            );
        });
    }
}

/// With `via = "both"`, a copy too large for the terminal reaches only this
/// machine's clipboard, and what is said once it has says so (#2793).
#[test]
fn a_copy_too_large_for_the_terminal_with_both_says_where_it_went() {
    let text = "x".repeat(LARGE);
    let mut wrong = Vec::new();
    for in_a_pager in [true, false] {
        with_helper("cat > got", |app, _| {
            app.state.active_project_mut().config.clipboard.via = crate::config::ClipboardVia::Both;
            copy(app, &text, in_a_pager);
            until_said(app, "yanked");
            let now = said(app);
            if !now.contains("this machine") || !now.contains("too large") {
                wrong.push(format!("pager {in_a_pager}: {now:?}"));
            }
        });
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// With `via = "both"`, a copy too large for the terminal that this machine's
/// helper fails too gives both reasons: the helper's alone would send a user
/// over SSH to mend a clipboard there (#2793).
#[test]
fn a_copy_that_neither_way_of_both_takes_says_why_of_each() {
    let text = "x".repeat(LARGE);
    let mut wrong = Vec::new();
    for in_a_pager in [true, false] {
        with_helper("cat > got; exit 3", |app, _| {
            app.state.active_project_mut().config.clipboard.via = crate::config::ClipboardVia::Both;
            copy(app, &text, in_a_pager);
            until_said(app, "clipboard: ");
            let now = said(app);
            if !now.contains("exit status: 3") || !now.contains("too large") {
                wrong.push(format!("pager {in_a_pager}: {now:?}"));
            }
        });
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
