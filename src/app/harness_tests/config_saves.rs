//! #2727: a config file heard of while an editor is saving it. An editor that
//! moves the old file away, empties it or writes it in pieces leaves a moment
//! when it lacks settings, which must not be taken for the file.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::broken_config::{hud, modes};
use super::projects_open::{Three, with_three};
use super::*;
use crate::app::FlashKind;
use crate::config::AgentHudMode;

const OFF: Option<AgentHudMode> = Some(AgentHudMode::Off);

/// The loop's passes over a config file, on a clock of the test's own.
struct Loop {
    ctx: RunCtx,
    now: Instant,
    rc: PathBuf,
}

impl Loop {
    /// `~/.spycrc.toml` holding `text`, read, and `:agent hud off` said over it.
    fn over(t: &mut Three, text: &str) -> Self {
        let rc = t.home.join(".spycrc.toml");
        std::fs::write(&rc, text).unwrap();
        t.app.reload_config();
        t.app.dispatch_command("agent hud off");
        t.app.state.flash = None;
        assert_eq!(modes(&t.app), [OFF; 2], "premise");
        Self {
            ctx: RunCtx::for_test(),
            now: Instant::now(),
            rc,
        }
    }

    /// One pass, the watcher having heard of the file.
    fn hears(&mut self, app: &mut App) {
        let event = notify::Event::new(notify::EventKind::Any).add_path(self.rc.clone());
        self.ctx.fs_pending.push(event);
        app.ingest_fs_and_maybe_refresh(self.now, &mut self.ctx);
    }

    /// The passes of the next two seconds, `each` after every one.
    fn runs_on(&mut self, app: &mut App, mut each: impl FnMut(&App)) {
        for _ in 0..40 {
            self.now += Duration::from_millis(50);
            app.ingest_fs_and_maybe_refresh(self.now, &mut self.ctx);
            each(app);
        }
    }
}

/// The file as each kind of save leaves it for a moment: gone, empty, or its
/// first half.
fn half_saved(rc: &Path, how: &str, whole: &str) {
    match how {
        "gone" => std::fs::remove_file(rc).unwrap(),
        "empty" => std::fs::write(rc, "").unwrap(),
        _ => std::fs::write(rc, &whole[..whole.find("[pane]").unwrap()]).unwrap(),
    }
}

/// A save heard of half way changes nothing until the file is whole: what was
/// said with `:agent hud off` stays, and the setting edited comes into force.
#[test]
fn a_save_heard_of_half_way_keeps_the_settings_until_it_is_whole() {
    for how in ["gone", "empty", "half"] {
        with_three(|t| {
            let mut spyc = Loop::over(t, &hud("compact"));
            let whole = format!("[pager]\ntab_width = 3\n{}", hud("compact"));
            half_saved(&spyc.rc, how, &whole);
            spyc.hears(&mut t.app);
            assert_eq!(modes(&t.app), [OFF; 2], "{how}");
            std::fs::write(&spyc.rc, &whole).unwrap();
            spyc.hears(&mut t.app);
            spyc.runs_on(&mut t.app, |app| assert_eq!(modes(app), [OFF; 2], "{how}"));
            let width = t.app.state.active_project().config.pager.tab_width;
            assert_eq!(width, 3, "{how}: the save counts");
        });
    }
}

/// A save in three pieces, each heard of: none of them counts before the last.
#[test]
fn a_file_still_changing_is_waited_for() {
    with_three(|t| {
        let mut spyc = Loop::over(t, &hud("compact"));
        let whole = format!("[pager]\ntab_width = 3\n[ui]\n{}", hud("compact"));
        for to in ["", "[pager]\n", "[pager]\ntab_width = 3\n"] {
            std::fs::write(&spyc.rc, to).unwrap();
            spyc.hears(&mut t.app);
            for _ in 0..3 {
                spyc.now += Duration::from_millis(50);
                t.app.ingest_fs_and_maybe_refresh(spyc.now, &mut spyc.ctx);
                assert_eq!(modes(&t.app), [OFF; 2], "{to:?}");
            }
        }
        std::fs::write(&spyc.rc, &whole).unwrap();
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, |app| assert_eq!(modes(app), [OFF; 2]));
        assert_eq!(t.app.state.active_project().config.pager.tab_width, 3);
    });
}

/// The control: a file deleted on purpose, or left empty, counts.
#[test]
fn a_file_that_stays_gone_or_empty_counts() {
    for how in ["gone", "empty"] {
        with_three(|t| {
            let mut spyc = Loop::over(t, &hud("compact"));
            half_saved(&spyc.rc, how, "");
            spyc.hears(&mut t.app);
            spyc.runs_on(&mut t.app, |_| ());
            assert_eq!(modes(&t.app), [None; 2], "{how}");
        });
    }
}

/// A file that stays broken is said once, however often the watcher tells of
/// it, and its settings stay. A broken file saved again is said again.
#[test]
fn a_file_that_stays_broken_is_said_once() {
    with_three(|t| {
        let mut spyc = Loop::over(t, &hud("compact"));
        let mut said = |t: &mut Three, text: Option<&str>| {
            if let Some(text) = text {
                std::fs::write(&spyc.rc, text).unwrap();
            }
            let mut times = 0;
            for _ in 0..3 {
                spyc.hears(&mut t.app);
                spyc.runs_on(&mut t.app, |_| ());
                let flash = t.app.state.flash.take();
                times += usize::from(flash.is_some_and(|f| matches!(f.kind, FlashKind::Error)));
            }
            times
        };
        assert_eq!(said(t, Some("[pane\n")), 1);
        assert_eq!(said(t, None), 0, "nothing new");
        assert_eq!(said(t, Some("[pager\n")), 1, "another mistake");
        assert_eq!(modes(&t.app), [OFF; 2]);
    });
}

/// `^R` reads what is there at once, and what the watcher tells of it after
/// that is nothing new.
#[test]
fn a_reload_by_hand_waits_for_nothing() {
    with_three(|t| {
        let mut spyc = Loop::over(t, &hud("compact"));
        std::fs::write(&spyc.rc, hud("full")).unwrap();
        t.app.apply(&Action::ReloadConfig).unwrap();
        assert_eq!(modes(&t.app), [Some(AgentHudMode::Full); 2]);
        t.app.state.flash = None;
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, |_| ());
        assert_eq!(t.app.flash_text(), None, "read again");
    });
}
