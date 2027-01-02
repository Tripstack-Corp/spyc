//! Tabs on another host through the App (#2182), on a real OpenSSH host
//! (`tests/common/ssh_host.rs`), the far side this machine with a `HOME` of its
//! own: a program that names the far one ran there. Every start's program adds
//! its pid to a file, so a second copy shows.
//!
//! Each skips, saying why, where OpenSSH can't run; on CI's Linux jobs it fails
//! instead.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, shows, tabs, type_into};
use super::*;
use crate::fork_lock::Fork as _;
use crate::pane::jar::place::HOLD;
use crate::pane::jar::test_dir::TestDir;
use crate::remote::{Alive, Failure, Source, Sources, Ssh, Target, Way};
use crate::state::sessions::{Manifest, SavedProgramState};

#[path = "../../../tests/common/ssh_host.rs"]
mod ssh_host;
use ssh_host::{Held, Setup, SshHost};

mod back;
mod beside_upgrades;
mod checker;
mod column;
mod column_check;
mod copied_paths;
mod copies;
mod dropped;
mod ended_away;
mod far_home;
mod files;
mod find;
mod had_ended;
mod hosts;
mod images;
mod jar_first;
mod joined;
mod late_answers;
mod leaving;
mod lines;
mod long_list;
mod lost_start;
mod marks;
mod moved_host;
mod moved_on;
mod name_taken;
mod named_later;
mod new_tab;
mod no_record;
mod no_room;
#[cfg(target_os = "macos")]
mod not_fetched;
mod not_from_here;
mod odd_names;
mod one_copy;
mod one_rule;
mod pastes;
mod pictures;
mod pictures_check;
mod pressed;
mod prompts;
mod read_wait;
mod refused;
mod reopened;
mod scene_ends;
mod send_path;
mod shells;
mod stall;
mod steps_shown;
mod stood_still;
mod stopped;
mod tools;
mod typed_lines;
mod typing;
mod unread;

/// This build's binaries, for this machine's own target only.
fn this_build(target: Target) -> Result<Sources, Failure> {
    let own = Target::own().expect("premise: the tests run on a target spyc ships for");
    if target != own {
        return Err(Failure::NotCarried {
            target,
            looked: PathBuf::from("/nowhere"),
        });
    }
    let jar = built_jar();
    let out = std::process::Command::new(&jar)
        .arg("build-info")
        .fork_output()
        .expect("the test's spyc-jar says its build");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines().map(str::to_string);
    Ok(Sources {
        spyc: Source::open(jar.with_file_name("spyc"))?,
        build: (
            lines.next().unwrap_or_default(),
            lines.next().unwrap_or_default(),
        ),
        jar: Source::open(jar)?,
    })
}

/// A host, an App whose configuration names it `name`, and the App's
/// directory. spyc's registry of hosts is the process's, so each test gives
/// its host a name of its own.
struct Scene {
    ssh: SshHost,
    dir: TestDir,
    name: &'static str,
    /// Seconds between the master's keepalives, `unanswered` of them ending
    /// it: spyc's own, so that a busy machine ends no connection.
    keepalive: u32,
    unanswered: u32,
}

impl Scene {
    fn new(name: &'static str) -> Option<Self> {
        Self::set_up(name, &Setup::default())
    }

    /// A scene whose host is reached through a relay, which takes its network
    /// away and gives it back.
    fn through_a_relay(name: &'static str) -> Option<Self> {
        let relay = true;
        let setup = Setup {
            relay,
            ..Setup::default()
        };
        Self::set_up(name, &setup)
    }

    /// A scene whose host's login shell runs `~/start-up` before each command.
    fn with_a_start_up_file(name: &'static str) -> Option<Self> {
        let start_up = true;
        let setup = Setup {
            start_up,
            ..Setup::default()
        };
        Self::set_up(name, &setup)
    }

    fn set_up(name: &'static str, setup: &Setup) -> Option<Self> {
        static NAMES: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
        let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
        let another = names.contains(&name);
        names.push(name);
        drop(names);
        assert!(!another, "two tests name their host {name}");
        let alive = Alive::default();
        Some(Self {
            ssh: SshHost::start_set_up(setup)?,
            dir: short_dir(),
            name,
            keepalive: alive.interval_secs,
            unanswered: alive.count,
        })
    }

    /// Have the master give up a host that says nothing for about three seconds:
    /// for a test that waits for that. A busy machine can bring it on too.
    fn giving_up_soon(mut self) -> Self {
        (self.keepalive, self.unanswered) = (1, 2);
        self
    }

    /// Run `test` with this scene's state directory, then end the host's
    /// master, however the test ends.
    fn run(mut self, test: impl FnOnce(&mut Self)) {
        let name = self.name;
        let _master = std::mem::DropGuard::new((), |()| {
            crate::remote::ssh::hosts().end(name);
        });
        let root = self.dir.path().to_path_buf();
        crate::state::with_state_root(&root, || test(&mut self));
    }

    /// The way to the host: the test's `ssh`, or `program` in its place.
    fn way(&self, program: Option<PathBuf>, more: &[&str]) -> Way {
        let client = self.ssh.client();
        let mut args = client.args;
        args.extend(more.iter().map(Into::into));
        Way {
            ssh: Ssh {
                program: program.unwrap_or(client.program),
                args,
                env: client.env,
                control_dir: self.dir.path().join("ctl"),
                alive: Alive {
                    interval_secs: self.keepalive,
                    count: self.unanswered,
                },
                compression: true,
                waits: crate::remote::Waits::default(),
            },
            alias: client.host.to_string(),
            sources: Arc::new(this_build),
        }
    }

    /// Have spyc go to the host by [`Self::way`].
    fn note_way(&self, program: Option<PathBuf>, more: &[&str]) {
        crate::remote::ssh::hosts().note_way(self.name, self.way(program, more));
    }

    /// Hold the copy of `spyc` that follows a jar to the host at its `cat -`, which
    /// nothing else there runs, until the hold is let go or dropped.
    fn holding_spyc(&self) -> Held {
        self.ssh.hold_far_back_with("cat", "-")
    }

    /// An App that knows the host.
    fn app(&self) -> App {
        self.note_way(None, &[]);
        self.app_as_noted()
    }

    /// [`Self::app`], the way to the host the test's. A jar there waits for it as long
    /// as for any spyc: on a busy machine less ends one before its tab has it (#2913).
    fn app_as_noted(&self) -> App {
        let mut app = jar_app(self.dir.path(), built_jar(), HOLD);
        (app.state.active_project_mut().config.remote.hosts)
            .insert(self.name.into(), self.ssh.client().host.to_string());
        app
    }

    /// A program that notes its pid and its `HOME`, a line each start, then
    /// echoes what is typed.
    fn noting(&self) -> String {
        format!(
            "echo \"$$ $HOME $PWD\" >> {}; exec cat",
            self.noted().display()
        )
    }

    /// [`Self::noting`] as one program, which a quit asks to end at once, as it does an
    /// agent: for a line of several its jar is asked first who is in front.
    fn noting_alone(&self) -> String {
        format!("sh -c '{}'", self.noting())
    }

    fn noted(&self) -> PathBuf {
        self.dir.path().join("noted")
    }

    /// The starts noted: each one's pid, its home and its directory.
    fn starts(&self) -> Vec<(i32, PathBuf, PathBuf)> {
        std::fs::read_to_string(self.noted())
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut words = line.split(' ');
                Some((
                    words.next()?.parse().ok()?,
                    words.next()?.into(),
                    words.next()?.into(),
                ))
            })
            .collect()
    }

    /// The pid of start `nth`, once it is noted, having run on the host.
    fn start(&self, nth: usize) -> i32 {
        eventually(&format!("start {nth} on the host"), || {
            self.starts().len() >= nth
        });
        let starts = self.starts();
        assert_eq!(starts.len(), nth, "another copy started: {starts:?}");
        let (pid, home, _) = &starts[nth - 1];
        assert_eq!(home, &self.ssh.remote_dir(), "it ran on this machine");
        *pid
    }

    /// `:tab @<host>` running [`Self::noting`], landed: its pid.
    fn tab(&self, app: &mut App) -> i32 {
        let effects = app.dispatch_command(&format!("tab @{} {}", self.name, self.noting()));
        assert!(effects.is_empty(), "{effects:?}");
        land(app);
        assert!(
            tabs(app).active().jarred(),
            "the tab didn't start: {}\n{}",
            shown(app),
            self.ssh.said()
        );
        self.start(1)
    }

    /// Kill the host's connection, and have none made again until the test
    /// notes a way.
    fn unreachable(&self) {
        self.note_way(None, &["-o", "Port=1"]);
        crate::remote::ssh::hosts().end(self.name);
    }

    /// Close the active tab once its start has landed, and wait for its end.
    fn close(&self, app: &mut App) {
        lands_jarred(app);
        app.close_active_tab_now();
        app.see_closes_out("test");
        self.all_ended();
    }

    /// No program the host ever ran for the tab runs.
    fn all_ended(&self) {
        for (pid, _, _) in self.starts() {
            eventually(&format!("program {pid} to end"), || !alive(pid));
        }
    }
}

/// Land what lands until the active tab's own start has: an earlier one's may
/// land first, and is ended.
fn lands_jarred(app: &mut App) {
    eventually("the tab's own start to land", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
    let said = shown(app);
    assert!(tabs(app).active().jarred(), "it didn't start: {said}");
}

/// `^a R` on the active tab as the user presses it, `y` given when it asks;
/// whether it asked.
fn restart(app: &mut App) -> bool {
    app.state.flash = None;
    tabs(app).active_mut().try_harvest_exit_status();
    app.restart_active_tab();
    let asked =
        matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane));
    if asked {
        // A held tab's question takes no key from before it is shown.
        app.note_frame_drawn(app.runtime.inputs_handled);
        app.runtime.inputs_handled += 1;
        app.handle_key(key('y')).expect("answer y");
    }
    let said = app.flash_text().unwrap_or_default();
    assert!(!super::never_twice::says_refused(said), "refused: {said}");
    asked
}

fn alive(pid: i32) -> bool {
    crate::running::runs(pid)
}

fn shown(app: &mut App) -> String {
    app.drain_pane_output();
    let said = tabs(app)
        .active()
        .with_screen(crate::pane::engine::TerminalScreen::contents);
    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The host the active tab goes by.
fn host_of(app: &mut App) -> Option<String> {
    let far = tabs(app).active_info().far.as_ref();
    far.map(|far| far.host.clone())
}

/// The threads a restore has a tab's folder and its project looked at on, before
/// it starts the tab (`session_restore/waiting.rs`).
const LOOKS: usize = 2;

/// The active tab's record in a save.
fn saved(app: &mut App) -> (Manifest, crate::state::sessions::SavedTab) {
    let mut manifest = app.build_manifest();
    left_by_a_gone_spyc(&mut manifest);
    let tab = manifest.projects[0].tabs[0].clone();
    (manifest, tab)
}

/// A save names the active tab as one on `host`, for this build and for a
/// 3.0 spyc, and as nothing a restore here could start or take back.
fn saved_as_remote(app: &mut App, host: &str) {
    let (_, tab) = saved(app);
    let remote = tab.remote.as_ref().map(|r| r.host.as_str());
    assert_eq!(remote, Some(host), "saved as a local tab: {tab:?}");
    assert_eq!(
        tab.copy_of.as_deref(),
        Some(host),
        "no mark for 3.0: {tab:?}"
    );
    assert_eq!(
        (&tab.jar_socket, &tab.jar_process, &tab.jar_program),
        (&None, &None, &None),
        "a jar of this machine's: {tab:?}"
    );
}

/// `:tab @<host>` runs its program in the home directory there, what is typed
/// comes back, the divider names the host, and closing it ends the program.
#[test]
fn a_remote_tab_runs_in_the_hosts_home_and_ends_with_its_close() {
    let Some(scene) = Scene::new("rt-home") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let (_, _, cwd) = scene.starts().remove(0);
        // On macOS a temporary folder is behind a symlink.
        let real = |dir: PathBuf| dir.canonicalize().unwrap();
        assert_eq!(
            real(cwd),
            real(scene.ssh.remote_dir()),
            "not in the far home"
        );
        type_into(&mut app, b"typed there\r");
        shows(&mut app, "typed there");
        let info = tabs(&mut app).active_info();
        assert_eq!(info.shown_label(), "echo@rt-home");
        let far = info.far.as_ref().map(|far| far.host.as_str());
        let divider = crate::app::render::chrome::shown_cwd(far, &info.cwd);
        assert_eq!(divider, "rt-home:~");
        saved_as_remote(&mut app, "rt-home");
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(!alive(pid), "closing the tab left its program");
        assert_eq!(scene.starts().len(), 1);
    });
}

/// #2785: a shutdown ends a tab's program on its host as `:q` does, so its question
/// names that tab beside those of this machine.
#[test]
fn a_shutdown_names_a_tab_on_a_host() {
    let Some(scene) = Scene::new("rt-shut") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let far = scene.tab(&mut app);
        let dir = scene.dir.path().to_path_buf();
        assert!(app.open_pane_tab_in("cat", &dir), "a tab of this machine");
        land(&mut app);
        let own = i32::try_from(std::process::id()).unwrap();
        let mut named = crate::pane::jar::shutdown::owned_in(&dir.join("spyc/jars"), own).tabs;
        let told = super::file_work::told_unfinished(&mut app);
        named.extend(serde_json::from_value::<Vec<String>>(told).unwrap());
        app.run_teardown();
        assert!(!alive(far), "premise: the quit ends it");
        let names = |what: &str| named.iter().any(|tab| tab.contains(what));
        assert!(names("cat"), "premise: a tab of this machine: {named:?}");
        assert!(names("@rt-shut"), "it ends unnamed: {named:?}");
    });
}

/// The first tab on a host puts spyc's build there, whatever else that host is writing:
/// its `sync` of every disk, which here never ends, holds up no tab.
#[test]
fn a_host_busy_writing_holds_up_no_first_tab() {
    let Some(scene) = Scene::new("rt-busy") else {
        return;
    };
    scene.run(|scene| {
        let _held = scene.ssh.hold_far("sync", "[ $# = 0 ] || exit 0");
        let mut app = scene.app();
        scene.tab(&mut app);
        scene.close(&mut app);
    });
}

/// `^a R` on a live remote tab ends its program there and starts it there
/// again, and on an ended one starts it there; the tab keeps its host.
#[test]
fn a_restart_of_a_remote_tab_starts_it_on_its_host_again() {
    let Some(scene) = Scene::new("rt-again") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        assert!(restart(&mut app), "a live program ended unasked");
        land(&mut app);
        let second = scene.start(2);
        assert!(!alive(first), "the first copy runs beside the second");
        assert_eq!(host_of(&mut app).as_deref(), Some("rt-again"));
        type_into(&mut app, b"second\r");
        shows(&mut app, "second");

        type_into(&mut app, b"\x04");
        eventually("the tab's program to end", || {
            app.drain_pane_output();
            !alive(second) && tabs(&mut app).active().is_closed()
        });
        saved_as_remote(&mut app, "rt-again");
        assert!(!restart(&mut app), "it asked to end an ended program");
        land(&mut app);
        let third = scene.start(3);
        assert_eq!(host_of(&mut app).as_deref(), Some("rt-again"));
        saved_as_remote(&mut app, "rt-again");
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(!alive(third));
    });
}

/// `^a R` on a tab whose host can't be reached runs nothing on this machine:
/// it says so and waits for the host, then starts the program there.
#[test]
fn a_restart_of_an_unreachable_remote_tab_never_runs_here() {
    let Some(scene) = Scene::new("rt-far-only") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        scene.unreachable();
        eventually("the tab to say its link dropped", || {
            stall::turn(&mut app);
            shown(&mut app).contains("link to rt-far-only dropped")
        });
        assert!(alive(first), "the program ended with the link");
        saved_as_remote(&mut app, "rt-far-only");
        assert!(restart(&mut app), "a live program ended unasked");
        eventually("the restart to say the host can't be reached", || {
            shown(&mut app).contains("Can't reach rt-far-only.")
        });
        saved_as_remote(&mut app, "rt-far-only");
        assert_eq!(scene.starts().len(), 1, "it started without its host");
        assert!(alive(first));
        scene.note_way(None, &[]);
        land(&mut app);
        scene.start(2);
        assert!(!alive(first), "the first copy runs beside the second");
        scene.close(&mut app);
    });
}

/// A new tab whose host can't be reached says so and was never started, and
/// its restart goes to the host and nowhere else.
#[test]
fn a_remote_tab_that_never_started_restarts_on_its_host() {
    let Some(scene) = Scene::new("rt-late") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.unreachable();
        app.dispatch_command(&format!("tab @rt-late {}", scene.noting()));
        land(&mut app);
        assert!(scene.starts().is_empty(), "{:?}", scene.starts());
        assert_eq!(host_of(&mut app).as_deref(), Some("rt-late"));
        saved_as_remote(&mut app, "rt-late");
        assert!(
            !restart(&mut app),
            "it asked to end a program that never ran"
        );
        saved_as_remote(&mut app, "rt-late");
        scene.note_way(None, &[]);
        land(&mut app);
        scene.start(1);
        scene.close(&mut app);
    });
}

/// `:q` ends a remote tab's program, and `spyc -r` then starts the tab on its
/// host again, waiting for it while it can't be reached.
#[test]
fn a_remote_tab_quit_and_restored_starts_again_on_its_host() {
    let Some(scene) = Scene::new("rt-quit") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (mut manifest, _) = saved(&mut app);
        app.run_teardown();
        assert!(!alive(first), "the quit left the program running");
        // As the quit's own save has it, once it has told the program (#2788).
        manifest.projects[0].tabs[0].program_state = SavedProgramState::ToldToEnd;
        drop(app);

        let mut app = scene.app();
        scene.unreachable();
        app.restore_session(&manifest);
        eventually("the tab to say it waits for its host", || {
            shown(&mut app).contains("Can't reach rt-quit.")
        });
        assert_eq!(scene.starts().len(), 1);
        saved_as_remote(&mut app, "rt-quit");
        scene.note_way(None, &[]);
        land(&mut app);
        scene.start(2);
        type_into(&mut app, b"back\r");
        shows(&mut app, "back");
        scene.close(&mut app);
    });
}

/// A spyc that went without ending its tabs left the program running there:
/// `spyc -r` takes the same one back, and starts nothing.
#[test]
fn a_remote_tab_left_running_is_taken_back_not_started_again() {
    let Some(scene) = Scene::new("rt-back") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        type_into(&mut app, b"before\r");
        shows(&mut app, "before");
        let (manifest, tab) = saved(&mut app);
        assert_eq!(tab.program_state, SavedProgramState::Running);
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);

        let mut app = scene.app();
        app.restore_session(&manifest);
        land(&mut app);
        shows(&mut app, "before");
        type_into(&mut app, b"after\r");
        shows(&mut app, "after");
        assert_eq!(scene.start(1), first);
        assert!(alive(first));
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(!alive(first), "a tab taken back wasn't ended by its close");
    });
}

/// A quit that can't reach a tab's host says which tab and which host it
/// leaves, and the save it follows starts nothing beside that program.
#[test]
fn a_quit_names_what_it_leaves_on_a_host_it_cant_reach() {
    let Some(scene) = Scene::new("rt-left") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        scene.unreachable();
        eventually("the tab to say its link dropped", || {
            stall::turn(&mut app);
            shown(&mut app).contains("dropped")
        });
        let (manifest, _) = saved(&mut app);
        app.run_teardown();
        let events: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
        let events = events.join("\n");
        assert!(
            events.contains(
                "remote host rt-left was unavailable and likely still has running jars: tab \
                 echo@rt-left"
            ),
            "the quit didn't name what it left: {events}"
        );
        assert!(
            alive(first),
            "premise: its host couldn't be asked to end it"
        );
        drop(app);

        let mut app = scene.app();
        app.restore_session(&manifest);
        land(&mut app);
        assert_eq!(scene.start(1), first, "taken back, not started beside");
        scene.close(&mut app);
    });
}

/// A host the configuration doesn't name starts nothing, and a command that
/// isn't one says how to write it.
#[test]
fn a_tab_on_no_known_host_starts_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        app.dispatch_command("tab @nowhere sh");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("no host named nowhere"), "{said}");
        for usage in ["tab", "tab claude", "tab @"] {
            app.dispatch_command(usage);
            let said = app.flash_text().unwrap_or_default().to_string();
            assert!(said.contains("usage: :tab @<host>"), "{usage}: {said}");
        }
        assert!(app.runtime.project().pane_tabs.is_none(), "a tab opened");
    });
}
