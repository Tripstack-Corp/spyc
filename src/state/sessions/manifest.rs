//! The recovery manifest: one file per spyc process, holding every project it
//! has open (#99, `docs/archive/PROJECTS_PLAN.md` §3). This is version 3, the
//! shape of version 2 with the jar records (`jar_socket`, `tasks`, `live`)
//! that a spyc with no jars must never read. A version 2 file reads as one of
//! this version, and a file with no `version` is a version 1 session, which
//! reads as a manifest with one project.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::judged::{Around, Judged, Taken};
use super::{AgentKind, SavedColumn, SavedTab, SavedVsplit};
use crate::config::AgentHudMode;
use crate::proc_group::table::{self, Table, Whereabouts};
use crate::project_id::ProjectId;
use crate::state::scope_registry::ScopeClaim;

/// A mark that holds only when it is `true`: anything else a record gives,
/// another type or `null` included, reads as `false` (`SavedTab::built_by_spyc`).
/// An absent mark, as in every file saved before it, is `false` by `#[serde(default)]`.
pub(super) fn only_true<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)? == serde_json::Value::Bool(true))
}

/// The manifest version this build writes. It reads this one, version 2 and
/// version 1. A file from a newer spyc is skipped, the way an older spyc skips
/// this one: v1 requires `cwd`, `tabs` and the pane fields at the top level,
/// and versions 2 and 3 write none of them.
///
/// 2.4.0, the release before jars, reads version 2 and restores each tab by
/// starting its program again. A file that may name a tab's jar is therefore
/// never version 2, so 2.4.0 skips it rather than run every program a second
/// time beside its jar.
pub const MANIFEST_VERSION: u32 = 3;

/// The version before jars, which this build still reads.
const BEFORE_JARS: u32 = 2;

/// Whether the spyc a manifest saves still runs, given what became of its
/// process (`proc_group::saved_spyc`, which goes by the rule a saved jar's
/// process does) and, for a process not this user's, whether a session jar
/// going by the manifest's name holds its lock (`held_named`, #1352): such a
/// process runs while one does, and isn't otherwise, since a spyc writes
/// only this user's manifests. A live one of this user's whose start can't
/// be read just now runs whatever a lock says (#2079): a free lock says its
/// jar has gone, never which process ran in it, so one an earlier spyc left
/// by the same name says nothing of the spyc at the pid.
fn running_on(saved: crate::proc_group::Saved, held_named: impl FnOnce() -> bool) -> bool {
    use crate::proc_group::Saved;
    match saved {
        Saved::Ours | Saved::Unconfirmed => true,
        Saved::NotOurs => held_named(),
        Saved::Gone => false,
    }
}

/// Whether a spyc has a session saved by `pid`: one that runs (`running`),
/// or, for a session saved as no running spyc's, the spyc `handed_over`
/// says it is on its way to.
fn taken_on(running: bool, pid: Option<u32>, handed_over: impl FnOnce() -> bool) -> bool {
    running || (pid.is_none() && handed_over())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    /// The file's name, `<id>.json`: random ([`super::new_id`]), so it says
    /// nothing of when. A restore that adopts the file keeps it.
    pub id: u64,
    pub epoch_secs: u64,
    #[serde(default)]
    pub saved_at: String,
    /// Spice-pair display name (e.g. `SAFFRON_PAPRIKA`), editable with `:name`.
    #[serde(default)]
    pub name: String,
    /// The spyc writing this file, and when it started. The start time is what
    /// tells that spyc from a later process the kernel gave the same pid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started: Option<u64>,
    /// That spyc's exact start (#1708), which decides over the seconds where
    /// both it and the read now have one.
    #[serde(flatten)]
    pub process_exact: ProcessExact,
    /// The process table that spyc ran in (#1848), as `process_boot`,
    /// `process_pid_ns`, `process_place` and `process_host`: what tells a
    /// session saved here from one another machine sharing this home saved.
    /// An older spyc's record has none, and is judged by its pid alone.
    #[serde(flatten)]
    pub process_table: Table,
    /// The project the user was in. An id names a project within this file
    /// only: the project a restore opens keeps the id it was given at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_project: Option<ProjectId>,
    pub projects: Vec<SavedProject>,
    /// The scope-coordination registry (`AppState::scope_registry`), so a crash
    /// mid-merge-train doesn't lose in-flight claims. Each claim re-binds to its
    /// owning tab via `SavedTab::claim_owner`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_claims: Vec<ScopeClaim>,
    /// The projects this spyc closed lately, newest first, one per anchor, for
    /// the switcher to reopen. A 2.3 build before them ignores the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_projects: Vec<ClosedProject>,
    /// The `!` captures and background tasks whose programs run in jars, for
    /// a restore to take back. A build before them ignores the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<SavedTask>,
}

/// A capture or background task whose program runs in a jar.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedTask {
    pub title: String,
    pub cmd_display: String,
    /// Its jar's socket, whose jar a restore takes back; never one started
    /// afresh.
    #[serde(flatten, with = "super::saved_path::one::jar_socket")]
    pub jar_socket: std::path::PathBuf,
}

/// A project a spyc closed, as it was when it closed, kept so the switcher can
/// reopen it with its tabs (`docs/archive/PROJECTS_PLAN.md` §3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosedProject {
    /// When it closed, in seconds since the epoch.
    pub closed_secs: u64,
    pub project: SavedProject,
}

/// One project: where its columns were, its split, its pane and its tabs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedProject {
    pub id: ProjectId,
    /// `PROJECT_HOME`. `None` after `:project clear`.
    #[serde(flatten, with = "super::saved_path::opt::home")]
    pub home: Option<PathBuf>,
    #[serde(default)]
    pub label: String,
    #[serde(flatten, with = "super::saved_path::one::start_dir")]
    pub start_dir: PathBuf,
    /// Column `a`'s directory. `None` from a version 1 file, which never saved
    /// it, so its column lands on the [`anchor`](Self::anchor).
    #[serde(flatten, with = "super::saved_path::opt::left_cwd")]
    pub left_cwd: Option<PathBuf>,
    /// The vertical split, with column `b`'s directory or the previewed file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vsplit: Option<SavedVsplit>,
    /// Column `a`'s cursor, picks and filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_column: Option<SavedColumn>,
    pub pane_height_pct: u16,
    #[serde(default)]
    pub pane_focused: bool,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    #[serde(default)]
    pub active_tab: usize,
    /// What `:agent hud` chose. `None` leaves the config file's preference,
    /// and so does a mode this spyc doesn't know ([`known_hud_mode`]).
    #[serde(
        default,
        deserialize_with = "known_hud_mode",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_hud: Option<AgentHudMode>,
    /// What `:setenv -p` saved here, as plain text; a plain `:setenv` never
    /// reaches the file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// The remote hosts on the project's list, by name (`app::remote_hosts`). A 3.0
    /// spyc passes over it. One that can't be read is no list.
    #[serde(
        default,
        deserialize_with = "super::remote::hosts",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub remote_hosts: Vec<String>,
}

impl SavedProject {
    /// Where the project lives: its home, else where it started. Column `a`
    /// falls back here, and so does a tab whose own directory has gone.
    pub fn anchor(&self) -> &Path {
        self.home.as_deref().unwrap_or(&self.start_dir)
    }
}

/// The exact start (#1708) of the spyc a manifest saves, flat beside
/// `process_started` as `process_boot_id`, `process_start_ticks` and
/// `process_start_us`: 3.0 ignores them, and a file of 3.0's lacks them.
/// Each is read leniently (`proc_group::exact::lenient`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessExact {
    #[serde(
        rename = "process_boot_id",
        default,
        deserialize_with = "crate::proc_group::exact::lenient::boot_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub boot_id: Option<uuid::Uuid>,
    #[serde(
        rename = "process_start_ticks",
        default,
        deserialize_with = "crate::proc_group::exact::lenient::count",
        skip_serializing_if = "Option::is_none"
    )]
    pub start_ticks: Option<u64>,
    #[serde(
        rename = "process_start_us",
        default,
        deserialize_with = "crate::proc_group::exact::lenient::count",
        skip_serializing_if = "Option::is_none"
    )]
    pub start_us: Option<u64>,
}

impl From<crate::proc_group::Exact> for ProcessExact {
    fn from(exact: crate::proc_group::Exact) -> Self {
        Self {
            boot_id: exact.boot_id,
            start_ticks: exact.start_ticks,
            start_us: exact.start_us,
        }
    }
}

impl From<ProcessExact> for crate::proc_group::Exact {
    fn from(exact: ProcessExact) -> Self {
        Self {
            boot_id: exact.boot_id,
            start_ticks: exact.start_ticks,
            start_us: exact.start_us,
        }
    }
}

/// Whether the spyc that saved a session as `pid`, started at `started`, is
/// still running and isn't this one: [`Manifest::running`], and the prune's
/// test of a file it may not be able to read whole.
pub fn another_spyc_runs(
    pid: Option<u32>,
    started: Option<u64>,
    exact: crate::proc_group::Exact,
) -> bool {
    let Some(pid) = pid else {
        return false;
    };
    // A live spyc of this user's whose start can't be read just now, or was
    // saved without one (#1697), is taken for one: no lock can be read here
    // to say otherwise.
    pid != std::process::id()
        && matches!(
            judged(pid, started, exact),
            crate::proc_group::Saved::Ours | crate::proc_group::Saved::Unconfirmed
        )
}

/// What became of the spyc a manifest saves as `pid`, started at `started`
/// or saved without its seconds, and with its exact start where saved
/// (#1708): one that couldn't read its seconds (#1697) is held, never taken
/// for gone while a process of this user's has its pid, unless its exact
/// start says otherwise.
pub(super) fn judged(
    pid: u32,
    started: Option<u64>,
    exact: crate::proc_group::Exact,
) -> crate::proc_group::Saved {
    crate::proc_group::saved_spyc(pid, started, exact)
}

/// Whether a live spyc holds the handover lock of the session saved in
/// `dir` under `id` ([`crate::state::handover_lock::hold`]). No file, or one that can't be
/// read, says no.
fn handover_held(dir: &std::path::Path, id: u64) -> bool {
    let Ok(file) = std::fs::File::open(crate::state::handover_lock::path(dir, id)) else {
        return false;
    };
    matches!(
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockShared),
        Err(rustix::io::Errno::AGAIN)
    )
}

/// What `judge` says, asked again as [`Manifest::judge_asking_again`] asks:
/// `elapsed` reads the time since the asking began, `sleep` waits between
/// checks. Another check starts only when one as long as the last would end
/// within `ASK_AGAIN_FOR`, so that clock bounds the whole wait (#2245).
fn asking_again(
    mut judge: impl FnMut() -> Judged,
    elapsed: impl Fn() -> std::time::Duration,
    mut sleep: impl FnMut(std::time::Duration),
) -> Judged {
    use crate::pane::jar::{ASK_AGAIN_EVERY, ASK_AGAIN_FOR, may_answer_later};
    loop {
        let began = elapsed();
        let judged = judge();
        let took = elapsed().saturating_sub(began);
        let again = judged.taken.is_none()
            && (!judged.on_its_way.is_empty()
                || judged.unanswered.iter().any(|s| may_answer_later(s)))
            && elapsed() + ASK_AGAIN_EVERY + took <= ASK_AGAIN_FOR;
        if !again {
            return judged;
        }
        sleep(ASK_AGAIN_EVERY);
    }
}

impl Manifest {
    /// Every jar this session lists: its projects' tabs', its closed
    /// projects' and its captures' and tasks'.
    pub fn jar_sockets(&self) -> impl Iterator<Item = &Path> {
        let open = self.projects.iter();
        let closed = self.closed_projects.iter().map(|c| &c.project);
        open.chain(closed)
            .flat_map(|p| p.tabs.iter().filter_map(|t| t.jar_socket.as_deref()))
            .chain(self.tasks.iter().map(|t| t.jar_socket.as_path()))
    }

    /// The jars it names that aren't there: gone, by their files alone
    /// (`place::gone`, which connects to none, so spyc's loop may ask), or
    /// every one of a session another machine saved, whose paths say nothing
    /// here and aren't looked at.
    pub(super) fn jars_not_there(&self) -> HashSet<PathBuf> {
        let elsewhere = self.saved_elsewhere();
        self.jar_sockets()
            .filter(|s| elsewhere || crate::pane::jar::place::gone(s))
            .map(Path::to_path_buf)
            .collect()
    }

    /// The project to restore: the one the user was in, else the first.
    pub fn active(&self) -> Option<&SavedProject> {
        self.active_project
            .and_then(|id| self.projects.iter().find(|p| p.id == id))
            .or_else(|| self.projects.first())
    }

    /// Whether a spyc saved this to hand its tabs to another (`^d`, `:upgrade`,
    /// `:detach`, `:attach`), and no spyc has saved it since. Such a save is no
    /// running spyc's; a quit's, a crash's or a periodic one has its spyc's pid.
    pub const fn handed_over(&self) -> bool {
        self.pid.is_none() && self.process_started.is_none()
    }

    /// Whether another spyc that wrote this file is still running, so restoring
    /// it would put a second process on the same file and conversations. A pid
    /// alone isn't proof: a crashed spyc's pid goes to the next process that
    /// asks, so the start time has to match too. This spyc's own file isn't
    /// another's.
    ///
    /// Another user's process at the pid (#1352) has no start to compare.
    /// Then the session jars going by this file's name decide: while one
    /// holds its lock, that session's spyc runs; with none holding one (a
    /// plain spyc has none), it is no spyc of this user's. A live process of
    /// this user's whose start can't be read just now, or was saved without
    /// one by a spyc that couldn't read it (#1697), runs whatever a lock says
    /// (#2079).
    pub fn running(&self) -> bool {
        let own = crate::pane::jar::session::own_session();
        self.running_in(
            &crate::pane::jar::place::this_users_sessions(),
            own.as_deref(),
        )
    }

    /// [`Self::running`], the session jars in `sessions`, this spyc's own at
    /// `own`.
    ///
    /// SPYC-TRAP(session-gone-only-here): only this process table says a spyc
    /// is gone (#1848). A session saved in an earlier boot of this machine
    /// isn't running; one saved on another table runs as far as this spyc can
    /// tell, since its pid names nothing here. An older spyc's record, which
    /// doesn't say where, is judged by its pid, as it always was.
    pub fn running_in(&self, sessions: &Path, own: Option<&Path>) -> bool {
        match self.whereabouts() {
            Some(Whereabouts::EarlierBoot) => return false,
            Some(Whereabouts::Elsewhere) => return true,
            Some(Whereabouts::Here) | None => {}
        }
        let Some(pid) = self.pid else {
            return false;
        };
        if pid == std::process::id() {
            return false;
        }
        let saved = judged(pid, self.process_started, self.process_exact.into());
        running_on(saved, || {
            crate::pane::jar::session::held_named(sessions, &self.name, own)
        })
    }

    /// Whether another spyc takes this session just now, or has taken all of it
    /// since it was read. The taker of it all removes its file before it lets
    /// the handover lock go (`state::handover_lock`), so the lock is read first:
    /// free, with the file still there, no `:attach` is taking the session, and
    /// one that has left something in it, as a project whose directory has gone,
    /// for `spyc -r` to bring back.
    pub fn taken_by_another(&self) -> bool {
        super::sessions_dir().is_some_and(|dir| {
            handover_held(&dir, self.id)
                || matches!(
                    dir.join(super::session_file_name(self.id)).symlink_metadata(),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound
                )
        })
    }

    /// Where the spyc that saved it ran, as this one can tell (#1848): `None`
    /// for a record that doesn't say, an older spyc's.
    pub fn whereabouts(&self) -> Option<Whereabouts> {
        self.process_table
            .recorded()
            .then(|| table::judge(&self.process_table, &table::here()))
    }

    /// Whether it was saved on another process table: never taken for gone,
    /// and made this spyc's own only when a person takes it over.
    pub fn saved_elsewhere(&self) -> bool {
        self.whereabouts() == Some(Whereabouts::Elsewhere)
    }

    /// Where it was saved, as a person is told, when that is another table.
    pub fn saved_where(&self) -> Option<String> {
        self.saved_elsewhere()
            .then(|| match &self.process_table.host {
                Some(host) => format!("saved on {host}, another machine"),
                None => "saved on another machine".to_owned(),
            })
    }

    /// Whether a spyc has this session ([`Judged::taken`]), so a restore of
    /// it from elsewhere is a copy that takes none of its jars: its spyc runs ([`Self::running`]),
    /// or it was saved as no running spyc's and is on its way to another
    /// (#2037). It is while the session jar going by its name holds its lock
    /// and still runs its program, that jar's spyc taking it, and while a
    /// live spyc owns a jar it names: a handover (`^d`, `:upgrade`,
    /// `:detach`, `:attach`) saves it so before it lets any jar go, and
    /// before its session jar runs. A crash leaves its jars with no owner and
    /// the lock free, or the jar holding only its spyc's exit: `spyc -r` takes
    /// the session whole. So does one whose jars still name, as their owner,
    /// a spyc this process table shows gone, before they have read its
    /// connection's close (#2225). This spyc's own session, by its own
    /// session jar's name, is its to take whoever holds the jars meanwhile. A jar that may
    /// be live and doesn't answer in time says nothing: it is left alone.
    ///
    /// Every jar it names is asked, so this runs off spyc's loop: a jar
    /// that doesn't answer holds its asker for the describe's wait.
    pub fn judge(&self) -> Judged {
        let own = crate::pane::jar::session::own_session();
        let saved = super::sessions_dir();
        let all = super::load_manifests();
        self.judge_in(Around {
            sessions: &crate::pane::jar::place::this_users_sessions(),
            own: own.as_deref(),
            saved: saved.as_deref(),
            all: &all,
        })
    }

    /// [`Self::judge`], with what is `around` it.
    pub fn judge_in(&self, around: Around<'_>) -> Judged {
        use crate::pane::jar::Owned;
        let Around {
            sessions,
            own,
            saved,
            all,
        } = around;
        if self.running_in(sessions, own) {
            return Judged::running(self);
        }
        if self.pid.is_none() {
            use crate::pane::jar::session::{SpycNamed, runs_spyc_named};
            match runs_spyc_named(sessions, &self.name, own) {
                SpycNamed::Runs => {
                    return Judged {
                        taken: Some(Taken::SessionJar),
                        not_there: self.jars_not_there(),
                        ..Judged::default()
                    };
                }
                // Whether its spyc runs isn't known, so neither is whether
                // that spyc is taking the jars: each is left alone (#2225).
                SpycNamed::Unanswered(socket) => {
                    let mut judged = Judged::none_asked(self);
                    judged.unanswered.insert(socket);
                    return judged;
                }
                SpycNamed::RunsNone => {}
            }
        }
        let mut judged = Judged::default();
        if self.is_own(own) {
            return judged;
        }
        // A jar another live process owns holds the session only while no
        // running spyc's saved session names it: one that does has taken
        // it, as a restore of a dead giver's file does, and the restore
        // leaves it to that spyc. One no such session names stays in this
        // record, its tab `[detached]`, so a record names it while it may
        // run.
        let mut on_its_way = false;
        for socket in self.jar_sockets() {
            match crate::pane::jar::owned(socket) {
                Owned::ByAnother(pid) => {
                    let taken = all.iter().any(|m| {
                        m.id != self.id
                            && pid.is_some()
                            && m.pid == pid
                            && m.jar_sockets().any(|s| s == socket)
                            && m.running_in(sessions, own)
                    });
                    on_its_way |= !taken;
                    if taken {
                        judged.held.insert(socket.to_path_buf());
                    } else {
                        judged.on_its_way.insert(socket.to_path_buf());
                    }
                }
                Owned::Unanswered => {
                    judged.unanswered.insert(socket.to_path_buf());
                }
                Owned::Nobody => {
                    judged.answered.insert(socket.to_path_buf());
                }
                Owned::NotByAnother => {}
            }
        }
        let handing = || saved.is_some_and(|dir| handover_held(dir, self.id));
        if taken_on(false, self.pid, handing) {
            judged.taken = Some(Taken::HandingOver);
        } else if taken_on(false, self.pid, || on_its_way) {
            judged.taken = Some(Taken::JarsHeld);
        }
        judged
    }

    /// [`Self::judge_in`], asked again while a jar that may be live doesn't
    /// answer, for as long as a live jar can be silent
    /// (`pane::jar::ASK_AGAIN_FOR`): a jar starved under load misses one
    /// describe's wait and answers a later one (#2225). That clock bounds
    /// the whole asking and concludes nothing: what still hasn't answered is
    /// left unanswered. A session another spyc has isn't asked again, nor
    /// one whose silent jars all refuse at once with no lock held
    /// (`pane::jar::may_answer_later`, #2245). A jar another spyc owns and no
    /// saved session says it does is asked again too (#2226): that spyc is
    /// letting it go, or saves the session it took it for within a moment, so
    /// the saved sessions are read again each time. Off spyc's loop only.
    pub fn judge_asking_again(&self, around: Around<'_>) -> Judged {
        let began = std::time::Instant::now();
        let mut asked = false;
        asking_again(
            || {
                let since = (around.saved.filter(|_| asked)).map(super::load_manifests_in);
                asked = true;
                self.judge_in(Around {
                    all: since.as_deref().unwrap_or(around.all),
                    ..around
                })
            },
            || began.elapsed(),
            std::thread::sleep,
        )
    }

    /// [`Self::judge_in`] when no jar needs asking: the session's spyc runs,
    /// or no socket it names is there and no session jar by its name holds
    /// its lock. `None` when a jar must be asked, off spyc's loop.
    pub fn judged_without_asking(&self, sessions: &Path, own: Option<&Path>) -> Option<Judged> {
        if self.running_in(sessions, own) {
            return Some(Judged::running(self));
        }
        let no_jar = !self.jar_sockets().any(|s| s.symlink_metadata().is_ok());
        let no_session_jar =
            self.pid.is_some() || !crate::pane::jar::session::held_named(sessions, &self.name, own);
        (no_jar && no_session_jar).then(Judged::default)
    }

    /// Whether [`Self::judge_in`] finds the session taken.
    #[cfg(test)]
    pub fn taken_in(&self, sessions: &Path, own: Option<&Path>) -> bool {
        self.judge_in(Around {
            sessions,
            own,
            saved: None,
            all: &[],
        })
        .taken
        .is_some()
    }

    /// Whether this is the session of the session jar at `own`, this spyc's.
    pub fn is_own(&self, own: Option<&Path>) -> bool {
        own.is_some_and(|own| crate::pane::jar::session::goes_by(own, &self.name))
    }

    /// This session without the tabs and tasks whose jars are `gone`, and
    /// the scope claims those tabs held, and without a project that had tabs
    /// and is left with none, unless that would leave no project: what
    /// another spyc took from it (#2037). The project the user was in, gone,
    /// gives way to the first one left, and the selected tab of one to the next.
    pub fn without_jars(&self, gone: &HashSet<PathBuf>) -> Self {
        self.without(gone, &HashSet::new())
    }

    /// [`Self::without_jars`], and without each tab that names no jar and whose
    /// id is one of `jarless` (#2743).
    pub fn without(&self, gone: &HashSet<PathBuf>, jarless: &HashSet<String>) -> Self {
        let mut kept = self.clone();
        if gone.is_empty() && jarless.is_empty() {
            return kept;
        }
        let named = |s: Option<&Path>| s.is_some_and(|s| gone.contains(s));
        kept.tasks.retain(|t| !named(Some(t.jar_socket.as_path())));
        let mut owners = HashSet::new();
        let mut emptied = HashSet::new();
        for project in &mut kept.projects {
            let had = project.tabs.len();
            let selected = project.active_tab;
            let (mut at, mut before) = (0, 0);
            project.tabs.retain(|t| {
                let by_id = t.jar_socket.is_none() && jarless.contains(&t.pane_id);
                let goes = by_id || named(t.jar_socket.as_deref());
                if goes && !t.claim_owner.is_empty() {
                    owners.insert(t.claim_owner.clone());
                }
                before += usize::from(goes && at < selected);
                at += 1;
                !goes
            });
            project.active_tab = (selected - before).min(project.tabs.len().saturating_sub(1));
            if had > 0 && project.tabs.is_empty() {
                emptied.insert(project.id);
            }
        }
        if kept.projects.len() > emptied.len() {
            kept.projects.retain(|p| !emptied.contains(&p.id));
        }
        kept.scope_claims.retain(|c| !owners.contains(&c.owner));
        if !kept
            .projects
            .iter()
            .any(|p| Some(p.id) == kept.active_project)
        {
            kept.active_project = kept.projects.first().map(|p| p.id);
        }
        kept
    }

    fn from_v1(v1: ManifestV1) -> Self {
        let project = SavedProject {
            id: ProjectId::new(),
            label: label_of(v1.project_home.as_deref().unwrap_or(&v1.cwd)),
            home: v1.project_home,
            start_dir: v1.cwd,
            left_cwd: None,
            vsplit: v1.vsplit,
            left_column: None,
            pane_height_pct: v1.pane_height_pct,
            pane_focused: v1.pane_focused,
            tabs: v1.tabs,
            active_tab: v1.active_tab,
            agent_hud: v1.agent_hud,
            env: BTreeMap::new(),
            remote_hosts: Vec::new(),
        };
        Self {
            version: MANIFEST_VERSION,
            id: v1.id,
            epoch_secs: v1.epoch_secs,
            saved_at: v1.saved_at,
            name: v1.name,
            pid: None,
            process_started: None,
            process_exact: ProcessExact::default(),
            process_table: Table::default(),
            active_project: Some(project.id),
            projects: vec![project],
            scope_claims: v1.scope_claims,
            closed_projects: Vec::new(),
            tasks: Vec::new(),
        }
    }
}

/// A tab's last status report, as a moved project carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLive {
    /// The reported state's name (`AgentActivity::name`).
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_on: Option<String>,
    /// How long the report had left to live, in milliseconds.
    pub left_ms: u64,
}

#[cfg(test)]
impl Manifest {
    /// A manifest with one project, started in `dir` with column `a` there, no
    /// home, holding `tabs`, saved on this process table.
    pub fn one_project(
        id: u64,
        epoch_secs: u64,
        name: &str,
        dir: impl Into<PathBuf>,
        tabs: Vec<SavedTab>,
    ) -> Self {
        let dir = dir.into();
        let project = SavedProject {
            id: ProjectId::new(),
            home: None,
            label: label_of(&dir),
            start_dir: dir.clone(),
            left_cwd: Some(dir),
            vsplit: None,
            left_column: None,
            pane_height_pct: 30,
            pane_focused: false,
            tabs,
            active_tab: 0,
            agent_hud: None,
            env: BTreeMap::new(),
            remote_hosts: Vec::new(),
        };
        Self {
            version: MANIFEST_VERSION,
            id,
            epoch_secs,
            saved_at: String::new(),
            name: name.into(),
            pid: None,
            process_started: None,
            process_exact: ProcessExact::default(),
            process_table: table::here(),
            active_project: Some(project.id),
            projects: vec![project],
            scope_claims: Vec::new(),
            closed_projects: Vec::new(),
            tasks: Vec::new(),
        }
    }

    /// This manifest with every project started in `dir`, column `a` there and
    /// no home: what a test restores, since restoring moves the process cwd.
    pub fn anchored_at(mut self, dir: &Path) -> Self {
        for project in &mut self.projects {
            project.home = None;
            project.start_dir = dir.to_path_buf();
            project.left_cwd = Some(dir.to_path_buf());
        }
        self
    }
}

/// What other spycs' agents are in, which a restore must not resume into: a
/// second process in a conversation splits it.
#[derive(Debug, Default)]
pub struct Held {
    /// Each conversation saved by its uuid, with its agent.
    ids: HashSet<(AgentKind, String)>,
    /// Each conversation saved by a name, claude's, with its agent and the
    /// directory the name is claude's in: a name is unique only within it.
    names: HashSet<(AgentKind, PathBuf, String)>,
    /// Each directory an agent runs in, with its agent and codex home: which
    /// conversation of that directory's it is in isn't always known.
    dirs: HashSet<(AgentKind, PathBuf, Option<PathBuf>)>,
}

impl Held {
    /// What the tabs of every running spyc in `manifests` are in. A manifest
    /// no spyc runs holds nothing, and this spyc's own file isn't another's
    /// ([`Manifest::running`]). A record a spyc couldn't open runs nothing.
    pub fn by_running(manifests: &[Manifest]) -> Self {
        let mut held = Self::default();
        let tabs = manifests
            .iter()
            .filter(|manifest| manifest.running())
            .flat_map(|manifest| &manifest.projects)
            .flat_map(|project| &project.tabs)
            .filter(|tab| !tab.unopened);
        for tab in tabs {
            held.add(tab);
        }
        held
    }

    /// Record `tab`'s agent as running.
    fn add(&mut self, tab: &SavedTab) {
        let ids = [&tab.agent_session_id, &tab.agent_session_name]
            .into_iter()
            .flatten()
            .map(String::as_str);
        self.add_running(
            tab.effective_kind(),
            ids,
            &tab.cwd,
            tab.codex_home.as_deref(),
        );
    }

    /// Record an agent of `kind` as running in `cwd` under `codex_home`, in
    /// the conversations `ids` names, each by its uuid or by a name. A tab
    /// running no agent is in nothing.
    pub fn add_running<'a>(
        &mut self,
        kind: AgentKind,
        ids: impl IntoIterator<Item = &'a str>,
        cwd: &Path,
        codex_home: Option<&Path>,
    ) {
        if kind == AgentKind::Other {
            return;
        }
        for id in ids {
            if super::is_uuid(id) {
                self.ids.insert((kind, id.to_owned()));
            } else {
                self.names.insert((kind, cwd.to_path_buf(), id.to_owned()));
            }
        }
        self.dirs
            .insert((kind, cwd.to_path_buf(), codex_home.map(Path::to_path_buf)));
    }

    /// Whether resuming `tab` in `cwd` puts it in something held: the
    /// conversation it saved, by uuid or by a name, or, with none saved, one
    /// only its command names (`zot -s NAME`), which an agent of that kind and
    /// codex home running in `cwd` may be in.
    pub fn holds(&self, tab: &SavedTab, cwd: &Path) -> bool {
        let kind = tab.effective_kind();
        if tab.agent_session_id.is_none() {
            return self
                .dirs
                .contains(&(kind, cwd.to_path_buf(), tab.codex_home.clone()));
        }
        [&tab.agent_session_id, &tab.agent_session_name]
            .into_iter()
            .flatten()
            .any(|id| {
                if super::is_uuid(id) {
                    self.ids.contains(&(kind, id.clone()))
                } else {
                    self.names.contains(&(kind, cwd.to_path_buf(), id.clone()))
                }
            })
    }
}

/// A project's name for the picker: the last component of `dir`.
pub fn label_of(dir: &Path) -> String {
    dir.file_name().map_or_else(
        || dir.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Read a saved file of any version this build knows, as one of
/// [`MANIFEST_VERSION`], or `None` for one it can't.
pub fn parse_manifest(value: serde_json::Value) -> Option<Manifest> {
    match value.get("version") {
        None => serde_json::from_value::<ManifestV1>(value)
            .ok()
            .map(Manifest::from_v1),
        Some(version)
            if [MANIFEST_VERSION, BEFORE_JARS]
                .iter()
                .any(|v| version.as_u64() == Some(u64::from(*v))) =>
        {
            serde_json::from_value::<Manifest>(value).ok().map(|m| {
                let mut m = Manifest {
                    version: MANIFEST_VERSION,
                    ..m
                };
                let closed = m.closed_projects.iter_mut().map(|c| &mut c.project);
                (m.projects.iter_mut().chain(closed))
                    .flat_map(|p| &mut p.tabs)
                    .for_each(SavedTab::names_no_jar_here_if_remote);
                m
            })
        }
        Some(_) => None,
    }
}

/// The version of a saved file that spyc 2.x restores, as
/// [`parse_manifest`] reads it: 1 for one with no `version`, 2 for version 2.
/// `None` for this version's file, which 2.x skips, and any other.
pub fn version_2x_restores(value: &serde_json::Value) -> Option<u32> {
    match value.get("version") {
        None => Some(1),
        Some(version) if version.as_u64() == Some(u64::from(BEFORE_JARS)) => Some(BEFORE_JARS),
        Some(_) => None,
    }
}

/// Several projects as one picker cell: `spyc (3 tabs) · web (1) · api`. The
/// first count names its unit; a project with no tabs shows none.
pub fn project_list_label(projects: &[SavedProject]) -> String {
    let mut unit = true;
    projects
        .iter()
        .map(|project| match project.tabs.len() {
            0 => project.label.clone(),
            n if std::mem::take(&mut unit) => {
                format!(
                    "{} ({n} tab{})",
                    project.label,
                    if n == 1 { "" } else { "s" }
                )
            }
            n => format!("{} ({n})", project.label),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A session as spyc saved it before manifests had a version: one project,
/// flat.
#[derive(Deserialize)]
struct ManifestV1 {
    id: u64,
    saved_at: String,
    epoch_secs: u64,
    /// `project_home`, else `start_dir`, at save time.
    cwd: PathBuf,
    tabs: Vec<SavedTab>,
    active_tab: usize,
    pane_height_pct: u16,
    pane_focused: bool,
    #[serde(default)]
    name: String,
    #[serde(default)]
    project_home: Option<PathBuf>,
    #[serde(default)]
    vsplit: Option<SavedVsplit>,
    #[serde(default)]
    scope_claims: Vec<ScopeClaim>,
    #[serde(default, deserialize_with = "known_hud_mode")]
    agent_hud: Option<AgentHudMode>,
}

/// A saved `:agent hud` choice, a mode a later spyc added read as none, which
/// leaves the config file's preference: one value no reader knows would
/// otherwise lose the whole session (#1438). The config file's own
/// `agent_hud` stays strict, where a typo is the user's to fix, so every
/// field a manifest holds a mode in reads through this, which
/// `every_enum_a_manifest_holds_reads_an_unknown_value` checks. A
/// non-string is a corrupt file and still errors.
fn known_hud_mode<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<AgentHudMode>, D::Error> {
    Ok(Option::<String>::deserialize(d)?
        .as_deref()
        .and_then(AgentHudMode::parse))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;
    use serde_json::json;

    fn agent_tab(
        kind: &str,
        id: Option<&str>,
        name: Option<&str>,
        cwd: &str,
        home: Option<&str>,
    ) -> SavedTab {
        serde_json::from_value(json!({
            "command": kind, "label": kind, "cwd": cwd, "agent_kind": kind,
            "agent_session_id": id, "agent_session_name": name, "codex_home": home
        }))
        .expect("fixture")
    }

    const U1: &str = "019e8b21-9e7c-7553-a118-d1cdada725fd";
    const U2: &str = "019e8b21-9e7c-7553-a118-d1cdada725fe";

    /// A session is another spyc's while that one holds its handover lock, and
    /// once its file has gone since it was read; with the lock free and the
    /// file there, it is one to restore.
    #[test]
    fn a_session_is_taken_while_its_lock_is_held_and_once_its_file_has_gone() {
        let root = tempfile::tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let saved = Manifest::one_project(7, 0, "ANISE", "/tmp", Vec::new());
            super::super::save_session(&saved).unwrap();
            let dir = super::super::sessions_dir().unwrap();
            assert!(!saved.taken_by_another(), "a session at rest");
            let lock = crate::state::handover_lock::Taking::hold(&dir, 7)
                .unwrap()
                .expect("a free lock");
            assert!(saved.taken_by_another(), "its lock held");
            drop(lock);
            assert!(!saved.taken_by_another(), "its taker gone, its file there");
            super::super::remove_session(7).unwrap();
            assert!(saved.taken_by_another(), "its file gone");
        });
    }

    /// A conversation is held by its uuid wherever it is resumed, and by
    /// claude's name for it within the directory the name is claude's in,
    /// either saved in the id's place or beside it; nothing else of that
    /// agent's, or of another agent's, is.
    #[test]
    fn a_conversation_is_held_by_its_uuid_or_its_name() {
        let mut held = Held::default();
        held.add(&agent_tab("claude", Some(U1), Some("fix-auth"), "/w", None));
        held.add(&agent_tab("claude", Some("named"), None, "/w", None));
        let (at, elsewhere) = (Path::new("/w"), Path::new("/v"));
        let claude = |id, name| agent_tab("claude", Some(id), name, "/w", None);
        assert!(held.holds(&claude(U1, None), elsewhere), "a uuid anywhere");
        assert!(held.holds(&claude("fix-auth", None), at));
        assert!(
            held.holds(&claude(U2, Some("named")), at),
            "its name beside its id"
        );
        assert!(
            !held.holds(&claude("fix-auth", None), elsewhere),
            "another directory's name"
        );
        assert!(!held.holds(&claude(U2, None), at), "its own conversation");
        let codex = agent_tab("codex", Some(U1), None, "/w", None);
        assert!(!held.holds(&codex, at), "another agent's");
    }

    /// A tab with no conversation saved is held where an agent of its kind and
    /// codex home runs in the directory it spawns in, which needn't be the one
    /// it saved.
    #[test]
    fn an_idless_tab_is_held_by_its_agents_directory_and_home() {
        let mut held = Held::default();
        held.add(&agent_tab("codex", Some(U1), None, "/w", Some("/h")));
        let idless = agent_tab("codex", None, None, "/gone", Some("/h"));
        assert!(held.holds(&idless, Path::new("/w")), "it spawns in /w");
        assert!(!held.holds(&idless, Path::new("/v")));
        let other_home = agent_tab("codex", None, None, "/w", Some("/h2"));
        assert!(
            !held.holds(&other_home, Path::new("/w")),
            "another home's newest"
        );
        let zot = agent_tab("zot", None, None, "/w", None);
        assert!(!held.holds(&zot, Path::new("/w")), "no zot runs there");
        held.add(&agent_tab("zot", None, None, "/w", None));
        assert!(
            held.holds(&zot, Path::new("/w")),
            "it may be in the session zot's command names"
        );
    }

    fn v1() -> serde_json::Value {
        json!({
            "id": 7, "saved_at": "then", "epoch_secs": 100, "cwd": "/w/proj",
            "tabs": [{ "command": "cat", "label": "cat", "cwd": "/w/proj/src" }],
            "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
            "name": "OLD_NAME", "project_home": "/w/proj",
            "vsplit": { "width_pct": 40, "full_height": true, "focus_right": false,
                        "right_cwd": "/w/proj/docs" },
            "scope_claims": [{ "id": 1, "owner": "o", "owner_label": "l",
                               "paths": ["src/*.rs"], "intent": "editing",
                               "pr": null, "note": null, "claimed_at_secs": 5 }],
            "agent_hud": "full"
        })
    }

    fn project(label: &str, tabs: usize) -> SavedProject {
        SavedProject {
            id: ProjectId::new(),
            home: None,
            label: label.into(),
            start_dir: PathBuf::from("/w").join(label),
            left_cwd: None,
            vsplit: None,
            left_column: None,
            pane_height_pct: 30,
            pane_focused: false,
            tabs: (0..tabs)
                .map(|_| SavedTab {
                    command: "cat".into(),
                    label: "cat".into(),
                    cwd: PathBuf::from("/w"),
                    agent_kind: super::super::AgentKind::Other,
                    agent_session_id: None,
                    agent_session_name: None,
                    codex_home: None,
                    codex_home_unresolved: false,
                    claude_home: None,
                    claim_owner: String::new(),
                    pane_id: String::new(),
                    agent_hint: None,
                    unopened: false,
                    jar_socket: None,
                    live: None,
                    jar_process: None,
                    jar_program: None,
                    program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
                    copy_of: None,
                    built_by_spyc: false,
                    remote: None,
                    vim: None,
                })
                .collect(),
            active_tab: 0,
            agent_hud: None,
            env: BTreeMap::new(),
            remote_hosts: Vec::new(),
        }
    }

    /// A version 1 session reads as one project, losing nothing it saved.
    #[test]
    fn a_version_1_session_reads_as_one_project() {
        let m = parse_manifest(v1()).expect("a version 1 session reads");
        assert_eq!((m.version, m.id, m.epoch_secs), (MANIFEST_VERSION, 7, 100));
        assert_eq!((m.name.as_str(), m.saved_at.as_str()), ("OLD_NAME", "then"));
        assert_eq!((m.pid, m.process_started), (None, None));
        assert_eq!(m.scope_claims.len(), 1);
        assert_eq!(m.projects.len(), 1);
        let p = &m.projects[0];
        assert_eq!(m.active_project, Some(p.id));
        assert_eq!(p.home.as_deref(), Some(Path::new("/w/proj")));
        assert_eq!(p.start_dir, Path::new("/w/proj"));
        assert_eq!(p.left_cwd, None, "a version 1 file never saved column a");
        assert_eq!(p.label, "proj");
        assert_eq!((p.pane_height_pct, p.pane_focused), (45, true));
        assert_eq!((p.tabs.len(), p.active_tab), (1, 0));
        assert_eq!(p.agent_hud, Some(AgentHudMode::Full));
        let split = p.vsplit.as_ref().expect("the split");
        assert_eq!(split.right_cwd.as_deref(), Some(Path::new("/w/proj/docs")));
    }

    /// With `:project clear` behind it, a version 1 session has no home, and
    /// its project is anchored where it started.
    #[test]
    fn a_version_1_session_without_a_home_is_anchored_on_its_cwd() {
        let mut old = v1();
        old.as_object_mut().unwrap().remove("project_home");
        let m = parse_manifest(old).expect("reads");
        assert_eq!(m.projects[0].home, None);
        assert_eq!(m.projects[0].anchor(), Path::new("/w/proj"));
    }

    /// A manifest survives its own text, and an older spyc, which reads
    /// everything as version 1, skips it rather than restoring a half of it.
    #[test]
    fn a_manifest_round_trips_and_is_no_version_1_session() {
        let mut m = parse_manifest(v1()).unwrap();
        m.pid = Some(42);
        m.process_started = Some(1_000);
        m.projects[0].left_cwd = Some(PathBuf::from("/w/proj/src"));
        let text = serde_json::to_value(&m).unwrap();
        assert_eq!(text["version"], json!(MANIFEST_VERSION));
        let back = parse_manifest(text.clone()).expect("its own version reads");
        assert_eq!(back.active_project, m.active_project);
        assert_eq!(back.projects[0].id, m.projects[0].id);
        assert_eq!(back.projects[0].left_cwd, m.projects[0].left_cwd);
        assert_eq!((back.pid, back.process_started), (Some(42), Some(1_000)));
        assert!(
            serde_json::from_value::<ManifestV1>(text).is_err(),
            "an older spyc must not read a manifest as its own format"
        );
    }

    /// A version 2 file, as 2.4.0 and the 3.0 builds before version 3 wrote
    /// it, still reads, jar records and all, and is saved again as this
    /// version.
    #[test]
    fn a_version_2_manifest_reads_as_this_version() {
        let mut text = serde_json::to_value(parse_manifest(v1()).unwrap()).unwrap();
        text["version"] = json!(2);
        let m = parse_manifest(text).expect("version 2 reads");
        assert_eq!(m.version, MANIFEST_VERSION);
        assert_eq!(m.projects.len(), 1);
        assert_eq!(
            serde_json::to_value(&m).unwrap()["version"],
            json!(MANIFEST_VERSION)
        );
    }

    /// The files 2.x restores are the ones with no `version` and version 2,
    /// pinned from 2.4.0's `parse_manifest`; this version's and a newer one
    /// are not.
    #[test]
    fn the_files_2_x_restores_are_versions_1_and_2() {
        assert_eq!(version_2x_restores(&v1()), Some(1));
        let mut text = serde_json::to_value(parse_manifest(v1()).unwrap()).unwrap();
        assert_eq!(version_2x_restores(&text), None, "this version's own save");
        text["version"] = json!(2);
        assert_eq!(version_2x_restores(&text), Some(2));
        text["version"] = json!(MANIFEST_VERSION + 1);
        assert_eq!(version_2x_restores(&text), None);
        text["version"] = json!("2");
        assert_eq!(version_2x_restores(&text), None, "2.4.0 skips a string");
    }

    /// A file from a newer spyc is skipped, not misread.
    #[test]
    fn a_newer_version_is_skipped() {
        let mut m = serde_json::to_value(parse_manifest(v1()).unwrap()).unwrap();
        m["version"] = json!(MANIFEST_VERSION + 1);
        assert!(parse_manifest(m.clone()).is_none());
        m["version"] = json!("2");
        assert!(parse_manifest(m).is_none());
    }

    /// The project restored is the one the user was in, else the first.
    #[test]
    fn the_active_project_is_the_one_named() {
        let mut m = parse_manifest(v1()).unwrap();
        let second = project("web", 0);
        m.active_project = Some(second.id);
        m.projects.push(second);
        assert_eq!(m.active().map(|p| p.label.as_str()), Some("web"));
        m.active_project = Some(ProjectId::new());
        assert_eq!(m.active().map(|p| p.label.as_str()), Some("proj"));
        m.active_project = None;
        assert_eq!(m.active().map(|p| p.label.as_str()), Some("proj"));
    }

    #[test]
    fn a_project_list_counts_tabs_naming_the_unit_once() {
        let label = |projects: &[SavedProject]| project_list_label(projects);
        assert_eq!(
            label(&[project("spyc", 3), project("web", 1), project("api", 0)]),
            "spyc (3 tabs) · web (1) · api"
        );
        assert_eq!(
            label(&[project("api", 0), project("web", 1), project("x", 2)]),
            "api · web (1 tab) · x (2)"
        );
        assert_eq!(label(&[project("solo", 0)]), "solo");
    }

    /// A manifest is running only while its pid is alive with the start time it
    /// recorded, or with none recorded (#1697), in a process other than this
    /// one.
    #[test]
    fn running_needs_the_pid_and_its_start_time() {
        let mut m = parse_manifest(v1()).unwrap();
        assert!(!m.running(), "no pid");
        let parent = std::os::unix::process::parent_id();
        let started = crate::proc_group::started_epoch_secs(parent).expect("the parent runs");
        m.pid = Some(parent);
        m.process_started = Some(started);
        assert!(m.running());
        m.process_started = Some(started + crate::proc_group::START_SLACK_SECS + 1);
        assert!(!m.running(), "the pid belongs to a later process");
        m.process_started = None;
        assert!(
            m.running(),
            "a live spyc saved without its start (#1697) is held, with no lock to say otherwise"
        );
        let mut gone = std::process::Command::new("true")
            .fork_spawn()
            .expect("spawn true");
        m.pid = Some(gone.id());
        let _ = gone.wait();
        assert!(!m.running(), "a gone spyc saved without its start");
        m.pid = Some(std::process::id());
        m.process_started = crate::proc_group::own_start_secs();
        assert!(!m.running(), "this spyc's own file");
    }

    /// #1708: a manifest whose pid a later process took within the same
    /// second isn't running, by its exact start, though seconds and slack
    /// read it as the spyc; with the spyc's own exact start, it is.
    #[test]
    fn a_manifest_whose_pid_has_another_exact_start_isnt_running() {
        let parent = std::os::unix::process::parent_id();
        let started = crate::proc_group::started_epoch_secs(parent).expect("the parent runs");
        let with = |bump| {
            let mut json = serde_json::to_value(parse_manifest(v1()).unwrap()).unwrap();
            let fields = json.as_object_mut().unwrap();
            fields.insert("pid".into(), parent.into());
            fields.insert("process_started".into(), started.into());
            for (k, v) in crate::proc_group::exact_tests::exact_fields(parent, bump) {
                fields.insert(format!("process_{k}"), v);
            }
            parse_manifest(json).unwrap()
        };
        assert!(with(0).running(), "the spyc itself");
        assert!(
            !with(1).running(),
            "a later process within the slack read as the manifest's spyc"
        );
    }

    /// #1352: a readable start time is decided by the slack; a live
    /// process of this user's whose start can't be read just now, with no
    /// lock to say otherwise, is taken for the spyc.
    #[test]
    fn an_unreadable_start_time_is_no_running_spyc() {
        use crate::proc_group::{START_SLACK_SECS, Signalable::Yes, Start, judge};
        let running = |start, started| running_on(judge(Yes, start, started), || false);
        assert!(!running(Start::Gone, 1_000));
        assert!(running(Start::At(1_001), 1_000));
        assert!(!running(Start::At(1_000 + START_SLACK_SECS + 1), 1_000));
        assert!(running(Start::Unreadable, 1));
    }

    /// #1352: a start time that can't be read is unknown, never a time. macOS
    /// reads launchd's (pid 1) as 0, so a file saying "pid 1, started at 1"
    /// was judged running by the 2 s slack; launchd is no spyc.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_pid_whose_start_time_cant_be_read_is_not_judged_running_by_it() {
        use sysinfo_crate::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let launchd = Pid::from_u32(1);
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[launchd]),
            true,
            ProcessRefreshKind::nothing(),
        );
        assert_eq!(
            sys.process(launchd).map(sysinfo_crate::Process::start_time),
            Some(0),
            "premise: sysinfo can't read launchd's start time, and says 0"
        );
        let mut m = parse_manifest(v1()).unwrap();
        m.pid = Some(1);
        m.process_started = Some(1);
        assert!(
            !m.running(),
            "an unreadable start time (0) was compared as a time: launchd taken for a running spyc"
        );
    }

    /// #1352's done-when, as #2079 leaves it: a live process of this user's
    /// whose start can't be read runs whatever a session jar's lock says,
    /// since a lock tells of its jar and never of the process at the pid. A
    /// start that reads is decided by it, whatever a lock says. Another
    /// user's process runs only while a session jar going by the session's
    /// name holds its lock.
    #[test]
    fn an_unreadable_start_time_runs_whatever_a_lock_says() {
        use crate::proc_group::{START_SLACK_SECS, Signalable, Start, judge};
        let on = |start, started, held: bool| {
            running_on(judge(Signalable::Yes, start, started), || held)
        };
        assert!(on(Start::Unreadable, 1, true));
        assert!(on(Start::Unreadable, 1, false));
        assert!(!on(Start::Gone, 1, true));
        assert!(on(Start::At(1), 1, false));
        assert!(!on(Start::At(1 + START_SLACK_SECS + 1), 1, true));
        // Another user's process is no spyc of this user's: a held lock decides.
        let others = judge(Signalable::NotPermitted, Start::At(1), 1);
        assert!(!running_on(others, || false));
        assert!(running_on(others, || true));
    }

    /// A killed spyc whose other thread can't end yet, in a sync the disk
    /// holds up, has gone, though a program in that state runs: taken for
    /// running, its session's restore would be a copy, its agents started twice.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_spyc_whose_first_thread_has_ended_runs_no_session() {
        use crate::proc_group::{Exact, Saved, saved_exactly};
        let mut spyc = crate::proc_group::zombie_tests::FirstThreadEnded::start();
        let (pid, started, exact) = (spyc.pid, spyc.started, spyc.exact);
        let mut m = parse_manifest(v1()).unwrap();
        m.pid = Some(pid);
        m.process_started = Some(started);
        let judged = [
            ("running_in", m.running_in(Path::new("/nonexistent"), None)),
            ("exact", another_spyc_runs(Some(pid), Some(started), exact)),
            (
                "seconds",
                another_spyc_runs(Some(pid), Some(started), Exact::NONE),
            ),
            ("no start", another_spyc_runs(Some(pid), None, exact)),
        ];
        let as_a_program = saved_exactly(pid, started, exact);
        assert!(
            spyc.runs(),
            "premise: its other thread ran as it was judged"
        );
        assert_eq!(as_a_program, Saved::Ours, "a program in that state runs");
        assert!(
            judged.iter().all(|(_, runs)| !runs),
            "a spyc that has gone is taken to run its session: {judged:?}"
        );
    }

    /// #2079: a live spyc of this user's whose start can't be read runs,
    /// whatever lock a session jar going by its name left behind: a free lock
    /// says its jar has gone, never which process ran in it, so one an
    /// earlier spyc left says nothing of the spyc at the saved pid.
    #[test]
    fn a_leftover_free_lock_by_its_name_says_nothing_of_an_unconfirmed_spyc() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let dir = crate::pane::jar::test_dir::TestDir::new("jmf");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let sessions = dir.path().join("s");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&sessions)
            .unwrap();
        assert!(
            crate::pane::jar::place::trusted_dir(&sessions).is_ok(),
            "premise: the session jars' directory is one spyc reads"
        );
        let leftover = sessions.join("NUTMEG_CASSIA.sock");
        std::fs::write(spyc_jar::lock::path(&leftover), b"").unwrap();
        assert_eq!(
            spyc_jar::lock::state(&leftover),
            spyc_jar::lock::LockState::Free,
            "premise: an earlier spyc's session jar left its lock, free"
        );
        // The session's spyc, standing in: a live process of this user's.
        let mut spyc = std::process::Command::new("sleep")
            .arg("600")
            .fork_spawn()
            .unwrap();
        let mut m = parse_manifest(v1()).unwrap();
        m.name = "NUTMEG_CASSIA".into();
        m.pid = Some(spyc.id());
        m.process_started = Some(1);
        crate::proc_group::READ_FAILS.set(Some(rustix::io::Errno::AGAIN.raw_os_error()));
        let saved = judged(spyc.id(), m.process_started, m.process_exact.into());
        let running = m.running_in(&sessions, None);
        crate::proc_group::READ_FAILS.set(None);
        let _ = spyc.kill();
        let _ = spyc.wait();
        assert_eq!(
            saved,
            crate::proc_group::Saved::Unconfirmed,
            "premise: the spyc is alive and this user's, its start unread"
        );
        assert!(
            running,
            "a free lock an earlier spyc left by the session's name took a live spyc whose \
             start can't be read for gone: a restore would run the session beside itself"
        );
    }

    /// #2037: a session saved as no running spyc's is taken while the
    /// session jar going by its name holds its lock, a handover's spyc on its
    /// way, and isn't once nothing holds it, a crash's. A running spyc's is
    /// taken whatever a lock says, and a gone spyc's isn't made taken by one:
    /// `running_in` has read that lock already.
    #[test]
    fn a_handed_over_session_is_taken_while_its_session_jar_runs() {
        assert!(taken_on(false, None, || true));
        assert!(!taken_on(false, None, || false));
        assert!(taken_on(true, Some(7), || false));
        assert!(!taken_on(false, Some(7), || true));
    }

    /// A `spyc-jar` in `dir` whose program stops before its `setsid`, at the
    /// debug pause point `program-start`, and the FIFO that stops it there.
    fn jar_held_before_setsid(dir: &std::path::Path, jar: &std::path::Path) -> (PathBuf, PathBuf) {
        use crate::fork_lock::Fork;
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("held-jar");
        crate::fork_lock::write_file(
            &script,
            format!(
                "#!/bin/sh\nSPYC_JAR_PAUSE=program-start SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
                dir.display(),
                jar.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fifo = dir.join("program-start");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .fork_status()
                .unwrap()
                .success()
        );
        (script, fifo)
    }

    /// The program stopped at `fifo`'s point: the FIFO's write end, which
    /// opens once the program has opened its read end there. Dropping it
    /// lets the program go on.
    fn held_at(fifo: &std::path::Path) -> std::fs::File {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap();
        let mut opened = None;
        crate::patience::until(
            "premise: the program stopped before its setsid",
            std::time::Duration::from_millis(20),
            || {
                opened = std::fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(flags)
                    .open(fifo)
                    .ok();
                opened.is_some()
            },
        );
        opened.unwrap()
    }

    /// #2037, end to end: a session saved as no running spyc's is taken while
    /// the session jar going by its name runs its program, and isn't once
    /// that program has ended, though the jar lingers holding its exit and
    /// its lock, as a session jar does once its spyc has died. The program
    /// is ended before its `setsid`, as a loaded macOS can hold a new
    /// binary's first run there (#2264).
    #[test]
    fn a_session_jar_holding_only_its_programs_exit_has_taken_nothing() {
        use crate::pane::pty_host::{PtyHost, PtySpec};
        use spyc_jar::lock::LockState;
        use std::time::Duration;
        let dir = crate::pane::jar::test_dir::TestDir::new("jmx");
        let binary = std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc-jar"))
            .find(|j| j.is_file())
            .expect("a built spyc-jar: make test builds it");
        let (held_jar, start) =
            jar_held_before_setsid(dir.path(), &crate::pane::jar::warmed(binary));
        let place = crate::pane::jar::Place {
            binary: held_jar,
            dirs: vec![dir.path().join("spyc"), dir.path().join("spyc").join("s")],
            tokens: dir.path().join("tokens"),
            hold: crate::pane::jar::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        let host = PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "exec cat",
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(crate::pane::jar::Spec {
                place,
                name: "session".into(),
                adopt: None,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: Some(Duration::from_secs(3600)),
                watch: None,
                info: Vec::new(),
            }),
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let socket = host.jar_socket().unwrap().to_path_buf();
        std::fs::write(socket.with_extension("name"), "CLOVE\n").unwrap();
        let sessions = socket.parent().unwrap().to_path_buf();
        let mut m = parse_manifest(v1()).unwrap();
        m.name = "CLOVE".into();
        m.pid = None;
        assert!(
            m.taken_in(&sessions, None),
            "the session jar going by its name runs its program"
        );
        let said = |key: &str| {
            spyc_jar::client::describe(&socket)
                .ok()?
                .into_iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
        };
        let program = said("program_pid")
            .and_then(|p| p.parse::<i32>().ok())
            .and_then(rustix::process::Pid::from_raw)
            .unwrap();
        host.sever_jar();
        std::mem::forget(host);
        let held = held_at(&start);
        crate::test_jars::signal_program(program, rustix::process::Signal::KILL);
        crate::patience::until(
            "premise: the session jar holds its program's exit",
            Duration::from_millis(50),
            || said("exit").is_some(),
        );
        drop(held);
        assert_eq!(
            spyc_jar::lock::state(&socket),
            LockState::Held,
            "premise: the jar lingers, holding its lock"
        );
        assert!(
            !m.taken_in(&sessions, None),
            "a session jar holding only its program's exit runs no spyc to take the session"
        );
        // #2225: one that doesn't answer in time, as a jar starved under load
        // misses a describe's wait, says nothing: the session isn't taken, and
        // every jar it names is left alone with it.
        let jar = said("pid")
            .and_then(|p| p.parse::<i32>().ok())
            .and_then(rustix::process::Pid::from_raw)
            .unwrap();
        rustix::process::kill_process(jar, rustix::process::Signal::STOP).unwrap();
        let judged = m.judge_in(Around {
            sessions: &sessions,
            own: None,
            saved: None,
            all: &[],
        });
        rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
        assert_eq!(
            judged.taken, None,
            "a session jar that didn't answer was taken to run its spyc: {judged:?}"
        );
        assert!(
            judged.unanswered.contains(&socket)
                && m.jar_sockets().all(|s| judged.unanswered.contains(s)),
            "a session jar that didn't answer left a jar of the session to be taken: {judged:?}"
        );
    }

    /// #2245: a `-r` pick waits on a jar that never answers, one that takes a
    /// connection and says nothing as a stopped jar does, for no longer than
    /// `ASK_AGAIN_FOR`, though each check takes a describe's wait: not that
    /// plus a check. Running out concludes nothing: the jar stays unanswered.
    #[test]
    fn a_jar_that_never_answers_holds_a_pick_no_longer_than_ask_again_for() {
        use crate::pane::jar::ASK_AGAIN_FOR;
        use std::cell::Cell;
        use std::time::Duration;
        let dir = crate::pane::jar::test_dir::TestDir::new("jmn");
        let socket = dir.path().join("silent.sock");
        let _silent = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let waited = Cell::new(Duration::ZERO);
        let judged = asking_again(
            || {
                waited.set(waited.get() + Duration::from_secs(2));
                Judged {
                    unanswered: HashSet::from([socket.clone()]),
                    ..Judged::default()
                }
            },
            || waited.get(),
            |pause| waited.set(waited.get() + pause),
        );
        assert!(
            waited.get() <= ASK_AGAIN_FOR,
            "a jar that never answers held the pick {:?}, past {ASK_AGAIN_FOR:?}",
            waited.get()
        );
        assert!(
            judged.unanswered.contains(&socket),
            "a jar that never answered was concluded of: {judged:?}"
        );
    }

    /// #2226: a jar another spyc owns, and no saved session says it does, is
    /// asked again while that spyc may be letting it go or about to save it,
    /// and for no longer than `ASK_AGAIN_FOR`.
    #[test]
    fn a_pick_asks_again_while_another_spyc_is_letting_a_jar_go() {
        use crate::pane::jar::ASK_AGAIN_FOR;
        use std::cell::Cell;
        use std::time::Duration;
        let socket = PathBuf::from("/j/theirs.sock");
        for (owned_for, asked) in [(2, Some(3)), (u32::MAX, None)] {
            let (checks, waited) = (Cell::new(0), Cell::new(Duration::ZERO));
            let judged = asking_again(
                || {
                    checks.set(checks.get() + 1);
                    let mut judged = Judged::default();
                    if checks.get() > owned_for {
                        judged.answered.insert(socket.clone());
                    } else {
                        judged.on_its_way.insert(socket.clone());
                    }
                    judged
                },
                || waited.get(),
                |pause| waited.set(waited.get() + pause),
            );
            assert!(waited.get() <= ASK_AGAIN_FOR, "waited {:?}", waited.get());
            assert_eq!(judged.on_its_way.is_empty(), asked.is_some());
            if let Some(asked) = asked {
                assert_eq!(checks.get(), asked, "times asked");
            } else {
                assert!(checks.get() > 2, "given up on after {}", checks.get());
            }
        }
    }

    /// #2245: a tab's jar socket that nobody listens on, its lock file gone
    /// (as a cleaner of `$TMPDIR` leaves a dead jar's), refuses at once:
    /// there is no slow answer to wait for, so a `-r` pick asks it once.
    /// Whether its jar is gone still can't be told, so the socket is left
    /// where it is, the jar unanswered.
    #[test]
    fn a_refusing_jar_socket_without_its_lock_is_asked_once() {
        use std::cell::Cell;
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        use std::time::Duration;
        let dir = crate::pane::jar::test_dir::TestDir::new("jmd");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let jars = dir.path().join("jars");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&jars)
            .unwrap();
        let socket = jars.join("dead.sock");
        crate::pane::jar::test_dir::dead_socket(&socket);
        assert!(
            crate::pane::jar::place::trusted(&socket).is_ok(),
            "premise: the socket is one spyc would reach, in a private directory"
        );
        assert_eq!(
            spyc_jar::lock::state(&socket),
            spyc_jar::lock::LockState::Unknown,
            "premise: the socket has no lock file"
        );
        assert_eq!(
            spyc_jar::client::reach_now(&socket).map_err(|e| e.kind()),
            Err(std::io::ErrorKind::ConnectionRefused),
            "premise: nobody listens on the socket"
        );
        let mut m = parse_manifest(v1()).unwrap();
        m.name = "THYME".into();
        m.pid = None;
        m.projects[0].tabs[0].jar_socket = Some(socket.clone());
        let checks = Cell::new(0);
        let waited = Cell::new(Duration::ZERO);
        let judged = asking_again(
            || {
                checks.set(checks.get() + 1);
                m.judge_in(Around {
                    sessions: dir.path(),
                    own: None,
                    saved: None,
                    all: &[],
                })
            },
            || waited.get(),
            |pause| waited.set(waited.get() + pause),
        );
        assert_eq!(
            checks.get(),
            1,
            "a socket nobody listens on was asked again: {judged:?}"
        );
        assert!(
            judged.unanswered.contains(&socket) && socket.symlink_metadata().is_ok(),
            "a refusing socket without its lock was concluded gone: {judged:?}"
        );
    }

    /// #1352's done-when, end to end on macOS, where launchd's start (pid 1)
    /// can't be read: a session saved as launchd's pid runs while a session
    /// jar going by its name holds its lock, unless that jar is this spyc's
    /// own, and doesn't once the jar has gone.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_unreadable_start_time_runs_while_its_session_jar_holds_its_lock() {
        use crate::pane::pty_host::{PtyHost, PtySpec};
        use std::time::Duration;
        let dir = crate::pane::jar::test_dir::TestDir::new("jms");
        let binary = std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc-jar"))
            .find(|j| j.is_file())
            .expect("a built spyc-jar: make test builds it");
        let place = crate::pane::jar::Place {
            binary: crate::pane::jar::warmed(binary),
            dirs: vec![dir.path().join("spyc"), dir.path().join("spyc").join("s")],
            tokens: dir.path().join("tokens"),
            hold: crate::pane::jar::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        let host = PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "exec cat",
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(crate::pane::jar::Spec {
                place,
                name: "session".into(),
                adopt: None,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: None,
                watch: None,
                info: Vec::new(),
            }),
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let socket = host.jar_socket().unwrap().to_path_buf();
        std::fs::write(socket.with_extension("name"), "ANISE\n").unwrap();
        let sessions = socket.parent().unwrap().to_path_buf();
        let mut m = parse_manifest(v1()).unwrap();
        m.name = "ANISE".into();
        m.pid = Some(1);
        m.process_started = Some(1);
        assert_eq!(
            crate::proc_group::start_of(1),
            crate::proc_group::Start::Unreadable,
            "premise: launchd's start can't be read"
        );
        assert!(
            m.running_in(&sessions, None),
            "a session jar going by its name holds its lock"
        );
        assert!(
            !m.running_in(&sessions, Some(&socket)),
            "this spyc's own session jar says nothing of the pid saved"
        );
        let pid = |key: &str| {
            spyc_jar::client::describe(&socket)
                .ok()?
                .into_iter()
                .find(|(k, _)| k == key)?
                .1
                .parse::<i32>()
                .ok()
                .and_then(rustix::process::Pid::from_raw)
        };
        let (jar, program) = (pid("pid").unwrap(), pid("program_pid").unwrap());
        host.sever_jar();
        std::mem::forget(host);
        crate::test_jars::signal_program(program, rustix::process::Signal::KILL);
        let _ = rustix::process::kill_process(jar, rustix::process::Signal::KILL);
        crate::patience::until(
            "premise: the session jar to go",
            Duration::from_millis(50),
            || spyc_jar::lock::state(&socket) != spyc_jar::lock::LockState::Held,
        );
        assert!(!m.running_in(&sessions, None), "its session jar has gone");
    }

    /// Every manifest spyc writes is this version, which 2.4.0 skips: each
    /// `Manifest` built in `src` (and each `Self` in its own `impl`) sets
    /// `version` to [`MANIFEST_VERSION`], and nothing sets it to anything
    /// else afterwards. Parsed, not read as text. Fails closed.
    #[test]
    fn every_manifest_written_is_this_version() {
        use syn::visit::Visit;
        /// Whether `attrs` hold `#[cfg(test)]`: the parsed form of
        /// `guard_support::production_half`, whose text cut can leave a file syn can't read.
        fn test_only(attrs: &[syn::Attribute]) -> bool {
            attrs.iter().any(|a| {
                a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test")
            })
        }

        /// An item's attributes, for the kinds that carry `#[cfg(test)]` here.
        fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
            match item {
                syn::Item::Fn(i) => &i.attrs,
                syn::Item::Mod(i) => &i.attrs,
                syn::Item::Impl(i) => &i.attrs,
                syn::Item::Const(i) => &i.attrs,
                syn::Item::Static(i) => &i.attrs,
                syn::Item::Use(i) => &i.attrs,
                syn::Item::Struct(i) => &i.attrs,
                syn::Item::Enum(i) => &i.attrs,
                syn::Item::Trait(i) => &i.attrs,
                syn::Item::Type(i) => &i.attrs,
                syn::Item::Macro(i) => &i.attrs,
                _ => &[],
            }
        }
        #[derive(Default)]
        struct Writers {
            in_manifest_impl: bool,
            built: usize,
            wrong: Vec<String>,
        }
        fn is_version_constant(expr: &syn::Expr) -> bool {
            matches!(expr, syn::Expr::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "MANIFEST_VERSION"))
        }
        impl<'a> Visit<'a> for Writers {
            fn visit_item(&mut self, item: &'a syn::Item) {
                if !test_only(item_attrs(item)) {
                    syn::visit::visit_item(self, item);
                }
            }
            fn visit_impl_item_fn(&mut self, f: &'a syn::ImplItemFn) {
                if !test_only(&f.attrs) {
                    syn::visit::visit_impl_item_fn(self, f);
                }
            }
            fn visit_item_impl(&mut self, item: &'a syn::ItemImpl) {
                let manifest = matches!(&*item.self_ty, syn::Type::Path(t) if t.path.segments.last().is_some_and(|s| s.ident == "Manifest"));
                let was = std::mem::replace(&mut self.in_manifest_impl, manifest);
                syn::visit::visit_item_impl(self, item);
                self.in_manifest_impl = was;
            }
            fn visit_expr_struct(&mut self, expr: &'a syn::ExprStruct) {
                let name = expr.path.segments.last().map(|s| s.ident.to_string());
                let manifest = name.as_deref() == Some("Manifest")
                    || (name.as_deref() == Some("Self") && self.in_manifest_impl);
                if manifest {
                    self.built += 1;
                    let version = expr
                        .fields
                        .iter()
                        .find(|f| matches!(&f.member, syn::Member::Named(n) if n == "version"));
                    if !version.is_some_and(|f| is_version_constant(&f.expr)) {
                        self.wrong.push(quote_line(expr));
                    }
                }
                syn::visit::visit_expr_struct(self, expr);
            }
            fn visit_expr_assign(&mut self, expr: &'a syn::ExprAssign) {
                if let syn::Expr::Field(field) = &*expr.left
                    && matches!(&field.member, syn::Member::Named(n) if n == "version")
                    && !is_version_constant(&expr.right)
                {
                    self.wrong.push("an assignment to `.version`".into());
                }
                syn::visit::visit_expr_assign(self, expr);
            }
        }
        fn quote_line(expr: &syn::ExprStruct) -> String {
            format!(
                "a {} built at line {}",
                expr.path
                    .segments
                    .last()
                    .map_or_default(|s| s.ident.to_string()),
                expr.path
                    .segments
                    .first()
                    .map_or(0, |s| s.ident.span().start().line)
            )
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut writers = Writers::default();
        let mut dirs = vec![root];
        let mut wrong = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !matches!(name.as_str(), "harness_tests" | "tests") {
                        dirs.push(path);
                    }
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs")
                    || name == "tests.rs"
                    || name.ends_with("_tests.rs")
                {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                let file =
                    syn::parse_file(&src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                if test_only(&file.attrs) {
                    continue;
                }
                writers.wrong.clear();
                writers.visit_file(&file);
                wrong.extend(
                    writers
                        .wrong
                        .iter()
                        .map(|w| format!("{}: {w}", path.display())),
                );
            }
        }
        assert!(
            writers.built >= 4,
            "premise: the scan finds the writers ({})",
            writers.built
        );
        assert!(
            wrong.is_empty(),
            "a manifest written at another version: {wrong:#?}"
        );
    }

    /// #2037: what another spyc took from a session, left out of its
    /// restore: the tabs and tasks whose jars are gone, the claims those tabs
    /// held, and a project left with no tab, the project in view giving way
    /// to the first left; a project that is all that's left stays, empty.
    #[test]
    fn a_session_without_the_jars_another_spyc_took_keeps_the_rest() {
        let mut m = parse_manifest(v1()).unwrap();
        let (mut alpha, mut beta) = (project("alpha", 2), project("beta", 2));
        for (p, name) in [(&mut alpha, "a"), (&mut beta, "b")] {
            for (i, t) in p.tabs.iter_mut().enumerate() {
                t.jar_socket = Some(PathBuf::from(format!("/j/{name}{i}.sock")));
            }
        }
        alpha.tabs[0].claim_owner = "o".into();
        m.active_project = Some(alpha.id);
        m.projects = vec![alpha, beta];
        m.tasks = vec![SavedTask {
            title: "t".into(),
            cmd_display: "make".into(),
            jar_socket: PathBuf::from("/j/t.sock"),
        }];
        let labels = |m: &Manifest| {
            m.projects
                .iter()
                .map(|p| p.label.clone())
                .collect::<Vec<_>>()
        };
        let moved = HashSet::from(["/j/a0.sock", "/j/a1.sock", "/j/t.sock"].map(PathBuf::from));
        let kept = m.without_jars(&moved);
        assert_eq!(labels(&kept), ["beta"], "alpha, all its tabs gone, stayed");
        assert_eq!(kept.projects[0].tabs.len(), 2);
        assert_eq!(
            kept.active_project,
            Some(kept.projects[0].id),
            "the project in view, gone, gave way to beta"
        );
        assert!(kept.tasks.is_empty(), "the task whose jar went stayed");
        assert!(
            kept.scope_claims.is_empty(),
            "the claim of a tab that went stayed"
        );
        let tab = HashSet::from([PathBuf::from("/j/b1.sock")]);
        let kept = m.without_jars(&tab);
        assert_eq!(labels(&kept), ["alpha", "beta"]);
        assert_eq!(kept.projects[1].tabs.len(), 1, "one tab of beta's went");
        assert_eq!(
            kept.scope_claims.len(),
            1,
            "a claim of a tab that stays went"
        );
        let mut solo = m.clone();
        solo.projects.truncate(1);
        let kept = solo.without_jars(&moved);
        assert_eq!(labels(&kept), ["alpha"], "the only project went");
        assert!(kept.projects[0].tabs.is_empty());
        assert_eq!(m.without_jars(&HashSet::new()).projects.len(), 2);
    }

    /// The tab that was selected stays so as others leave the session, with a jar or
    /// without; gone itself, the next one is, or the last.
    #[test]
    fn a_session_without_some_tabs_keeps_the_selected_one() {
        let mut m = parse_manifest(v1()).unwrap();
        let mut alpha = project("alpha", 4);
        for (i, t) in alpha.tabs.iter_mut().enumerate() {
            t.pane_id = format!("t{i}");
            t.jar_socket = (i % 2 == 1).then(|| PathBuf::from(format!("/j/{i}.sock")));
        }
        m.projects = vec![alpha];
        for (selected, gone, stays) in [
            (1, &[0][..], "t1"),
            (2, &[0, 1], "t2"),
            (2, &[3], "t2"),
            (1, &[0, 1], "t2"),
            (3, &[0, 3], "t2"),
        ] {
            m.projects[0].active_tab = selected;
            let (jarred, jarless): (Vec<usize>, Vec<_>) = gone.iter().partition(|i| *i % 2 == 1);
            let jars = jarred.iter().map(|i| PathBuf::from(format!("/j/{i}.sock")));
            let ids = jarless.iter().map(|i| format!("t{i}"));
            let kept = m.without(&jars.collect(), &ids.collect());
            let kept = &kept.projects[0];
            assert_eq!(kept.tabs.len(), 4 - gone.len(), "premise");
            assert_eq!(
                kept.tabs[kept.active_tab].pane_id, stays,
                "{selected} {gone:?}"
            );
        }
        let all = ["t0", "t2"].map(String::from);
        let jars = ["/j/1.sock", "/j/3.sock"].map(PathBuf::from);
        let kept = m.without(&jars.into(), &all.into());
        assert_eq!(kept.projects[0].active_tab, 0, "no tab is left");
    }

    /// #2037: several session jars go by one name, one running its program
    /// and the rest lingering over their dead programs, holding their exit
    /// and their lock. The session is taken whichever the directory lists
    /// first.
    #[test]
    fn a_dead_session_jar_by_the_same_name_hides_no_running_one() {
        by_one_name(false, "jmy");
        by_one_name(true, "jmz");
    }

    fn by_one_name(dead_first: bool, tag: &str) {
        use crate::pane::pty_host::{PtyHost, PtySpec};
        use std::time::Duration;
        fn said(socket: &std::path::Path, key: &str) -> Option<String> {
            spyc_jar::client::describe(socket)
                .ok()?
                .into_iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
        }
        let dir = crate::pane::jar::test_dir::TestDir::new(tag);
        let binary = std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc-jar"))
            .find(|j| j.is_file())
            .expect("a built spyc-jar: make test builds it");
        let spawn = |name: &str| {
            let place = crate::pane::jar::Place {
                binary: crate::pane::jar::warmed(binary.clone()),
                dirs: vec![dir.path().join("spyc"), dir.path().join("spyc").join("s")],
                tokens: dir.path().join("tokens"),
                hold: crate::pane::jar::place::HOLD,
                repaint_hold: Duration::from_secs(2),
            };
            PtyHost::spawn(PtySpec {
                project_env: &[],
                shell: None,
                command: "exec cat",
                rows: 24,
                cols: 80,
                cwd: dir.path(),
                env: &[],
                term: "dumb",
                nudge_winch: false,
                debug_dump: false,
                exec_replace: false,
                capture_launch_env: false,
                jar: Some(crate::pane::jar::Spec {
                    place,
                    name: name.into(),
                    adopt: None,
                    adopt_process: None,
                    retake: false,
                    only_back: false,
                    after_quit: None,
                    replay_from: None,
                    exit_linger: Some(Duration::from_secs(300)),
                    watch: None,
                    info: Vec::new(),
                }),
                earlier: crate::pane::earlier::Earlier::None,
                forget: crate::pane::earlier::Forget::default(),
                keep_unfinished: false,
            })
            .unwrap()
        };
        // The program by its pid, not its group: until the jar's `pty-child`
        // has called `setsid`, no group bears its number, so a group kill in
        // that instant reaches nothing and the program runs on.
        let kill = |socket: &std::path::Path| {
            let program = said(socket, "program_pid")
                .and_then(|p| p.parse::<i32>().ok())
                .and_then(rustix::process::Pid::from_raw)
                .unwrap();
            rustix::process::kill_process(program, rustix::process::Signal::KILL)
                .expect("the program, alive, takes the kill");
        };
        let mut live = (!dead_first).then(|| spawn("live"));
        let mut dead = Vec::new();
        let mut sessions = None;
        for i in 0..3 {
            let host = spawn(&format!("dead{i}"));
            let socket = host.jar_socket().unwrap().to_path_buf();
            sessions.get_or_insert_with(|| socket.parent().unwrap().to_path_buf());
            std::fs::write(socket.with_extension("name"), "CLOVE\n").unwrap();
            host.sever_jar();
            std::mem::forget(host);
            kill(&socket);
            crate::patience::until(
                "premise: the dead session jar holds its program's exit",
                Duration::from_millis(50),
                || said(&socket, "exit").is_some(),
            );
            dead.push(socket);
        }
        let live = live.take().unwrap_or_else(|| spawn("live"));
        let live_socket = live.jar_socket().unwrap().to_path_buf();
        std::fs::write(live_socket.with_extension("name"), "CLOVE\n").unwrap();
        let sessions = sessions.unwrap();
        assert_eq!(
            live_socket.parent(),
            Some(sessions.as_path()),
            "premise: one directory"
        );
        let listed: Vec<String> = std::fs::read_dir(&sessions)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let mut m = parse_manifest(v1()).unwrap();
        m.name = "CLOVE".into();
        m.pid = None;
        let taken = m.taken_in(&sessions, None);
        live.sever_jar();
        kill(&live_socket);
        std::mem::forget(live);
        assert!(
            taken,
            "a session jar by the session's name runs its program, but {} lingering dead ones \
             by the same name hide it (dead_first {dead_first}): {listed:?}",
            dead.len()
        );
    }

    /// #2380: a manifest naming three jars: one whose files have gone and one
    /// whose lock is free, both ended before anyone judged it, and the one at
    /// the path given, which listens. The listener keeps that one there.
    fn one_jar_of_three_there(dir: &Path) -> (Manifest, PathBuf, std::os::unix::net::UnixListener) {
        use std::os::unix::net::UnixListener;
        let [missing, free, there] =
            ["missing", "free", "there"].map(|n| dir.join(format!("{n}.sock")));
        crate::pane::jar::test_dir::dead_socket(&free);
        std::fs::write(spyc_jar::lock::path(&free), "").unwrap();
        let listening = UnixListener::bind(&there).unwrap();
        let mut m = parse_manifest(v1()).unwrap();
        m.name = "CLOVE".into();
        m.projects = vec![project("alpha", 3)];
        for (tab, socket) in m.projects[0]
            .tabs
            .iter_mut()
            .zip([missing, free, there.clone()])
        {
            tab.jar_socket = Some(socket);
        }
        (m, there, listening)
    }

    /// #2380: a session's spyc runs, and goes on naming the jar of a tab
    /// whose program has ended, since it keeps the tab. A picker that marks
    /// its row `running`, asking no jar, found only the jars that were still
    /// there.
    #[test]
    fn a_running_verdict_found_only_the_jars_still_there() {
        let dir = tempfile::tempdir().unwrap();
        let (mut m, there, _listening) = one_jar_of_three_there(dir.path());
        let mut spyc = std::process::Command::new("sleep")
            .arg("60")
            .fork_spawn()
            .expect("spawn sleep");
        m.pid = Some(spyc.id());
        let at_once = m.judged_without_asking(dir.path(), None);
        let asking = m.judge_in(Around {
            sessions: dir.path(),
            own: None,
            saved: None,
            all: &[],
        });
        let _ = spyc.kill();
        let _ = spyc.wait();
        for judged in [
            at_once.expect("a running spyc's needs no jar asked"),
            asking,
        ] {
            assert_eq!(judged.taken, Some(Taken::Running), "premise");
            assert_eq!(
                judged.asked(&m),
                HashSet::from([there.clone()]),
                "a jar gone before the picker looked is among those it found: {judged:?}"
            );
        }
    }

    /// #2380: a session another machine saved names that machine's jars,
    /// which say nothing here: its verdict found none.
    #[test]
    fn a_verdict_of_another_machines_session_found_no_jar() {
        let dir = tempfile::tempdir().unwrap();
        let (mut m, _, _listening) = one_jar_of_three_there(dir.path());
        m.process_table.boot = Some(uuid::Uuid::from_u128(1));
        assert!(m.saved_elsewhere(), "premise");
        let judged = m
            .judged_without_asking(dir.path(), None)
            .expect("another machine's needs no jar asked");
        assert_eq!(judged.taken, Some(Taken::Running), "premise");
        assert_eq!(judged.asked(&m), HashSet::new(), "{judged:?}");
    }

    /// #2380: a session handed to the session jar going by its name, which
    /// runs its spyc, and then one whose session jar doesn't answer: neither
    /// verdict asks the jars the session names, and each found only the ones
    /// still there. The silent one leaves every jar alone all the same.
    #[test]
    fn a_session_jars_verdict_found_only_the_jars_still_there() {
        use crate::pane::pty_host::{PtyHost, PtySpec};
        use std::time::Duration;
        let dir = crate::pane::jar::test_dir::TestDir::new("jma");
        let (mut m, there, _listening) = one_jar_of_three_there(dir.path());
        m.pid = None;
        let binary = std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc-jar"))
            .find(|j| j.is_file())
            .expect("a built spyc-jar: make test builds it");
        let place = crate::pane::jar::Place {
            binary: crate::pane::jar::warmed(binary),
            dirs: vec![dir.path().join("spyc"), dir.path().join("spyc").join("s")],
            tokens: dir.path().join("tokens"),
            hold: crate::pane::jar::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        let host = PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "exec cat",
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(crate::pane::jar::Spec {
                place,
                name: "session".into(),
                adopt: None,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: None,
                watch: None,
                info: Vec::new(),
            }),
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let socket = host.jar_socket().unwrap().to_path_buf();
        std::fs::write(socket.with_extension("name"), "CLOVE\n").unwrap();
        let sessions = socket.parent().unwrap().to_path_buf();
        let judge = || {
            m.judge_in(Around {
                sessions: &sessions,
                own: None,
                saved: None,
                all: &[],
            })
        };
        let jar = spyc_jar::client::describe(&socket)
            .unwrap()
            .into_iter()
            .find(|(k, _)| k == "pid")
            .and_then(|(_, p)| p.parse::<i32>().ok())
            .and_then(rustix::process::Pid::from_raw)
            .unwrap();
        let runs = judge();
        rustix::process::kill_process(jar, rustix::process::Signal::STOP).unwrap();
        let silent = judge();
        rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
        drop(host);
        assert_eq!(runs.taken, Some(Taken::SessionJar), "premise");
        assert_eq!(silent.taken, None, "premise");
        assert!(
            m.jar_sockets().all(|s| silent.unanswered.contains(s)),
            "a session jar that didn't answer left a jar to be taken: {silent:?}"
        );
        assert_eq!(
            [runs.asked(&m), silent.asked(&m)],
            [
                HashSet::from([there.clone()]),
                HashSet::from([socket, there])
            ],
            "the verdicts of a session jar running its spyc, and of a silent one"
        );
    }
}
