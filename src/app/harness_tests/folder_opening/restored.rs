//! Restoring a session that has a folder on a disk that doesn't answer
//! (#2675): the screen says which folder it waits for, `Esc` or `^C` goes on
//! with the rest, and the save loses nothing. The watches hold each look for
//! the folder too, so one made on the loop's thread panics.

use serde_json::{Value, json};

use super::super::manifest_v2::{manifest, project, read_manifest, tab, write_manifest};
use super::*;

const P1: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5c01";
const P2: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5c02";
const ID: u64 = 2675;

fn state_root(on: &Loop) -> PathBuf {
    on.here.parent().unwrap().join("state")
}

/// Save a session with these projects, the first in view.
fn save(on: &Loop, projects: Vec<Value>) {
    let saved = manifest(ID, "SLOWDISK", 1_700_000_000, P1, projects);
    write_manifest(&state_root(on), ID, &saved);
}

/// `P1` at `root/other` with a tab there and one on the dead disk, `P2` on the
/// dead disk with a tab there and a list the user had filtered.
fn save_one_beside_a_dead_one(on: &Loop) {
    let (other, dead) = (on.other(), on.sub.clone());
    let tabs = vec![tab("lives", &other), tab("away", &dead)];
    let mut second = project(P2, &dead, &dead, vec![tab("there", &dead)]);
    second["left_column"] = json!({ "cursor": "later.txt", "filter": "l*" });
    save(on, vec![project(P1, &other, &other, tabs), second]);
}

/// Pick the session as `spyc -r` offers it.
fn pick(on: &mut Loop) {
    on.app.show_session_picker();
    on.keys("1");
}

/// What the pager in view says, with its title.
fn screen(on: &Loop) -> String {
    let pager = on.app.view.project().pager.as_ref();
    pager.map_or_default(|view| {
        let lines = view.lines.iter().map(ToString::to_string);
        std::iter::once(view.title.clone())
            .chain(lines)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// The labels of the tabs open in the project at `home`.
fn tabs_at(on: &Loop, home: &Path) -> Vec<String> {
    let id = (on.app.state.open_projects())
        .find(|p| p.home.as_deref() == Some(home))
        .unwrap_or_else(|| panic!("no project at {}: {}", home.display(), on.said()))
        .id;
    let sets = on.app.runtime.every_tab_set();
    sets.filter(|(project, _)| *project == id)
        .flat_map(|(_, set)| set.tabs())
        .map(|tab| (tab.info.label.as_given(crate::pane::tabs::AsGiven::ForTest)).to_owned())
        .collect()
}

fn open(on: &Loop) -> usize {
    on.app.state.open_projects().count()
}

/// The saved labels of the tabs of project `n` of the session's file.
fn saved_tabs(saved: &Value, n: usize) -> Vec<&str> {
    let tabs = saved["projects"][n]["tabs"].as_array().unwrap();
    tabs.iter().map(|t| t["label"].as_str().unwrap()).collect()
}

fn give_up(on: &mut Loop, by: char) {
    match by {
        'c' => on.ctrl('c'),
        _ => on.press(KeyCode::Esc),
    }
}

/// The wait is on screen with the folder's name, and either key ends it: both
/// projects are open, the tab that isn't on the dead disk runs, and the two that
/// are there aren't started and stay in the save, with the list as it was left.
/// Nothing more starts once the disk answers.
#[test]
fn a_dead_folder_is_named_and_given_up_with_nothing_lost() {
    for by in ['e', 'c'] {
        with_loop(|on| {
            save_one_beside_a_dead_one(on);
            let (dead, other) = (on.sub.clone(), on.other());
            let slow = ReadWatch::holding_looks(&dead);
            pick(on);
            let shown = screen(on);
            assert!(
                shown.contains("here/sub"),
                "it says what it waits for: {shown}"
            );
            assert!(shown.contains("Esc"), "and how to go on: {shown}");
            assert_eq!(open(on), 1, "restored before the disk answered");

            give_up(on, by);
            on.app.land_starting_tabs();
            assert_eq!(open(on), 2, "{}", on.said());
            assert_eq!(on.dir(), other);
            assert_eq!(tabs_at(on, &other), ["lives"]);
            assert_eq!(tabs_at(on, &dead), [""; 0]);

            on.app.save_session();
            let saved = read_manifest(&state_root(on), on.app.state.session_id.unwrap());
            assert_eq!(saved_tabs(&saved, 0), ["lives", "away"]);
            assert_eq!(saved_tabs(&saved, 1), ["there"]);
            let second = &saved["projects"][1];
            assert_eq!(second["left_cwd"], json!(dead));
            assert_eq!(second["left_column"]["filter"], json!("l*"));
            assert_eq!(second["left_column"]["cursor"], json!("later.txt"));

            slow.let_go();
            on.pass();
            assert_eq!(tabs_at(on, &other), ["lives"], "started again");
            assert_eq!(tabs_at(on, &dead), [""; 0], "started late");
            assert_eq!(slow.reads_on_this_thread(), 0);
        });
    }
}

/// A disk that is only slow: the session comes back whole by itself.
#[test]
fn a_slow_folder_restores_by_itself_once_it_answers() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let (dead, other) = (on.sub.clone(), on.other());
        let slow = ReadWatch::holding_looks(&dead);
        pick(on);
        assert_eq!(open(on), 1, "premise: it waits");
        slow.let_go();
        crate::patience::until("the session", Duration::from_millis(5), || {
            on.pass();
            open(on) == 2
        });
        on.app.land_starting_tabs();
        assert_eq!(tabs_at(on, &other), ["lives", "away"]);
        assert_eq!(tabs_at(on, &dead), ["there"]);
        assert_eq!(on.app.state.session_id, Some(ID));
    });
}

/// The project in view is the one on the dead disk. Given up, its list stays
/// empty, and once the disk answers it shows as it was left.
#[test]
fn a_dead_project_in_view_fills_once_its_disk_answers() {
    with_loop(|on| {
        let (dead, other) = (on.sub.clone(), on.other());
        let mut first = project(P1, &dead, &dead, vec![tab("there", &dead)]);
        first["left_column"] = json!({ "cursor": "later.txt", "filter": "l*" });
        let second = project(P2, &other, &other, vec![tab("lives", &other)]);
        save(on, vec![first, second]);
        let slow = ReadWatch::holding_looks(&dead);
        pick(on);
        on.press(KeyCode::Esc);
        on.app.land_starting_tabs();
        assert_eq!(open(on), 2, "{}", on.said());
        assert_eq!(tabs_at(on, &other), ["lives"]);
        assert_eq!(on.dir(), dead);
        assert!(on.app.state.cur().unread, "nothing was read");

        slow.let_go();
        crate::patience::until("the list", Duration::from_millis(5), || {
            on.pass();
            !on.app.state.cur().unread
        });
        let col = on.app.state.cur();
        assert_eq!(col.temp_filter.as_deref(), Some("l*"));
        assert_eq!(col.rows[col.cursor.index].path, dead.join("later.txt"));
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// `spyc attach`: spyc in its own jar restores its session as it starts. While
/// it waits it saves nothing, as its session is still the one in the file.
#[test]
fn a_session_attached_to_waits_on_screen_and_saves_nothing_meanwhile() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let before = read_manifest(&state_root(on), ID);
        let at = state_root(on).join("SLOWDISK.sock");
        on.app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("SLOWDISK", at));
        let slow = ReadWatch::holding_looks(&on.sub);
        let effects = on.app.restore_own_session_here();
        on.run(effects);
        assert!(screen(on).contains("here/sub"), "{}", screen(on));

        on.app.state.keeps_session = true;
        on.app.save_session();
        assert_eq!(read_manifest(&state_root(on), ID), before);
        let files = std::fs::read_dir(state_root(on).join("sessions")).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        let saved: Vec<String> = names.filter(|name| name.contains(".json")).collect();
        assert_eq!(saved, [format!("{ID}.json")], "saved an empty session");

        on.press(KeyCode::Esc);
        on.app.land_starting_tabs();
        assert_eq!(open(on), 2, "{}", on.said());
        assert_eq!(tabs_at(on, &on.other()), ["lives"]);
        assert_eq!(on.app.state.session_name.as_deref(), Some("SLOWDISK"));
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// `q` drops the restore, as it does while the jars are asked: the file stays
/// as it is, and an answer that comes later restores nothing.
#[test]
fn a_restore_dropped_while_it_waits_leaves_the_save_alone() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let before = read_manifest(&state_root(on), ID);
        let slow = ReadWatch::holding_looks(&on.sub);
        pick(on);
        on.keys("q");
        assert_eq!(screen(on), "", "it closed");
        slow.let_go();
        std::thread::sleep(Duration::from_millis(50));
        on.pass();
        assert_eq!(open(on), 1);
        assert_eq!(read_manifest(&state_root(on), ID), before);
    });
}

/// A spyc that has gone since saved the session again while this one waited:
/// it comes back as it was saved last, not as it was read before the wait.
#[test]
fn a_session_saved_again_during_the_wait_comes_back_as_saved_last() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let (dead, other) = (on.sub.clone(), on.other());
        let slow = ReadWatch::holding_looks(&dead);
        pick(on);
        let tabs = vec![tab("later", &other), tab("away", &dead)];
        save(on, vec![project(P1, &other, &other, tabs)]);
        on.press(KeyCode::Esc);
        crate::patience::until("the later save", Duration::from_millis(5), || {
            on.pass();
            screen(on).contains("waiting for a disk")
        });
        assert_eq!(open(on), 1, "restored as it was read first");
        on.press(KeyCode::Esc);
        on.app.land_starting_tabs();
        assert_eq!(tabs_at(on, &other), ["later"]);
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// [`a_session_saved_again_during_the_wait_comes_back_as_saved_last`], with the
/// folder that isn't on the dead disk answering only once the second look for it
/// is under way: `Esc` twice gives up the dead one alone.
#[test]
fn a_folder_that_answers_isnt_given_up_with_the_dead_one() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let (dead, other) = (on.sub.clone(), on.other());
        let slow = ReadWatch::holding_looks(&dead);
        pick(on);
        let tabs = vec![tab("later", &other), tab("away", &dead)];
        save(on, vec![project(P1, &other, &other, tabs)]);
        let (made, is_made) = std::sync::mpsc::channel();
        let (pressed, both_pressed) = std::sync::mpsc::channel();
        std::thread::scope(|threads| {
            let other = other.clone();
            // Another thread's watch: to this one's loop its folder is not dead.
            threads.spawn(move || {
                let late = ReadWatch::holding_looks(&other);
                made.send(()).unwrap();
                late.until_held();
                // A loop that waits for the folder comes to no second `Esc`
                // before it answers, so this ends by the clock there.
                let _ = both_pressed.recv_timeout(Duration::from_millis(200));
                late.let_go();
            });
            is_made.recv().unwrap();
            on.press(KeyCode::Esc);
            assert_eq!(open(on), 1, "premise: it waits again: {}", on.said());
            on.press(KeyCode::Esc);
            let _ = pressed.send(());
        });
        on.app.land_starting_tabs();
        assert_eq!(tabs_at(on, &other), ["later"]);
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// Saved again during the wait with a program in a jar, which is asked before the
/// session comes back: the second of two quick `Esc`s, or `^C`s, finds that
/// screen and doesn't drop the restore the first one went on with.
#[test]
fn a_second_esc_keeps_the_restore_the_first_went_on_with() {
    for by in ['e', 'c'] {
        with_loop(|on| {
            save_one_beside_a_dead_one(on);
            let (dead, other) = (on.sub.clone(), on.other());
            let _slow = ReadWatch::holding_looks(&dead);
            pick(on);
            let jars = super::super::jar_start::short_dir();
            let socket = jars.path().join("silent.sock");
            // It takes a connection and says nothing.
            let silent = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let mut jarred = tab("jarred", &other);
            jarred["jar_socket"] = json!(socket);
            let tabs = vec![tab("later", &other), jarred];
            save(on, vec![project(P1, &other, &other, tabs)]);

            give_up(on, by);
            let shown = screen(on);
            assert!(shown.contains("checking its jars"), "premise: {shown:?}");
            give_up(on, by);
            let shown = screen(on);
            assert!(
                shown.contains("checking its jars"),
                "dropped by {by}: {shown:?}"
            );

            drop(silent);
            std::fs::remove_file(&socket).unwrap();
            crate::patience::until("the session", Duration::from_millis(5), || {
                on.pass();
                screen(on).is_empty()
            });
            on.app.land_starting_tabs();
            let tabs = tabs_at(on, &other);
            assert!(tabs.iter().any(|label| label == "later"), "{tabs:?}");
        });
    }
}

/// A jar that takes a connection and says nothing, until it goes.
struct SilentJar {
    dir: crate::pane::jar::test_dir::TestDir,
    listener: std::os::unix::net::UnixListener,
}

impl SilentJar {
    fn new() -> Self {
        let dir = super::super::jar_start::short_dir();
        let listener = std::os::unix::net::UnixListener::bind(dir.path().join("silent.sock"));
        Self {
            listener: listener.unwrap(),
            dir,
        }
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("silent.sock")
    }

    fn go(self) {
        let socket = self.socket();
        drop(self.listener);
        std::fs::remove_file(socket).unwrap();
    }
}

/// The session that waits for the dead disk is saved again, with a program in
/// `jar` and a tab on that disk, and `Esc` is pressed: its jars are asked.
fn goes_on_to_ask(on: &mut Loop, jar: &SilentJar) {
    let (dead, other) = (on.sub.clone(), on.other());
    let mut jarred = tab("jarred", &other);
    jarred["jar_socket"] = json!(jar.socket());
    let tabs = vec![tab("later", &other), jarred, tab("away", &dead)];
    save(on, vec![project(P1, &other, &other, tabs)]);
    on.press(KeyCode::Esc);
    let shown = screen(on);
    assert!(shown.contains("checking its jars"), "premise: {shown:?}");
}

/// The screen on which a restore goes on to ask the jars: `Esc` closes a help
/// over it and nothing more, and `q` drops the restore, the save left alone.
#[test]
fn esc_closes_the_help_over_a_restore_that_goes_on_and_q_drops_it() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let _slow = ReadWatch::holding_looks(&on.sub);
        pick(on);
        let jar = SilentJar::new();
        goes_on_to_ask(on, &jar);
        let before = read_manifest(&state_root(on), ID);

        on.keys("H");
        let shown = screen(on);
        assert!(shown.contains("Help: a session on its way"), "{shown}");
        for _ in 0..2 {
            on.press(KeyCode::Esc);
            let shown = screen(on);
            assert!(shown.contains("checking its jars"), "{shown:?}");
        }

        on.keys("q");
        assert_eq!(screen(on), "", "it closed");
        jar.go();
        std::thread::sleep(Duration::from_millis(50));
        on.pass();
        assert_eq!(open(on), 1);
        assert_eq!(read_manifest(&state_root(on), ID), before);
    });
}

/// `Esc` there says which key drops the restore, in a narrow terminal too.
#[test]
fn esc_on_a_restore_that_goes_on_names_the_key_that_drops_it() {
    for by in ['e', 'c'] {
        with_loop(|on| {
            save_one_beside_a_dead_one(on);
            let _slow = ReadWatch::holding_looks(&on.sub);
            pick(on);
            let jar = SilentJar::new();
            goes_on_to_ask(on, &jar);
            let shown = drawn_at(&mut on.app, (60, 20));
            assert!(shown.contains("drop it"), "its keys: {shown}");
            give_up(on, by);
            let shown = drawn_at(&mut on.app, (60, 20));
            assert!(shown.contains("q drops the restore"), "by {by}: {shown}");
            jar.go();
        });
    }
}

/// `Esc` ends a search typed there, so `q` is a key again.
#[test]
fn esc_ends_a_search_typed_on_a_restore_that_goes_on() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let _slow = ReadWatch::holding_looks(&on.sub);
        pick(on);
        let jar = SilentJar::new();
        goes_on_to_ask(on, &jar);
        let typing = |on: &Loop| {
            let pager = on.app.view.project().pager.as_ref();
            pager.is_some_and(crate::ui::pager::PagerView::is_typing_search)
        };
        on.keys("/x");
        assert!(typing(on), "premise");
        on.press(KeyCode::Esc);
        assert!(!typing(on), "the search goes on");
        let shown = screen(on);
        assert!(shown.contains("checking its jars"), "{shown:?}");
        on.keys("q");
        assert_eq!(screen(on), "", "it closed");
        jar.go();
    });
}

/// The later save has a folder on the dead disk too: once its jars have
/// answered it waits again, and there `Esc` goes on again.
#[test]
fn esc_goes_on_from_the_wait_that_follows_the_jars() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let (dead, other) = (on.sub.clone(), on.other());
        let slow = ReadWatch::holding_looks(&dead);
        pick(on);
        let jar = SilentJar::new();
        goes_on_to_ask(on, &jar);
        jar.go();
        crate::patience::until("the second wait", Duration::from_millis(5), || {
            on.pass();
            screen(on).contains("waiting for a disk")
        });
        assert_eq!(open(on), 1, "premise: not restored yet");
        on.press(KeyCode::Esc);
        assert_eq!(screen(on), "", "it went on");
        on.app.land_starting_tabs();
        let tabs = tabs_at(on, &other);
        assert!(tabs.iter().any(|label| label == "later"), "{tabs:?}");
        assert!(!tabs.iter().any(|label| label == "away"), "{tabs:?}");
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// [`a_session_that_waits_for_a_disk_is_not_handed_over`], once it has gone on
/// and its jars are asked: spyc still has only the empty project, under the
/// session's name. A help over that screen changes nothing of it.
#[test]
fn a_session_that_goes_on_to_ask_its_jars_is_not_handed_over() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let at = state_root(on).join("SLOWDISK.sock");
        on.app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("SLOWDISK", at));
        on.app.state.session_name = Some("SLOWDISK".into());
        // Another file than the one installed.
        let older = state_root(on).join("older");
        std::fs::write(&older, b"").unwrap();
        on.app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        let _slow = ReadWatch::holding_looks(&on.sub);
        let effects = on.app.restore_own_session_here();
        on.run(effects);
        let jar = SilentJar::new();
        goes_on_to_ask(on, &jar);
        let before = read_manifest(&state_root(on), ID);

        for keys in ["", "H"] {
            on.keys(keys);
            on.app.state.keeps_session = true;
            on.app.save_session();
            let files = std::fs::read_dir(state_root(on).join("sessions")).unwrap();
            let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
            let saved: Vec<String> = names.filter(|name| name.contains(".json")).collect();
            assert_eq!(saved, [format!("{ID}.json")], "saved an empty session");
            let why = on.app.handover_refusal().unwrap_or_default();
            assert!(why.contains("being restored"), "{why:?}");
            let ask = crate::mcp_cmd::McpCommand::Upgrade { ask: 1 };
            let answer = on.app.execute_mcp_command(ask);
            let refused = matches!(&answer, crate::mcp_cmd::McpResponse::Error { message }
                if message.contains("being restored"));
            assert!(refused, "{answer:?}");
        }
        assert_eq!(read_manifest(&state_root(on), ID), before);

        on.press(KeyCode::Esc);
        on.keys("q");
        let why = on.app.handover_refusal().unwrap_or_default();
        assert!(!why.contains("being restored"), "once dropped: {why:?}");
        jar.go();
    });
}

/// `spyc attach` with a newer spyc installed asks for an upgrade, and `^d` for
/// a handover. Either would save the empty project on screen under the
/// session's name, and the next spyc would restore that. Both are refused, and
/// say why, for as long as the session waits.
#[test]
fn a_session_that_waits_for_a_disk_is_not_handed_over() {
    with_loop(|on| {
        save_one_beside_a_dead_one(on);
        let before = read_manifest(&state_root(on), ID);
        let at = state_root(on).join("SLOWDISK.sock");
        on.app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("SLOWDISK", at));
        on.app.state.session_name = Some("SLOWDISK".into());
        // Another file than the one installed.
        let older = state_root(on).join("older");
        std::fs::write(&older, b"").unwrap();
        on.app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        let _slow = ReadWatch::holding_looks(&on.sub);
        let effects = on.app.restore_own_session_here();
        on.run(effects);
        assert!(screen(on).contains("here/sub"), "premise: it waits");

        let ask = crate::mcp_cmd::McpCommand::Upgrade { ask: 1 };
        let answer = on.app.execute_mcp_command(ask);
        let refused = matches!(&answer, crate::mcp_cmd::McpResponse::Error { message }
            if message.contains("waits for a disk"));
        assert!(refused, "{answer:?}");
        on.app.upgrade();
        assert!(!on.app.state.should_quit, "it went on");
        assert!(on.said().contains("waits for a disk"), "{:?}", on.said());
        let why = on.app.handover_refusal().unwrap_or_default();
        assert!(why.contains("waits for a disk"), "{why:?}");
        let files = std::fs::read_dir(state_root(on).join("sessions")).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        let saved: Vec<String> = names.filter(|name| name.contains(".json")).collect();
        assert_eq!(saved, [format!("{ID}.json")], "saved an empty session");
        assert_eq!(read_manifest(&state_root(on), ID), before);

        on.press(KeyCode::Esc);
        let why = on.app.handover_refusal().unwrap_or_default();
        assert!(!why.contains("waits for a disk"), "once restored: {why:?}");
        on.app.land_starting_tabs();
    });
}

/// A copy of a running session, one of its folders on a dead disk: the tab kept
/// unopened there is a copy's still when the copy is restored again, so its
/// program doesn't start beside the original's.
#[test]
fn a_copys_tab_on_a_dead_disk_is_a_copys_at_its_next_restore() {
    with_loop(|on| {
        let (dead, other) = (on.sub.clone(), on.other());
        let first = project(P1, &other, &other, Vec::new());
        let second = project(P2, &dead, &dead, vec![tab("there", &dead)]);
        let live = std::os::unix::process::parent_id();
        let mut saved = manifest(ID, "SLOWDISK", 1_700_000_000, P1, vec![first, second]);
        saved["pid"] = json!(live);
        saved["process_started"] = json!(super::super::manifest_v2::started_at(live));
        write_manifest(&state_root(on), ID, &saved);
        // As a start gives itself one.
        let copy = ID + 1;
        on.app.state.session_id = Some(copy);
        let slow = ReadWatch::holding_looks(&dead);
        pick(on);
        on.press(KeyCode::Esc);
        assert_eq!(open(on), 2, "{}", on.said());
        assert_eq!(tabs_at(on, &dead), [""; 0]);
        on.app.save_session();
        assert_eq!(on.app.state.session_id, Some(copy), "premise: a copy");
        slow.let_go();

        // The copy's spyc has gone, and the original runs on.
        let mut again = read_manifest(&state_root(on), copy);
        assert_eq!(saved_tabs(&again, 1), ["there"]);
        again["pid"] = json!(super::super::manifest_v2::dead_pid());
        write_manifest(&state_root(on), copy, &again);
        let jars = super::super::jar_start::short_dir();
        on.app = App::test_app_in_jars(on.here.clone(), &jars);
        let again = crate::state::sessions::load_manifests();
        let again = again.into_iter().find(|m| m.id == copy).unwrap();
        let effects = on.app.restore_session(&again);
        on.run(effects);
        on.app.land_starting_tabs();
        assert_eq!(tabs_at(on, &dead), ["there"]);
        let sets = on.app.runtime.every_tab_set();
        let held: Vec<bool> = sets
            .flat_map(|(_, set)| set.tabs())
            .map(|tab| tab.info.copy_of.is_some())
            .collect();
        assert_eq!(held, [true], "it started beside the original's");
    });
}
