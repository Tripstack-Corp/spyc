//! #2680: a codex tab is never given another tab's conversation. codex here is
//! a stand-in, and the lines it would write are put in its files by the test.

use super::jar_orphans::crash;
use super::jar_start::{
    built_jar, end, end_stand_ins, eventually, jar_app, jar_says, land, script, short_dir, tabs,
};
use super::restore_prompts::{saved_at, session_of};
use super::*;
use crate::app::codex_pin::HomeSnapshot;
use crate::state::codex_transcript::RolloutMeta;
use crate::state::sessions::SavedTab;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const MINE: &str = "019e8b21-9e7c-7553-a118-d1cdada725fd";
pub(super) const BESIDE: &str = "019e8b21-9e7c-7553-a118-d1cdada725fe";
pub(super) const THIRD: &str = "019e8b21-9e7c-7553-a118-d1cdada725ff";

/// A directory with a fake codex in it, and the home its files go to.
pub(super) struct Place {
    pub(super) dir: PathBuf,
    pub(super) home: PathBuf,
    codex: String,
}

/// Run `test` in a place of its own with a spyc that runs its tabs in stand-in
/// jars, as often as it asks for one.
fn in_stand_ins(test: impl FnOnce(&Place, &dyn Fn() -> App)) {
    let dir = short_dir();
    crate::state::with_state_root(&dir.path().join("state"), || {
        let place = Place::in_dir(dir.path());
        let spyc = || App::test_app_in_jars(place.dir.clone(), &dir);
        test(&place, &spyc);
    });
}

/// Run `test` in a place of its own with a spyc that runs its tabs in jars,
/// as often as it asks for one.
pub(super) fn in_jars(test: impl FnOnce(&Place, &dyn Fn() -> App)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let spyc = || jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        test(&Place::in_dir(dir.path()), &spyc);
    });
}

impl Place {
    fn in_dir(dir: &Path) -> Self {
        let dir = std::fs::canonicalize(dir).unwrap();
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let noted = dir.join("starts").display().to_string();
        let body = format!("echo \"codex $*\" >> {noted}\nexec tail -f /dev/null\n");
        let codex = script(&bin, "codex", &body).display().to_string();
        let home = dir.join("codex-home");
        Self { dir, home, codex }
    }

    /// A conversation codex keeps, begun at the time given.
    pub(super) fn conversation(&self, id: &str, started: &str) -> PathBuf {
        let day = self.home.join("sessions/2026/12/01");
        std::fs::create_dir_all(&day).unwrap();
        let path = day.join(format!("rollout-2026-12-01T00-00-00-{id}.jsonl"));
        let meta = serde_json::json!({
            "type": "session_meta", "payload": {"id": id, "cwd": self.dir, "timestamp": started}
        });
        std::fs::write(&path, format!("{meta}\n")).unwrap();
        path
    }

    /// What codex writes for a sub-agent of a conversation, `/review` one.
    fn a_review(&self, id: &str) {
        let path = self.conversation(id, &jiff::Timestamp::now().to_string());
        let text = std::fs::read_to_string(&path).unwrap();
        let mut meta: serde_json::Value = serde_json::from_str(&text).unwrap();
        meta["payload"]["source"] = serde_json::json!({"subagent": "review"});
        std::fs::write(&path, format!("{meta}\n")).unwrap();
    }

    /// [`MINE`], last written long ago.
    pub(super) fn an_old_conversation(&self) -> PathBuf {
        let mine = self.conversation(MINE, "2026-12-01T00:00:00Z");
        let long_ago = std::time::SystemTime::now() - Duration::from_hours(25);
        let file = std::fs::File::options().append(true).open(&mine).unwrap();
        file.set_modified(long_ago).unwrap();
        mine
    }

    /// The starts of the fake codex so far, once there are `count`.
    pub(super) fn starts(&self, count: usize) -> Vec<String> {
        let read = || std::fs::read_to_string(self.dir.join("starts")).unwrap_or_default();
        eventually("codex to start", || read().lines().count() >= count);
        read().lines().map(str::to_owned).collect()
    }

    /// Open a codex tab, the `count`th start, its home known.
    pub(super) fn open(&self, app: &mut App, count: usize) {
        assert!(app.open_pane_tab_in(&self.codex, &self.dir));
        self.starts(count);
        tabs(app).active_info_mut().codex_home = Some(self.home.clone());
    }

    /// The tab as a save has it, its conversation not known.
    fn unknown(&self) -> SavedTab {
        serde_json::from_value(serde_json::json!({
            "command": self.codex, "label": "mine", "cwd": self.dir, "agent_kind": "codex",
            "codex_home": self.home
        }))
        .unwrap()
    }
}

/// Read codex's conversations as the loop does, a few times over.
pub(super) fn scan(app: &mut App) {
    for _ in 0..3 {
        app.kick_codex_session_scan();
        // Waiting for none would use up the 30 s without output for which a
        // tab's conversation is looked for.
        if app.runtime.codexes.scanning {
            app.runtime.codex_pin_pending.wait(Duration::from_secs(5));
        }
        app.apply_codex_session_pins();
    }
}

/// A person going on in a conversation: codex appends to its file.
pub(super) fn goes_on(file: &Path) {
    let mut file = std::fs::File::options().append(true).open(file).unwrap();
    let line = serde_json::json!({
        "type": "event_msg", "payload": {"type": "user_message", "message": "on"}
    });
    writeln!(file, "{line}").unwrap();
}

/// codex notes whole seconds: let the next thing happen in another.
pub(super) fn another_second() {
    std::thread::sleep(Duration::from_millis(1_200));
}

/// Close the active tab, and let spyc see its codex end.
pub(super) fn closes(app: &mut App) {
    let program = tabs(app).active().host.jar_facts().program();
    let program = program.expect("premise: its program is known");
    app.close_active_tab_now();
    eventually("codex to end", || !crate::pane::jar::runs(program));
    app.apply_codex_session_pins();
}

pub(super) fn ids(app: &mut App) -> Vec<Option<String>> {
    let tabs = tabs(app).tabs().iter();
    tabs.map(|tab| tab.info.codex_session_id.clone()).collect()
}

/// What each of two tabs is saved with, and what a second restore runs: the
/// first restored with its conversation not known, the second opened after.
fn after_a_restore_and_a_tab_beside_it(resumes: bool) -> ([Option<String>; 2], Vec<String>) {
    let mut out = None;
    in_stand_ins(|place, spyc| {
        let mine = place.an_old_conversation();
        let mut app = spyc();
        app.restore_session(&session_of(&[place.unknown()]));
        app.land_starting_tabs();
        place.starts(1);
        another_second();
        if resumes {
            goes_on(&mine);
        }
        scan(&mut app);
        another_second();
        place.open(&mut app, 2);
        land(&mut app);
        place.conversation(BESIDE, &jiff::Timestamp::now().to_string());
        scan(&mut app);
        let mut saved = [saved_at(&mut app, 0), saved_at(&mut app, 1)];
        end_stand_ins(app, &mut saved);
        std::fs::remove_file(place.dir.join("starts")).unwrap();
        let mut again = spyc();
        again.restore_session(&session_of(&saved));
        again.land_starting_tabs();
        let ran = place.starts(2);
        out = Some((saved.map(|tab| tab.agent_session_id), ran));
    });
    out.unwrap()
}

/// Back in its conversation by codex's `/resume`, the tab is saved with it,
/// and the tab opened after with its own.
#[test]
fn a_tab_back_in_its_conversation_is_never_given_the_next_tabs() {
    let ([mine, beside], ran) = after_a_restore_and_a_tab_beside_it(true);
    assert_eq!(mine.as_deref(), Some(MINE), "{ran:?}");
    assert_eq!(beside.as_deref(), Some(BESIDE), "{ran:?}");
}

/// With nothing typed in it, either tab may have begun the new conversation:
/// it is nobody's, and both start fresh at the next restore.
#[test]
fn a_tab_left_alone_is_never_given_the_next_tabs() {
    let (saved, ran) = after_a_restore_and_a_tab_beside_it(false);
    assert_eq!(saved, [None, None], "{ran:?}");
    assert!(ran.iter().all(|run| !run.contains("resume")), "{ran:?}");
}

/// The same after `^a R` of a tab whose conversation isn't known.
#[test]
fn a_restarted_tab_is_never_given_the_next_tabs() {
    in_stand_ins(|place, spyc| {
        let mine = place.an_old_conversation();
        let mut app = spyc();
        place.open(&mut app, 1);
        land(&mut app);
        // The loop's next pass.
        app.apply_codex_session_pins();
        app.restart_tab_now(0);
        land(&mut app);
        app.apply_codex_session_pins();
        place.starts(2);
        another_second();
        goes_on(&mine);
        scan(&mut app);
        another_second();
        place.open(&mut app, 3);
        land(&mut app);
        place.conversation(BESIDE, &jiff::Timestamp::now().to_string());
        scan(&mut app);
        let want = [MINE, BESIDE].map(|id| Some(id.to_owned()));
        assert_eq!(ids(&mut app), want);
    });
}

/// The one codex tab there is, opened by hand, back in an older conversation
/// by `/resume`: a restore and `^a R` go back to it.
#[test]
fn a_tab_opened_by_hand_and_gone_back_is_saved_with_its_conversation() {
    in_stand_ins(|place, spyc| {
        let mine = place.an_old_conversation();
        let mut app = spyc();
        place.open(&mut app, 1);
        land(&mut app);
        another_second();
        goes_on(&mine);
        scan(&mut app);
        let mut saved = saved_at(&mut app, 0);
        assert_eq!(saved.agent_session_id.as_deref(), Some(MINE));
        app.restart_tab_now(0);
        land(&mut app);
        assert!(place.starts(2)[1].contains(MINE), "`^a R`");
        end_stand_ins(app, [&mut saved]);
        let mut again = spyc();
        again.restore_session(&session_of(&[saved]));
        again.land_starting_tabs();
        assert!(place.starts(3)[2].contains(MINE), "a restore");
    });
}

/// `/review` in a tab makes a file of its own beside its conversation's: it is
/// no waiting tab's, which gets its own once that begins.
#[test]
fn a_review_in_a_known_tab_is_not_given_to_a_waiting_one() {
    in_stand_ins(|place, spyc| {
        let mut app = spyc();
        place.open(&mut app, 1);
        land(&mut app);
        another_second();
        place.conversation(MINE, &jiff::Timestamp::now().to_string());
        scan(&mut app);
        another_second();
        place.open(&mut app, 2);
        land(&mut app);
        another_second();
        place.a_review(THIRD);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE), None]));
        another_second();
        place.conversation(BESIDE, &jiff::Timestamp::now().to_string());
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE), Some(BESIDE)]));
    });
}

/// A lone tab's own `/review` leaves it its conversation, begun there or gone
/// back to, though spyc first looks after both.
#[test]
fn a_review_in_a_lone_tab_leaves_it_its_conversation() {
    for gone_back in [true, false] {
        in_stand_ins(|place, spyc| {
            let mine = place.an_old_conversation();
            let mut app = spyc();
            place.open(&mut app, 1);
            land(&mut app);
            another_second();
            place.a_review(THIRD);
            another_second();
            let want = if gone_back {
                goes_on(&mine);
                MINE
            } else {
                place.conversation(BESIDE, &jiff::Timestamp::now().to_string());
                BESIDE
            };
            scan(&mut app);
            assert_eq!(ids(&mut app), known(&[Some(want)]));
        });
    }
}

/// The conversation a copied session's record names is the original's, which
/// goes on in it: the copy's tab isn't given it, but does get its own.
#[test]
fn a_copys_tab_is_never_given_its_originals_conversation() {
    in_stand_ins(|place, spyc| {
        let mine = place.an_old_conversation();
        let mut original = session_of(&[SavedTab {
            agent_session_id: Some(MINE.into()),
            ..place.unknown()
        }]);
        let runs = std::os::unix::process::parent_id();
        original.pid = Some(runs);
        original.process_started = Some(super::manifest_v2::started_at(runs));
        let mut app = spyc();
        app.restore_session(&original);
        land(&mut app);
        let started = place.starts(1);
        assert!(!started[0].contains(MINE), "premise: a copy starts fresh");
        tabs(&mut app).active_info_mut().codex_home = Some(place.home.clone());
        another_second();
        goes_on(&mine);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[None]));
        another_second();
        place.conversation(BESIDE, &jiff::Timestamp::now().to_string());
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(BESIDE)]));
    });
}

/// A codex tab is closed and a new one goes on in its conversation: no other
/// runs that could have.
#[test]
fn a_new_tab_that_goes_on_in_a_closed_tabs_conversation_is_given_it() {
    in_jars(|place, spyc| {
        let mut app = spyc();
        place.open(&mut app, 1);
        land(&mut app);
        another_second();
        let mine = place.conversation(MINE, &jiff::Timestamp::now().to_string());
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE)]), "premise");
        closes(&mut app);
        another_second();
        place.open(&mut app, 2);
        land(&mut app);
        another_second();
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[None]), "nothing is typed yet");
        goes_on(&mine);
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE)]));
        app.apply_codex_session_pins();
        assert_eq!(ids(&mut app), known(&[Some(MINE)]), "it keeps it");
        end(&mut app);
    });
}

/// Taken back from its jar after a crash, as after `^d` or `:upgrade`, with
/// nothing typed in it before: a tab is given the conversation it goes on in
/// then, an older one or the one codex noted the start of when it started.
#[test]
fn a_tab_taken_back_before_its_first_prompt_is_given_what_it_goes_on_in() {
    for gone_back in [true, false] {
        in_jars(|place, spyc| {
            let mine = place.an_old_conversation();
            let mut app = spyc();
            place.open(&mut app, 1);
            land(&mut app);
            let at_start = at(program_started(&mut app));
            let saved = saved_at(&mut app, 0);
            assert_eq!(saved.agent_session_id, None, "premise: not known");
            crash(app);
            another_second();
            let mut app = spyc();
            app.restore_session(&session_of(&[saved]));
            land(&mut app);
            assert!(tabs(&mut app).active().adopted(), "premise: taken back");
            scan(&mut app);
            assert_eq!(ids(&mut app), known(&[None]), "nothing is typed yet");
            another_second();
            let want = if gone_back {
                goes_on(&mine);
                MINE
            } else {
                place.conversation(BESIDE, &at_start);
                BESIDE
            };
            scan(&mut app);
            assert_eq!(ids(&mut app), known(&[Some(want)]));
            end(&mut app);
        });
    }
}

/// Two tabs, one in its conversation and one that waits, as spyc is moved to
/// another terminal or replaced: the waiting one's first prompt after that
/// makes the file codex noted the start of as it started. It is that tab's.
#[test]
fn a_tab_moved_before_its_first_prompt_is_given_its_own_beside_a_known_one() {
    in_jars(|place, spyc| {
        let mut app = spyc();
        place.open(&mut app, 1);
        land(&mut app);
        let first = program_started(&mut app);
        let mine = place.conversation(MINE, &at(first));
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE)]), "premise");
        eventually("a later second", || {
            crate::sysinfo::epoch_secs() > first + 3
        });
        place.open(&mut app, 2);
        land(&mut app);
        let second = program_started(&mut app);
        let saved = [saved_at(&mut app, 0), saved_at(&mut app, 1)];
        let socket = saved[0].jar_socket.clone().unwrap();
        tabs(&mut app).tabs()[0].pane.host.sever_jar();
        crash(app);
        eventually("the first jar hears its owner go", || {
            jar_says(&socket, "owner").is_some_and(|o| o.starts_with("none"))
        });
        another_second();

        let mut app = spyc();
        app.restore_session(&session_of(&saved));
        land(&mut app);
        for tab in 0..2 {
            tabs(&mut app).switch_to(tab);
            while !tabs(&mut app).active().adopted() {
                land(&mut app);
            }
        }
        another_second();
        goes_on(&mine);
        place.conversation(BESIDE, &at(second));
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE), Some(BESIDE)]));
        for tab in 0..2 {
            tabs(&mut app).switch_to(tab);
            end(&mut app);
        }
    });
}

/// When the active tab's codex, opened here, notes that it started. Linux
/// counts a program's start up to a second early, so before its tab's; codex
/// reads the clock.
pub(super) fn program_started(app: &mut App) -> u64 {
    let program = tabs(app).active().host.jar_facts().program();
    let started = program.expect("premise: its program is known").started;
    started.max(tabs(app).active_info().agent_epoch_secs())
}

/// `secs` as codex notes a start.
pub(super) fn at(secs: u64) -> String {
    let secs = i64::try_from(secs).unwrap();
    jiff::Timestamp::from_second(secs).unwrap().to_string()
}

/// A desk of tabs whose times and files the test sets, `0` being a while ago.
struct Desk<'a> {
    app: App,
    place: &'a Place,
    zero: u64,
    files: Vec<RolloutMeta>,
}

/// Run `test` at a desk whose first tabs were restored fresh at `0`.
fn at_a_desk(restored: usize, test: impl FnOnce(&mut Desk)) {
    in_stand_ins(|place, spyc| {
        let mut app = spyc();
        if restored > 0 {
            app.restore_session(&session_of(&vec![place.unknown(); restored]));
            app.land_starting_tabs();
            place.starts(restored);
        }
        let zero = crate::sysinfo::epoch_secs() - 1_000;
        for tab in 0..restored {
            tabs(&mut app).tabs_mut()[tab].info.spawn_epoch_secs = zero;
        }
        test(&mut Desk {
            app,
            place,
            zero,
            files: Vec::new(),
        });
    });
}

impl Desk<'_> {
    /// Open a tab as if at `at`.
    fn open(&mut self, at: u64) {
        let count = self.place.starts(0).len() + 1;
        self.place.open(&mut self.app, count);
        land(&mut self.app);
        tabs(&mut self.app).active_info_mut().spawn_epoch_secs = self.zero + at;
    }

    /// The conversation `id`, last written at `at`: begun long before spyc
    /// started if this is the first the test says of it.
    fn goes_on(&mut self, id: &str, at: u64) {
        let at = self.zero + at;
        if let Some(file) = self.files.iter_mut().find(|file| file.uuid == id) {
            file.mtime_secs = at;
        } else {
            self.files.push(self.file(id, 1, at));
        }
    }

    fn begins(&mut self, id: &str, at: u64) {
        let at = self.zero + at;
        self.files.push(self.file(id, at, at));
    }

    fn file(&self, id: &str, started_secs: u64, mtime_secs: u64) -> RolloutMeta {
        RolloutMeta {
            uuid: id.into(),
            cwd: self.place.dir.to_string_lossy().into_owned(),
            started_secs,
            mtime_secs,
            made_secs: None,
        }
    }

    /// The conversation each tab is known in once a scan of the files lands.
    fn scanned(&mut self) -> Vec<Option<String>> {
        let panes = tabs(&mut self.app).tabs().iter();
        let snapshot = HomeSnapshot {
            home: self.place.home.clone(),
            pane_ids: panes.map(|tab| tab.info.id.clone()).collect(),
            rollouts: self.files.clone(),
            written: Vec::new(),
        };
        self.app
            .runtime
            .codex_pin_pending
            .land(vec![snapshot].into());
        self.app.apply_codex_session_pins();
        ids(&mut self.app)
    }

    /// The status hook of the tab's codex names its conversation.
    fn hook_says(&mut self, tab: usize, id: &str) {
        tabs(&mut self.app).tabs_mut()[tab].info.codex_session_id = Some(id.into());
        self.app.apply_codex_session_pins();
    }
}

pub(super) fn known(ids: &[Option<&str>]) -> Vec<Option<String>> {
    ids.iter().map(|id| id.map(str::to_owned)).collect()
}

/// Two tabs restored fresh, both gone back, in either order: nothing says
/// which is in which, nor who began a later one, however often spyc looks.
#[test]
fn two_tabs_gone_back_are_given_nothing() {
    for order in [[MINE, BESIDE], [BESIDE, MINE]] {
        at_a_desk(2, |desk| {
            desk.goes_on(order[0], 10);
            assert_eq!(desk.scanned(), known(&[None, None]), "one is back");
            desk.goes_on(order[1], 20);
            assert_eq!(desk.scanned(), known(&[None, None]), "both are back");
            desk.open(30);
            desk.begins(THIRD, 40);
            assert_eq!(desk.scanned(), known(&[None; 3]), "a third began one");
        });
    }
}

/// Either of two tabs opened by hand may have gone back to the conversation.
/// Once one of them has closed, what is written after is the other's.
#[test]
fn a_conversation_two_tabs_may_have_gone_back_to_waits_for_one_to_close() {
    at_a_desk(0, |desk| {
        desk.open(0);
        desk.open(5);
        desk.goes_on(MINE, 10);
        assert_eq!(desk.scanned(), known(&[None, None]));
        closes(&mut desk.app);
        assert_eq!(desk.scanned(), known(&[None]), "either wrote it last");
        desk.goes_on(MINE, 1_100);
        assert_eq!(desk.scanned(), known(&[Some(MINE)]));
    });
}

/// The same for one begun while both waited.
#[test]
fn a_conversation_two_tabs_may_have_begun_waits_for_one_to_close() {
    at_a_desk(0, |desk| {
        desk.open(0);
        desk.open(5);
        desk.begins(MINE, 10);
        assert_eq!(desk.scanned(), known(&[None, None]));
        closes(&mut desk.app);
        assert_eq!(desk.scanned(), known(&[None]), "either began it");
        desk.goes_on(MINE, 1_100);
        assert_eq!(desk.scanned(), known(&[Some(MINE)]));
    });
}

/// One goes back before a new tab opens and the other after it.
#[test]
fn tabs_gone_back_before_and_after_a_new_one_are_given_nothing_of_its() {
    at_a_desk(2, |desk| {
        desk.goes_on(MINE, 10);
        desk.scanned();
        desk.open(20);
        desk.begins(THIRD, 25);
        desk.goes_on(BESIDE, 30);
        assert_eq!(desk.scanned(), known(&[None; 3]));
    });
}

/// A tab opened while an idle one waits begins a conversation. It may be
/// either's, and stays nobody's when the idle one has gone.
#[test]
fn a_tab_that_closed_still_counts_as_one_that_may_have_begun_it() {
    at_a_desk(0, |desk| {
        desk.open(0);
        desk.open(10);
        desk.begins(MINE, 20);
        assert_eq!(desk.scanned(), known(&[None, None]));
        tabs(&mut desk.app).switch_to(1);
        desk.app.close_active_tab_now();
        assert_eq!(desk.scanned(), known(&[None]));
    });
}

/// A conversation a closed tab was known in is not one a tab restored fresh
/// went back to.
#[test]
fn a_closed_tabs_conversation_is_not_the_one_a_tab_went_back_to() {
    at_a_desk(1, |desk| {
        desk.open(10);
        desk.hook_says(1, MINE);
        desk.goes_on(MINE, 20);
        tabs(&mut desk.app).switch_to(1);
        desk.app.close_active_tab_now();
        assert_eq!(desk.scanned(), known(&[None]));
    });
}

/// Three tabs, each its own conversation begun before the next tab opens: a
/// late scan and one after each give the same.
#[test]
fn tabs_that_begin_theirs_in_turn_each_get_their_own() {
    let all = [MINE, BESIDE, THIRD];
    for scans in [true, false] {
        at_a_desk(0, |desk| {
            for (at, id) in (0..).step_by(10).zip(all) {
                desk.open(at);
                desk.begins(id, at + 5);
                if scans {
                    desk.scanned();
                }
            }
            assert_eq!(desk.scanned(), known(&all.map(Some)), "scans: {scans}");
        });
    }
}

/// Beside a tab whose hooks name its conversation, a tab gone back is given
/// nothing: spyc doesn't know which tabs have hooks, so either may be in it.
/// Neither is it given one that begins later.
#[test]
fn a_tab_gone_back_beside_a_known_one_is_given_nothing() {
    at_a_desk(1, |desk| {
        desk.open(5);
        desk.begins(BESIDE, 6);
        desk.hook_says(1, BESIDE);
        desk.goes_on(MINE, 10);
        assert_eq!(desk.scanned(), known(&[None, Some(BESIDE)]));
        desk.begins(THIRD, 20);
        assert_eq!(desk.scanned(), known(&[None, Some(BESIDE)]));
        desk.hook_says(1, THIRD);
        assert_eq!(desk.scanned(), known(&[None, Some(THIRD)]));
    });
}

/// Every conversation a tab's hooks have named is its own, the last one and
/// those before it.
#[test]
fn a_conversation_a_known_tab_left_is_not_given_to_another() {
    at_a_desk(0, |desk| {
        desk.open(0);
        desk.begins(MINE, 5);
        desk.hook_says(0, MINE);
        desk.open(10);
        desk.begins(BESIDE, 20);
        desk.hook_says(0, BESIDE);
        desk.goes_on(MINE, 25);
        desk.hook_says(0, MINE);
        assert_eq!(desk.scanned(), known(&[Some(MINE), None]));
    });
}

/// A hook that names a conversation spyc had worked out to be another tab's
/// takes it back from that tab.
#[test]
fn a_hook_takes_back_what_spyc_gave_another_tab() {
    at_a_desk(0, |desk| {
        desk.open(0);
        desk.begins(MINE, 5);
        desk.scanned();
        desk.open(10);
        desk.begins(BESIDE, 20);
        assert_eq!(desk.scanned(), known(&[Some(MINE), Some(BESIDE)]));
        desk.hook_says(0, BESIDE);
        assert_eq!(ids(&mut desk.app), known(&[Some(BESIDE), None]));
        assert_eq!(desk.scanned(), known(&[Some(BESIDE), None]));
    });
}

/// A tab a restore held back, its codex never started, began nothing.
#[test]
fn a_tab_that_never_started_leaves_no_doubt() {
    at_a_desk(0, |desk| {
        let held = SavedTab {
            copy_of: Some("here".into()),
            ..desk.place.unknown()
        };
        desk.app.restore_session(&session_of(&[held]));
        let info = tabs(&mut desk.app).active_info_mut();
        assert!(info.held(), "premise: nothing was started");
        info.spawn_epoch_secs = desk.zero;
        desk.open(10);
        desk.begins(MINE, 20);
        assert_eq!(desk.scanned(), known(&[None, Some(MINE)]));
    });
}

/// A codex told to work in another directory may have begun a conversation in
/// this one.
#[test]
fn a_codex_that_works_elsewhere_may_have_begun_it() {
    at_a_desk(0, |desk| {
        let elsewhere = desk.place.dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let command = format!("{} -C {}", desk.place.codex, desk.place.dir.display());
        assert!(desk.app.open_landed_tab_in(&command, &elsewhere));
        desk.place.starts(1);
        let info = tabs(&mut desk.app).active_info_mut();
        info.spawn_epoch_secs = desk.zero;
        info.codex_home = Some(desk.place.home.clone());
        desk.open(10);
        desk.begins(MINE, 20);
        assert_eq!(desk.scanned(), known(&[None, None]));
    });
}

/// A codex tab made a task and back is the codex it was, whether the two moves
/// come in one second or not, and a codex opened meanwhile is another: each is
/// in its own conversation.
#[test]
fn a_codex_made_a_task_and_back_keeps_its_conversation() {
    for waits in [false, true] {
        in_stand_ins(|place, spyc| {
            let mut app = spyc();
            place.open(&mut app, 1);
            land(&mut app);
            let mine = place.conversation(MINE, &jiff::Timestamp::now().to_string());
            scan(&mut app);
            assert_eq!(ids(&mut app), [Some(MINE.to_owned())], "premise");
            let own = tabs(&mut app).active_info().id.clone();
            app.demote_pane_to_task();
            if waits {
                app.apply_codex_session_pins();
                another_second();
                place.open(&mut app, 2);
                land(&mut app);
                place.conversation(BESIDE, &jiff::Timestamp::now().to_string());
                scan(&mut app);
            }
            app.promote_task_to_pane(None);
            let back = tabs(&mut app).active_info_mut();
            assert_eq!(back.id, own);
            back.codex_home = Some(place.home.clone());
            // Its conversation is looked for again, and found once it writes.
            another_second();
            goes_on(&mine);
            scan(&mut app);
            let beside = waits.then(|| Some(BESIDE.to_owned()));
            let want: Vec<_> = beside.into_iter().chain([Some(MINE.to_owned())]).collect();
            assert_eq!(ids(&mut app), want, "{waits}");
        });
    }
}

/// A codex tab made a task and back while the file list shows another
/// directory is saved as the tab it was: in its conversation, that one's home
/// and its own directory. A restore goes on there.
#[test]
fn a_codex_made_a_task_and_back_is_restored_where_it_was() {
    in_stand_ins(|place, spyc| {
        let mut app = spyc();
        place.open(&mut app, 1);
        land(&mut app);
        place.conversation(MINE, &jiff::Timestamp::now().to_string());
        scan(&mut app);
        assert_eq!(ids(&mut app), known(&[Some(MINE)]), "premise");
        app.demote_pane_to_task();
        let elsewhere = place.dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        app.state.chdir(&elsewhere).unwrap();
        app.promote_task_to_pane(None);
        let mut saved = saved_at(&mut app, 0);
        assert_eq!(saved.agent_session_id.as_deref(), Some(MINE));
        assert_eq!(saved.codex_home.as_ref(), Some(&place.home));
        assert_eq!(saved.cwd, place.dir);
        // Its program is started again, not found in its jar.
        saved.jar_socket = None;
        end(&mut app);
        drop(app);
        let mut again = spyc();
        again.restore_session(&session_of(&[saved]));
        assert!(place.starts(2)[1].contains(MINE));
    });
}

/// In a jar, a codex made a task and back is in its conversation, known before
/// it was a task or begun while it was one. A codex opened meanwhile has its
/// own.
#[test]
fn a_codex_in_a_jar_made_a_task_and_back_finds_its_conversation() {
    for begun_before in [true, false] {
        in_jars(|place, spyc| {
            let mut app = spyc();
            place.open(&mut app, 1);
            land(&mut app);
            let begins = |place: &Place| {
                another_second();
                place.conversation(MINE, &jiff::Timestamp::now().to_string())
            };
            let before = begun_before.then(|| begins(place));
            scan(&mut app);
            let had = before.as_ref().map(|_| MINE);
            assert_eq!(ids(&mut app), known(&[had]), "premise");
            app.demote_pane_to_task();
            app.apply_codex_session_pins();
            let mine = before.unwrap_or_else(|| begins(place));
            another_second();
            app.promote_task_to_pane(None);
            assert!(tabs(&mut app).active().jar_socket().is_some(), "premise");
            assert_eq!(ids(&mut app), known(&[had]), "as it is a tab again");
            another_second();
            goes_on(&mine);
            scan(&mut app);
            assert_eq!(ids(&mut app), known(&[Some(MINE)]), "{begun_before}");
            another_second();
            place.open(&mut app, 2);
            land(&mut app);
            another_second();
            place.conversation(BESIDE, &jiff::Timestamp::now().to_string());
            scan(&mut app);
            assert_eq!(ids(&mut app), known(&[Some(MINE), Some(BESIDE)]));
            closes(&mut app);
            end(&mut app);
        });
    }
}

/// A conversation found is on the status line with no key pressed, its
/// codex saying nothing meanwhile (#2795).
#[test]
fn a_conversation_found_is_shown_without_a_key() {
    in_stand_ins(|place, spyc| {
        let mut app = spyc();
        place.open(&mut app, 1);
        place.conversation(MINE, &jiff::Timestamp::now().to_string());
        let mut resting = super::stays_old::Resting::new(&mut app);
        resting.until_shown(&format!("codex:{}", crate::state::sessions::short_id(MINE)));
    });
}

/// The pin itself says that what is shown changed, and a pass that pins nothing
/// doesn't.
#[test]
fn a_pin_asks_for_a_frame_only_when_it_shows() {
    in_stand_ins(|place, spyc| {
        let mut app = spyc();
        place.open(&mut app, 1);
        place.conversation(MINE, &jiff::Timestamp::now().to_string());
        let mut asked = 0;
        eventually("the conversation to be found", || {
            app.kick_codex_session_scan();
            asked += usize::from(app.apply_codex_session_pins());
            tabs(&mut app).active_info().codex_session_id.is_some()
        });
        assert_eq!(asked, 1);
        assert!(!app.apply_codex_session_pins(), "nothing changed since");
    });
}
