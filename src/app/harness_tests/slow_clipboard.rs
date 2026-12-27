//! "yanked" is said once the clipboard's helper has taken the text, however
//! long that takes, and a helper that never does holds up nothing.
//!
//! Each helper here is a script that waits for a `sleep` the test ends, so no
//! test measures a time.

use super::*;
use std::path::Path;
use std::time::Duration;

/// Reads once its `sleep`, whose pid is in `up`, has ended.
const SLOW: &str = "sleep 1000 & echo $! > up; wait; cat > got";

/// Reads all, and fails once its `sleep` has ended.
const STAYS: &str = "cat > got; sleep 1000 & echo $! > up; wait; exit 3";

/// Larger than any pipe holds, so a helper has all of it only by reading.
const LARGE: usize = 512 * 1024;

fn run(app: &mut App, effects: Vec<Effect>) {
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
fn with_helper(script: &str, test: impl FnOnce(&mut App, &Path)) {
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
fn said(app: &App) -> String {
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
    let stops = "if [ ! -e first ]; then echo $$ > first; kill -STOP $$; fi; cat > got";
    let mut lost = Vec::new();
    for whose in [Whose::Systems, Whose::Users] {
        with(whose, stops, |app, dir| {
            copy(app, "older", false);
            let first = pid_in(&dir.join("first"));
            crate::patience::until("it to stop", Duration::from_millis(2), || {
                crate::proc_group::any_stopped(
                    rustix::process::getpgrp().as_raw_pid().unsigned_abs(),
                ) || crate::proc_group::any_stopped(first)
            });
            std::thread::sleep(Duration::from_millis(200));
            copy(app, "newer", false);
            let came = (0..500).any(|_| {
                std::thread::sleep(Duration::from_millis(10));
                std::fs::read(dir.join("got")).is_ok_and(|got| got == b"newer")
            });
            if !came {
                lost.push(whose);
                // Not reaped while it is stopped, so the pid is still its own.
                let pid = rustix::process::Pid::from_raw(i32::try_from(first).unwrap()).unwrap();
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
        });
    }
    assert!(lost.is_empty(), "the next copy never came: {lost:?}");
}

/// A helper that stays, as `xclip -quiet` does, serves its text on when the
/// next copy fails, and then goes on by itself: how it ends is said.
#[test]
fn a_helper_that_stays_outlives_a_newer_copy_that_fails() {
    let first_stays = "if [ ! -e first ]; then : > first; cat > got; sleep 1000 & \
                       echo $! > up; wait; exit 4; else cat > no; exit 3; fi";
    for whose in [Whose::Systems, Whose::Users] {
        with(whose, first_stays, |app, dir| {
            copy(app, "older", false);
            until_said(app, "yanked");
            let sleeps = pid_in(&dir.join("up"));
            copy(app, "newer", false);
            until_said(app, "exit status: 3");
            assert!(crate::sysinfo::pid_alive(sleeps), "{whose:?}: it was ended");
            wake(sleeps);
            until_said(app, "exit status: 4");
        });
    }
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
