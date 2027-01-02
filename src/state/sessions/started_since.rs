//! What a spyc started after the save on disk was made, and crashed before it
//! could save (#2541, #2539). `^a R` gives a tab a new id and a new jar, so
//! the save names the program the restart ended, and restored as saved, the
//! tab would start beside the one that runs. Each start is marked before its
//! program can run (`pane::jar::start_mark`), and a saved session is read
//! with the marks: a tab restarted since is the restarted one, one saved as it
//! started names the program that start began, and one whose program has ended
//! names what a restore started in its place.
//!
//! A save takes the marks it says as much as, so an older save of the same tab
//! has only that later one to go by: one whose program has ended is read with
//! the program that runs now ([`follow_each_other`], #2571). A tab `^a R` gave
//! a new id since is linked to its old one by the mark alone, so a save leaves
//! that while another session's file names the old one ([`OtherSaves`],
//! #2540), and so does a restart that began nothing ([`follow_ids`], #2878).

use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::pane::earlier::Earlier;
use crate::pane::jar::start_mark::{Start, mid_start};
use crate::proc_group::Exact;
use crate::state::sessions::{Manifest, SavedProgramState, SavedTab};

/// `manifest` with each tab `starts` says was started since it was saved
/// named as that start left it.
pub(super) fn follow(manifest: &mut Manifest, starts: &[Start]) {
    let saver = manifest.pid.map(|pid| (pid, manifest.process_exact.into()));
    for tab in tabs_of(manifest) {
        if let Some(start) = since(tab, starts) {
            name(tab, start);
        } else if restart_began_nothing(tab, saver, starts) {
            begins_nothing(tab);
        }
    }
}

/// Whether `^a R` ended the program `tab`'s save names, and the spyc that made
/// the save, `saver`, went before the start in its place began anything (#2788):
/// the program didn't end by itself, and the tab was to start. A mark another
/// spyc left may be older than the save, and says nothing of it.
fn restart_began_nothing(tab: &SavedTab, saver: Option<(u32, Exact)>, starts: &[Start]) -> bool {
    let named = matches!(
        tab.program_state,
        SavedProgramState::Running | SavedProgramState::Ended
    );
    let its = |s: &&Start| s.by == saver && s.replaces.contains(&tab.pane_id);
    let exact = saver.is_some_and(|(_, exact)| exact != Exact::NONE);
    (named && exact && !tab.pane_id.is_empty())
        && (starts.iter().filter(its)).any(Start::got_no_further)
        && Earlier::of_saved(tab).shown_ended().is_ok()
}

fn tabs_of(session: &mut Manifest) -> impl Iterator<Item = &mut SavedTab> {
    let closed = (session.closed_projects.iter_mut()).map(|c| &mut c.project);
    (session.projects.iter_mut().chain(closed)).flat_map(|p| &mut p.tabs)
}

/// `manifest` with each tab `^a R` gave a new id since by that id, though the
/// start in its place has begun nothing, as `unbegun` say (#2878). The session
/// with the new id and this one start the one tab then, in the one jar. Not
/// while the tab's program may run, which that start would have ended first.
pub(super) fn follow_ids(manifest: &mut Manifest, unbegun: &[Start]) {
    for tab in tabs_of(manifest).filter(|t| !t.pane_id.is_empty()) {
        let restarts = || (unbegun.iter()).filter(|s| s.replaces.contains(&tab.pane_id));
        let last = restarts().find(|s| !restarts().any(|later| later.replaces.contains(&s.tab)));
        if let Some(last) = last
            && Earlier::of_saved(tab).shown_ended().is_ok()
        {
            tab.pane_id.clone_from(&last.tab);
        }
    }
}

/// `sessions` with each tab whose program has ended named as another of them,
/// its spyc gone, names it, where that one's program runs: a restore keeps a
/// tab's id, so both are the one tab, started again since the older save. A
/// copy of a tab another spyc runs is no such tab. A spyc that runs has its
/// tabs itself: a restore beside it finds a jar of theirs at the id's own
/// socket, and starts a copy of a tab with none, as it always did.
pub(super) fn follow_each_other(sessions: &mut [Manifest]) {
    let follows = |tab: &SavedTab| {
        let copy = tab.copy_of.is_some() || tab.program_state == SavedProgramState::Fresh;
        !tab.pane_id.is_empty() && !copy
    };
    let mut named: HashMap<String, Vec<(usize, SavedTab)>> = HashMap::new();
    for (at, session) in sessions.iter_mut().enumerate() {
        for tab in tabs_of(session).filter(|t| follows(t)) {
            let of_id = named.entry(tab.pane_id.clone()).or_default();
            of_id.push((at, tab.clone()));
        }
    }
    let gone = |at: usize| {
        let session = &sessions[at];
        session.pid != Some(std::process::id()) && !session.running()
    };
    let runs =
        |tab: &SavedTab| tab.jar_program.is_some() && Earlier::of_saved(tab).shown_ended().is_err();
    // Few tabs are in two sessions, and only theirs are looked for.
    let running: HashMap<String, SavedTab> = (named.into_iter())
        .filter(|(_, tabs)| tabs.len() > 1)
        .filter_map(|(id, tabs)| {
            let one = (tabs.into_iter()).find(|(at, tab)| runs(tab) && gone(*at))?;
            Some((id, one.1))
        })
        .collect();
    for tab in sessions.iter_mut().flat_map(tabs_of).filter(|t| follows(t)) {
        if let Some(runs) = running.get(&tab.pane_id)
            && Earlier::of_saved(tab).shown_ended().is_ok()
        {
            tab.jar_socket.clone_from(&runs.jar_socket);
            tab.jar_process = runs.jar_process;
            tab.jar_program = runs.jar_program;
            tab.program_state = runs.program_state;
            tab.unopened = false;
        }
    }
}

/// The files of the sessions but one, read once, when first asked.
pub struct OtherSaves {
    sessions: PathBuf,
    own: Option<String>,
    texts: OnceCell<Option<Vec<String>>>,
}

impl OtherSaves {
    /// Those beside the tokens directory `tokens`, but session `own`'s, where it
    /// is known.
    pub fn beside(tokens: &Path, own: Option<u64>) -> Self {
        Self {
            sessions: tokens.with_file_name("sessions"),
            own: own.map(super::session_file_name),
            texts: OnceCell::new(),
        }
    }

    /// Read them now, for a later [`Self::name`] to ask no disk.
    pub fn read_ahead(&self) {
        self.texts.get_or_init(|| self.read().ok());
    }

    /// Whether one names a tab by one of `ids`, looked for as text: a file
    /// this spyc can't parse counts. So may one that is there and can't be
    /// read, or a directory that can't be listed.
    pub fn name(&self, ids: &[String]) -> bool {
        let mut ids = ids.iter().filter(|id| !id.is_empty()).peekable();
        if ids.peek().is_none() {
            return false;
        }
        match self.texts.get_or_init(|| self.read().ok()) {
            Some(texts) => ids.any(|id| {
                let id = format!("\"{id}\"");
                texts.iter().any(|text| text.contains(&id))
            }),
            None => true,
        }
    }

    fn read(&self) -> std::io::Result<Vec<String>> {
        let found = |e: &std::io::Error| e.kind() != std::io::ErrorKind::NotFound;
        let files = match crate::state::private::list(&self.sessions) {
            Err(e) if !found(&e) => return Ok(Vec::new()),
            files => files?,
        };
        let others = (files.into_iter())
            .filter(|f| self.own.as_ref().is_none_or(|own| f.name != own.as_str()))
            .filter(|f| f.path.extension().is_some_and(|x| x == "json"));
        let mut texts = Vec::new();
        for file in others {
            crate::reads_here::reading();
            match crate::state::private::read_to_string(&file.path) {
                Err(e) if !found(&e) => {}
                text => texts.push(text?),
            }
        }
        Ok(texts)
    }
}

/// A session's file in `dir` that names a tab by one of `ids`, looked for as text,
/// and that no restore can parse: what it says of the tab isn't known.
pub fn unparsed_naming(dir: &Path, ids: &[String]) -> Option<PathBuf> {
    let files = crate::state::private::list(dir).ok()?;
    let files = (files.into_iter()).filter(|f| f.path.extension().is_some_and(|x| x == "json"));
    files.map(|f| f.path).find(|path| {
        crate::reads_here::reading();
        crate::state::private::read_to_string(path).is_ok_and(|text| {
            let named = ids.iter().any(|id| text.contains(&format!("\"{id}\"")));
            named
                && (serde_json::from_str(&text)
                    .ok()
                    .and_then(super::parse_manifest))
                .is_none()
        })
    })
}

/// The start in `tab`'s place that its save doesn't name: its last restart,
/// the start that save caught going, once it had started something or is known
/// to have started nothing, one told to end whose program it doesn't name, or
/// one made since that save's own program ended ([`since_its_end`]).
///
/// A restart ends the program before it, so a tab whose saved program runs was
/// saved after any restart of its id: the mark is one an older spyc passed over
/// (#2563).
fn since<'a>(tab: &SavedTab, starts: &'a [Start]) -> Option<&'a Start> {
    if tab.pane_id.is_empty() {
        return None;
    }
    let runs = tab.jar_program.is_some_and(crate::pane::jar::program_runs);
    let restarts = || {
        (starts.iter())
            .filter(|s| !runs && s.began())
            .filter(|s| s.replaces.contains(&tab.pane_id))
    };
    // One a later restart replaced, its mark not yet gone, isn't the last.
    let last = restarts().find(|s| !restarts().any(|later| later.replaces.contains(&s.tab)));
    last.or_else(|| {
        (starts.iter()).find(|s| s.tab == tab.pane_id).filter(|s| {
            if s.jar.is_none() && s.program.is_none() && !s.asked() {
                // A save that names a program has that to go by.
                return s.got_no_further() && mid_start(tab) && tab.jar_program.is_none();
            }
            let unnamed = mid_start(tab) || (s.told && tab.jar_program.is_none());
            unnamed || since_its_end(tab, s)
        })
    })
}

/// Whether `start`, of `tab` by the id its save has, as a restore's is, was
/// made since that save: the mark names another jar and program than the save
/// does, and the save's has ended, as every start finds first. A mark of the
/// save's own start, or of its jar taken back, names what the save does.
fn since_its_end(tab: &SavedTab, start: &Start) -> bool {
    let own_jar = start.jar.is_some() && start.jar == tab.jar_process;
    let own_program = start.program.is_some() && start.program == tab.jar_program;
    !own_jar && !own_program && Earlier::of_saved(tab).shown_ended().is_ok()
}

/// `tab` as a save made once `start` had got so far would have it.
fn name(tab: &mut SavedTab, start: &Start) {
    if start.got_no_further() {
        begins_nothing(tab);
        return;
    }
    let was = tab.jar_socket.take();
    tab.jar_socket = (start.socket.clone()).or_else(|| {
        // The mark couldn't write the path: beside the jar the tab had.
        start.jar?;
        let name = crate::pane::jar::place::short_name(&start.tab);
        Some(was?.with_file_name(format!("{name}.sock")))
    });
    tab.pane_id.clone_from(&start.tab);
    tab.jar_process = start.jar;
    tab.jar_program = start.program;
    tab.program_state = match start.program {
        _ if start.told => SavedProgramState::ToldToEnd,
        Some(_) => SavedProgramState::Running,
        None => SavedProgramState::Starting,
    };
    if !start.told && start.ran_nothing() {
        begins_nothing(tab);
    }
    tab.unopened = false;
    tab.copy_of = None;
}

/// `tab` as one whose start ran nothing: that began once the program before it
/// was found ended, so nothing of the tab runs, and its save names nothing
/// that did ([`SavedTab::says_it_ran`]).
const fn begins_nothing(tab: &mut SavedTab) {
    tab.program_state = SavedProgramState::Ended;
    tab.jar_process = None;
    tab.jar_program = None;
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::state::sessions::{JarProcess, parse_manifest};

    /// A session whose one tab was saved as `tab`, in `state`.
    fn session(tab: serde_json::Value) -> Manifest {
        let mut saved = serde_json::json!({"command": "cat", "label": "cat", "cwd": "/w"});
        (saved.as_object_mut().unwrap()).extend(tab.as_object().unwrap().clone());
        parse_manifest(serde_json::json!({
            "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w", "tabs": [saved],
            "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
        }))
        .expect("a session")
    }

    fn process(pid: u32) -> JarProcess {
        JarProcess {
            pid,
            started: 5,
            exact: crate::proc_group::Exact::NONE,
        }
    }

    fn start(tab: &str, replaces: &[&str], program: Option<u32>) -> Start {
        Start {
            tab: tab.into(),
            replaces: replaces.iter().map(ToString::to_string).collect(),
            socket: Some(format!("/j/{tab}.sock").into()),
            jar: program.map(|pid| process(pid + 1)),
            program: program.map(process),
            unasked: false,
            told: false,
            by: None,
        }
    }

    /// The tab `tab` as read with `starts`: its id, jar, program and state.
    fn read(
        tab: serde_json::Value,
        starts: &[Start],
    ) -> (String, Option<String>, Option<u32>, SavedProgramState) {
        let mut session = session(tab);
        follow(&mut session, starts);
        let tab = session.projects[0].tabs.remove(0);
        let jar = tab.jar_socket.map(|s| s.display().to_string());
        let program = tab.jar_program.map(|p| p.pid);
        (tab.pane_id, jar, program, tab.program_state)
    }

    fn ran(id: &str) -> serde_json::Value {
        serde_json::json!({
            "pane_id": id, "jar_socket": format!("/j/{id}.sock"), "program_state": "running",
            "jar_program": {"pid": 10, "started": 5},
        })
    }

    /// #2541: a tab restarted since its save is read as the restarted tab, the
    /// last of several restarts, however its marks are listed.
    #[test]
    fn a_tab_restarted_since_its_save_is_read_as_its_last_restart() {
        let last = (
            "c".to_string(),
            Some("/j/c.sock".to_string()),
            Some(30),
            SavedProgramState::Running,
        );
        let mut starts = vec![
            start("b", &["a"], Some(20)),
            start("c", &["a", "b"], Some(30)),
        ];
        assert_eq!(read(ran("a"), &starts), last);
        starts.reverse();
        assert_eq!(read(ran("a"), &starts), last);
        assert_eq!(read(ran("b"), &starts), last);
    }

    /// One whose program nothing named yet is a tab still starting: nothing
    /// says what it ran.
    #[test]
    fn a_restart_with_no_program_named_yet_reads_as_starting() {
        assert_eq!(
            read(ran("a"), &[start("b", &["a"], None)]),
            (
                "b".to_string(),
                Some("/j/b.sock".to_string()),
                None,
                SavedProgramState::Starting,
            )
        );
    }

    /// One whose jar went before any spyc asked it for its program ran
    /// nothing, and its tab can start again. While that jar runs, or once a
    /// spyc has asked it, nothing says so.
    #[test]
    fn a_restart_whose_jar_was_never_asked_reads_as_ended() {
        let here = crate::pane::jar::process_of(std::process::id());
        let gone = Some(crate::pane::jar::test_dir::gone_jar());
        let state = |jar, unasked| {
            let restarted = Start {
                jar,
                unasked,
                ..start("b", &["a"], None)
            };
            let (tab, _, program, state) = read(ran("a"), &[restarted]);
            assert_eq!((tab.as_str(), program), ("b", None));
            state
        };
        assert!(here.is_some(), "premise: this test's own start is read");
        assert_eq!(
            [state(gone, true), state(here, true), state(gone, false)],
            [
                SavedProgramState::Ended,
                SavedProgramState::Starting,
                SavedProgramState::Starting,
            ],
            "(never asked and gone, still running, asked and gone)"
        );
    }

    /// #2539: a tab saved as it started is read with the program its start
    /// named. One saved running keeps what its save says: another tab's
    /// start, or its own, says no more.
    #[test]
    fn a_tab_saved_starting_is_read_with_the_program_its_start_named() {
        let starts = [start("a", &[], Some(20)), start("z", &["y"], Some(40))];
        let starting = serde_json::json!({
            "pane_id": "a", "jar_socket": "/j/a.sock", "program_state": "starting",
        });
        assert_eq!(
            read(starting, &starts),
            (
                "a".to_string(),
                Some("/j/a.sock".to_string()),
                Some(20),
                SavedProgramState::Running,
            )
        );
        let (runs, running) = running();
        assert_eq!(read(running, &starts).2, Some(runs.0.id()));
        let unnamed = serde_json::json!({"jar_socket": "/j/x.sock"});
        let nameless = start("b", &[""], Some(20));
        assert_eq!(read(unnamed, &[nameless]).2, None, "a tab with no id");
    }

    /// #2878: a tab `^a R` gave new ids, each start having begun nothing, has the
    /// last of them, however the marks are listed. One whose program runs was
    /// saved since, and keeps its own.
    #[test]
    fn a_tab_whose_restarts_began_nothing_is_read_by_its_last_id() {
        let mut unbegun = vec![start("b", &["a"], None), start("c", &["a", "b"], None)];
        let id = |tab: serde_json::Value, unbegun: &[Start]| {
            let mut session = session(tab);
            follow_ids(&mut session, unbegun);
            let tab = session.projects[0].tabs.remove(0);
            (tab.pane_id, tab.jar_program.map(|p| p.pid))
        };
        for _ in 0..2 {
            for tab in ["a", "b", "c"] {
                assert_eq!(id(ran(tab), &unbegun), ("c".to_string(), Some(10)), "{tab}");
            }
            assert_eq!(id(ran("z"), &unbegun).0, "z", "another tab");
            unbegun.reverse();
        }
        let (runs, running) = running();
        assert_eq!(id(running, &unbegun), ("a".to_string(), Some(runs.0.id())));
    }

    /// A program that runs until dropped.
    struct Runs(std::process::Child);

    impl Drop for Runs {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The tab `a` as saved with a program that runs.
    fn running() -> (Runs, serde_json::Value) {
        use crate::fork_lock::Fork as _;
        use std::os::unix::process::CommandExt as _;
        let runs = std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .fork_spawn()
            .unwrap();
        let mut tab = ran("a");
        tab["jar_program"] =
            serde_json::to_value(crate::pane::jar::process_of(runs.id()).unwrap()).unwrap();
        (Runs(runs), tab)
    }

    /// #2563: a tab whose saved program runs was saved after any restart its id
    /// had, which ended the program before it: a mark of one that an older spyc
    /// passed over says nothing of the tab. Once that program has ended, the
    /// mark is followed.
    #[test]
    fn a_restarts_mark_older_than_the_save_isnt_followed() {
        let older = [start("b", &["a"], Some(20))];
        let (runs, running) = running();
        let (tab, _, program, _) = read(running.clone(), &older);
        assert_eq!((tab.as_str(), program), ("a", Some(runs.0.id())));
        drop(runs);
        let (tab, _, program, _) = read(running, &older);
        assert_eq!((tab.as_str(), program), ("b", Some(20)));
    }

    /// #2571: an older save of a tab, its program ended, is read with the
    /// program a later session's save names, while that runs. A copy keeps to
    /// itself, and so does a save whose own program runs.
    #[test]
    fn an_old_save_is_read_with_the_program_a_later_one_names() {
        let (runs, later) = running();
        let read = |old: serde_json::Value| {
            let mut sessions = [session(later.clone()), session(old)];
            follow_each_other(&mut sessions);
            let program = |s: &Manifest| s.projects[0].tabs[0].jar_program.map(|p| p.pid);
            assert_eq!(program(&sessions[0]), Some(runs.0.id()), "the later one");
            program(&sessions[1])
        };
        assert_eq!(read(ran("a")), Some(runs.0.id()));
        assert_eq!(read(ran("b")), Some(10), "another tab");
        let mut copy = ran("a");
        copy["copy_of"] = "elsewhere".into();
        assert_eq!(read(copy), Some(10), "a copy");
        let (other, mut own) = running();
        own["pane_id"] = "a".into();
        assert_eq!(read(own), Some(other.0.id()), "its own runs");
    }

    /// A spyc that runs has its tabs itself: an old save of one follows no save
    /// of that spyc's, and follows the same save once that spyc is gone.
    #[test]
    fn an_old_save_follows_no_save_of_a_spyc_that_runs() {
        let (runs, later) = running();
        for (spyc, program) in [(Some(std::process::id()), 10), (None, runs.0.id())] {
            let mut sessions = [session(later.clone()), session(ran("a"))];
            sessions[0].pid = spyc;
            follow_each_other(&mut sessions);
            let read = sessions[1].projects[0].tabs[0].jar_program;
            assert_eq!(read.map(|p| p.pid), Some(program), "saved by {spyc:?}");
        }
    }

    /// #2563: a start its spyc marked and got no further with, that spyc gone,
    /// shows a tab saved meanwhile to run nothing, as does a mark of this process
    /// that this spyc never wrote, an `:upgrade`'s spyc before it. While that
    /// spyc runs, or where nothing says which machine's it was, it shows nothing.
    #[test]
    fn a_start_that_got_no_further_than_its_mark_reads_as_ended() {
        let here = serde_json::to_value(crate::proc_group::table::here()).unwrap();
        assert!(here["process_boot"].is_string(), "premise: {here}");
        let gone = serde_json::json!({
            "pid": crate::pane::jar::test_dir::gone_jar().pid, "started": 5,
        });
        let mut own = serde_json::to_value(crate::proc_group::own_exact()).unwrap();
        own["pid"] = std::process::id().into();
        own["started"] = serde_json::json!(crate::proc_group::own_start_secs());
        let runs = crate::pane::jar::process_of(std::os::unix::process::parent_id());
        assert!(
            runs.is_some(),
            "premise: this test's parent's start is read"
        );
        let runs = serde_json::to_value(runs).unwrap();
        let read = |tab: &serde_json::Value, spyc: &serde_json::Value, table: bool| {
            let tmp = tempfile::tempdir().unwrap();
            let write = |path: &str, said: &serde_json::Value| {
                let path = tmp.path().join(path);
                crate::state::private::make_dir(path.parent().unwrap()).unwrap();
                crate::state::private::write(&path, said.to_string().as_bytes()).unwrap();
            };
            let saved = serde_json::to_value(session(tab.clone())).unwrap();
            write("sessions/7.json", &saved);
            let mut mark = spyc.clone();
            let said = mark.as_object_mut().unwrap();
            if table {
                said.extend(here.as_object().unwrap().clone());
            }
            let start = Start {
                tab: "b".into(),
                socket: Some("/j/b.sock".into()),
                unasked: true,
                ..Start::default()
            };
            said.insert("start".into(), serde_json::to_value(start).unwrap());
            write("jar-tokens/.0123456789abcdef.starting", &mark);
            let read = crate::state::sessions::load_manifests_in(&tmp.path().join("sessions"));
            let tab = &read[0].projects[0].tabs[0];
            (tab.program_state, tab.jar_program.map(|p| p.pid))
        };
        let caught = serde_json::json!({"pane_id": "b", "program_state": "starting"});
        let mut named = ran("b");
        named["program_state"] = "starting".into();
        assert_eq!(
            [
                read(&caught, &gone, true),
                read(&caught, &own, true),
                read(&caught, &runs, true),
                read(&caught, &gone, false),
                read(&named, &gone, true),
            ],
            [
                (SavedProgramState::Ended, None),
                (SavedProgramState::Ended, None),
                (SavedProgramState::Starting, None),
                (SavedProgramState::Starting, None),
                (SavedProgramState::Starting, Some(10)),
            ],
            "(its spyc gone, upgraded, running, on a machine not named; the save names a program)"
        );
    }

    /// A restored tab keeps its id, so its start's mark replaces none. It is
    /// followed once what the save names has ended, as the start found first,
    /// and not where it is the save's own: a take-back's, or an earlier start's.
    #[test]
    fn a_restored_tabs_start_is_read_once_its_saves_program_has_ended() {
        let later = start("a", &[], Some(20));
        let ended = serde_json::json!({
            "pane_id": "a", "jar_socket": "/j/a.sock", "program_state": "ended",
        });
        for saved in [ran("a"), ended] {
            let (_, _, program, state) = read(saved, std::slice::from_ref(&later));
            assert_eq!((program, state), (Some(20), SavedProgramState::Running));
        }
        let mut own = ran("a");
        own["jar_process"] = serde_json::to_value(process(21)).unwrap();
        assert_eq!(
            read(own, std::slice::from_ref(&later)).2,
            Some(10),
            "its jar"
        );
        let unnamed = Start {
            jar: None,
            program: Some(process(10)),
            ..later
        };
        let mut told = ran("a");
        told["program_state"] = "told_to_end".into();
        assert_eq!(
            read(told, &[unnamed]).3,
            SavedProgramState::ToldToEnd,
            "its program"
        );
    }

    /// #2050: a start that failed, its jar told to end, reads so, whichever of
    /// its save and its mark names the program, and whether it was a restart.
    #[test]
    fn a_failed_start_reads_as_told_to_end() {
        let told = |id: &str, replaces: &[&str], program| Start {
            told: true,
            ..start(id, replaces, program)
        };
        let nameless = serde_json::json!({
            "pane_id": "a", "jar_socket": "/j/a.sock", "program_state": "told_to_end",
        });
        let starting = serde_json::json!({
            "pane_id": "a", "jar_socket": "/j/a.sock", "program_state": "starting",
        });
        for (saved, start, id, program) in [
            (nameless, told("a", &[], Some(20)), "a", Some(20)),
            (starting.clone(), told("a", &[], Some(20)), "a", Some(20)),
            (starting, told("a", &[], None), "a", None),
            (ran("a"), told("b", &["a"], Some(20)), "b", Some(20)),
        ] {
            let (tab, _, ran, state) = read(saved, &[start]);
            assert_eq!(
                (tab.as_str(), ran, state),
                (id, program, SavedProgramState::ToldToEnd)
            );
        }
        let (runs, running) = running();
        assert_eq!(
            read(running, &[told("a", &[], Some(20))]).2,
            Some(runs.0.id()),
            "a save that names what runs"
        );
    }

    /// A start whose jar was asked for its program, and that couldn't name the
    /// jar in its mark, may have begun one: read off the disk, a tab saved as it
    /// started names no program, whichever its save names. So is a tab it
    /// restarted. One no jar was asked for began nothing.
    #[test]
    fn a_start_asked_with_no_jar_named_leaves_no_program_to_go_by() {
        let read = |tab: &serde_json::Value, unasked: bool, socket: Option<&str>| {
            let tmp = tempfile::tempdir().unwrap();
            let write = |path: &str, said: &serde_json::Value| {
                let path = tmp.path().join(path);
                crate::state::private::make_dir(path.parent().unwrap()).unwrap();
                crate::state::private::write(&path, said.to_string().as_bytes()).unwrap();
            };
            let saved = serde_json::to_value(session(tab.clone())).unwrap();
            write("sessions/7.json", &saved);
            let start = Start {
                socket: socket.map(Into::into),
                unasked,
                ..start("b", &["a"], None)
            };
            let mark = serde_json::json!({"pid": 1, "started": 5, "start": start});
            write("jar-tokens/.0123456789abcdef.starting", &mark);
            let read = crate::state::sessions::load_manifests_in(&tmp.path().join("sessions"));
            let tab = &read[0].projects[0].tabs[0];
            (tab.program_state, tab.jar_program.map(|p| p.pid))
        };
        let mut caught = ran("b");
        caught["program_state"] = "starting".into();
        let nothing_named = (SavedProgramState::Starting, None);
        let jar = Some("/j/b.sock");
        assert_eq!(read(&caught, false, jar), nothing_named, "caught starting");
        assert_eq!(read(&ran("a"), false, jar), nothing_named, "restarted");
        assert_eq!(
            read(&caught, true, jar),
            (SavedProgramState::Starting, Some(10)),
            "never asked"
        );
        assert_eq!(
            read(&ran("a"), false, None),
            (SavedProgramState::Running, Some(10)),
            "a restart with no jar, crashed before its program"
        );
    }

    /// A jar whose path the mark couldn't write is beside the one it replaced.
    #[test]
    fn a_jar_whose_path_isnt_text_is_beside_the_one_before() {
        let unwritten = Start {
            socket: None,
            ..start("b", &["a"], Some(20))
        };
        let name = crate::pane::jar::place::short_name("b");
        assert_eq!(
            read(ran("a"), &[unwritten]).1,
            Some(
                Path::new("/j")
                    .join(format!("{name}.sock"))
                    .display()
                    .to_string()
            )
        );
    }

    /// Read off the disk: the saved session's tab is the restarted one, for
    /// every reader of the sessions, and the sweep spares both jars.
    #[test]
    fn a_saved_session_is_read_with_the_marks_beside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (sessions, marks) = (tmp.path().join("sessions"), tmp.path().join("jar-tokens"));
        let write = |path: &Path, said: &serde_json::Value| {
            crate::state::private::make_dir(path.parent().unwrap()).unwrap();
            crate::state::private::write(path, said.to_string().as_bytes()).unwrap();
        };
        let saved = serde_json::to_value(session(ran("a"))).unwrap();
        write(&sessions.join("7.json"), &saved);
        let mark = serde_json::json!({
            "pid": 1, "started": 5, "start": start("b", &["a"], Some(20)),
        });
        write(&marks.join(".0123456789abcdef.starting"), &mark);
        let read = crate::state::sessions::load_manifests_in(&sessions);
        assert_eq!(read[0].projects[0].tabs[0].pane_id, "b");
        let named = crate::state::sessions::jar_sockets_named_in(&sessions).unwrap();
        let both = ["/j/a.sock", "/j/b.sock"].map(std::path::PathBuf::from);
        assert_eq!(named.into_iter().collect::<Vec<_>>(), both);
    }

    /// SPYC-TRAP `restart-read-with-marks`: the save that names the restarted
    /// tab lands, and takes its mark, as another spyc has just read the save
    /// before it. The marks were read first, so the tab is the restarted one.
    #[test]
    fn a_save_that_lands_mid_read_doesnt_bring_the_ended_program_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (sessions, marks) = (tmp.path().join("sessions"), tmp.path().join("jar-tokens"));
        for dir in [&sessions, &marks] {
            crate::state::private::make_dir(dir).unwrap();
        }
        let write = |path: &Path, said: &serde_json::Value| {
            crate::state::private::write(path, said.to_string().as_bytes()).unwrap();
        };
        let file = sessions.join("7.json");
        let mark = marks.join(".0123456789abcdef.starting");
        write(&file, &serde_json::to_value(session(ran("a"))).unwrap());
        write(
            &mark,
            &serde_json::json!({"pid": 1, "started": 5, "start": start("b", &["a"], Some(20))}),
        );
        let gone = mark.clone();
        crate::state::sessions::mid_read::after_read_for_test(move || {
            write(&file, &serde_json::to_value(session(ran("b"))).unwrap());
            std::fs::remove_file(gone).unwrap();
        });
        let read = crate::state::sessions::load_manifests_in(&sessions);
        assert!(!mark.exists(), "premise: the save landed mid-read");
        assert_eq!(read[0].projects[0].tabs[0].pane_id, "b");
    }

    /// A closed project's tab restarted since the save is the restarted one
    /// too: reopened, the project takes its program back and starts none.
    #[test]
    fn a_closed_projects_tab_is_read_as_its_last_restart() {
        let mut session = session(ran("a"));
        let project = session.projects.remove(0);
        session
            .closed_projects
            .push(crate::state::sessions::ClosedProject {
                closed_secs: 100,
                project,
            });
        follow(&mut session, &[start("b", &["a"], Some(20))]);
        let tab = &session.closed_projects[0].project.tabs[0];
        assert_eq!(
            (tab.pane_id.as_str(), tab.jar_program.map(|p| p.pid)),
            ("b", Some(20))
        );
    }

    /// A tab whose saved program runs as another user was saved after any
    /// restart of its id, as one whose program is this user's was (#2563).
    #[test]
    fn a_program_that_runs_as_another_user_is_the_tabs_last() {
        let Some(program) = crate::proc_group::other_user_tests::others_program() else {
            return;
        };
        let mut tab = ran("a");
        tab["jar_program"] = serde_json::to_value(program).unwrap();
        let (id, _, named, _) = read(tab, &[start("b", &["a"], Some(20))]);
        assert_eq!((id.as_str(), named), ("a", Some(1)));
    }
}
