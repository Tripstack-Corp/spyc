//! Pin each Codex pane to its exact session within its captured home.
//! Explicit resume and hook ids take precedence. The off-thread discovery
//! worker scans separate home trees and applies only to the panes it captured.
//! [`whose`] says which file is which tab's, and gives a tab none where more
//! than one could have written it. [`writers`] asks the system which codex has a
//! file open, and that settles it. Readers never select an unclaimed rollout.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::{App, Wake};
use crate::pane::pty_host::LaunchEnvironment;
use crate::state::codex_transcript::RolloutMeta;
use crate::state::sessions::{AgentKind, Manifest, load_manifests_in};

mod elsewhere;
mod whose;
pub(super) mod writers;

use elsewhere::Elsewhere;
use whose::{CodexRun, Seen, assign_codex_sessions};
use writers::{Tab, Written};

/// Quiesce discovery after this long without pane output. A reader stays
/// unbound rather than substituting another session when discovery is idle.
const PIN_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// The scan worker waits this long before reading the session dir, so repeated
/// kicks while the rollout hasn't appeared yet *poll* rather than busy-spin.
const SCAN_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// One unpinned codex tab, as the pure assignment sees it.
#[derive(Debug, Clone)]
pub(super) struct UnpinnedTab {
    pub idx: usize,
    /// Canonicalized by the caller so this stays a plain string compare.
    pub cwd: String,
    pub spawn: u64,
}

/// The codexes spyc knows of.
#[derive(Default)]
pub(super) struct Codexes {
    /// Whether a scan of their files is in flight.
    pub scanning: bool,
    /// Each one it has had in a tab, those gone among them.
    runs: Vec<CodexRun>,
    /// Those in other spycs' tabs that may write beside them.
    elsewhere: Vec<CodexRun>,
    /// The conversations of the sessions this one was copied from, whose own
    /// codexes may go on in them.
    originals: HashSet<String>,
    /// The conversations some codex was seen to have open. Once it closes one,
    /// the times would give that to a tab that waits; only a tab that opens it
    /// is in it.
    seen_open: HashSet<String>,
}

/// What a scan found.
#[derive(Default)]
pub(super) struct Look {
    pub homes: Vec<HomeSnapshot>,
    /// The codexes in other sessions' tabs, read after the homes: whoever
    /// wrote what is found there may have been saved since.
    elsewhere: Vec<Elsewhere>,
    /// [`crate::proc_group::starts_hold`], as the scan ended.
    starts_hold: bool,
}

#[cfg(test)]
impl From<Vec<HomeSnapshot>> for Look {
    /// What a scan finds with no other session and a clock never set.
    fn from(homes: Vec<HomeSnapshot>) -> Self {
        Self {
            homes,
            elsewhere: Vec::new(),
            starts_hold: true,
        }
    }
}

/// Worker result scoped to the home and pane ids that requested its scan.
pub(super) struct HomeSnapshot {
    pub home: PathBuf,
    pub pane_ids: HashSet<String>,
    pub rollouts: Vec<RolloutMeta>,
    /// Those of the rollouts that some codex has open.
    pub written: Vec<Written>,
}

/// Pane identity and an owned path to its private post-rc metadata.
struct LaunchRecord {
    id: String,
    cwd: PathBuf,
    home: Option<PathBuf>,
    env_file: Option<PathBuf>,
    /// The program of a pane taken back from its jar, which wrote its metadata
    /// for the spyc that started it.
    program: Option<crate::state::sessions::JarProcess>,
    /// The tab's program: codex, or what it runs under.
    pid: Option<u32>,
    /// Since when its codex has run, where its conversation isn't known.
    waits_since: Option<u64>,
}

fn collect_home_snapshots(records: Vec<LaunchRecord>) -> Vec<HomeSnapshot> {
    let mut homes: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let on = |r: &LaunchRecord| {
        let program = r.pid?;
        let since = r.waits_since;
        Some((Tab { program, since }, writers::terminal_of(program)?))
    };
    let tabs: Vec<_> = records.iter().filter_map(on).collect();
    let waiting = |r: &LaunchRecord| Some((canonical(&r.cwd), r.waits_since?));
    let waiting: Vec<_> = records.iter().filter_map(waiting).collect();
    // One not written since a waiting tab in its directory started is no such
    // tab's yet.
    let in_doubt = |r: &&RolloutMeta| {
        let may = |(cwd, since): &(String, u64)| cwd_eq(&r.cwd, cwd) && *since <= r.mtime_secs;
        waiting.iter().any(may)
    };
    for record in records {
        let home = record.home.or_else(|| {
            let env = match record.program {
                Some(program) => LaunchEnvironment::of_program(program)?,
                None => LaunchEnvironment::read(record.env_file.as_deref()?)?,
            };
            crate::agent::codex_home::from_launch(&env, &record.cwd)
        });
        if let Some(home) = home {
            homes.entry(home).or_default().insert(record.id);
        }
    }
    homes
        .into_iter()
        .map(|(home, pane_ids)| {
            let rollouts = crate::state::codex_transcript::scan_rollout_metas(&home);
            let doubtful = rollouts.iter().filter(in_doubt);
            let doubtful: HashSet<&str> = doubtful.map(|r| r.uuid.as_str()).collect();
            let files = if doubtful.is_empty() {
                Vec::new()
            } else {
                let wanted = |uuid: &str| doubtful.contains(uuid);
                crate::state::codex_transcript::rollouts_of(&home, wanted)
            };
            let written = writers::written(files, &tabs);
            HomeSnapshot {
                home,
                pane_ids,
                rollouts,
                written,
            }
        })
        .collect()
}

/// `dir` with its links followed, as text to compare.
fn canonical(dir: &std::path::Path) -> String {
    let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    real.to_string_lossy().into_owned()
}

/// Whether a codex tab is recent enough to keep trying to pin: within
/// [`PIN_WINDOW`] of its last output, or of its spawn if it hasn't emitted yet.
///
/// Pure so the spawn-vs-output distinction is testable without a live pane — it is
/// the fix for the wrong-transcript bug and deserves to be pinned by a test rather
/// than inferred from a timer.
fn codex_pin_window_open(
    last_output_at: Option<std::time::Instant>,
    spawn_at: std::time::Instant,
) -> bool {
    last_output_at.unwrap_or(spawn_at).elapsed() < PIN_WINDOW
}

/// Same-directory check tolerating the macOS `/private` symlink, in either
/// direction (the rollout's `session_meta` cwd vs the tab's canonicalized cwd).
fn cwd_eq(session_cwd: &str, tab_cwd: &str) -> bool {
    session_cwd == tab_cwd
        || session_cwd.trim_prefix("/private") == tab_cwd
        || tab_cwd.trim_prefix("/private") == session_cwd
}

impl App {
    /// Whether any codex tab is still unpinned and recently ACTIVE — i.e. worth a
    /// scan.
    ///
    /// The window runs from the pane's last output, not its spawn, and that
    /// distinction is the whole bug it fixes. codex writes its rollout when it first
    /// does something, not when it starts; a spawn-anchored window closed 30s after
    /// launch, so a tab you opened and read for a minute before typing was never
    /// pinned — permanently. `^a v` then fell through to the mtime heuristic, which
    /// hands every pane in a cwd to whichever codex session is *busiest*, including
    /// another spyc instance's. That is exactly how it came to show the wrong
    /// conversation.
    ///
    /// Still quiesces, on two independent conditions: a pinned tab drops out
    /// immediately (`codex_session_id` is set), and an idle one drops out
    /// [`PIN_WINDOW`] after it stops emitting. So a codex that never writes a
    /// rollout costs one scan per output burst while it is active, not forever.
    fn needs_codex_pin(&self) -> bool {
        self.runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs())
            .any(|e| {
                (e.info.codex_session_id.is_none() || e.info.codex_home.is_none())
                    && codex_pin_window_open(e.info.last_output_at, e.info.spawn_at)
                    && e.info.agent().kind() == AgentKind::Codex
            })
    }

    /// Kick an off-thread home-scoped scan when a codex tab still needs
    /// pinning and none is in flight. The snapshot lands in `codex_pin_pending`
    /// and wakes the loop (`Message::Wake(Wake::CodexSession)`); `apply_codex_session_pins`
    /// does the assignment. The scan reads every rollout's first line, so it runs
    /// OFF the loop — never on the render/input path.
    pub(crate) fn kick_codex_session_scan(&mut self) {
        if !self.needs_codex_pin() || self.runtime.codexes.scanning {
            return;
        }
        self.runtime.codexes.scanning = true;
        let records = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|entry| entry.info.agent().kind() == AgentKind::Codex)
            .map(|entry| LaunchRecord {
                id: entry.info.id.clone(),
                cwd: entry.info.cwd.clone(),
                home: entry.info.codex_home.clone(),
                env_file: entry
                    .pane
                    .host
                    .launch_environment_path()
                    .map(std::path::Path::to_path_buf),
                program: (entry.pane.host.jar_facts().program()).filter(|_| entry.pane.adopted()),
                pid: entry.pane.process_id(),
                waits_since: (entry.info.codex_session_id.is_none())
                    .then(|| entry.info.agent_epoch_secs()),
            })
            .collect();
        let own = self.state.session_id;
        let saved = crate::state::sessions::sessions_dir();
        let started = self.runtime.codexes.runs.iter().map(CodexRun::started);
        let since = started.min().unwrap_or(u64::MAX);
        let pending = self
            .runtime
            .codex_pin_pending
            .sender(self.runtime.pane_wake_tx.clone(), Wake::CodexSession);
        super::landing::spawn_worker(
            pending,
            move || {
                // Brief wait so a not-yet-written rollout gets a chance to appear
                // and repeated kicks poll at ~SCAN_DELAY rather than spin.
                std::thread::sleep(SCAN_DELAY);
                let homes = collect_home_snapshots(records);
                let sessions = saved.as_deref().map_or_default(load_manifests_in);
                Look {
                    homes,
                    elsewhere: elsewhere::codexes(&sessions, own, since),
                    starts_hold: crate::proc_group::starts_hold(),
                }
            },
            // Stopped before the scan finished: no rollouts, so nothing pins.
            |_| Look::default(),
        );
    }

    /// This spyc has a copy of `session`: what its record names as a codex
    /// tab's conversation is given to no tab here.
    pub(super) fn leave_an_originals_conversations(&mut self, session: &Manifest) {
        let tabs = session.projects.iter().flat_map(|project| &project.tabs);
        let codexes = tabs.filter(|tab| tab.agent_kind == AgentKind::Codex);
        let ids = codexes.filter_map(|tab| tab.agent_session_id.clone());
        self.runtime.codexes.originals.extend(ids);
    }

    /// Remember every codex now in a tab, and since when one no longer is.
    /// Takes back from a tab a conversation worked out to be its that another
    /// tab was told is its own.
    fn note_codex_runs(&mut self) {
        let now = crate::sysinfo::epoch_secs();
        let mut runs = std::mem::take(&mut self.runtime.codexes.runs);
        let mut here = vec![false; runs.len()];
        let tabs = self.runtime.every_tab_set();
        for entry in tabs.flat_map(|(_, tabs)| tabs.tabs()) {
            if entry.info.agent().kind() != AgentKind::Codex {
                continue;
            }
            let known = runs.iter().position(|run| run.is(&entry.info));
            let at = known.unwrap_or_else(|| {
                runs.push(CodexRun::of(entry));
                here.push(false);
                runs.len() - 1
            });
            here[at] = true;
            runs[at].note(entry, now);
        }
        let (open, gone): (Vec<_>, Vec<_>) =
            runs.into_iter().zip(here).partition(|(_, here)| *here);
        let mut runs: Vec<CodexRun> = open.into_iter().map(|(run, _)| run).collect();
        for (mut before, _) in gone {
            before.leaves(now);
            let program = before.process();
            let same = |run: &&mut CodexRun| program.is_some() && run.process() == program;
            // Moved away and brought back, it is the codex that left.
            match runs.iter_mut().find(same) {
                Some(back) => back.was(before),
                None => runs.push(before),
            }
        }
        for at in 0..runs.len() {
            let Some(id) = runs[at].wrongly_in(&runs) else {
                continue;
            };
            runs[at].never_in(&id);
            let mut tabs = self.runtime.every_tab_set_mut();
            let entry = tabs.find_map(|(_, tabs)| {
                let mut tabs = tabs.tabs_mut().iter_mut();
                tabs.find(|entry| runs[at].is(&entry.info))
            });
            if let Some(entry) = entry {
                entry.info.codex_session_id = None;
            }
        }
        self.runtime.codexes.runs = runs;
    }

    /// Give each tab the snapshots were taken for the home its launch told,
    /// and return the homes learned.
    fn learn_codex_homes(&mut self, snapshots: &[HomeSnapshot]) -> Vec<PathBuf> {
        let mut learned: Vec<PathBuf> = Vec::new();
        let tabs = self.runtime.every_tab_set_mut();
        for entry in tabs.flat_map(|(_, tabs)| tabs.tabs_mut()) {
            if entry.info.codex_home.is_some() || entry.info.agent().kind() != AgentKind::Codex {
                continue;
            }
            let of = snapshots
                .iter()
                .find(|s| s.pane_ids.contains(&entry.info.id));
            if let Some(snapshot) = of {
                entry.info.codex_home = Some(snapshot.home.clone());
                if !learned.contains(&snapshot.home) {
                    learned.push(snapshot.home.clone());
                }
            }
        }
        learned
    }

    /// Remember the codexes a look found in other spycs' tabs.
    fn note_codexes_elsewhere(&mut self, look: Vec<Elsewhere>, starts_hold: bool) {
        let mut known = std::mem::take(&mut self.runtime.codexes.elsewhere);
        for run in &mut self.runtime.codexes.runs {
            let same = |codex: &Elsewhere| codex.program == run.process();
            run.moved |= run.process().is_some() && !run.open() && look.iter().any(same);
        }
        let own = self.runtime.codexes.runs.iter();
        let own = own.filter_map(CodexRun::process).collect();
        let tabs = self.runtime.every_tab_set();
        let panes = tabs.flat_map(|(_, tabs)| tabs.tabs());
        let panes = panes.map(|entry| entry.info.id.as_str()).collect();
        let now = crate::sysinfo::epoch_secs();
        elsewhere::note(&mut known, look, &own, &panes, starts_hold, now);
        self.runtime.codexes.elsewhere = known;
    }

    /// Drain a landed rollout snapshot, ending the scan in flight, and pin
    /// unclaimed sessions onto unpinned codex tabs ([`whose`]).
    /// Every project's tabs are one pool: a session one project's tab holds is
    /// claimed for all of them.
    /// Returns whether the tab in view names another conversation for it.
    /// Called from the pre-recv scan.
    pub(crate) fn apply_codex_session_pins(&mut self) -> bool {
        let shown = self.conversation_shown();
        self.note_codex_runs();
        if let Some(look) = self.runtime.codex_pin_pending.latest() {
            self.pin_codex_sessions(look);
        }
        shown != self.conversation_shown()
    }

    /// The conversation the tab in view names, on the status line and in the
    /// agent strip.
    fn conversation_shown(&self) -> Option<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.active_info().pinned_session_id().map(str::to_owned)
    }

    fn pin_codex_sessions(&mut self, look: Look) {
        let (mut snapshots, starts_hold) = (look.homes, look.starts_hold);
        self.runtime.codexes.scanning = false;
        // jar_adopt's codex_moved test counts these.
        crate::spyc_debug!("codex tabs: a look at their conversations landed");
        for snapshot in &mut snapshots {
            let originals = &self.runtime.codexes.originals;
            snapshot.rollouts.retain(|r| !originals.contains(&r.uuid));
            snapshot.written.retain(|w| !originals.contains(&w.uuid));
        }
        let learned = self.learn_codex_homes(&snapshots);
        self.note_codex_runs();
        self.note_codexes_elsewhere(look.elsewhere, starts_hold);
        let open = snapshots.iter().flat_map(|snapshot| &snapshot.written);
        let open = open.map(|w| w.uuid.clone());
        self.runtime.codexes.seen_open.extend(open);
        let seen_open = std::mem::take(&mut self.runtime.codexes.seen_open);
        let mut runs = std::mem::take(&mut self.runtime.codexes.runs);
        let elsewhere = std::mem::take(&mut self.runtime.codexes.elsewhere);
        let mut tabs: Vec<&mut crate::pane::TabEntry> = self
            .runtime
            .every_tab_set_mut()
            .flat_map(|(_, tabs)| tabs.tabs_mut().iter_mut())
            .collect();
        for snapshot in &snapshots {
            for tab in unpinned_tabs(&tabs, snapshot) {
                let entry = &mut *tabs[tab.idx];
                // By its program: `^a R` may have put another in the tab since.
                let program = entry.pane.process_id();
                let told = |pid| writers::told(&snapshot.written, pid, tab.spawn);
                let told = program.and_then(told);
                let Some(uuid) = told else { continue };
                if let Some(run) = runs.iter_mut().find(|run| run.is(&entry.info)) {
                    run.is_in(uuid);
                }
                entry.info.codex_session_id = Some(uuid.to_owned());
            }
            let there = runs.iter().filter(|run| run.may_be_in(&snapshot.home));
            let here = there.map(|run| {
                let tab = tabs.iter().position(|entry| run.is(&entry.info));
                run.seen(tab, &snapshot.rollouts)
            });
            let others = elsewhere
                .iter()
                .filter(|run| run.may_be_in(&snapshot.home))
                .map(|run| Seen {
                    elsewhere: true,
                    ..run.seen(None, &snapshot.rollouts)
                });
            let seen: Vec<Seen> = here.chain(others).collect();
            // One that has some open, but which isn't told, is in none of the
            // others.
            let mut unpinned = unpinned_tabs(&tabs, snapshot);
            unpinned.retain(|tab| {
                let program = tabs[tab.idx].pane.process_id();
                !program.is_some_and(|pid| writers::writes_any(&snapshot.written, pid))
            });
            // The times say whose the others are.
            let open = |r: &&RolloutMeta| seen_open.contains(&r.uuid);
            let closed = snapshot.rollouts.iter().filter(|r| !open(r));
            let closed: Vec<RolloutMeta> = closed.cloned().collect();
            for (idx, uuid) in assign_codex_sessions(&unpinned, &seen, &closed, starts_hold) {
                let info = &mut tabs[idx].info;
                let file = snapshot.rollouts.iter().find(|r| r.uuid == uuid);
                let run = runs.iter_mut().find(|run| run.is(info));
                if let (Some(run), Some(file)) = (run, file) {
                    run.guess(&uuid, file.mtime_secs);
                }
                info.codex_session_id = Some(uuid);
            }
        }
        drop(tabs);
        self.runtime.codexes.runs = runs;
        self.runtime.codexes.elsewhere = elsewhere;
        self.runtime.codexes.seen_open = seen_open;
        for home in learned {
            self.wire_codex_home(&home);
        }
    }
}

/// The codex tabs `snapshot` was taken for whose conversation isn't known.
fn unpinned_tabs(tabs: &[&mut crate::pane::TabEntry], snapshot: &HomeSnapshot) -> Vec<UnpinnedTab> {
    tabs.iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.info.codex_session_id.is_none()
                && entry.info.codex_home.as_ref() == Some(&snapshot.home)
                && snapshot.pane_ids.contains(&entry.info.id)
                && entry.info.agent().kind() == AgentKind::Codex
        })
        .map(|(idx, entry)| {
            let info = &entry.info;
            UnpinnedTab {
                idx,
                cwd: canonical(&info.cwd),
                spawn: info.agent_epoch_secs(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`super::assign_codex_sessions`] where these tabs' codexes, and one in
    /// each of `claimed`, are all spyc has had.
    fn assign_codex_sessions(
        unpinned: &[UnpinnedTab],
        claimed: &HashSet<String>,
        snapshot: &[RolloutMeta],
    ) -> Vec<(usize, String)> {
        let seen = |tab: Option<&UnpinnedTab>, had: Vec<String>| Seen {
            tab: tab.map(|tab| tab.idx),
            elsewhere: false,
            cwd: tab.map_or("/repo", |tab| &tab.cwd).to_string(),
            anywhere: false,
            start: tab.map_or(0, |tab| tab.spawn),
            from: tab.map_or(0, |tab| tab.spawn),
            left: None,
            gone: None,
            known: tab.is_none().then_some(0),
            had,
            lets_go: None,
        };
        let waiting = unpinned.iter().map(|tab| seen(Some(tab), Vec::new()));
        let elsewhere = claimed.iter().map(|id| seen(None, vec![id.clone()]));
        let seen: Vec<Seen> = waiting.chain(elsewhere).collect();
        super::assign_codex_sessions(unpinned, &seen, snapshot, true)
    }

    /// A landed snapshot ends the scan in flight, so a codex tab still
    /// unpinned gets another.
    #[test]
    fn a_landed_snapshot_ends_the_scan_in_flight() {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/proj"));
        app.runtime.codexes.scanning = true;
        app.runtime.codex_pin_pending.land(Look::default());
        app.apply_codex_session_pins();
        assert!(!app.runtime.codexes.scanning);
    }

    /// A look asks every process of the user's once, however many conversations
    /// are in doubt.
    #[test]
    fn a_look_asks_the_processes_once_for_all_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("codex-home");
        let day = home.join("sessions/2026/12/01");
        std::fs::create_dir_all(&day).unwrap();
        for n in 0..4 {
            let id = format!("019e8b21-9e7c-7553-a118-d1cdada725f{n}");
            let meta = serde_json::json!({"type": "session_meta", "payload": {
                "id": id, "cwd": dir.path(), "timestamp": "2026-12-01T00:00:00Z"
            }});
            let file = day.join(format!("rollout-2026-12-01T00-00-00-{id}.jsonl"));
            std::fs::write(file, format!("{meta}\n")).unwrap();
        }
        let record = |waits_since| LaunchRecord {
            id: "tab".into(),
            cwd: dir.path().to_path_buf(),
            home: Some(home.clone()),
            env_file: None,
            program: None,
            pid: None,
            waits_since,
        };
        let asks = |waits_since| {
            let records = vec![record(waits_since)];
            crate::reads_here::reads_of(|| {
                let found = collect_home_snapshots(records);
                assert_eq!(found[0].rollouts.len(), 4, "premise");
            })
        };
        assert_eq!(asks(Some(0)), 1);
        assert_eq!(asks(None), 0, "no tab waits");
    }

    /// A rollout whose file was last written at `started` — the fresh-session
    /// shape, where start and last-write coincide closely enough.
    fn meta(uuid: &str, cwd: &str, started: u64) -> RolloutMeta {
        RolloutMeta {
            mtime_secs: started,
            made_secs: None,
            uuid: uuid.to_string(),
            cwd: cwd.to_string(),
            started_secs: started,
        }
    }

    #[test]
    fn assigns_the_earliest_after_spawn_rollout() {
        let snap = vec![
            meta("old", "/repo", 100),   // predates spawn
            meta("mine", "/repo", 1005), // just after spawn
            meta("later", "/repo", 2000),
        ];
        let unpinned = vec![UnpinnedTab {
            idx: 0,
            cwd: "/repo".to_string(),
            spawn: 1000,
        }];
        let out = assign_codex_sessions(&unpinned, &HashSet::new(), &snap);
        assert_eq!(out, vec![(0, "mine".to_string())]);
    }

    #[test]
    fn two_fresh_panes_same_cwd_get_distinct_sessions() {
        // A spawned first (t=1000), B second (t=1010); each wrote its own
        // rollout. Spawn-ordered assignment must give A the earlier, B the later.
        let snap = vec![meta("sessB", "/repo", 1010), meta("sessA", "/repo", 1000)];
        let unpinned = vec![
            UnpinnedTab {
                idx: 0,
                cwd: "/repo".to_string(),
                spawn: 1000,
            }, // A
            UnpinnedTab {
                idx: 1,
                cwd: "/repo".to_string(),
                spawn: 1010,
            }, // B
        ];
        let out = assign_codex_sessions(&unpinned, &HashSet::new(), &snap);
        assert_eq!(
            out,
            vec![(0, "sessA".to_string()), (1, "sessB".to_string())]
        );
    }

    #[test]
    fn respects_already_claimed_and_cwd() {
        let snap = vec![meta("taken", "/repo", 1001), meta("free", "/repo", 1002)];
        let mut claimed = HashSet::new();
        claimed.insert("taken".to_string());
        let unpinned = vec![UnpinnedTab {
            idx: 0,
            cwd: "/repo".to_string(),
            spawn: 1000,
        }];
        let out = assign_codex_sessions(&unpinned, &claimed, &snap);
        assert_eq!(out, vec![(0, "free".to_string())]);

        // Wrong cwd → nothing to pin.
        let other = vec![UnpinnedTab {
            idx: 0,
            cwd: "/elsewhere".to_string(),
            spawn: 1000,
        }];
        assert_eq!(
            assign_codex_sessions(&other, &HashSet::new(), &snap),
            [] as [(usize, String); 0]
        );
    }

    /// A rollout whose `session_meta` is frozen far in the past but which is
    /// being appended to right now — the resumed-session shape.
    fn resumed_meta(uuid: &str, cwd: &str, started: u64, mtime: u64) -> RolloutMeta {
        RolloutMeta {
            uuid: uuid.to_string(),
            cwd: cwd.to_string(),
            started_secs: started,
            mtime_secs: mtime,
            made_secs: None,
        }
    }

    #[test]
    fn a_resumed_session_pins_despite_a_frozen_start_time() {
        // `codex resume --last` appends to the ORIGINAL rollout, so its
        // `started_secs` predates the pane by weeks and the start-time filter
        // can never match. Liveness is the only usable signal.
        let snap = vec![resumed_meta("resumed", "/repo", 1, 2_000)];
        let tab = UnpinnedTab {
            idx: 0,
            cwd: "/repo".to_string(),
            spawn: 1_000,
        };
        assert_eq!(
            assign_codex_sessions(&[tab], &HashSet::new(), &snap),
            vec![(0, "resumed".to_string())],
            "a resumed tab must pin to the rollout it is actively writing"
        );
    }

    #[test]
    fn a_tab_never_adopts_an_old_rollout_beside_another_that_could_write_it() {
        // Opened as `codex` or `codex resume`, either may have gone back.
        let snap = vec![resumed_meta("someones", "/repo", 1, 2_000)];
        let tabs = [(0, 1_000), (1, 1_500)].map(|(idx, spawn)| UnpinnedTab {
            idx,
            cwd: "/repo".to_string(),
            spawn,
        });
        assert_eq!(
            assign_codex_sessions(&tabs, &HashSet::new(), &snap),
            [] as [(usize, String); 0]
        );
        assert_eq!(
            assign_codex_sessions(&tabs[..1], &HashSet::new(), &snap),
            [(0, "someones".to_string())],
            "alone, however it was opened"
        );
    }

    #[test]
    fn simultaneous_resuming_panes_wait_for_explicit_identity() {
        // Two simultaneous resumes have no timestamp evidence of ownership.
        let snap = vec![
            resumed_meta("older", "/repo", 1, 2_000),
            resumed_meta("newer", "/repo", 2, 2_500),
        ];
        let tabs = vec![
            UnpinnedTab {
                idx: 0,
                cwd: "/repo".to_string(),
                spawn: 1_000,
            },
            UnpinnedTab {
                idx: 1,
                cwd: "/repo".to_string(),
                spawn: 1_000,
            },
        ];
        let out = assign_codex_sessions(&tabs, &HashSet::new(), &snap);
        assert!(
            out.is_empty(),
            "activity alone cannot identify simultaneous resumes"
        );
    }

    #[test]
    fn a_stale_rollout_is_not_adopted_even_when_resuming() {
        // Liveness means "grown since this pane spawned". A rollout last
        // touched before the pane existed is somebody else's history.
        let snap = vec![resumed_meta("stale", "/repo", 1, 500)];
        let tab = UnpinnedTab {
            idx: 0,
            cwd: "/repo".to_string(),
            spawn: 1_000,
        };
        assert!(
            assign_codex_sessions(&[tab], &HashSet::new(), &snap).is_empty(),
            "a rollout that has not grown since spawn is not this pane's"
        );
    }

    #[test]
    fn no_rollout_after_spawn_leaves_unpinned() {
        let snap = vec![meta("stale", "/repo", 500)]; // all predate spawn
        let unpinned = vec![UnpinnedTab {
            idx: 0,
            cwd: "/repo".to_string(),
            spawn: 1000,
        }];
        assert_eq!(
            assign_codex_sessions(&unpinned, &HashSet::new(), &snap),
            [] as [(usize, String); 0]
        );
    }

    #[test]
    fn cwd_eq_handles_private_symlink_both_directions() {
        assert!(cwd_eq("/repo", "/repo"));
        assert!(cwd_eq("/private/var/x", "/var/x"));
        assert!(cwd_eq("/var/x", "/private/var/x"));
        assert!(!cwd_eq("/a", "/b"));
    }
    /// **The wrong-transcript bug (#230).** codex writes its rollout when it first
    /// does something, not at spawn. A window anchored to spawn therefore closed on
    /// a tab you opened and read for a while before typing — leaving it permanently
    /// unpinned, so `^a v` fell through to the mtime heuristic and showed whichever
    /// codex session was busiest (possibly another spyc instance's).
    #[test]
    fn the_pin_window_follows_output_not_spawn() {
        use std::time::{Duration, Instant};
        // `checked_sub`: an `Instant` can sit near the monotonic clock's origin on a
        // freshly booted machine, where subtracting would underflow.
        let long_ago = Instant::now()
            .checked_sub(PIN_WINDOW + Duration::from_secs(5))
            .expect("monotonic clock is past PIN_WINDOW in any real run");

        // Spawned well outside the window and never emitted: nothing to pin against
        // yet, and no reason to keep scanning.
        assert!(
            !codex_pin_window_open(None, long_ago),
            "an idle, never-active tab should not hold the scan open"
        );

        // Same old spawn, but it just emitted — its rollout exists NOW, which is
        // precisely when a pin becomes possible. The old spawn-anchored check gave
        // up here, which is the bug.
        assert!(
            codex_pin_window_open(Some(Instant::now()), long_ago),
            "recent output must re-open the window regardless of spawn age"
        );

        // Output that has itself gone stale closes it again, so the scan quiesces
        // instead of running forever against a codex that never writes a rollout.
        let a_window_ago = Instant::now()
            .checked_sub(PIN_WINDOW)
            .expect("monotonic clock is past PIN_WINDOW in any real run");
        assert!(!codex_pin_window_open(Some(long_ago), a_window_ago));
    }

    /// A freshly spawned tab that hasn't emitted yet is still worth scanning — the
    /// common case, and the one the original window was written for.
    #[test]
    fn a_fresh_tab_is_scannable_before_any_output() {
        assert!(codex_pin_window_open(None, std::time::Instant::now()));
    }
    #[test]
    fn simultaneous_fresh_panes_wait_for_identity_instead_of_cross_binding() {
        let snap = vec![meta("first", "/repo", 1000), meta("second", "/repo", 1000)];
        let tabs = vec![
            UnpinnedTab {
                idx: 0,
                cwd: "/repo".into(),
                spawn: 1000,
            },
            UnpinnedTab {
                idx: 1,
                cwd: "/repo".into(),
                spawn: 1000,
            },
        ];
        assert_eq!(
            assign_codex_sessions(&tabs, &HashSet::new(), &snap),
            [] as [(usize, String); 0]
        );
    }

    #[test]
    fn an_unnamed_resume_with_multiple_live_candidates_does_not_choose_the_newest() {
        let snap = vec![
            resumed_meta("older", "/repo", 1, 2000),
            resumed_meta("newer", "/repo", 2, 2500),
        ];
        let tab = UnpinnedTab {
            idx: 0,
            cwd: "/repo".into(),
            spawn: 1000,
        };
        assert_eq!(
            assign_codex_sessions(&[tab], &HashSet::new(), &snap),
            [] as [(usize, String); 0]
        );
    }
}
