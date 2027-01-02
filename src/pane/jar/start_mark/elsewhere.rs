//! Whether the program of a tab `^a R` is about to start runs already, in the jar
//! of another spyc: two sessions on disk may name one tab, and each be open in a
//! spyc of its own.
//!
//! SPYC-TRAP(restart-looks-elsewhere): what the restarting spyc knows of its tab
//! says only what it ran itself. The marks, the sessions and the jars say what the
//! others did, and a start goes ahead only where none of them may run the tab.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::described::Described;
use super::super::place::{Place, SocketState, socket_state, this_users_socket, tokens_of};
use super::super::take::{Holder, holder_in, owned_elsewhere_now};
use super::super::{process_of, program_runs, runs};
use super::{JarProcess, Starter, also, marks_in, path_of_tab, read, table};
use crate::pane::earlier::Forget;
use crate::proc_group::table::Whereabouts;
use crate::state::sessions::{
    Manifest, SavedProgramState, SavedTab, load_manifests_in, unparsed_naming,
};

/// Why `^a R` started nothing: the tab's program runs, or may run, by another
/// spyc's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunElsewhere {
    /// The program that runs; `None` where one may, and nothing names it.
    pub program: Option<JarProcess>,
    /// Whether a spyc has it now, as far as can be told.
    pub has_a_spyc: bool,
    /// What couldn't be asked, where only that could tell.
    pub untold: Option<Untold>,
}

/// What may say that the tab runs, and can't be asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Untold {
    /// A jar there is, by its pid when known: its wait ran out, which says
    /// nothing of what it runs.
    Jar(Option<u32>),
    /// The file of a session or a mark, which names the tab and doesn't read.
    Record(PathBuf),
}

impl std::fmt::Display for RunElsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("can't restart: ")?;
        match (&self.untold, self.program) {
            (Some(Untold::Jar(pid)), _) => {
                let pid = pid.map_or_else(String::new, |pid| format!(" (pid {pid})"));
                write!(
                    f,
                    "this tab's jar{pid} doesn't answer, so its program may still run. ^a R tries \
                     again"
                )
            }
            (Some(Untold::Record(path)), _) => write!(
                f,
                "spyc can't read {}, which may say that this tab runs elsewhere. Move it away, \
                 then ^a R starts the tab",
                path.display()
            ),
            (None, Some(program)) if self.has_a_spyc => write!(
                f,
                "another spyc runs this tab's program (pid {}). End it there, then ^a R starts it \
                 here",
                program.pid
            ),
            (None, Some(program)) => write!(
                f,
                "this tab's program still runs (pid {}), with no spyc. End it, then ^a R starts it \
                 again",
                program.pid
            ),
            (None, None) if self.has_a_spyc => f.write_str(
                "another spyc may run this tab's program. Close the tab there, then ^a R starts it \
                 here",
            ),
            (None, None) => f.write_str(
                "a spyc that has gone had started this tab's program, which may still run. ^a R \
                 tries again, ^a x closes the tab",
            ),
        }
    }
}

impl std::error::Error for RunElsewhere {}

impl RunElsewhere {
    const fn untold(what: Untold) -> Self {
        Self {
            program: None,
            has_a_spyc: false,
            untold: Some(what),
        }
    }
}

/// What another spyc's mark or session says runs.
struct Found {
    program: Option<JarProcess>,
    socket: Option<PathBuf>,
    its_spyc_runs: bool,
}

/// What the marks and the sessions say of a tab.
#[derive(Default)]
struct Said {
    found: Vec<Found>,
    /// The jars whose program has ended: one that lingers holds none.
    over: Vec<JarProcess>,
}

impl Said {
    /// A mark for the tab.
    fn by_mark(&mut self, mark: &Starter) {
        let start = &mark.start;
        // Only this process table can say that a program has ended.
        let here = table::judge(&mark.table, &table::here()) != Whereabouts::Elsewhere;
        let program = start.program.filter(|_| here);
        let socket = start.socket.clone();
        // The program itself: what it left running here isn't another spyc's.
        if program.is_some_and(|program| !program_runs(program)) {
            self.over.extend(start.jar);
            return;
        }
        // This spyc knows its own.
        if mark.is_this() {
            return;
        }
        // A start that waits for its jar and a restart that began nothing read
        // alike, and the second runs nothing.
        let nothing = !start.began()
            || start.ran_nothing()
            || (start.told && mark.may_go())
            || (here && left_nothing(mark));
        if program.is_some() || !nothing {
            self.found.push(Found {
                program,
                socket,
                its_spyc_runs: !here || mark.names_another_running().is_some(),
            });
        }
    }

    /// The tab as `session` names it.
    fn by_session(&mut self, session: &Manifest, tab: &SavedTab) {
        use SavedProgramState as State;
        let here = !session.saved_elsewhere();
        let program = tab.jar_program.filter(|_| here);
        let socket = tab.jar_socket.clone();
        let over = matches!(tab.program_state, State::Ended | State::Fresh);
        if over || program.is_some_and(|program| !program_runs(program)) {
            self.over.extend(tab.jar_process.filter(|_| here));
            return;
        }
        if is_this_spycs(session) {
            return;
        }
        // One it couldn't open is as the spyc before it left it.
        let its_spyc_runs = session.running() && !tab.unopened;
        let held = |s: &PathBuf| spyc_jar::lock::state(s) == spyc_jar::lock::LockState::Held;
        if program.is_some() || its_spyc_runs || socket.as_ref().is_some_and(held) {
            self.found.push(Found {
                program,
                socket,
                its_spyc_runs,
            });
        }
    }
}

/// Whether `session` is this spyc's own: its pid alone may be one that an earlier
/// process had, or another machine's has.
fn is_this_spycs(session: &Manifest) -> bool {
    use crate::proc_group::{Exact, own_exact};
    let saved = Exact::from(session.process_exact);
    let told = saved != Exact::NONE && own_exact() != Exact::NONE;
    session.pid == Some(std::process::id())
        && !session.saved_elsewhere()
        && (!told || saved == own_exact())
}

/// What the jar at `socket` says of itself within `wait`, where nothing else tells
/// of one: why the tab can't start, if it runs a program there or may. `over` are
/// the jars whose program has ended.
fn refused_by_its_jar(socket: &Path, over: &[JarProcess], wait: Duration) -> Option<RunElsewhere> {
    use spyc_jar::lock;
    if socket_state(socket) != SocketState::Live {
        return None;
    }
    let jar = match lock::holder(socket) {
        lock::Holder::Held(pid) => Some(pid),
        lock::Holder::Missing | lock::Holder::Free | lock::Holder::Unreadable => None,
    };
    if over.iter().any(|o| Some(o.pid) == jar && runs(*o)) {
        return None;
    }
    let Ok(said) = Described::within(socket, wait) else {
        // SPYC-TRAP(jar-gone-on-evidence): its lock says whether it has gone, never
        // the wait.
        return (socket_state(socket) == SocketState::Live)
            .then(|| RunElsewhere::untold(Untold::Jar(jar)));
    };
    if said.field("exit").is_some() {
        return None;
    }
    let program = said.pid("program_pid").filter(|pid| *pid != 0);
    let program = program.filter(|_| said.is_here()).and_then(process_of);
    let has_a_spyc = match holder_in(&said) {
        Holder::This => return None,
        Holder::Other(_) | Holder::NoWord(_) | Holder::Predecessor(_) => true,
        Holder::Gone(_) | Holder::Unnamed | Holder::Nobody | Holder::Met(_) => false,
    };
    // One no spyc asked yet runs nothing, and ends with nothing run.
    (has_a_spyc || program.is_some()).then_some(RunElsewhere {
        program,
        has_a_spyc,
        untold: None,
    })
}

/// A record of the tab `ids` name that is there and doesn't read: a mark, among
/// `unread` of those in `tokens`, or a session's file beside them.
fn record_untold(tokens: &Path, ids: &[String], unread: &[PathBuf]) -> Option<PathBuf> {
    let mut own = ids.iter().map(|id| path_of_tab(tokens, id));
    own.find(|path| unread.contains(path) && path.symlink_metadata().is_ok())
        .or_else(|| unparsed_naming(&tokens.with_file_name("sessions"), ids))
}

/// Whether the spyc that made `mark` has gone, and the jar it started has too, of
/// itself: a jar killed with its program running leaves its socket. Nothing else
/// would ever end a refusal for a start that names no program.
fn left_nothing(mark: &Starter) -> bool {
    let socket = mark.start.socket.as_deref();
    let bound = |s: &Path| socket_state(s) != SocketState::Missing;
    mark.names_another_running().is_none()
        && !mark.shows_life()
        && (mark.of_an_earlier_boot() || !socket.is_some_and(bound))
}

/// `ids`, and every other id the marks say the same tab had or has.
fn every_id(mut ids: Vec<String>, marks: &[Starter]) -> Vec<String> {
    ids.retain(|id| !id.is_empty());
    loop {
        let (known, mut more) = (ids.len(), Vec::new());
        for mark in marks.iter().filter(|mark| names(mark, &ids)) {
            more.extend(mark.start.replaces.iter().chain([&mark.start.tab]).cloned());
        }
        also(&mut ids, more.into_iter().filter(|id| !id.is_empty()));
        if ids.len() == known {
            return ids;
        }
    }
}

/// Whether `mark` is of a tab that has, or had, one of `ids`.
fn names(mark: &Starter, ids: &[String]) -> bool {
    ids.contains(&mark.start.tab) || mark.start.replaces.iter().any(|id| ids.contains(id))
}

/// Whether the tab `forget` is of, by any id it had, is run by no other spyc's
/// start, as the marks in `place` (this user's when `None`), the sessions beside
/// them and the jars say; each jar nothing else tells of is asked what it runs
/// within `wait`, and one that is there and doesn't answer may run it. Where the
/// start goes ahead, `forget` has every such id. Reads the disk and asks jars:
/// never on the loop.
pub fn run_by_no_other(
    place: Option<&Place>,
    forget: &Forget,
    wait: Duration,
) -> Result<(), RunElsewhere> {
    let Some(tokens) = tokens_of(place) else {
        return Ok(());
    };
    let owner = |socket: &Path| owned_elsewhere_now(socket, wait);
    let mut said = Said::default();
    // Marks before sessions: a mark goes only once a save says as much.
    let (mut marks, mut unread) = (Vec::new(), Vec::new());
    for path in marks_in(&tokens) {
        match read(&path) {
            Some(mark) => marks.push(mark),
            None => unread.push(path),
        }
    }
    // A save made since may have cleared those before, never the last.
    let mut ids = forget.replaced();
    also(&mut ids, forget.restarted().map(str::to_owned));
    let ids = every_id(ids, &marks);
    for mark in marks.iter().filter(|m| names(m, &ids)) {
        said.by_mark(mark);
    }
    for session in &load_manifests_in(&tokens.with_file_name("sessions")) {
        let closed = session.closed_projects.iter().map(|c| &c.project);
        let tabs = (session.projects.iter().chain(closed)).flat_map(|p| &p.tabs);
        for tab in tabs.filter(|t| t.copy_of.is_none() && ids.contains(&t.pane_id)) {
            said.by_session(session, tab);
        }
    }
    let named = said.found.iter().find(|found| found.program.is_some());
    if let Some(found) = named.or_else(|| said.found.first()) {
        return Err(RunElsewhere {
            program: found.program,
            has_a_spyc: found.its_spyc_runs || found.socket.as_deref().and_then(owner).is_some(),
            untold: None,
        });
    }
    let mut sockets = ids.iter().map(|id| match place {
        Some(place) => place.socket(id),
        None => this_users_socket(id),
    });
    if let Some(refused) = sockets.find_map(|s| refused_by_its_jar(&s, &said.over, wait)) {
        return Err(refused);
    }
    if let Some(record) = record_untold(&tokens, &ids, &unread) {
        return Err(RunElsewhere::untold(Untold::Record(record)));
    }
    // SPYC-TRAP(restarts-mark-outlives-its-save): this start's mark ties them all to
    // the tab, or a save would drop it while another spyc's session names the tab by
    // an id that spyc gave it.
    forget.replacing(ids);
    Ok(())
}
