//! Session save / restore.
//!
//! Each session is a JSON [`Manifest`] of every open project's layout, written
//! at quit and by the autosave. Stored in `$XDG_STATE_HOME/spyc/sessions/` (or
//! `~/.local/state/spyc/sessions/`), one `<id>.json` per session. The id is
//! random ([`new_id`]; before #2488, the clock's milliseconds at its start),
//! and a restore that adopts the file keeps it, so the name says nothing about
//! recency.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub mod claim;
mod judged;
mod manifest;
#[cfg(test)]
pub mod mid_read;
mod named_sockets;
mod program_state;
mod resume_token;
mod saved_path;
mod spared;
mod started_since;
pub use judged::{Around, Judged, Taken};
pub use manifest::{
    ClosedProject, Held, MANIFEST_VERSION, Manifest, ProcessExact, SavedLive, SavedProject,
    SavedTask, another_spyc_runs, label_of, parse_manifest, project_list_label,
};
pub use named_sockets::jar_sockets_named_in;
pub use program_state::SavedProgramState;
pub use resume_token::{
    extract_agy_resume_token, extract_claude_resume_token, extract_codex_resume_token, is_uuid,
};
pub use spared::kept_from_the_prune;

pub const MAX_SESSIONS: usize = 20;

/// Which interactive coding agent (if any) the tab is hosting.
/// Drives session-save and resume-on-restore behaviour — claude uses
/// a UUID-or-name token plus `/resume` over stdin (CLI flag is
/// regression-prone), codex uses `codex resume <UUID>` directly.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Claude,
    Codex,
    Agy,
    Zot,
    /// Anything else (`bash`, `vim`, `make`, …). No session resume.
    #[default]
    Other,
}

/// Hand-written so an unrecognized kind degrades to [`AgentKind::Other`]
/// instead of failing the parse. `load_manifests` drops any session file it
/// can't deserialize, so a derived impl turns "spyc retired an agent" into
/// "every tab, cwd and vsplit in that restore point silently disappears from
/// `-r`" — which is what dropping the `gemini` variant did.
impl<'de> Deserialize<'de> for AgentKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // An unrecognized NAME degrades to `Other` — "restore this tab without
        // agent resume", a far cheaper loss than the session. A non-string still
        // errors: that's a corrupt file, not a spyc-version difference, and
        // swallowing it would leave the input stream unconsumed anyway.
        Ok(match String::deserialize(d)?.as_str() {
            "claude" => Self::Claude,
            "codex" => Self::Codex,
            "agy" => Self::Agy,
            "zot" => Self::Zot,
            _ => Self::Other,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTab {
    pub command: String,
    pub label: String,
    #[serde(flatten, with = "saved_path::one::cwd")]
    pub cwd: PathBuf,
    /// Which agent this tab is hosting. Older saves (pre-1.41.6)
    /// don't carry this; `effective_kind()` infers Claude when an
    /// `agent_session_id` is present (the only resume case before
    /// codex support).
    #[serde(default)]
    pub agent_kind: AgentKind,
    /// Resume token. UUID for codex; UUID-or-thread-name for claude.
    /// Renamed from `claude_session_id` in v1.41.6 — the deserialize
    /// alias keeps older saves loadable.
    #[serde(
        default,
        alias = "claude_session_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_session_id: Option<String>,
    /// Display name (claude custom-title only — codex doesn't ship
    /// one). Renamed from `claude_session_name`; deserialize alias
    /// kept for older saves.
    #[serde(
        default,
        alias = "claude_session_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_session_name: Option<String>,
    /// Codex home used by the saved pane. Older saves inherit the launch home.
    #[serde(flatten, with = "saved_path::opt::codex_home")]
    pub codex_home: Option<PathBuf>,
    /// A modern save whose launch home was unavailable; restore keeps it unopened.
    /// Older saves default false and inherit the new launch home.
    #[serde(default, skip_serializing_if = "is_false")]
    pub codex_home_unresolved: bool,
    /// The Claude Code home a claude tab named for itself, through its status
    /// hook or its launch record (`agent::claude_home`). Absent when it named
    /// none, and on older saves: their restore reads spyc's own.
    #[serde(flatten, with = "saved_path::opt::claude_home")]
    pub claude_home: Option<PathBuf>,
    /// P2 scope-coordination owner key (`TabInfo::claim_owner`) — persisted so
    /// a restored tab can reclaim its pre-crash `ScopeClaim`s. Absent on older
    /// saves (`#[serde(default)]`); an empty string means "no claim owner was
    /// ever assigned to restore onto" — `restore_session` leaves the freshly
    /// spawned tab's own fresh key in that case.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub claim_owner: String,
    /// The tab's `TabInfo::id`, its `SPYC_PANE_ID`. A restored tab takes it
    /// back, so an agent that outlived spyc still names this tab. Empty on
    /// older saves, which restore with a fresh id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pane_id: String,
    /// The tab's `[[pane.tab]] agent` hint (#610). With it, `command` may be a
    /// wrapper, which restore relaunches as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_hint: Option<AgentKind>,
    /// A record a restore couldn't open, kept saved for a later one to try: no
    /// agent runs it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unopened: bool,
    /// The socket of the jar the tab's program ran in (`[pane] jars`), which
    /// a restore takes back while it still runs. Recorded, never worked out
    /// again from an environment that may have changed (finding 14).
    #[serde(flatten, with = "saved_path::opt::jar_socket")]
    pub jar_socket: Option<PathBuf>,
    /// That jar as a process, its pid and start time: a restore that finds
    /// neither its socket nor its lock file (a logout and login between two
    /// of the jar's checks) still tells a jar that runs from one that has
    /// gone. Absent on older saves, which an older spyc ignores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar_process: Option<JarProcess>,
    /// The program that jar ran, as a process: a restore whose jar has gone
    /// looks for what of it still runs, since a program that ignores the
    /// hangup outlives its jar (#1582). Absent on older saves, which an older
    /// spyc ignores; a restore then starts the tab as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar_program: Option<JarProcess>,
    /// What the save knew of that program (#1869): that it runs, was told to
    /// end or ended, or that a start in its place was in flight, its jar not
    /// yet confirmed. Absent on a file written before spyc saved it, the one
    /// case a restore starts the tab without looking for what it left.
    #[serde(default, skip_serializing_if = "SavedProgramState::unwritten")]
    pub program_state: SavedProgramState,
    /// What the tab's agent last reported, saved only when its project moves
    /// to a session of its own (`:detach project`): an agent blocked on a
    /// prompt reports nothing more until it's answered, so the spyc that
    /// takes the tab learns it from the one that had it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<SavedLive>,
    /// A tab a copy of a session saved on another machine (#1848), or one
    /// another spyc here still runs (#1997), left unstarted: the host its
    /// program may still run on, as spyc names it.
    /// Every later restore of the record leaves the tab unstarted too, saying
    /// so, until `^a R` starts it. Whatever else the field holds still holds
    /// the tab ([`crate::proc_group::table::held_on`]).
    #[serde(
        default,
        deserialize_with = "crate::proc_group::table::held_on",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_of: Option<String>,
    /// spyc built the tab's command (#1848), so a copy starts it fresh.
    #[serde(default, skip_serializing_if = "is_false")]
    #[serde(deserialize_with = "manifest::only_true")]
    pub built_by_spyc: bool,
}

/// A jar as a process: its pid, and when it started, in seconds since the
/// epoch (`proc_group::start_of`), so a pid reused since names no jar. Its
/// exact start (#1708) beside them, as flat optional fields (`boot_id`,
/// `start_ticks`, `start_us`) that 3.0 ignores and a record of 3.0's
/// lacks: then the seconds decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct JarProcess {
    pub pid: u32,
    pub started: u64,
    #[serde(flatten)]
    pub exact: crate::proc_group::Exact,
}

// Serde's skip callback receives a reference to the field.
#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_false(value: &bool) -> bool {
    !*value
}

impl SavedTab {
    /// Agent kind, inferring Claude for older saves that didn't
    /// carry the field but recorded a session id (only Claude was
    /// supported then).
    pub const fn effective_kind(&self) -> AgentKind {
        match self.agent_kind {
            AgentKind::Other if self.agent_session_id.is_some() => AgentKind::Claude,
            k => k,
        }
    }

    /// Whether the tab is an agent's: its hint names one, or its record does.
    pub fn is_an_agents(&self) -> bool {
        self.agent_hint.is_some() || self.effective_kind() != AgentKind::Other
    }
}

/// Persisted vertical-split state for `-r` restore. Primitives only, so the
/// `sessions` layer stays free of `app::state` types (the app layer converts).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedVsplit {
    /// The right column's width share (percent).
    pub width_pct: u16,
    /// `true` = full-height layout, `false` = top-only.
    pub full_height: bool,
    /// `true` = the right column (`b`) owned the keyboard.
    pub focus_right: bool,
    /// The previewed file, re-loaded into the right column on restore (Stage-1
    /// preview split). Mutually exclusive with `right_cwd`.
    #[serde(flatten, with = "saved_path::opt::preview_path")]
    pub preview_path: Option<PathBuf>,
    /// The second *commander*'s (column `b`) cwd, reopened on restore (PR G).
    /// `None` for a preview split; `Some` for a full second commander.
    #[serde(flatten, with = "saved_path::opt::right_cwd")]
    pub right_cwd: Option<PathBuf>,
    /// Column `b`'s cursor, picks and filter, for a second commander.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_column: Option<SavedColumn>,
}

/// What a column showed in its directory: the file under its cursor, its
/// picks and its `=` filter (#1308), so a restore, and a handover with it,
/// puts them back. A build before them ignores the field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedColumn {
    /// The name of the file under the cursor: an index would land on another
    /// file once the directory changes.
    #[serde(flatten, with = "saved_path::opt::cursor")]
    pub cursor: Option<PathBuf>,
    #[serde(flatten, with = "saved_path::list::picks")]
    pub picks: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
}

thread_local! {
    static AGY_HOME_OVERRIDE: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// The home agy keeps its state under (`.gemini/antigravity-cli/` in it), for
/// the save and restore reads. A unit test sees none unless it pins one with
/// [`with_agy_home`], so no test depends on the developer's own conversations.
fn agy_home() -> Option<PathBuf> {
    if let Some(home) = AGY_HOME_OVERRIDE.with(|c| c.borrow().clone()) {
        return Some(home);
    }
    if cfg!(test) {
        return None;
    }
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Test-only: run `body` with [`agy_home`] pinned to `home`, unwound when
/// `body` returns or panics.
#[cfg(test)]
pub fn with_agy_home<R>(home: &std::path::Path, body: impl FnOnce() -> R) -> R {
    AGY_HOME_OVERRIDE.with(|c| *c.borrow_mut() = Some(home.to_path_buf()));
    let _guard =
        std::mem::DropGuard::new((), |()| AGY_HOME_OVERRIDE.with(|c| *c.borrow_mut() = None));
    body()
}

/// Where the saved sessions are. A worker reading them is handed this, since a
/// test's state root is its own thread's.
pub fn sessions_dir() -> Option<PathBuf> {
    crate::state::state_root().map(|r| r.join("sessions"))
}

/// Save `manifest` in its file, on disk before it returns, so neither a
/// `SIGKILL` mid-write nor a power cut after it leaves an empty or short
/// `<id>.json` (#2101): the crash-sufficiency the debounced autosave relies
/// on, which saves on a worker so spyc's loop waits for no sync.
#[track_caller]
pub fn save_session(manifest: &Manifest) -> std::io::Result<()> {
    let Some(dir) = sessions_dir() else {
        return Ok(());
    };
    save_waited_for(&dir, manifest)
}

/// [`save_session`] in `dir`, a [`sessions_dir`] a worker was handed.
#[track_caller]
pub fn save_session_in(dir: &std::path::Path, manifest: &Manifest) -> std::io::Result<()> {
    save_in(dir, manifest, crate::state::private::write_synced)?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Session);
    Ok(())
}

/// [`save_session`], and an error with nowhere to save it: a moved project's
/// tabs are found by this file once spyc lets their jars go (finding 6).
#[track_caller]
pub fn save_session_durably(manifest: &Manifest) -> std::io::Result<()> {
    let dir = sessions_dir()
        .ok_or_else(|| std::io::Error::other("no state directory to save the session in"))?;
    save_waited_for(&dir, manifest)
}

/// [`save_session_in`], for a caller that goes on only once it is on disk.
#[track_caller]
fn save_waited_for(dir: &std::path::Path, manifest: &Manifest) -> std::io::Result<()> {
    save_aside(dir, manifest)?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Session);
    Ok(())
}

/// [`save_in`], synced; asked by spyc's first thread, on another, which it
/// waits for.
//
// SPYC-TRAP(first-thread-syncs-no-save): a spyc killed with its first thread
// in a sync reads as running until the disk is done, and `spyc -r` then
// starts its agents again.
fn save_aside(dir: &std::path::Path, manifest: &Manifest) -> std::io::Result<()> {
    let save = || {
        crate::pause::at_once_made("session.writing");
        save_in(dir, manifest, crate::state::private::write_synced)
    };
    if !crate::terminal::on_the_first_thread() {
        return save();
    }
    std::thread::scope(|s| {
        let saving = std::thread::Builder::new()
            .name("spyc-save".into())
            .spawn_scoped(s, save);
        match saving {
            Ok(saving) => saving
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("the save stopped unexpectedly"))),
            // No thread to be had: saved here, rather than not at all.
            Err(_) => save(),
        }
    })
}

fn save_in(
    dir: &std::path::Path,
    manifest: &Manifest,
    write: fn(&std::path::Path, &[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    crate::state::private::make_dir(dir)?;
    let path = dir.join(session_file_name(manifest.id));
    let json = serde_json::to_string_pretty(manifest).map_err(std::io::Error::other)?;
    write(&path, json.as_bytes())?;
    prune_old(dir, &path);
    Ok(())
}

/// Take the tasks whose jars are `gone` out of the session saved under
/// `id`, the rest of it as saved: a quit saves before it ends them.
pub fn forget_tasks(id: u64, gone: &[PathBuf]) -> std::io::Result<()> {
    let Some(path) = sessions_dir().map(|d| d.join(session_file_name(id))) else {
        return Ok(());
    };
    let text = match crate::state::private::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        text => text?,
    };
    let saved = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    let Some(mut manifest) = parse_manifest(saved) else {
        return Err(std::io::Error::other("not a session this spyc reads"));
    };
    let listed = manifest.tasks.len();
    manifest.tasks.retain(|t| !gone.contains(&t.jar_socket));
    if manifest.tasks.len() == listed {
        return Ok(());
    }
    save_session(&manifest)
}

/// A new session's id, which names its file: 52 bits of the system's random
/// source, so spycs started at one moment each have their own (#2488). Bit 52
/// is always set, which keeps it apart from the ids of builds before, the
/// clock's milliseconds, and it stays a number a double holds exactly, for
/// what reads the file's JSON that way. An id says nothing of when.
pub fn new_id() -> u64 {
    const TOP: u64 = 1 << 52;
    TOP | (uuid::Uuid::new_v4().as_u64_pair().1 & (TOP - 1))
}

fn session_file_name(id: u64) -> String {
    format!("{id}.json")
}

/// Remove the session saved under `id`: one another spyc has taken whole
/// (`:attach project`), now saved in that spyc's own.
#[track_caller]
pub fn remove_session(id: u64) -> std::io::Result<()> {
    let dir = sessions_dir()
        .ok_or_else(|| std::io::Error::other("no state directory to remove the session from"))?;
    crate::state::private::remove(&dir.join(session_file_name(id)))?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::SessionRemoved);
    Ok(())
}

/// The version of the file saved under `id`, when it is one spyc 2.x
/// restores ([`manifest::version_2x_restores`]): a restore that adopts it
/// saves it as this version, which 2.x skips.
pub fn saved_for_2x(id: u64) -> Option<u32> {
    let path = sessions_dir()?.join(session_file_name(id));
    let text = crate::state::private::read_to_string(&path).ok()?;
    manifest::version_2x_restores(&serde_json::from_str(&text).ok()?)
}

/// Whether a restore point is already saved under `id`.
pub fn session_exists(id: u64) -> bool {
    sessions_dir().is_some_and(|dir| {
        crate::state::private::look(&dir.join(session_file_name(id))).is_ok_and(|f| f.is_file())
    })
}

/// Every saved session this build can read, newest first.
pub fn load_manifests() -> Vec<Manifest> {
    sessions_dir().map_or_else(Vec::new, |dir| load_manifests_in(&dir))
}

/// The names the saved sessions go by, the one saved as `except` aside.
pub fn names_saved(except: Option<u64>) -> std::collections::BTreeSet<String> {
    load_manifests()
        .into_iter()
        .filter(|m| Some(m.id) != except && !m.name.is_empty())
        .map(|m| m.name)
        .collect()
}

/// [`load_manifests`] from `dir`, a [`sessions_dir`], each tab a spyc started
/// again since its save named as that start left it ([`started_since`]).
pub fn load_manifests_in(dir: &std::path::Path) -> Vec<Manifest> {
    let Ok(entries) = crate::state::private::list(dir) else {
        return Vec::new();
    };
    // SPYC-TRAP(restart-read-with-marks): each tab as its last start left it.
    // Marks before sessions: a mark goes only once a save says as much.
    let starts = crate::pane::jar::start_mark::left_beside(dir);
    let mut sessions: Vec<Manifest> = entries
        .into_iter()
        .filter(|e| e.path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|e| {
            let text = crate::state::private::read_to_string(&e.path).ok()?;
            parse_manifest(serde_json::from_str(&text).ok()?)
        })
        .collect();
    for session in &mut sessions {
        started_since::follow(session, &starts);
    }
    sessions.sort_by_key(|s| std::cmp::Reverse(s.epoch_secs));
    // No dedup: every saved session is a distinct restore point (its own
    // `<id>.json` with its own agent transcripts / vsplit), so collapsing by
    // cwd + commands would silently drop genuinely-different sessions that
    // happen to share a directory and tab layout. `prune_old` (MAX_SESSIONS)
    // already bounds how many accumulate.
    sessions
}

fn prune_old(dir: &std::path::Path, just_saved: &std::path::Path) {
    // Listed and removed through the folder's handle, walked down from the
    // root spyc's start checked: a link swapped in for the root since prunes
    // nothing of anyone's.
    let Ok(entries) = crate::state::private::list(dir) else {
        return;
    };
    let files: Vec<(PathBuf, std::time::SystemTime)> = entries
        .into_iter()
        .filter(|e| e.path.extension().is_some_and(|ext| ext == "json"))
        .map(|e| {
            let saved = e.modified();
            (e.path, saved)
        })
        .collect();
    for path in prune_sparing(files, just_saved, MAX_SESSIONS, kept_from_the_prune) {
        let _ = crate::state::private::remove(&path);
    }
}

/// [`prune_sparing`], sparing none.
#[cfg(test)]
fn prune_victims(
    files: Vec<(PathBuf, std::time::SystemTime)>,
    keep: &std::path::Path,
    max: usize,
) -> Vec<PathBuf> {
    prune_sparing(files, keep, max, |_| false)
}

/// The session files to delete to get back down to `max`: the least recently
/// written, never `keep`, the file the current save just wrote, and none
/// `spared` says so of: a session whose spyc runs keeps its file however long
/// it has sat idle (H8 of the 3.0 review). The directory holds more than
/// `max` only while more than that many are spared. `spared` is asked only
/// of a file that would go.
///
/// SPYC-TRAP(session-prune-by-last-save): rank by write time, never by name.
fn prune_sparing(
    mut files: Vec<(PathBuf, std::time::SystemTime)>,
    keep: &std::path::Path,
    max: usize,
    spared: impl Fn(&std::path::Path) -> bool,
) -> Vec<PathBuf> {
    let excess = files.len().saturating_sub(max);
    files.retain(|(path, _)| path != keep);
    files.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    files
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| !spared(path))
        .take(excess)
        .collect()
}

/// Claude session info returned by `find_claude_sessions`.
pub struct ClaudeSessionInfo {
    pub session_id: String,
    pub name: Option<String>,
    /// Wall-clock start time in epoch SECONDS (Claude's `startedAt`
    /// field is millis; converted on read so callers don't have to
    /// remember the unit).
    pub started_at_secs: u64,
}

/// Find every Claude Code session record under `home` (Claude's configuration
/// directory, which keeps them in `sessions/`) whose `cwd` matches the given
/// path. Returned sorted by `startedAt` descending (most recent first). Useful
/// when multiple Claude panes share a cwd and need to be matched 1:1 against
/// their session records by spawn time — otherwise they all collapse onto the
/// most-recent record.
pub fn find_claude_sessions(
    home: &std::path::Path,
    cwd: &std::path::Path,
) -> Vec<ClaudeSessionInfo> {
    let Ok(entries) = std::fs::read_dir(home.join("sessions")) else {
        return Vec::new();
    };

    let cwd_str = cwd.to_string_lossy();
    let mut found: Vec<(u64, String, Option<String>)> = Vec::new();

    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let session_cwd = val["cwd"].as_str().unwrap_or("");
        let session_id = val["sessionId"].as_str().unwrap_or("");
        let started_at = val["startedAt"].as_u64().unwrap_or(0);
        let name = val["name"].as_str().map(String::from);

        if session_id.is_empty() || session_cwd.is_empty() {
            continue;
        }
        // Match cwd (handle /private/tmp vs /tmp macOS symlink).
        let matches =
            [session_cwd, session_cwd.trim_prefix("/private")].contains(&cwd_str.as_ref());

        if matches {
            found.push((started_at, session_id.to_string(), name));
        }
    }

    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found
        .into_iter()
        .map(|(started_at_ms, id, name)| {
            // Session name may live in the conversation JSONL as a
            // `custom-title` entry rather than in the session file.
            let name = name.or_else(|| find_claude_session_name(home, &id));
            ClaudeSessionInfo {
                session_id: id,
                name,
                started_at_secs: started_at_ms / 1000,
            }
        })
        .collect()
}

/// What a "session candidate" looks like to the picker — just enough
/// for the closest-match-with-claim-skip logic. Implemented for
/// `ClaudeSessionInfo` and `AgySessionInfo`.
pub trait SessionCandidate {
    fn session_id(&self) -> &str;
    fn started_at_secs(&self) -> u64;
}

impl SessionCandidate for ClaudeSessionInfo {
    fn session_id(&self) -> &str {
        &self.session_id
    }
    fn started_at_secs(&self) -> u64 {
        self.started_at_secs
    }
}

/// Pure helper: out of a list of session candidates (typically from
/// `find_claude_sessions` or `find_agy_sessions`), pick the one
/// whose `started_at_secs` is closest to `pane_spawn_epoch_secs` AND
/// whose `session_id` is not in `claimed`. Returns `None` if every
/// candidate is already claimed or the list is empty. Stable: ties
/// broken by input order.
///
/// Extracted so the multi-pane disambiguation has a unit test that
/// doesn't depend on filesystem state under a Claude home or
/// `~/.gemini/`.
pub fn pick_closest_unclaimed_session<T: SessionCandidate>(
    candidates: Vec<T>,
    pane_spawn_epoch_secs: u64,
    claimed: &std::collections::HashSet<String>,
) -> Option<T> {
    candidates
        .into_iter()
        .filter(|c| !claimed.contains(c.session_id()))
        .min_by_key(|c| c.started_at_secs().abs_diff(pane_spawn_epoch_secs))
}

/// Slug for a cwd as Claude stores its conversations:
/// `/Users/x/src/spyc` → `-Users-x-src-spyc`.
///
/// Claude rewrites *any* non-alphanumeric/hyphen character to `-`,
/// not just `/`. So `my_platform` becomes `my-platform`
/// in the on-disk path. We mirror that exactly — anything else
/// produces a slug that doesn't match Claude's directory and the
/// resume resolver returns None, leaving a session unresumable.
pub fn project_slug(cwd: &std::path::Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// True if a JSONL exists for `session_id` under `home`'s project slug for
/// `cwd`. This is the file `claude --resume <id>` actually reads.
///
/// Checks both `cwd` and its canonical (symlink-resolved) form, since
/// macOS's `/var` → `/private/var` symlink means `getcwd()` inside Claude
/// may produce a different slug than what spyc passes in.
pub fn claude_jsonl_exists(
    home: &std::path::Path,
    cwd: &std::path::Path,
    session_id: &str,
) -> bool {
    let projects = home.join("projects");
    let file = format!("{session_id}.jsonl");
    if projects.join(project_slug(cwd)).join(&file).exists() {
        return true;
    }
    if let Ok(canon) = std::fs::canonicalize(cwd)
        && canon != cwd
        && projects.join(project_slug(&canon)).join(&file).exists()
    {
        return true;
    }
    false
}

/// Resolve the on-disk conversation JSONL path for `session_id` under
/// `home`'s project slug for `cwd` (the file `claude --resume <id>` reads,
/// and what the transcript scrollback view renders). Checks both `cwd`
/// and its canonical form for the macOS symlink-slug mismatch. Returns
/// the first existing path, or `None`.
pub fn claude_jsonl_path(
    home: &std::path::Path,
    cwd: &std::path::Path,
    session_id: &str,
) -> Option<PathBuf> {
    let projects = home.join("projects");
    let file = format!("{session_id}.jsonl");
    let direct = projects.join(project_slug(cwd)).join(&file);
    if direct.exists() {
        return Some(direct);
    }
    if let Ok(canon) = std::fs::canonicalize(cwd) {
        let via_canon = projects.join(project_slug(&canon)).join(&file);
        if via_canon.exists() {
            return Some(via_canon);
        }
    }
    None
}

/// The session ID (filename stem) of the most-recently-modified JSONL under
/// `<home>/projects/<slug>/`, the conversation the no-arg `claude --resume`
/// picker would surface first for this cwd, if it was last written at or after
/// `since` (epoch secs).
pub fn most_recent_jsonl_for_cwd_since(
    home: &std::path::Path,
    cwd: &std::path::Path,
    since: u64,
) -> Option<String> {
    let since = std::time::UNIX_EPOCH + std::time::Duration::from_secs(since);
    newest_jsonl_for_cwd(home, cwd)
        .filter(|(written, _)| *written >= since)
        .map(|(_, id)| id)
}

fn newest_jsonl_for_cwd(
    home: &std::path::Path,
    cwd: &std::path::Path,
) -> Option<(std::time::SystemTime, String)> {
    let dir = home.join("projects").join(project_slug(cwd));
    let entries = std::fs::read_dir(&dir).ok()?;
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(mtime) = meta.modified() else { continue };
        if best.as_ref().is_none_or(|(ts, _)| mtime > *ts) {
            best = Some((mtime, stem.to_string()));
        }
    }
    best
}

#[derive(Debug, Clone)]
pub struct AgySessionInfo {
    pub session_id: String,
    pub started_at_secs: u64,
}

impl SessionCandidate for AgySessionInfo {
    fn session_id(&self) -> &str {
        &self.session_id
    }
    fn started_at_secs(&self) -> u64 {
        self.started_at_secs
    }
}

/// Where agy stores one conversation's transcript:
/// `<home>/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl`.
/// Shared with `state::agy_transcript`'s `^a v` resolver — same file, same ground
/// truth for "this conversation exists".
pub fn agy_transcript_path(home: &std::path::Path, conversation_id: &str) -> PathBuf {
    home.join(".gemini/antigravity-cli/brain")
        .join(conversation_id)
        .join(".system_generated/logs/transcript.jsonl")
}

/// True if `session_id` names a real agy conversation — its own transcript file
/// exists. `cwd` is unused: unlike claude's per-project transcript dir, agy's
/// `brain/<id>/` is keyed purely by conversation id.
///
/// Deliberately NOT history.jsonl-based (`find_agy_sessions`), despite the name
/// mirroring `claude_jsonl_exists`. `history.jsonl` is agy's typed-PROMPT log,
/// not a conversation index: it only tags a line with `conversationId` when that
/// message was sent inside an ALREADY-`--conversation`/`--continue`-resumed
/// process. A brand-new conversation's id NEVER appears there, no matter how
/// real or active it is — so validating a live-reported id against it made a
/// perfectly good pin look nonexistent, silently fell back to spawn-proximity
/// guessing, and resumed a stale conversation from weeks earlier instead of the
/// one the user was actually just in.
pub fn agy_jsonl_exists(_cwd: &std::path::Path, session_id: &str) -> bool {
    agy_home().is_some_and(|home| agy_conversation_exists_under_home(&home, session_id))
}

/// [`agy_jsonl_exists`] with `home` passed in, so it's testable without
/// mutating the process environment.
fn agy_conversation_exists_under_home(home: &std::path::Path, session_id: &str) -> bool {
    agy_transcript_path(home, session_id).exists()
}

/// The main checkout's root for `cwd` — the parent of the *common* git dir, so a
/// linked worktree resolves to the repo it was created from.
///
/// `discover` rather than `open`: a pane's cwd is often a subdirectory, and
/// `gix::open` only accepts a worktree root or a `.git` dir (it does no upward
/// search), so `open` would silently return `None` for exactly the nested case
/// this exists to handle.
fn main_repo_root(cwd: &std::path::Path) -> Option<PathBuf> {
    let repo = gix::discover(cwd).ok()?;
    let common = repo.common_dir();
    let canon = std::fs::canonicalize(common).unwrap_or_else(|_| common.to_path_buf());
    canon.parent().map(std::path::Path::to_path_buf)
}

/// True if agy's recorded `workspace` names `target`, tolerating macOS's
/// `/private` symlink mirror (agy may record either form).
fn agy_workspace_matches(workspace: &str, target: &str) -> bool {
    workspace == target || workspace.trim_prefix("/private") == target
}

/// Find every Agy session for a given cwd by parsing `history.jsonl`.
/// Agy writes all history to `~/.gemini/antigravity-cli/history.jsonl`.
///
/// **Known gap:** `history.jsonl` only tags a line with `conversationId` for a
/// message sent inside an already-resumed (`--conversation`/`--continue`)
/// process — a conversation that's never been explicitly resumed by id is
/// invisible here, no matter how active it is. This is fine for what this
/// function is actually for (a best-effort proximity GUESS when there's no live
/// pin), but it means this is NOT a reliable existence check — see
/// `agy_jsonl_exists`, which deliberately does NOT go through this.
///
/// Returned sorted by `started_at_secs` descending.
pub fn find_agy_sessions(cwd: &std::path::Path) -> Vec<AgySessionInfo> {
    let Some(home) = agy_home() else {
        return Vec::new();
    };
    let history_path = home.join(".gemini/antigravity-cli/history.jsonl");
    let Ok(text) = std::fs::read_to_string(&history_path) else {
        return Vec::new();
    };

    let cwd_str = cwd.to_string_lossy();
    // Resolved ONCE, not per line: it's a repo discovery plus a `canonicalize`,
    // and it doesn't vary with the line being examined. Agy records the
    // workspace it was launched in, which for a pane in a linked worktree may be
    // the main checkout, so both spellings count as this pane's.
    let main_repo = main_repo_root(cwd).map(|p| p.to_string_lossy().into_owned());
    let mut sessions: std::collections::HashMap<String, u64> = std::collections::HashMap::new();

    for line in text.lines() {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(workspace) = val.get("workspace").and_then(|v| v.as_str()) else {
            continue;
        };
        let matches = agy_workspace_matches(workspace, &cwd_str)
            || main_repo
                .as_deref()
                .is_some_and(|main| agy_workspace_matches(workspace, main));
        if !matches {
            continue;
        }
        let Some(conversation_id) = val.get("conversationId").and_then(|v| v.as_str()) else {
            continue;
        };
        let timestamp = val
            .get("timestamp")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let secs = timestamp / 1000;

        // Keep the EARLIEST stamp per conversation: history holds one line per
        // turn, and the picker matches a session against the pane's spawn time,
        // which lines up with when the conversation started — not its last turn.
        let entry = sessions.entry(conversation_id.to_string()).or_insert(secs);
        *entry = (*entry).min(secs);
    }

    let mut found: Vec<AgySessionInfo> = sessions
        .into_iter()
        .map(|(session_id, started_at_secs)| AgySessionInfo {
            session_id,
            started_at_secs,
        })
        .collect();

    found.sort_by_key(|f| std::cmp::Reverse(f.started_at_secs));
    found
}

/// Parse an ISO-8601 / RFC 3339 timestamp
/// to epoch seconds via `jiff`. Accepts both forms emitted in the
/// wild — `2026-05-08T12:27:31.927Z` and `2026-05-08T12:27:31Z` —
/// plus naive `2026-05-08T12:27:31` (no zone) by tagging UTC.
pub fn parse_iso8601_to_epoch_secs(s: &str) -> Option<u64> {
    // Try strict RFC 3339 first (handles fractional seconds + Z / offsets).
    if let Ok(ts) = s.parse::<jiff::Timestamp>() {
        let secs = ts.as_second();
        if secs < 0 {
            return None;
        }
        return Some(secs as u64);
    }
    // Fallback: zoneless `YYYY-MM-DDTHH:MM:SS` — assume UTC.
    // Defensive against upstream drift.
    let civil: jiff::civil::DateTime = s.parse().ok()?;
    let zoned = civil.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?;
    let secs = zoned.timestamp().as_second();
    if secs < 0 {
        return None;
    }
    Some(secs as u64)
}

/// Look up a Claude session's custom title from its conversation JSONL.
/// Searches `<home>/projects/*/\<sessionId\>.jsonl` for `custom-title` entries.
/// (`pub`, not `pub(crate)`: the enclosing `sessions` module is private, so
/// clippy's `redundant_pub_crate` rejects `pub(crate)` here.)
pub fn find_claude_session_name(home: &std::path::Path, session_id: &str) -> Option<String> {
    let projects_dir = home.join("projects");
    let entries = std::fs::read_dir(&projects_dir).ok()?;

    for project in entries.filter_map(Result::ok) {
        let jsonl_path = project.path().join(format!("{session_id}.jsonl"));
        if !jsonl_path.exists() {
            continue;
        }
        if let Some(title) = title_from_jsonl_tail(&jsonl_path) {
            return Some(title);
        }
    }
    None
}

/// Read the tail of a Claude conversation JSONL and return its most recent
/// non-empty `custom-title`. Tail-reads the last 64 KB (bounded memory on the
/// 100+ MB files that pile up on the session-restore path) and decodes lossily
/// so a mid-codepoint seek boundary can't drop the whole file.
fn title_from_jsonl_tail(path: &std::path::Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 64 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > TAIL {
        let _ = file.seek(SeekFrom::Start(len - TAIL));
    }
    // Read bytes + decode lossily, NOT `read_to_string`: a mid-file seek can
    // land in the middle of a multi-byte UTF-8 codepoint, which makes the
    // strict decode in `read_to_string` fail and silently drop the whole file
    // (so a title would be missed at random byte alignments).
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let buf = String::from_utf8_lossy(&bytes);
    // When we seeked mid-file the first bytes may be a partial line — skip it.
    let scan = if len > TAIL {
        buf.find('\n').map_or(buf.as_ref(), |i| &buf[i + 1..])
    } else {
        buf.as_ref()
    };
    // Scan lines in reverse — last custom-title wins.
    for line in scan.lines().rev() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
            && val["type"].as_str() == Some("custom-title")
            && let Some(title) = val["customTitle"].as_str()
            && !title.is_empty()
        {
            return Some(title.to_string());
        }
    }
    None
}

// Short-id resolution for the status bar's agent segment now lives in
// each `AgentProfile::resolve_short_id` (see `crate::agent`), driven by
// the shared `closest_short_id` helper. `short_id` below is the shared
// formatter both the profiles and tests use.

/// Keeps the tail, not the head, matching the agent HUD's session cell
/// (`display_truncate_tail`) so the status bar and the HUD read the same
/// session as the same fragment. A codex-style id's leading digits are
/// timestamp-ordered, so two tabs spawned close together can share a head;
/// the tail is where they actually differ.
pub fn short_id(uuid: &str) -> String {
    let chars: Vec<char> = uuid.chars().collect();
    chars[chars.len().saturating_sub(8)..].iter().collect()
}

/// Human-readable relative time: "just now", "5 minutes ago", "2 days ago".
pub fn format_relative_time(epoch_secs: u64) -> String {
    let diff = crate::sysinfo::epoch_secs().saturating_sub(epoch_secs);
    if diff < 10 {
        "just now".to_string()
    } else if diff < 60 {
        format!("{diff} seconds ago")
    } else if diff < 3600 {
        let m = diff / 60;
        format!("{m} minute{} ago", if m == 1 { "" } else { "s" })
    } else if diff < 86400 {
        let h = diff / 3600;
        format!("{h} hour{} ago", if h == 1 { "" } else { "s" })
    } else if diff < 604_800 {
        let d = diff / 86400;
        format!("{d} day{} ago", if d == 1 { "" } else { "s" })
    } else {
        let d = diff / 86400;
        format!("{d} days ago")
    }
}

#[cfg(test)]
pub mod cross_version_tests;
#[cfg(test)]
#[path = "elsewhere_tests.rs"]
pub mod elsewhere;
#[cfg(test)]
mod fixture_3_0_tests;
#[cfg(test)]
mod frozen_v3;
#[cfg(test)]
mod saved_path_tests;
#[cfg(test)]
mod tests;
