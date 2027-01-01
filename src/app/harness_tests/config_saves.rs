//! #2727: a config file heard of while an editor is saving it. An editor that
//! moves the old file away, empties it or writes it in pieces leaves a moment
//! when it lacks settings, which must not be taken for the file.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::broken_config::{hud, modes};
use super::jar_start::short_dir;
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
        let ctx = RunCtx::for_test();
        let now = ctx.last_refresh;
        Self { ctx, now, rc }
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

/// The project in view as a launch in its folder leaves it.
fn launched(t: &mut Three) -> Loop {
    let crate::app::bootstrap::launch::LaunchRead { reads, config, .. } =
        crate::app::bootstrap::read_at_launch(&t.x_home);
    t.app.view.config_reads = reads;
    t.app.state.active_project_mut().config = config;
    t.app.state.flash = None;
    let ctx = RunCtx::for_test();
    let now = ctx.last_refresh;
    let rc = t.home.join(".spycrc.toml");
    Loop { ctx, now, rc }
}

/// macOS may tell a new watcher of a file written just before it: the launch
/// has read that one, so it isn't read again, nor said to be. An edit is.
#[test]
fn a_file_the_launch_read_is_not_said_again() {
    for own in [false, true] {
        let config = short_dir();
        crate::state::with_config_root(config.path(), || {
            with_three(|t| {
                std::fs::write(t.home.join(".spycrc.toml"), hud("compact")).unwrap();
                if own {
                    let dir = config.path().join("projects");
                    std::fs::create_dir_all(&dir).unwrap();
                    let text = format!("home = {:?}\n", t.x_home);
                    std::fs::write(dir.join("other-name.toml"), text).unwrap();
                }
                // The other project was open before: the launch opens one alone.
                t.app.state.projects.retain(|p| p.id == t.x);
                let mut spyc = launched(t);
                spyc.hears(&mut t.app);
                let quiet = |app: &App| assert_eq!(app.flash_text(), None, "{own}");
                spyc.runs_on(&mut t.app, quiet);
                std::fs::write(&spyc.rc, "[pager]\ntab_width = 3\n").unwrap();
                spyc.hears(&mut t.app);
                spyc.runs_on(&mut t.app, |_| ());
                let said = t.app.flash_text().unwrap_or_default().to_string();
                assert!(said.starts_with("reloaded"), "{own}: {said}");
                let width = t.app.state.active_project().config.pager.tab_width;
                assert_eq!(width, 3, "{own}: an edit counts");
            });
        });
    }
}

/// As one more folder is watched the watcher may tell again of what it told
/// of before. A project's files are read as it opens, and one that closes
/// changes none.
#[test]
fn a_project_opened_or_closed_has_no_file_said_again() {
    with_three(|t| {
        std::fs::write(t.home.join(".spycrc.toml"), hud("compact")).unwrap();
        let rc = t.z_home.join(".spycrc.toml");
        std::fs::write(&rc, "[pager]\ntab_width = 3\n").unwrap();
        t.app.state.projects.retain(|p| p.id == t.x);
        let mut spyc = launched(t);
        t.app.open_project_now(&t.z_home);
        let z = t.app.state.active;
        assert_ne!(z, t.x, "premise");
        t.app.state.flash = None;
        let quiet = |app: &App| assert_eq!(app.flash_text(), None);
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, quiet);
        std::fs::remove_file(&rc).unwrap();
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, |_| ());
        let width = t.app.state.active_project().config.pager.tab_width;
        assert_ne!(width, 3, "a file that goes counts");
        t.app.close_project_now(z);
        t.app.state.flash = None;
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, quiet);
    });
}

/// A project closed and opened again has its file as it was read then, not as
/// the first time: the file going later counts.
#[test]
fn a_project_opened_again_has_its_file_read_anew() {
    with_three(|t| {
        let rc = t.z_home.join(".spycrc.toml");
        t.app.state.projects.retain(|p| p.id == t.x);
        let mut spyc = launched(t);
        t.app.open_project_now(&t.z_home);
        t.app.close_project_now(t.app.state.active);
        std::fs::write(&rc, "[pager]\ntab_width = 3\n").unwrap();
        t.app.open_project_now(&t.z_home);
        let width = |app: &App| app.state.active_project().config.pager.tab_width;
        assert_eq!(width(&t.app), 3, "premise");
        std::fs::remove_file(&rc).unwrap();
        spyc.rc = rc;
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, |_| ());
        assert_ne!(width(&t.app), 3, "a file that goes counts");
    });
}

/// Each way to save the file after the launch read it counts, whatever the time
/// the file is given: the same second, one put over it, a link's target, a file
/// that wasn't there, and a save under the launch's own read.
#[test]
fn an_edit_after_the_launch_counts_however_it_is_saved() {
    const EDIT: &str = "[pager]\ntab_width = 3\n";
    let mut missed = Vec::new();
    for how in ["same time", "put over", "link", "new", "under the read"] {
        with_three(|t| {
            let rc = t.home.join(".spycrc.toml");
            let target = t.home.join("dotfile");
            if how == "link" {
                std::fs::write(&target, hud("compact")).unwrap();
                std::os::unix::fs::symlink(&target, &rc).unwrap();
            } else if how != "new" {
                std::fs::write(&rc, hud("compact")).unwrap();
            }
            let written = |rc: &Path| std::fs::metadata(rc).and_then(|m| m.modified());
            let before = written(&rc).ok();
            t.app.state.projects.retain(|p| p.id == t.x);
            let mut spyc = launched(t);
            match how {
                "same time" => {
                    std::fs::write(&rc, EDIT).unwrap();
                    let file = std::fs::File::options().write(true).open(&rc).unwrap();
                    file.set_modified(before.unwrap()).unwrap();
                    assert_eq!(written(&rc).ok(), before, "premise");
                }
                "put over" => {
                    std::fs::write(&target, EDIT).unwrap();
                    std::fs::rename(&target, &rc).unwrap();
                }
                "link" => std::fs::write(&target, EDIT).unwrap(),
                "new" => std::fs::write(&rc, EDIT).unwrap(),
                _ => {
                    let reads = crate::app::config::ConfigReads::at_launch(&t.x_home);
                    std::fs::write(&rc, EDIT).unwrap();
                    launched(t);
                    t.app.view.config_reads = reads;
                }
            }
            spyc.hears(&mut t.app);
            spyc.runs_on(&mut t.app, |_| ());
            let said = t.app.flash_text().unwrap_or_default().to_string();
            let width = t.app.state.active_project().config.pager.tab_width;
            if !said.starts_with("reloaded") || width != 3 {
                missed.push((how, said, width));
            }
        });
    }
    assert_eq!(missed, []);
}

/// An edit of the file two projects share counts in both, and so does putting
/// back what the launch read, by hand or as the very file it was.
#[test]
fn a_shared_file_edited_and_put_back_counts_in_each_project() {
    for by_hand in [true, false] {
        with_three(|t| {
            let kept = t.home.join("kept");
            std::fs::write(t.home.join(".spycrc.toml"), hud("compact")).unwrap();
            t.app.state.projects.retain(|p| p.id == t.x);
            let mut spyc = launched(t);
            t.app.open_project_now(&t.z_home);
            let widths = |app: &App| -> Vec<_> {
                let open = app.state.open_projects();
                open.map(|p| p.config.pager.tab_width).collect()
            };
            let first = widths(&t.app);
            assert!(!first.contains(&3), "premise");
            std::fs::rename(&spyc.rc, &kept).unwrap();
            std::fs::write(&spyc.rc, "[pager]\ntab_width = 3\n").unwrap();
            spyc.hears(&mut t.app);
            spyc.runs_on(&mut t.app, |_| ());
            assert_eq!(widths(&t.app), [3; 2], "the edit");
            if by_hand {
                std::fs::write(&spyc.rc, hud("compact")).unwrap();
            } else {
                std::fs::rename(&kept, &spyc.rc).unwrap();
            }
            spyc.hears(&mut t.app);
            spyc.runs_on(&mut t.app, |_| ());
            assert_eq!(widths(&t.app), first, "put back, by hand: {by_hand}");
        });
    }
}

/// A project opens on an edit of the shared file that spyc hasn't read for the
/// others, and the old file is put back: the new project has it as well.
#[test]
fn a_shared_file_put_back_after_a_project_opened_counts() {
    with_three(|t| {
        let kept = t.home.join("kept");
        std::fs::write(t.home.join(".spycrc.toml"), hud("compact")).unwrap();
        t.app.state.projects.retain(|p| p.id == t.x);
        let mut spyc = launched(t);
        let width = |app: &App| app.state.active_project().config.pager.tab_width;
        let first = width(&t.app);
        std::fs::rename(&spyc.rc, &kept).unwrap();
        std::fs::write(&spyc.rc, "[pager]\ntab_width = 3\n").unwrap();
        t.app.open_project_now(&t.z_home);
        assert_eq!(width(&t.app), 3, "premise");
        std::fs::rename(&kept, &spyc.rc).unwrap();
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, |_| ());
        assert_eq!(width(&t.app), first);
    });
}

/// `^R` on a file the launch read, then an edit: each is read.
#[test]
fn an_edit_after_a_reload_by_hand_counts() {
    with_three(|t| {
        std::fs::write(t.home.join(".spycrc.toml"), hud("compact")).unwrap();
        t.app.state.projects.retain(|p| p.id == t.x);
        let mut spyc = launched(t);
        t.app.apply(&Action::ReloadConfig).unwrap();
        let said = t.app.flash_text().unwrap_or_default().to_string();
        assert!(said.starts_with("reloaded"), "{said:?}");
        std::fs::write(&spyc.rc, "[pager]\ntab_width = 3\n").unwrap();
        spyc.hears(&mut t.app);
        spyc.runs_on(&mut t.app, |_| ());
        assert_eq!(t.app.state.active_project().config.pager.tab_width, 3);
    });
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
