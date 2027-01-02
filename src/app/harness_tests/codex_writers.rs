//! Whose a conversation is where the times of codex's files can't tell (#2736,
//! #2750, #2770): the codex that has the file open for writing says. codex
//! here is a stand-in that opens the file the test names, as codex does at a
//! first prompt or a `/resume`.

use super::codex_pins::{
    BESIDE, MINE, Place, THIRD, another_second, at, closes, ids, in_jars, known, scan,
};
use super::jar_orphans::crash;
use super::jar_start::{end, eventually, land, script, tabs};
use super::restore_prompts::{saved_at, session_of};
use super::*;
use crate::app::codex_pin::writers;
use crate::state::sessions::SavedTab;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::Duration;

/// Run `test` in a place whose codex goes to the file it is told, twice at
/// most ([`uses`]).
fn with_writers(test: impl FnOnce(&Place, &dyn Fn() -> App)) {
    with_codex(
        |dir| {
            format!(
                "{}{}exec tail -f /dev/null\n",
                goes(dir, 1, 3),
                goes(dir, 2, 3)
            )
        },
        test,
    );
}

/// The script's lines that go to the `nth` file the test names and keep it open as
/// `fd`, in place of what was open there. Each has a FIFO of its own: `read` is done at
/// the line's end, and the next would find the last one's writer still there, then read
/// no more than its close.
fn goes(dir: &Path, nth: u8, fd: u8) -> String {
    let go = format!("{}/go.$SPYC_PANE_ID.{nth}", dir.display());
    format!(
        r#"mkfifo {go} || exit 1
read -r file < {go}
exec {fd}>>"$file"
echo '{{}}' >&{fd} || exit 1
"#
    )
}

/// Run `test` in a place whose codex notes its start and then runs `body`'s
/// lines, given the place's directory.
fn with_codex(body: impl FnOnce(&Path) -> String, test: impl FnOnce(&Place, &dyn Fn() -> App)) {
    in_jars(|place, spyc| {
        let (dir, body) = (place.dir.display(), body(&place.dir));
        let body = format!(
            r#"echo "codex $*" >> {dir}/starts || exit 1
{body}"#
        );
        script(&place.dir.join("bin"), "codex", &body);
        test(place, spyc);
    });
}

/// The codex of the active tab goes on in `file`, the `nth` it is told, and keeps it
/// open, having closed what it was in.
fn uses(place: &Place, app: &mut App, nth: u8, file: &Path) {
    let id = &tabs(app).active_info().id;
    sends(&place.dir.join(format!("go.{id}.{nth}")), file);
}

/// What reads `go` goes to `file`.
fn sends(go: &Path, file: &Path) {
    let read = || std::fs::read_to_string(file).unwrap();
    let before = read().len();
    let mut writer = None;
    eventually(&format!("codex to read {}", go.display()), || {
        writer = open_if_read(go);
        writer.is_some()
    });
    writeln!(writer.unwrap(), "{}", file.display()).unwrap();
    eventually("codex to write", || read().len() > before);
}

/// The FIFO `go` open to write, once it is there and somebody reads it.
fn open_if_read(go: &Path) -> Option<std::fs::File> {
    let mut how = std::fs::OpenOptions::new();
    match how.write(true).custom_flags(libc::O_NONBLOCK).open(go) {
        Ok(writer) => Some(writer),
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENXIO)) => None,
        Err(e) => panic!("{}: {e}", go.display()),
    }
}

/// Open a codex tab in `app`, the `count`th start, and let its second pass.
fn opens(place: &Place, app: &mut App, count: usize) {
    place.open(app, count);
    land(app);
    writers::ask(tabs(app).active().process_id().unwrap());
    app.apply_codex_session_pins();
    another_second();
}

fn now() -> String {
    at(crate::sysinfo::epoch_secs())
}

/// `app` crashes with one tab, and a new spyc takes that back from its jar.
fn moved(spyc: &dyn Fn() -> App, mut app: App) -> App {
    let saved = saved_at(&mut app, 0);
    assert_eq!(saved.agent_session_id, None, "premise: not known");
    crash(app);
    another_second();
    let mut app = spyc();
    app.restore_session(&session_of(&[saved]));
    land(&mut app);
    assert!(tabs(&mut app).active().adopted(), "premise: taken back");
    app.apply_codex_session_pins();
    another_second();
    app
}

/// A codex spyc knows nothing of, in a terminal or in a spyc that hasn't saved
/// it, begins a conversation in the directory, or goes back to an older one,
/// while one tab here waits. The tab isn't given it, and gets its own.
#[test]
fn a_waiting_tab_is_not_given_what_a_codex_outside_writes() {
    for gone_back in [false, true] {
        with_writers(|place, spyc| {
            let old = place.an_old_conversation();
            let (mut here, mut outside) = (spyc(), spyc());
            opens(place, &mut here, 1);
            opens(place, &mut outside, 2);
            let mine = if gone_back {
                old
            } else {
                place.conversation(MINE, &now())
            };
            uses(place, &mut outside, 1, &mine);
            scan(&mut here);
            assert_eq!(ids(&mut here), known(&[None]), "gone back: {gone_back}");
            another_second();
            let own = place.conversation(BESIDE, &now());
            uses(place, &mut here, 1, &own);
            scan(&mut here);
            assert_eq!(ids(&mut here), known(&[Some(BESIDE)]));
            end(&mut here);
            end(&mut outside);
        });
    }
}

/// `/new` in a tab without hooks: the new conversation is no waiting tab's.
#[test]
fn a_waiting_tab_is_not_given_the_new_one_of_a_tab_beside_it() {
    with_writers(|place, spyc| {
        let mut app = spyc();
        opens(place, &mut app, 1);
        let mine = place.conversation(MINE, &now());
        uses(place, &mut app, 1, &mine);
        scan(&mut app);
        another_second();
        opens(place, &mut app, 2);
        assert_eq!(ids(&mut app), known(&[Some(MINE), None]), "premise");
        let new = place.conversation(BESIDE, &now());
        tabs(&mut app).switch_to(0);
        uses(place, &mut app, 2, &new);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE), None]));
        for tab in 0..2 {
            tabs(&mut app).switch_to(tab);
            end(&mut app);
        }
    });
}

/// A tab taken back from its jar beside another spyc's codex, which its saved
/// session names, and first used by `/resume` then: it is known in what it went
/// back to.
#[test]
fn a_moved_tab_first_used_by_resume_beside_another_spycs_is_known() {
    with_writers(|place, spyc| {
        let old = place.an_old_conversation();
        let (mut other, mut app) = (spyc(), spyc());
        opens(place, &mut other, 1);
        opens(place, &mut app, 2);
        assert!(other.autosave_now(), "premise: the other session is saved");
        let mut app = moved(spyc, app);
        uses(place, &mut app, 1, &old);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE)]));
        end(&mut app);
        end(&mut other);
    });
}

/// A copy of a session is moved while its codex tab waits, and the original's
/// codex begins another conversation, which no save names yet. The copy's tab
/// isn't given it.
#[test]
fn a_moved_copys_tab_is_not_given_what_its_original_begins() {
    with_writers(|place, spyc| {
        let mut original = spyc();
        opens(place, &mut original, 1);
        let mine = place.conversation(MINE, &now());
        uses(place, &mut original, 1, &mine);
        scan(&mut original);
        let runs = std::os::unix::process::parent_id();
        let mut session = session_of(&[SavedTab {
            jar_socket: None,
            jar_process: None,
            jar_program: None,
            pane_id: String::new(),
            ..saved_at(&mut original, 0)
        }]);
        session.pid = Some(runs);
        session.process_started = Some(super::manifest_v2::started_at(runs));
        let mut copy = spyc();
        copy.restore_session(&session);
        land(&mut copy);
        writers::ask(tabs(&mut copy).active().process_id().unwrap());
        let started = place.starts(2);
        assert!(!started[1].contains(MINE), "premise: a copy starts fresh");
        tabs(&mut copy).active_info_mut().codex_home = Some(place.home.clone());
        copy.apply_codex_session_pins();
        another_second();
        let mut copy = moved(spyc, copy);
        let new = place.conversation(BESIDE, &now());
        uses(place, &mut original, 2, &new);
        scan(&mut copy);
        assert_eq!(ids(&mut copy), known(&[None]));
        end(&mut copy);
        end(&mut original);
    });
}

/// The codex outside ends, and closes its file. spyc saw whose that was, so the
/// tab that waits isn't given it then either.
#[test]
fn a_waiting_tab_is_not_given_what_a_codex_outside_wrote_before_it_ended() {
    with_writers(|place, spyc| {
        let (mut here, mut outside) = (spyc(), spyc());
        opens(place, &mut here, 1);
        opens(place, &mut outside, 2);
        let theirs = place.conversation(MINE, &now());
        uses(place, &mut outside, 1, &theirs);
        scan(&mut here);
        assert_eq!(ids(&mut here), known(&[None]), "while it runs");
        closes(&mut outside);
        scan(&mut here);
        assert_eq!(ids(&mut here), known(&[None]), "once it ended");
        end(&mut here);
    });
}

/// The same of a tab here that went on by `/new` and was closed.
#[test]
fn a_waiting_tab_is_not_given_the_new_one_of_a_tab_closed_since() {
    with_writers(|place, spyc| {
        let mut app = spyc();
        opens(place, &mut app, 1);
        let mine = place.conversation(MINE, &now());
        uses(place, &mut app, 1, &mine);
        scan(&mut app);
        another_second();
        opens(place, &mut app, 2);
        let new = place.conversation(BESIDE, &now());
        tabs(&mut app).switch_to(0);
        uses(place, &mut app, 2, &new);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE), None]), "premise");
        closes(&mut app);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[None]));
        end(&mut app);
    });
}

/// A codex that has two open is in one of them, so it isn't given a third that
/// somebody has closed since.
#[test]
fn a_tab_that_writes_in_two_is_given_no_third() {
    let two = |dir: &Path| {
        format!(
            "{}{}exec tail -f /dev/null\n",
            goes(dir, 1, 3),
            goes(dir, 2, 4)
        )
    };
    with_codex(two, |place, spyc| {
        let old = place.an_old_conversation();
        let mut app = spyc();
        opens(place, &mut app, 1);
        uses(place, &mut app, 1, &old);
        let another = place.conversation(BESIDE, &now());
        uses(place, &mut app, 2, &another);
        another_second();
        place.conversation(THIRD, &now());
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[None]));
        end(&mut app);
    });
}

/// A tab's background job, by its process group, which outlives the tab: it is
/// ended however the test ends.
struct Job(u32);

impl Drop for Job {
    fn drop(&mut self) {
        let group = rustix::process::Pid::from_raw(self.0.cast_signed());
        if let Some(group) = group {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

/// A job in the background of the tab's terminal, as `codex exec` from a shell,
/// isn't the codex the tab shows: what it writes is not the tab's, and the tab
/// is given its own beside it.
#[test]
fn a_tab_is_not_given_what_a_job_in_its_background_writes() {
    let body = |dir: &Path| {
        let (at, own) = (dir.display(), goes(dir, 1, 3));
        format!(
            r#"mkfifo {at}/job
set -m
(read -r file < {at}/job; exec 3>>"$file"; echo '{{}}' >&3; exec tail -f /dev/null) &
set +m
echo $! > {at}/its-pid
{own}exec tail -f /dev/null
"#
        )
    };
    with_codex(body, |place, spyc| {
        let mut app = spyc();
        opens(place, &mut app, 1);
        let pid = || std::fs::read_to_string(place.dir.join("its-pid")).unwrap_or_default();
        eventually("the job to start", || pid().ends_with('\n'));
        let job = Job(pid().trim().parse().unwrap());
        writers::ask(job.0);
        let its = place.conversation(MINE, &now());
        sends(&place.dir.join("job"), &its);
        scan(&mut app);
        let before = ids(&mut app);
        another_second();
        let own = place.conversation(BESIDE, &now());
        uses(place, &mut app, 1, &own);
        scan(&mut app);
        let after = ids(&mut app);
        end(&mut app);
        assert_eq!(before, known(&[None]));
        assert_eq!(after, known(&[Some(BESIDE)]));
    });
}

/// codex under a program that gives it a terminal of its own, as `script` does,
/// is still the tab's.
#[test]
fn a_tab_whose_codex_has_a_terminal_of_its_own_is_given_its_conversation() {
    let body = |dir: &Path| {
        let (at, own) = (dir.display(), goes(dir, 1, 3));
        let inner = format!("echo $$ > {at}/its-pid\n{own}exec tail -f /dev/null\n");
        script(dir, "inner", &inner);
        if cfg!(target_os = "macos") {
            format!("exec script -q /dev/null {at}/inner\n")
        } else {
            format!("exec script -qc {at}/inner /dev/null\n")
        }
    };
    with_codex(body, |place, spyc| {
        let mut app = spyc();
        opens(place, &mut app, 1);
        let pid = || std::fs::read_to_string(place.dir.join("its-pid")).unwrap_or_default();
        eventually("codex to start", || pid().ends_with('\n'));
        writers::ask(pid().trim().parse().unwrap());
        let own = place.conversation(MINE, &now());
        uses(place, &mut app, 1, &own);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE)]));
        end(&mut app);
    });
}

/// A job in the background of the terminal `script` made isn't the codex the
/// tab shows either: what it writes is not the tab's.
#[test]
fn a_tab_is_not_given_what_a_job_behind_its_own_terminals_codex_writes() {
    let body = |dir: &Path| {
        let (at, own) = (dir.display(), goes(dir, 1, 3));
        let inner = format!(
            r#"mkfifo {at}/job
set -m
(read -r file < {at}/job; exec 3>>"$file"; echo '{{}}' >&3; exec tail -f /dev/null) &
set +m
echo $! > {at}/its-pid
echo $$ > {at}/own-pid
{own}exec tail -f /dev/null
"#
        );
        script(dir, "inner", &inner);
        if cfg!(target_os = "macos") {
            format!("exec script -q /dev/null {at}/inner\n")
        } else {
            format!("exec script -qc {at}/inner /dev/null\n")
        }
    };
    with_codex(body, |place, spyc| {
        let mut app = spyc();
        opens(place, &mut app, 1);
        let pid = |of: &str| std::fs::read_to_string(place.dir.join(of)).unwrap_or_default();
        eventually("codex to start", || pid("own-pid").ends_with('\n'));
        let job = Job(pid("its-pid").trim().parse().unwrap());
        writers::ask(job.0);
        writers::ask(pid("own-pid").trim().parse().unwrap());
        let its = place.conversation(MINE, &now());
        sends(&place.dir.join("job"), &its);
        scan(&mut app);
        let before = ids(&mut app);
        another_second();
        let own = place.conversation(BESIDE, &now());
        uses(place, &mut app, 1, &own);
        scan(&mut app);
        let after = ids(&mut app);
        end(&mut app);
        assert_eq!(before, known(&[None]));
        assert_eq!(after, known(&[Some(BESIDE)]));
    });
}

/// A shell's codex ends and its next one starts while a look is out: what the
/// look saw the first write isn't the second's.
#[test]
fn a_shells_next_codex_is_not_given_what_the_one_before_wrote() {
    with_writers(|place, spyc| {
        let mut app = spyc();
        opens(place, &mut app, 1);
        let first = place.conversation(MINE, &now());
        uses(place, &mut app, 1, &first);
        app.kick_codex_session_scan();
        app.runtime.codex_pin_pending.wait(Duration::from_secs(5));
        another_second();
        tabs(&mut app).active_info_mut().running = Some(crate::pane::RunningAgent {
            kind: crate::state::sessions::AgentKind::Codex,
            pid: 1,
            started_epoch_secs: crate::sysinfo::epoch_secs(),
            backgrounded: false,
            on_shared_daemon: false,
        });
        app.apply_codex_session_pins();
        assert_eq!(ids(&mut app), known(&[None]));
        end(&mut app);
    });
}
