//! The tabs a copy of a session keeps saved, unopened, because spyc can't
//! start their codex again: one given a prompt, a `codex exec`, a command it
//! can't rebuild, a home it never learned. Their programs run on in the
//! original's jars, and nothing the copy keeps leads back to one of those, not
//! once `Space x` and `Space j`, a handover or a crash has it read its own
//! record. The original takes them all back.

use super::super::jar_orphans::{look, offering};
use super::super::projects_close::leader_from_pane;
use super::super::projects_open::{Three, leader, with_three};
use super::unclaimed::Blocked;
use super::*;
use crate::pane::jar::start_mark::AskedMarks;
use crate::state::sessions::{Judged, Manifest};
use std::collections::HashSet;

/// Each codex: its arguments, whether its home is known, and why a restore
/// leaves it unopened.
const CODEXES: [(&str, bool, &str); 4] = [
    ("'fix it'", true, "initial prompts"),
    ("exec 'fix it'", true, "non-interactive"),
    ("--model a --model b", true, "repeated option --model"),
    ("", false, "Codex home was not captured"),
];

/// How a restore comes to make a copy.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Made {
    /// No claim could be made, the original's spyc gone.
    Unclaimed,
    /// The original's spyc ran then, and has gone since.
    WhileItRan,
}

const MADE: [Made; 2] = [Made::Unclaimed, Made::WhileItRan];

/// A session of a program's tab and one of each of [`CODEXES`], in jars.
struct Original {
    spyc: Option<App>,
    saved: Manifest,
    jars: Vec<PathBuf>,
    _ends: Vec<Ended>,
}

impl Original {
    fn runs_in(dir: &Path) -> Self {
        let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let body = format!("echo $$ >> '{}'\nexec cat\n", dir.join("pid").display());
        let codex = super::super::jar_start::script(&bin, "codex", &body);
        let codexes = CODEXES.map(|(args, home, _)| (format!("{} {args}", codex.display()), home));
        let commands = std::iter::once((marking(dir), false)).chain(codexes);
        let (mut jars, mut ends) = (Vec::new(), Vec::new());
        for (n, (command, home)) in commands.enumerate() {
            assert!(app.open_pane_tab_in(command.trim(), dir));
            land(&mut app);
            eventually("its program started", || starts(dir).len() == n + 1);
            tabs(&mut app).active_info_mut().codex_home = home.then(|| dir.to_path_buf());
            let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
            let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
            ends.push(Ended {
                jar: rustix::process::Pid::from_raw(jar).unwrap(),
                program: starts(dir)[n],
            });
            jars.push(socket);
        }
        let mut saved = app.build_manifest();
        left_by_a_gone_spyc(&mut saved);
        crate::state::sessions::save_session(&saved).unwrap();
        Self {
            spyc: Some(app),
            saved,
            jars,
            _ends: ends,
        }
    }

    /// Its spyc crashes, if it hasn't; its programs run on.
    fn spyc_goes(&mut self) {
        let Some(mut app) = self.spyc.take() else {
            return;
        };
        let gone = app.runtime.project_mut().pane_tabs.take().unwrap();
        for tab in gone.tabs() {
            tab.pane.host.sever_jar();
        }
        drop(gone);
        eventually("the jars to have no owner", || self.unowned());
    }

    fn unowned(&self) -> bool {
        self.jars.iter().all(|jar| owner_none(jar))
    }

    /// `app` restores it as a copy, and then its spyc has gone.
    fn copied_into(&mut self, app: &mut App, made: Made) {
        if made == Made::Unclaimed {
            self.spyc_goes();
            let _blocked = Blocked::claims();
            app.restore_session(&self.saved);
        } else {
            let runs = Judged::running(&self.saved);
            app.restore_session_judged(&self.saved, &runs, &HashSet::new(), AskedMarks::default());
        }
        assert_ne!(app.state.session_id, Some(self.saved.id), "premise: a copy");
        settled(app);
        self.spyc_goes();
    }

    /// The copy in `app` has none of its jars and keeps nothing that names
    /// one; each codex's tab is unopened there, for its own reason.
    fn is_left_alone_by(&self, app: &mut App, dir: &Path, when: &str) {
        settled(app);
        let back = taken_back(app);
        assert!(
            !back.contains(&true),
            "{when}: took the original's: {back:?}"
        );
        assert!(self.unowned(), "{when}: an original's jar has an owner");
        assert_eq!(starts(dir).len(), CODEXES.len() + 1, "{when}: started one");
        let kept = &app.state.active_project().deferred_tabs;
        assert_eq!(kept.len(), CODEXES.len(), "{when}");
        for (kept, (args, _, why)) in kept.iter().zip(CODEXES) {
            assert!(kept.reason.contains(why), "{when}, {args}: {}", kept.reason);
        }
        names_none(app, when);
    }

    /// Its own restore has each program back, none started again.
    fn comes_back_whole(&self, dir: &Path) {
        let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&self.saved);
        settled(&mut app);
        assert_eq!(app.state.session_id, Some(self.saved.id), "a copy again");
        assert_eq!(taken_back(&mut app), [true; CODEXES.len() + 1]);
        assert_eq!(starts(dir).len(), CODEXES.len() + 1);
        assert!(starts(dir).into_iter().all(alive), "a copy ended one");
    }
}

/// No tab in `app`'s save names a jar, nor an id that a jar goes by.
fn names_none(app: &mut App, when: &str) {
    let saved = app.build_manifest();
    for tab in saved.projects.iter().flat_map(|p| &p.tabs) {
        assert_eq!(tab.jar_socket, None, "{when}: {}", tab.command);
        assert_eq!(tab.jar_process, None, "{when}: {}", tab.command);
        assert!(
            !tab.unopened || tab.pane_id.is_empty(),
            "{when}: {}",
            tab.command
        );
    }
}

/// The marks in `dir` that a spyc starts or asks a jar.
fn starts_marked(dir: &Path) -> Vec<PathBuf> {
    let kept = std::fs::read_dir(dir.join("tokens")).unwrap();
    (kept.map(|e| e.unwrap().path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "starting"))
        .collect()
}

/// Every tab's start in the project in view over.
fn settled(app: &mut App) {
    eventually("every tab's start to be over", || {
        app.apply_pane_starts();
        app.drain_pane_output();
        let tabs = app.runtime.project_mut().pane_tabs.as_mut();
        tabs.is_none_or(|tabs| {
            tabs.mark_exited();
            tabs.tabs().iter().all(|e| !e.pane.starting())
        })
    });
}

/// Whether each open tab of the project in view was taken back from its jar.
fn taken_back(app: &mut App) -> Vec<bool> {
    let tabs = app.runtime.project_mut().pane_tabs.as_ref();
    tabs.map_or_else(Vec::new, |tabs| {
        tabs.tabs().iter().map(|e| e.pane.adopted()).collect()
    })
}

/// The copy's project closed and opened again reads the copy's own record.
#[test]
fn a_copys_project_opened_again_takes_no_codex_of_the_originals() {
    for made in MADE {
        with_three(|t| {
            let dir = short_dir();
            std::fs::write(t.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
            let Three { app, .. } = t;
            let mut original = Original::runs_in(dir.path());
            let place = &original.spyc.as_ref().unwrap().runtime.jar_place;
            app.runtime.jar_place.clone_from(place);
            original.copied_into(app, made);
            original.is_left_alone_by(app, dir.path(), &format!("{made:?}, just made"));

            leader_from_pane(app, 'x');
            if matches!(app.state.mode, Mode::Prompting(_)) {
                app.handle_key(key('y')).unwrap();
            }
            assert_eq!(app.state.closed_projects.len(), 1, "premise: closed");
            leader(app, 'j');
            let listed = |app: &App| app.state.pending_projects.as_ref().map_or(0, Vec::len) == 2;
            assert!(app.land_closed_rows(listed), "premise: it can be reopened");
            app.handle_key(key('2')).unwrap();
            app.land_open_folders();
            original.is_left_alone_by(app, dir.path(), &format!("{made:?}, opened again"));
            original.comes_back_whole(dir.path());
        });
    }
}

/// So does a spyc that has the copy after a crash, or that it was handed to.
#[test]
fn a_copys_own_record_takes_back_no_codex_of_the_originals() {
    for made in MADE {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut original = Original::runs_in(dir.path());
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            original.copied_into(&mut app, made);
            let mut copy = app.build_manifest();
            for handed_over in [false, true] {
                if handed_over {
                    (copy.pid, copy.process_started) = (None, None);
                } else {
                    left_by_a_gone_spyc(&mut copy);
                }
                crate::state::sessions::save_session(&copy).unwrap();
                let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
                next.restore_session(&copy);
                assert_eq!(next.state.session_id, Some(copy.id), "premise: its own");
                let when = format!("{made:?}, handed over {handed_over}");
                original.is_left_alone_by(&mut next, dir.path(), &when);
            }
            original.comes_back_whole(dir.path());
        });
    }
}

/// A jar this spyc keeps for a later restore, silent as it restored a part of
/// the session, is the original's still once the session restored again is a
/// copy: the copy's tab is held as any other.
#[test]
fn a_copy_keeps_no_jar_that_didnt_answer() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut original = Original::runs_in(dir.path());
        original.spyc_goes();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let silent = Judged {
            unanswered: original.jars.iter().cloned().collect(),
            ..Judged::default()
        };
        app.restore_session_judged(
            &original.saved,
            &silent,
            &HashSet::new(),
            AskedMarks::default(),
        );
        let kept = app.state.active_project().deferred_tabs.len();
        assert_eq!(kept, CODEXES.len() + 1, "premise: it keeps them all");
        // As a save that lists them leaves the jars.
        let marks = || starts_marked(dir.path());
        for mark in marks() {
            std::fs::remove_file(mark).unwrap();
        }
        original.copied_into(&mut app, Made::Unclaimed);
        let left = marks();
        assert!(left.is_empty(), "it hides the original's jars: {left:?}");
        original.is_left_alone_by(&mut app, dir.path(), "after a silent jar");
        original.comes_back_whole(dir.path());
    });
}

/// The copy's look for jars no spyc owns knows the original by an unopened
/// tab alone, its held one closed.
#[test]
fn a_copy_with_only_unopened_tabs_of_the_originals_offers_none_of_its_jars() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut original = Original::runs_in(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        original.copied_into(&mut app, Made::Unclaimed);
        let beside = dir.path().join("beside");
        std::fs::create_dir(&beside).unwrap();
        app.close_active_tab_now();
        assert!(app.open_pane_tab_in(&marking(&beside), &beside));
        settled(&mut app);
        let mut copy = app.build_manifest();
        left_by_a_gone_spyc(&mut copy);
        crate::state::sessions::save_session(&copy).unwrap();
        let own = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        crash_away(&mut app, &own);

        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        next.restore_session(&copy);
        settled(&mut next);
        assert_eq!(
            taken_back(&mut next),
            [true],
            "premise: its own tab is back"
        );
        look(&mut next);
        assert!(!offering(&next), "it offers the original's");
        assert!(original.unowned());
        end(&mut next);
    });
}
