//! What a start says when the program its tab had may still run: beside what
//! that program left (#1582), or with nothing to look for (#1792), and the
//! stand-in that keeps what the tab knew of the program, so the next start
//! looks again; and the stand-in of a start that failed, labelled by what its
//! jar says now.

use std::path::Path;

use crate::pane::earlier::{Earlier, Forget};
use crate::pane::jar;

use super::super::Pane;
use super::Record;

/// What spyc can say of the jar a refused start's tab ran its program in
/// (#2061): that it ended only where a fact shows it (`jar::shown_ended`).
#[derive(Debug, Clone, Copy)]
pub(super) enum LastJar<'a> {
    /// The tab names none: it never had one, or kept no record of it.
    Unnamed,
    /// A fact shows it ended; the process that runs no more, when that is it.
    Ended(&'a Path, Option<jar::JarProcess>),
    /// Nothing shows it ended: its record names no process, and its socket
    /// and lock file are gone, as a logout's cleanup leaves a jar that runs
    /// on. Where it was, when the tab keeps that.
    Unreached(Option<&'a Path>),
}

impl<'a> LastJar<'a> {
    /// The jar at `socket`, its record naming `process`, as it is now.
    pub(super) fn at(socket: Option<&'a Path>, process: Option<jar::JarProcess>) -> Self {
        match socket {
            None => Self::Unnamed,
            Some(s) if jar::shown_ended(s, process) => Self::Ended(s, process),
            Some(s) => Self::Unreached(Some(s)),
        }
    }

    /// Where it was, when known.
    const fn path(self) -> Option<&'a Path> {
        match self {
            Self::Unnamed => None,
            Self::Ended(s, _) => Some(s),
            Self::Unreached(s) => s,
        }
    }

    /// The process that ran it and runs no more, when known.
    const fn ended(self) -> Option<jar::JarProcess> {
        match self {
            Self::Ended(_, process) => process,
            Self::Unnamed | Self::Unreached(_) => None,
        }
    }

    /// What a refusal calls what still runs of the tab's program.
    const fn survivors(self) -> &'static str {
        match self {
            Self::Unnamed => "what this tab's program left",
            Self::Ended(..) => "what outlived this tab's lost jar",
            Self::Unreached(_) => "what still runs of this tab's program",
        }
    }
}

/// The label of a tab whose start was refused, its record naming the jar at
/// `socket`, as `process`: `[detached]` while that jar may hold the
/// program, `[jar unreachable]` when it can't be found and nothing shows it
/// ended (#2061), else `[jar lost]`.
fn refused_label(socket: Option<&Path>, process: Option<jar::JarProcess>) -> jar::Lost {
    match LastJar::at(socket, process) {
        LastJar::Unnamed | LastJar::Ended(..) => jar::Lost::Gone,
        LastJar::Unreached(_) if jar::held(socket, process).is_some() => jar::Lost::Held,
        LastJar::Unreached(_) => jar::Lost::Unreached,
    }
}

/// What a restart says of a tab that names neither its program nor a jar,
/// the program's end unseen, and once a kill went to it (#2080).
const UNSEEN: &str = "restart: nothing was started; this tab's program's end wasn't seen, so this \
                      tab can't be restarted. ^a x closes the tab, and ^a c opens a new one";
const UNSEEN_TOLD: &str = "restart: nothing was started; this tab's program was told to end, and \
                           its end wasn't seen, so this tab can't be restarted. ^a x closes the \
                           tab, and ^a c opens a new one";

/// What a restart says when its tab's jar can't be found or reached and
/// nothing shows it ended (#2061), and once a kill went to the program,
/// which it then never says may still run.
const UNSEEN_UNREACHED: &str = "restart: nothing was started; this tab's jar can't be found or \
                                reached, nothing shows whether it ended, and its program's end \
                                wasn't seen, so this tab can't be restarted. ^a x closes the tab, \
                                and ^a c opens a new one";
const UNSEEN_TOLD_UNREACHED: &str = "restart: nothing was started; this tab's program was told to \
                                     end in its jar, which can't be found or reached, and its end \
                                     wasn't seen, so this tab can't be restarted. ^a x closes the \
                                     tab, and ^a c opens a new one";

/// What a restart says when a kill went to its tab's program and the jar has
/// gone, the program's end unseen, with no program known to look for (#1792).
const UNSEEN_GONE: &str = "restart: nothing was started; this tab's program was told to end in \
                           its jar, which has gone, and its end wasn't seen, so this tab can't be \
                           restarted. ^a x closes the tab, and ^a c opens a new one";

/// What a restart says when its tab's jar has gone before any kill went,
/// the program's end unseen, with no program known to look for (#1792).
const UNSEEN_LOST: &str = "restart: nothing was started; this tab's jar has gone and its \
                           program's end wasn't seen, so this tab can't be restarted. ^a x closes \
                           the tab, and ^a c opens a new one";

/// What a restored tab says when its save named no program spyc can look
/// for, written while one ran or while a start was in flight (#1869), and no
/// kill had gone to it.
const UNSEEN_SAVED: &str = "restart: nothing was started; this tab's save names no program spyc \
                            can look for, so this tab can't be restarted. Ending anything of it \
                            you know still runs doesn't make it startable; ^a x closes the tab, \
                            and ^a c opens a new one";

/// Why nothing was started when something runs under the program's group
/// or session ids that can't be tied to it by its start: a later process
/// may have taken its pid, so a `kill` could end another's process (#2048).
const UNTIED: &str = "something runs under this tab's program's process group or session, but \
                      spyc can't tie it to the program by its start (a later process may have \
                      taken the program's pid), so it names no pid";

/// What a restart says beside what can't be tied to the program
/// ([`UNTIED`]).
fn untied() -> String {
    format!(
        "restart: nothing was started; {UNTIED}, and this tab can't be restarted while that \
         runs. ^a x closes the tab"
    )
}

/// What a restart says when its tab was still starting: what that start began,
/// if anything, nothing names yet (#1792).
const UNSEEN_STARTING: &str = "restart: nothing was started; this tab was still starting, and \
                               nothing can name what that start ran. ^a x closes the tab, and ^a \
                               c opens a new one";

/// A restart that started nothing: its jar has gone, or can't be found, the
/// program's end unseen, while what the program left still runs, or nothing
/// can tell; `told` once a kill went to it (#1792), `beside` the program
/// looked for where it, or what it left, was found running (#1910).
#[derive(Debug)]
pub(super) struct UnseenEnd {
    why: String,
    pub(super) told: bool,
    beside: Option<jar::JarProcess>,
    /// The jar's process, when that it runs no more is what showed the jar
    /// ended (#2061).
    ended: Option<jar::JarProcess>,
}

impl std::fmt::Display for UnseenEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for UnseenEnd {}

/// Why a start in the place of a tab whose jar has gone, the program's end
/// unseen, starts nothing: what `program` left still runs (#1582), or, no
/// program known, nothing can tell (#1792). `None` to go ahead. `jar` is the
/// tab's, `None` for one that had none.
pub(super) fn unseen_refusal(
    program: Option<jar::JarProcess>,
    told: bool,
    jar: LastJar,
) -> Option<String> {
    match program {
        Some(program) => survivors(program).map(|left| match left {
            Outlived::Untied => naming(&untied(), jar),
            Outlived::Named(left) => refusal(&left, jar),
        }),
        None => Some(nothing_named(told, jar)),
    }
}

/// Why a start in the place of a program nothing names starts nothing:
/// `told` once a kill went to it, `jar` as far as spyc can say of it.
fn nothing_named(told: bool, jar: LastJar) -> String {
    let why = match (jar, told) {
        (LastJar::Unnamed, false) => UNSEEN,
        (LastJar::Unnamed, true) => UNSEEN_TOLD,
        (LastJar::Ended(..), false) => UNSEEN_LOST,
        (LastJar::Ended(..), true) => UNSEEN_GONE,
        (LastJar::Unreached(_), false) => UNSEEN_UNREACHED,
        (LastJar::Unreached(_), true) => UNSEEN_TOLD_UNREACHED,
    };
    naming(why, jar)
}

/// `why`, naming the jar the start asked for, if any (#1792).
fn naming(why: &str, jar: LastJar) -> String {
    match jar.path() {
        Some(jar) => format!("{why} (its jar: {})", jar.display()),
        None => why.to_string(),
    }
}

/// Whether a start may go ahead in the place of a tab whose jar has gone,
/// the program's end unseen (`told` once a kill went to it): only once
/// nothing `program` left runs, which needs it known ([`unseen_refusal`]).
pub(super) fn left_unseen(
    program: Option<jar::JarProcess>,
    told: bool,
    jar: LastJar,
) -> anyhow::Result<()> {
    unseen_refusal(program, told, jar).map_or(Ok(()), |why| {
        Err(UnseenEnd {
            why,
            told,
            beside: program,
            ended: jar.ended(),
        }
        .into())
    })
}

/// [`left_unseen`], naming what still runs of `unended`, the program an
/// earlier restart never saw end, when no `program` is known to look for.
pub(super) fn left_behind(
    program: Option<jar::JarProcess>,
    unended: Option<jar::JarProcess>,
    told: bool,
    jar: LastJar,
) -> anyhow::Result<()> {
    match (program, unended) {
        (None, Some(unended)) => Err(unended_end(unended, told, jar)),
        _ => left_unseen(program, told, jar),
    }
}

/// A start refused over `unended`, a program its restart never saw end.
fn unended_end(unended: jar::JarProcess, told: bool, jar: LastJar) -> anyhow::Error {
    UnseenEnd {
        why: unended_refusal(unended, told, jar),
        told,
        beside: None,
        ended: jar.ended(),
    }
    .into()
}

/// A start `start_program` refused, said as a restart says one: beside what
/// a program left (#1582), or with nothing to look for (#1792). Any other error
/// as it is. `jar`, the jar the start asked for, is named, unless the program
/// ran in none.
pub(super) fn said(e: anyhow::Error, jar: LastJar) -> anyhow::Error {
    let Some(refused) = crate::pane::earlier::refused(&e) else {
        return e;
    };
    let why = if refused.starting {
        naming(UNSEEN_STARTING, jar)
    } else if refused.saved && !refused.told {
        naming(UNSEEN_SAVED, jar)
    } else if refused.untied {
        naming(&untied(), jar)
    } else if refused.left.is_empty() {
        let jar = if refused.jarred {
            jar
        } else {
            LastJar::Unnamed
        };
        nothing_named(refused.told, jar)
    } else if refused.jarred {
        refusal(&say_survivors(refused.left.clone()), jar)
    } else {
        refusal_without_jar(&say_survivors(refused.left.clone()))
    };
    UnseenEnd {
        why,
        told: refused.told,
        beside: refused.program,
        ended: jar.ended().filter(|_| refused.jarred),
    }
    .into()
}

/// The refusal of a start beside what a program that ran without a jar
/// left: spyc's `kill` on a line of its own, what each pid runs after it,
/// said as [`say_survivors`] says it.
fn refusal_without_jar(left: &Survivors) -> String {
    let Survivors { named, pids } = left;
    format!(
        "restart: nothing was started; what this tab's program left still runs. This ends \
         it:\nkill {pids}\nand then ^a R starts this tab; ^a x closes it and leaves that \
         running. It runs: {named}"
    )
}

/// `pane`, the stand-in of a start that failed with `e`, looking on for the
/// program `e` refused it beside (#1910): it, or what it left, was found
/// running as the start refused, so nothing has started in the tab's place
/// since, and the tab starts once that has gone. The one `unended` names,
/// which its restart was to end first and never saw end, is only named while
/// it runs (#2025): its jar ran on without this spyc, so another may have
/// started its program again there.
fn looking_on(mut pane: Pane, e: &anyhow::Error, unended: Option<jar::JarProcess>) -> Pane {
    if let Some(program) = e.downcast_ref::<UnseenEnd>().and_then(|u| u.beside) {
        pane.host.keep_looking_for(program);
    } else if let Some(program) = unended {
        pane.host.left_unended(program);
    }
    pane
}

/// The stand-in of a tab whose start was refused with `e`, its record naming
/// the jar at `socket`, as `process`, and `earlier` the program it looked
/// for: it keeps that program, and a kill gone to it, so
/// the next start looks again.
pub(super) fn refused_at(
    e: &anyhow::Error,
    (socket, process): (Option<&Path>, Option<jar::JarProcess>),
    earlier: Earlier,
    forget: &Forget,
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let told = earlier.told();
    let known = Known {
        told,
        next: Next::after(forget, Earlier::None),
    };
    let jarred = not_started(e, socket, process, false, known, size);
    let mut pane = Pane::standing_in(jarred, false, size, wake)?;
    pane.host.forget = forget.clone();
    pane.host.set_told_to_end(told);
    Ok(looking_on(pane, e, None))
}

/// The stand-in of a tab whose start in the place of one whose jar at
/// `socket` had gone was refused with `e`: it keeps that jar, a kill gone to
/// the program, and the program `e` refused it beside.
pub(super) fn refused_beside(
    e: &anyhow::Error,
    socket: &Path,
    facts: jar::JarFacts,
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let told = facts.told_to_end;
    let known = Known {
        told,
        next: Next::Starts,
    };
    let jarred = not_started(e, Some(socket), facts.process, false, known, size);
    let mut pane = Pane::standing_in(jarred, false, size, wake)?;
    pane.host.set_told_to_end(told);
    Ok(looking_on(pane, e, facts.unended()))
}

/// What still runs of a program whose jar is gone (#1582).
pub(super) struct Survivors {
    /// Each pid with what it runs, so the user can tell their own work from
    /// an unrelated process.
    pub(super) named: String,
    /// The pids alone, for a `kill` to copy.
    pids: String,
}

/// The most of a survivor's command line said, in columns.
const COMMAND_SAID: usize = 60;

/// The most survivors named; the rest are counted.
const NAMED_AT_MOST: usize = 3;

/// What still runs under a gone jar's program's ids, as a restart says it.
enum Outlived {
    /// Tied to the program by its start, so named, with its `kill`.
    Named(Survivors),
    /// Counted but not tied, so named by no pid (#2048).
    Untied,
}

/// What still runs of the program `program` names, whose jar is gone
/// (#1582); `None` when nothing does (`proc_group::left_of_exactly`).
/// Named only while it is tied to the program by its start
/// (`proc_group::Left::tied`, #2048).
fn survivors(program: jar::JarProcess) -> Option<Outlived> {
    let left = crate::proc_group::left_of_exactly(program.pid, program.started, program.exact);
    if left.is_empty() {
        return None;
    }
    Some(if left.tied {
        Outlived::Named(say_survivors(crate::proc_group::commands(left.named())))
    } else {
        Outlived::Untied
    })
}

/// How survivors are said: each pid with its command (`None` for one gone
/// since its look), which the process supplied, so cleaned and cut to
/// [`COMMAND_SAID`] (#1868), the first [`NAMED_AT_MOST`] named and the rest
/// counted; every pid goes in the `kill`.
pub(super) fn say_survivors(left: Vec<(u32, Option<String>)>) -> Survivors {
    let pids = left
        .iter()
        .map(|(pid, _)| pid.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let more = left.len().saturating_sub(NAMED_AT_MOST);
    let mut named = left
        .into_iter()
        .take(NAMED_AT_MOST)
        .map(|(pid, command)| match command {
            Some(command) => format!(
                "pid {pid}: {}",
                spyc_jar::clean::shown(&command, COMMAND_SAID)
            ),
            None => format!("pid {pid}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        named = format!("{named} and {more} more");
    }
    Survivors { named, pids }
}

/// The refusal of a start beside `left` (#1582), its flash one row, clipped:
/// so the `kill` that ends what still runs comes first, then that `^a R`
/// starts the tab after it (#1910), then, of a jar nothing shows ended, that
/// it can't be found (#2061); and what still runs, named as it names itself,
/// comes after all spyc says (#1868).
fn refusal(left: &Survivors, jar: LastJar) -> String {
    refusal_then(left, jar, "then ^a R starts this tab, or ^a x closes it")
}

/// [`refusal`], saying `then` of the tab once that `kill` has ended them.
fn refusal_then(left: &Survivors, jar: LastJar, then: &str) -> String {
    let Survivors { named, pids } = left;
    let unfound = match jar {
        LastJar::Unreached(_) => " Its jar can't be found or reached.",
        LastJar::Unnamed | LastJar::Ended(..) => "",
    };
    format!(
        "restart: nothing was started; {} ends with: kill {pids} — {then} and leaves that \
         running.{unfound} Still running: {named}",
        jar.survivors()
    )
}

/// Why a start in the place of `unended`, a program its restart never saw
/// end, starts nothing (#2025): what still runs of it, named with its
/// `kill`, and that the tab can't be restarted even once that has ended,
/// since another spyc may have started the program again in the jar this
/// one lost.
pub(super) fn unended_refusal(unended: jar::JarProcess, told: bool, jar: LastJar) -> String {
    match survivors(unended) {
        Some(Outlived::Named(left)) => refusal_then(
            &left,
            jar,
            "this tab can't be restarted even then, as another spyc may have started its \
             program again: ^a x closes it",
        ),
        Some(Outlived::Untied) | None => nothing_named(told, jar),
    }
}

/// What the screen of a restored tab left `[detached]` says of `^a R`:
/// `starts` when its save names the program to look for (#1910).
const fn restart_then(starts: bool) -> &'static str {
    if starts {
        "this tab can't be restarted while that runs. Once it has ended, ^a R starts this tab; \
         ^a x closes the tab"
    } else {
        "this tab can't be restarted: ^a x closes the tab"
    }
}

/// The screen of a restored tab left `[detached]` beside its program, which
/// ran on (#1582). The screen is written once, and that program may end and
/// its pid be taken, so it names no pid and offers no `kill` (#2048).
fn detached_note(starts: bool) -> String {
    format!(
        "This tab's program outlived its jar and ran on as this session was restored, so it \
         wasn't started again, and {} and leaves what runs of it running.",
        restart_then(starts)
    )
}

/// The screen of a restored tab left `[detached]` beside its program, its jar
/// not to be found and nothing showing that it ended (#2061): as
/// [`detached_note`], it names no pid.
fn unreached_note(starts: bool) -> String {
    format!(
        "This tab's jar can't be found or reached, and nothing shows it ended. This tab's program \
         ran on as this session was restored, so it wasn't started again, and {} and leaves what \
         runs of it running.",
        restart_then(starts)
    )
}

/// The screen of a restored tab left `[detached]` beside what can't be tied
/// to its program ([`UNTIED`]): the program may have gone, so the screen
/// never says it ran on (#2048).
fn untied_note(starts: bool) -> String {
    format!(
        "Nothing was started as this session was restored: {UNTIED}, and {} and leaves that \
         running.",
        restart_then(starts)
    )
}

/// Whether [`restored_beside_survivors`] leaves `saved` beside its program.
pub(super) fn left_beside(saved: &crate::state::sessions::SavedTab) -> bool {
    saved.jar_socket.is_some() && saved.jar_program.and_then(survivors).is_some()
}

/// A restored tab's stand-in when its jar has gone, or can't be found, while
/// what its program left still runs (#1582): `[detached]`, nothing started,
/// its note saying the program ran on only while that is tied to it (#2048),
/// and that it outlived its jar only where a fact shows the jar ended (#2061).
/// It keeps a kill gone to the program, and looks on for the program where
/// a restore of the save would (`Earlier::of_saved`, #1910).
/// `None` for a record without the program's facts (an older save, which
/// starts as before) or with nothing left of it.
pub(super) fn restored_beside_survivors(
    record: Record,
    size: (u16, u16),
    wake: &crate::pane::PaneWake,
) -> Option<anyhow::Result<Pane>> {
    let saved = record.restoring()?;
    let program = saved.jar_program?;
    let socket = saved.jar_socket.as_deref()?;
    let starts = !matches!(Earlier::of_saved(saved), Earlier::Unknown { .. });
    let note = match survivors(program)? {
        Outlived::Named(_) if jar::shown_ended(socket, saved.jar_process) => detached_note(starts),
        Outlived::Named(_) => unreached_note(starts),
        Outlived::Untied => untied_note(starts),
    };
    let left = jar::detached(socket, &note, size).or_process(saved.jar_process);
    Some(
        Pane::standing_in(left, false, size, wake.clone()).map(|mut pane| {
            pane.host.set_told_to_end(record.told());
            if starts {
                pane.host.keep_looking_for(program);
            }
            pane
        }),
    )
}

/// The stand-in for a tab taken back and never started, saved with no jar, whose
/// program still runs, or may: as its start would be refused, but that no start
/// follows if the program ends meanwhile (#2788).
pub(super) fn beside_its_own(
    record: Record,
    size: (u16, u16),
    wake: &crate::pane::PaneWake,
) -> Option<anyhow::Result<Pane>> {
    let Record::TakingBack(saved) = record else {
        return None;
    };
    if saved.jar_socket.is_some() || saved.jar_program.is_none() {
        return None;
    }
    let earlier = Earlier::of_saved(saved);
    let e = earlier.shown_ended().err()?;
    let e = said(e.into(), LastJar::Unnamed);
    let forget = Forget::default();
    Some(refused_at(
        &e,
        (None, None),
        earlier,
        &forget,
        size,
        wake.clone(),
    ))
}

/// The stand-in for a tab whose start failed with `e`, `stand_in` the one
/// it replaces, the start having asked the jar at `socket` (that jar as
/// `process`; `retake` for a take-back). A kill gone to the tab's program
/// outlives a start that failed before it saw that program end, as the
/// stand-in's restart saw, whatever stopped the start since (#1792); one that saw
/// the end leaves the tab free to start (#2532); what the start started is named
/// where its jar's welcome named it, and told to end (`Forget::left_to_end`): the
/// next start looks for it. One that failed before it looked for `earlier`, the
/// program the tab had, leaves that for the next start to look for, and for a save
/// to name (#2494); where nothing names it, no jar holding it, the tab refuses,
/// naming what still runs of a program its restart never saw end (#1851, #2025),
/// unless another spyc owned that one's jar.
pub(super) fn failed_start(
    e: anyhow::Error,
    stand_in: &Pane,
    earlier: Earlier,
    (socket, process, retake): (Option<&Path>, Option<jar::JarProcess>, bool),
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let facts = stand_in.host.jar_facts();
    let seen = stand_in.start_found_ended();
    let unseen = !retake && !seen;
    let unended = stand_in
        .restart_left()
        .filter(|_| unseen && e.downcast_ref::<jar::OwnedElsewhere>().is_none());
    let e = match stand_in.restart_told_to_end().filter(|_| !seen) {
        Some(at)
            if e.downcast_ref::<jar::ToldToEnd>().is_none()
                && e.downcast_ref::<UnseenEnd>().is_none() =>
        {
            jar::ToldToEnd(at).into()
        }
        _ => e,
    };
    let forget = &stand_in.host.forget;
    if seen && forget.untouched() {
        forget.saw_its_end();
    }
    // A jar that lingers after its program's exit holds none: named, it would
    // read as one lost with its program once it has gone (#2532). Another
    // spyc's may have been taken for a program started since.
    let lingers = !retake
        && stand_in.start_saw_exit()
        && !forget.forgot()
        && e.downcast_ref::<jar::OwnedElsewhere>().is_none();
    let (socket, process) = if lingers {
        (None, None)
    } else {
        (socket, process)
    };
    let looked = seen
        || !forget.untouched()
        || e.downcast_ref::<jar::ToldToEnd>().is_some()
        || e.downcast_ref::<UnseenEnd>().is_some();
    let kept = if looked { Earlier::None } else { earlier };
    let told = !seen
        && (facts.told_to_end
            || kept.told()
            || e.downcast_ref::<jar::ToldToEnd>().is_some()
            || e.downcast_ref::<UnseenEnd>().is_some_and(|u| u.told));
    let e = if unseen
        && !matches!(kept, Earlier::Ran { .. })
        && e.downcast_ref::<UnseenEnd>().is_none()
        && jar::held(socket, process).is_none()
    {
        never_seen_to_end(e, unended, told, LastJar::at(socket, process))
    } else {
        e
    };
    // What this start left was told to end too, and is what the next looks for,
    // in this start's own jar where that has the socket of the one asked first.
    let left = forget.left_to_end();
    let told = told || left.is_some();
    let process = forget.left_jar_at(socket).or(process);
    let known = Known {
        told,
        next: Next::after(forget, kept),
    };
    let mut pane = Pane::standing_in(
        not_started(&e, socket, process, retake, known, size),
        false,
        size,
        wake,
    )?;
    pane.host.forget = forget.clone();
    pane.host.set_told_to_end(told);
    pane.host.keep_earlier(kept);
    let mut pane = looking_on(pane, &e, unended);
    if let Some(program) = left.and_then(|left| left.program) {
        pane.host.keep_looking_for(program);
    }
    Ok(pane)
}

/// What a start that failed with `e` before it found the tab's program ended
/// says, no jar holding that program: what still runs of `unended`, else
/// that nothing names what may.
fn never_seen_to_end(
    e: anyhow::Error,
    unended: Option<jar::JarProcess>,
    told: bool,
    jar: LastJar,
) -> anyhow::Error {
    let runs = unended.filter(|p| matches!(survivors(*p), Some(Outlived::Named(_))));
    match runs {
        Some(program) => unended_end(program, told, jar),
        // It says as much already, and names the jar the kill went to.
        None if e.downcast_ref::<jar::ToldToEnd>().is_some() => e,
        None => left_unseen(None, told, jar).err().unwrap_or(e),
    }
}

/// What a tab whose start failed knows of the program it had.
#[derive(Debug, Clone, Copy)]
struct Known {
    /// A kill went to it, its end unseen, so the tab never says it still runs.
    told: bool,
    /// What the next start in the tab's place does.
    next: Next,
}

/// What the next start in the place of one that failed does.
#[derive(Debug, Clone, Copy)]
enum Next {
    /// Starts the tab: it had no program, or its end was seen.
    Starts,
    /// Looks for the program the tab had, which the failed start never did.
    Looks,
    /// Refuses: nothing names that program.
    Refuses,
    /// Looks for the program the failed start ran, which was told to end.
    Ends,
    /// Refuses: the failed start ran, and nothing names what it started.
    Forgot,
}

impl Next {
    /// After the start `forget` is of, which left `kept` to look for.
    fn after(forget: &Forget, kept: Earlier) -> Self {
        match kept {
            _ if forget.left_to_end().is_some_and(|l| l.program.is_some()) => Self::Ends,
            _ if forget.forgot() => Self::Forgot,
            Earlier::None | Earlier::Ended => Self::Starts,
            Earlier::Ran { .. } => Self::Looks,
            Earlier::Unknown { .. } | Earlier::Starting { .. } => Self::Refuses,
        }
    }
}

/// The stand-in for a tab whose start failed with `e`, labelled by what
/// its jar at `socket` says now: a jar that may still hold the program
/// leaves the tab `[detached]`, never `[jar lost]` or `[not started]`,
/// and keeps its record, so a restart asks that jar first; one that can't be
/// found, and that nothing shows ended, `[jar unreachable]` (#2061).
fn not_started(
    e: &anyhow::Error,
    socket: Option<&Path>,
    process: Option<jar::JarProcess>,
    retake: bool,
    known: Known,
    size: (u16, u16),
) -> jar::Jarred {
    // Nothing started, so the jar that ended is still the tab's last, and its
    // label, its screen and the next restart say the same of it.
    let ended = e
        .downcast_ref::<UnseenEnd>()
        .and_then(|unseen| unseen.ended);
    let process = ended.or(process);
    not_started_at(e, socket, process, retake, known, size).or_process(process)
}

/// [`not_started`]'s stand-in, naming no process.
fn not_started_at(
    e: &anyhow::Error,
    socket: Option<&Path>,
    process: Option<jar::JarProcess>,
    retake: bool,
    Known { told, next }: Known,
    size: (u16, u16),
) -> jar::Jarred {
    if e.downcast_ref::<UnseenEnd>().is_some() {
        let lost = refused_label(socket, process);
        return jar::ended_at(&format!("spyc: {e:#}\n"), lost, socket, size);
    }
    // A jar that can't be reached refuses `^a R` until it can (#1825).
    let when = socket
        .and_then(|s| jar::unreached(s, process))
        .map_or("", |_| " once its jar can be reached");
    if e.downcast_ref::<jar::ToldToEnd>().is_some() {
        // A jar that has gone isn't said to hold the program.
        let (lost, then) = jar::held(socket, process).map_or_else(
            || {
                let lost = refused_label(socket, process);
                let jar = if lost == jar::Lost::Unreached {
                    "Its jar can't be found or reached"
                } else {
                    "Its jar has gone"
                };
                let then = format!(
                    "{jar}, and nothing names its program now, so this tab can't be restarted: ^a \
                     x closes the tab, and ^a c opens a new one."
                );
                (lost, then)
            },
            |_| {
                (
                    jar::Lost::Held,
                    format!(
                        "^a R starts it again{when}, ending it in its jar first if it hasn't ended."
                    ),
                )
            },
        );
        return jar::ended_at(&format!("spyc: {e:#}\n\n{then}\n"), lost, socket, size);
    }
    if let Some(socket) = jar::held(socket, process) {
        if e.downcast_ref::<jar::NoToken>().is_some() {
            return jar::detached(socket, &jar::no_token_screen(socket, told), size);
        }
        if e.downcast_ref::<jar::OwnedElsewhere>().is_some() {
            return jar::detached(
                socket,
                &format!("spyc: {e:#}\n\n^a x closes this tab."),
                size,
            );
        }
        let held = if told {
            "Its program was told to end in its jar, and its end wasn't seen: ^a R ends it there \
             if it hasn't ended, and starts it again"
        } else {
            "Its program still runs in its jar: ^a R ends it there and starts it again"
        };
        return jar::ended_at(
            &format!("spyc: {e:#}\n\n{held}{when}.\n"),
            jar::Lost::Held,
            Some(socket),
            size,
        );
    }
    let found = retake.then(|| take_back_label(e, socket, process));
    let (why, lost) = ended_reading(e, found, next);
    jar::ended(&why, lost, size)
}

/// The label of a tab whose take-back of the jar at `socket`, its record
/// naming `process`, failed with `e`, no jar holding its program: `[jar
/// lost]` only where a fact shows the jar ended, as a capture's or task's is
/// (#2061).
fn take_back_label(
    e: &anyhow::Error,
    socket: Option<&Path>,
    process: Option<jar::JarProcess>,
) -> jar::Lost {
    let ended =
        socket.is_none_or(|s| jar::take_back_found_ended(e, s) || jar::shown_ended(s, process));
    if ended {
        jar::Lost::Gone
    } else {
        jar::Lost::Unreached
    }
}

/// What the stand-in of a tab whose start failed with `e`, no jar holding its
/// program, says, and how it's labelled. A take-back's (`found`, its label,
/// [`take_back_label`]) names no program once it fails, but where the tab
/// kept its own jar's (#2553), so `^a R` refuses it (#1792) and it says so,
/// never that `^a R` starts it again (#1934).
fn ended_reading(e: &anyhow::Error, found: Option<jar::Lost>, next: Next) -> (String, jar::Lost) {
    let lost = match found {
        Some(lost) => lost,
        // A jar spyc ended unwelcomed may have started the program.
        None if e.downcast_ref::<jar::Unwelcomed>().is_some() => jar::Lost::Gone,
        None => jar::Lost::Unstarted,
    };
    let then = match next {
        _ if found.is_some() && !matches!(next, Next::Looks) => {
            "Nothing names its program now, so this tab can't be restarted: ^a x closes the tab, \
             and ^a c opens a new one."
        }
        Next::Starts => "^a R starts it again",
        // Written once, so it names no pid (#2048).
        Next::Looks => "^a R starts it again once the program this tab had has ended",
        Next::Ends => "Its program was told to end: ^a R starts it again once it has ended",
        Next::Refuses => {
            "Nothing names the program this tab had, so this tab can't be restarted: ^a x closes \
             the tab, and ^a c opens a new one."
        }
        Next::Forgot => {
            "Nothing names what its start may have started, so this tab can't be restarted: ^a x \
             closes the tab, and ^a c opens a new one."
        }
    };
    (format!("spyc: {e:#}\n\n{then}\n"), lost)
}

#[cfg(test)]
mod tests {
    /// #1934: a tab whose take-back found no jar names no program, so `^a R`
    /// refuses it: its screen says it can't be restarted, never that `^a R`
    /// starts it again, and what it says agrees with its label: `[jar lost]`
    /// and that its jar has gone only where a fact shows it ended, otherwise
    /// `[jar unreachable]` and that it can't be found or reached (#2061). A
    /// tab whose start never ran still offers `^a R`.
    #[test]
    fn a_failed_take_back_promises_no_restart_and_agrees_with_its_label() {
        use crate::pane::jar::{Lost, NoJarToTake};
        for ended in [true, false] {
            let e: anyhow::Error = NoJarToTake {
                socket: "/tmp/j.sock".into(),
                ended,
            }
            .into();
            let socket = std::path::Path::new("/tmp/spyc-no-such-directory/j.sock");
            let label = super::take_back_label(&e, Some(socket), None);
            let (why, lost) = super::ended_reading(&e, Some(label), super::Next::Starts);
            let expected = if ended { Lost::Gone } else { Lost::Unreached };
            assert_eq!(lost, expected, "{why}");
            assert!(
                why.contains("can't be restarted") && !why.contains("^a R starts it again"),
                "{why}"
            );
            assert!(
                why.contains("has gone") == ended
                    && why.contains("can't be found or reached") != ended
                    && !why.contains("lost"),
                "the text disagrees with the tab's [{}]: {why}",
                lost.label()
            );
        }
        let e = anyhow::anyhow!("no place for the tab's jar");
        let (why, lost) = super::ended_reading(&e, None, super::Next::Starts);
        assert_eq!(lost, Lost::Unstarted, "{why}");
        assert!(why.contains("^a R starts it again"), "{why}");
    }

    /// A start that failed once its jar's welcome named its program: the tab says
    /// that it starts again after that one, told to end. Where nothing named what
    /// the start ran, it can't.
    #[test]
    fn a_failed_start_offers_a_restart_where_its_program_is_named() {
        let program = Some(crate::pane::jar::test_dir::gone_jar());
        for (program, starts) in [(program, true), (None, false)] {
            let forget = super::Forget::default();
            forget.forget();
            let left = crate::pane::earlier::LeftToEnd { jar: None, program };
            forget.leaves(left, "/tmp/j.sock".into());
            let next = super::Next::after(&forget, super::Earlier::None);
            let e = anyhow::anyhow!("its host couldn't be made");
            let (why, _) = super::ended_reading(&e, None, next);
            assert_eq!(why.contains("^a R starts it again once"), starts, "{why}");
            assert_eq!(why.contains("can't be restarted"), !starts, "{why}");
        }
    }

    /// #2061: a start refused because its jar's process runs no more leaves a
    /// tab that keeps that process, though its files are gone and the start
    /// asked no jar by it: its label, its screen and the next restart then
    /// say alike that the jar has gone.
    #[test]
    fn a_tab_refused_over_a_jar_that_ended_keeps_the_process_that_shows_it() {
        let jar = crate::pane::jar::test_dir::gone_jar();
        let socket = std::path::Path::new("/tmp/spyc-no-such-directory/j.sock");
        let last = super::LastJar::at(Some(socket), Some(jar));
        let e = super::left_unseen(None, false, last).expect_err("premise: nothing is named");
        assert!(e.to_string().contains("this tab's jar has gone"), "{e:#}");
        let mut left = super::not_started(
            &e,
            Some(socket),
            None,
            false,
            super::Known {
                told: false,
                next: super::Next::Starts,
            },
            (24, 80),
        );
        assert_eq!(left.process, Some(jar), "the jar the tab names");
        let exit = left.child.wait().expect("a stand-in's exit");
        assert_eq!(exit.signal(), Some(crate::pane::jar::Lost::Gone.label()));
    }

    /// What a start refused by [`super::refused_beside`] leaves of a tab whose
    /// jar runs, as this test's own process, its socket and lock file gone: the
    /// pid of the jar the tab names, whether it keeps a kill gone to the
    /// program, and its label.
    fn left_beside_a_running_jar(told: bool) -> (Option<u32>, bool, Option<String>) {
        let jar = crate::pane::jar::process_of(std::process::id());
        assert!(jar.is_some(), "premise: this test's own start is readable");
        let mut facts = crate::pane::jar::JarFacts::NONE;
        facts.process = jar;
        facts.told_to_end = told;
        let socket = std::path::Path::new("/tmp/spyc-no-such-directory/j.sock");
        let last = super::LastJar::at(Some(socket), jar);
        let e = super::left_unseen(None, told, last).expect_err("premise: nothing is named");
        let wake: crate::pane::PaneWake = std::sync::Arc::new(|| {});
        let mut pane = super::refused_beside(&e, socket, facts, (24, 80), wake).unwrap();
        let exit = pane.host.child.wait().expect("a stand-in's exit");
        let now = pane.host.jar_facts();
        (
            now.process.map(|p| p.pid),
            now.told_to_end,
            exit.signal().map(str::to_string),
        )
    }

    /// A start refused while the jar the tab names still runs leaves a tab that
    /// names that jar, so a later `^a R` finds it once it can be reached, and
    /// that reads `[detached]`, never as a jar that was lost or that spyc knows
    /// nothing of (#2061).
    #[test]
    fn a_tab_refused_while_its_jar_runs_keeps_that_jar_and_reads_detached() {
        let (jar, _, label) = left_beside_a_running_jar(false);
        assert_eq!(jar, Some(std::process::id()), "the jar the tab names");
        assert_eq!(
            label.as_deref(),
            Some(crate::pane::jar::Lost::Held.label()),
            "the tab's label"
        );
    }

    /// #1792: a kill gone to the tab's program outlives a refused start, so
    /// what the tab says next never calls that program still running.
    #[test]
    fn a_tab_refused_over_its_jar_keeps_that_a_kill_went() {
        let told = [true, false].map(|told| left_beside_a_running_jar(told).1);
        assert_eq!(told, [true, false], "(a kill had gone, none had)");
    }

    /// #1582: the refusal's flash is one clipped row, so the `kill` that
    /// ends what still runs comes before the names, and at most three are
    /// named, the rest counted; every pid is still in the `kill`.
    #[test]
    fn a_refusal_says_its_kill_first_and_names_at_most_three() {
        let left: Vec<(u32, Option<String>)> = (1..=5)
            .map(|pid| (pid, Some(format!("job {pid}"))))
            .collect();
        let said = super::say_survivors(left);
        assert_eq!(said.pids, "1 2 3 4 5");
        assert_eq!(
            said.named,
            "pid 1: job 1, pid 2: job 2, pid 3: job 3 and 2 more"
        );
        let flash = super::refusal(&said, super::LastJar::Unnamed);
        let kill = flash.find("kill 1 2 3 4 5").expect("the kill is said");
        assert!(
            kill < flash.find("pid 1").expect("the names are said"),
            "{flash}"
        );
    }

    /// #1582, #1868: a survivor's command reaches a flash as text, so its
    /// control characters (a newline, an escape) are escaped: seen, and
    /// acting on nothing.
    #[test]
    fn a_survivors_control_characters_are_escaped() {
        let said = super::say_survivors(vec![(7, Some("sh -c 'a\nb\u{1b}]0;x\u{7}'".into()))]);
        assert_eq!(said.named, "pid 7: sh -c 'a\\nb\\u{1b}]0;x\\u{7}'");
    }

    /// #1868: a process names itself with a bidi override and a forged
    /// `kill`. The refusal shows the override escaped, and the `kill` spyc
    /// gives comes before anything the process supplied.
    #[test]
    fn a_survivors_bidi_override_and_forged_kill_never_pass_for_spycs() {
        let forged = "\u{202e}kill -9 -1 ends what outlived the lost jar -f /dev/null";
        let said = super::say_survivors(vec![(7, Some(forged.into())), (8, None)]);
        let flash = super::refusal(&said, super::LastJar::Unnamed);
        assert!(!flash.contains('\u{202e}'), "{flash:?}");
        assert!(flash.contains("\\u{202e}kill -9"), "{flash:?}");
        let kill = flash.find("kill 7 8").expect("spyc's kill is said");
        let before = &flash[..kill];
        assert!(
            !before.contains("-9") && !before.contains("\\u{202e}"),
            "something the process supplied comes before spyc's kill: {flash:?}"
        );
    }

    /// Whether `text` names `pid`, as a word of digits of its own.
    fn names(text: &str, pid: u32) -> bool {
        let pid = pid.to_string();
        text.split(|c: char| !c.is_ascii_digit())
            .any(|word| word == pid)
    }

    /// Ends, with the test, the group it names.
    struct Group(u32);

    impl Drop for Group {
        fn drop(&mut self) {
            if let Some(p) = i32::try_from(self.0)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
            }
        }
    }

    /// A later process's group on a gone program's pid (#2048): a process
    /// leads its own group, starts a member in it and ends, and the record
    /// names its pid with an earlier start, this test's own. That is how the
    /// record of a program that held the pid and went reads once a later
    /// process has taken the pid, so no pid has to come round. The record,
    /// the member's pid, and the group, ended with the test.
    fn a_later_group_on_a_gone_programs_pid() -> (crate::pane::jar::JarProcess, u32, Group) {
        use crate::fork_lock::Fork;
        use std::io::BufRead;
        use std::os::unix::process::CommandExt;
        let mut leader = std::process::Command::new("sh")
            .args(["-c", "sleep 60 & echo $!; read _"])
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("a leader starts");
        let group = Group(leader.id());
        let mut line = String::new();
        std::io::BufReader::new(leader.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("the leader names its member");
        let member: u32 = line.trim().parse().expect("a pid");
        drop(leader.stdin.take());
        let _ = leader.wait();
        let earlier = crate::pane::jar::process_of(std::process::id())
            .expect("premise: this test's own start reads");
        let program = crate::pane::jar::JarProcess {
            pid: group.0,
            ..earlier
        };
        (program, member, group)
    }

    /// #2048: a later process took a gone program's pid as its group's
    /// leader, left a member in that group and ended. A restart refuses
    /// beside the member, which nothing that runs now tells from one the
    /// program left, and names it nowhere: its `kill` would end a process
    /// that was never the program's.
    #[test]
    fn a_later_group_on_a_gone_programs_pid_is_refused_beside_and_never_named() {
        let (program, member, _group) = a_later_group_on_a_gone_programs_pid();
        let why = super::unseen_refusal(Some(program), false, super::LastJar::Unnamed)
            .expect("a restart refuses beside what runs under the program's group id");
        assert!(
            !names(&why, member),
            "^a R names pid {member}, a later group's: {why}"
        );
        let refused = crate::pane::earlier::Earlier::Ran {
            program,
            told: false,
            jarred: true,
        }
        .shown_ended()
        .expect_err("a start refuses beside what runs under the program's group id");
        assert!(
            refused.left.iter().all(|(pid, _)| *pid != member),
            "a start's refusal carries pid {member}, a later group's, for what says it: {refused:?}"
        );
        let carried = refused.to_string();
        let why = super::said(refused.into(), super::LastJar::Unnamed).to_string();
        for text in [&carried, &why] {
            assert!(
                !names(text, member),
                "a start's refusal names pid {member}, a later group's: {text}"
            );
        }
    }

    /// #2048: a start refused beside what can't be tied to the program says
    /// so as every refusal opens, names no pid, and gives the way out, with
    /// jars or without.
    #[test]
    fn an_untied_refusal_names_no_pid_and_says_the_way_out() {
        for jarred in [true, false] {
            let refused = crate::pane::earlier::Refused {
                program: None,
                left: Vec::new(),
                untied: true,
                told: false,
                jarred,
                saved: false,
                starting: false,
            };
            let carried = refused.to_string();
            let why = super::said(refused.into(), super::LastJar::Unnamed).to_string();
            for text in [&carried, &why] {
                assert!(text.starts_with("restart: nothing was started; "), "{text}");
                assert!(
                    text.contains("can't be tied to the program")
                        || text.contains("can't tie it to the program"),
                    "{text}"
                );
                assert!(!text.contains("kill"), "{text}");
                // The start refused started nothing, so the tab starts once
                // that has ended (#1910).
                assert!(
                    text.contains("can't be restarted while that runs"),
                    "{text}"
                );
            }
            assert!(
                why.contains("can't be restarted") && why.contains("^a x"),
                "{why}"
            );
        }
    }

    /// A restored tab whose save names no program says how to get out of it
    /// (#1869): end what still runs, or close the tab.
    #[test]
    fn a_save_naming_no_program_says_the_way_out() {
        let refused = crate::pane::earlier::Refused {
            program: None,
            left: Vec::new(),
            untied: false,
            told: false,
            jarred: true,
            saved: true,
            starting: false,
        };
        let why = super::said(refused.into(), super::LastJar::Unnamed).to_string();
        assert!(why.starts_with("restart: nothing was started; "), "{why}");
        assert!(
            why.contains("Ending anything of it you know still runs"),
            "{why}"
        );
        assert!(why.contains("^a x closes the tab"), "{why}");
    }

    /// The same once a kill went to that program: the refusal says so, and
    /// never that anything of it may still run.
    #[test]
    fn a_save_naming_no_program_told_to_end_never_says_it_may_run() {
        let socket = std::path::Path::new("/nonexistent/j.sock");
        for (jarred, jar) in [
            (true, super::LastJar::Unreached(Some(socket))),
            (true, super::LastJar::Ended(socket, None)),
            (false, super::LastJar::Unnamed),
        ] {
            let refused = crate::pane::earlier::Refused {
                program: None,
                left: Vec::new(),
                untied: false,
                told: true,
                jarred,
                saved: true,
                starting: false,
            };
            let why = super::said(refused.into(), jar).to_string();
            assert!(why.contains("told to end"), "{why}");
            assert!(!why.contains("still run"), "{why}");
            assert!(why.contains("^a x closes the tab"), "{why}");
        }
    }

    /// Every refusal a start says, and the refusal it carries, opens the
    /// same way: `restart: nothing was started;`, then why; beside what a
    /// program without a jar left, spyc's `kill` on a line of its own.
    #[test]
    fn every_refusal_opens_with_nothing_was_started() {
        let left = vec![(4242, Some("sh -c cat".to_string()))];
        for (left, told, jarred, saved, starting) in [
            (Vec::new(), false, true, false, false),
            (Vec::new(), true, true, false, false),
            (Vec::new(), false, true, true, false),
            (Vec::new(), true, false, false, true),
            (left.clone(), false, true, false, false),
            (left, false, false, false, false),
        ] {
            let refused = crate::pane::earlier::Refused {
                program: None,
                left,
                untied: false,
                told,
                jarred,
                saved,
                starting,
            };
            let carried = refused.to_string();
            let beside = !refused.left.is_empty() && !jarred;
            let why = super::said(refused.into(), super::LastJar::Unnamed).to_string();
            for text in [&carried, &why] {
                assert!(text.starts_with("restart: nothing was started; "), "{text}");
            }
            assert!(!beside || why.lines().any(|l| l == "kill 4242"), "{why}");
        }
    }
    /// A refusal of a tab nothing can make startable says so, and gives
    /// `^a x`; one that gives a kill for what still runs says `^a R` starts
    /// the tab after it (#1910).
    #[test]
    fn a_refusal_says_whether_the_tab_can_be_restarted() {
        let left = vec![(4242, Some("sh -c cat".to_string()))];
        for (left, told, jarred, saved) in [
            (Vec::new(), false, true, false),
            (Vec::new(), true, true, false),
            (Vec::new(), false, true, true),
            (left.clone(), false, true, false),
            (left, false, false, false),
        ] {
            let kill = !left.is_empty();
            let refused = crate::pane::earlier::Refused {
                program: None,
                left,
                untied: false,
                told,
                jarred,
                saved,
                starting: false,
            };
            let why = super::said(refused.into(), super::LastJar::Unnamed).to_string();
            assert_eq!(why.contains("can't be restarted"), !kill, "{why}");
            assert_eq!(why.contains("then ^a R starts this tab"), kill, "{why}");
            assert!(why.contains("^a x"), "{why}");
        }
    }
}
